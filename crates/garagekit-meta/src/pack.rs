//! Vehicle resource packing: merge several car resources into one.
//!
//! Planning reads files but never writes. Stream subfolders are flattened because
//! FiveM resolves assets by filename. Conflicts keep the first input with an error.
//! Review issues before applying; label Lua is copied verbatim, not sandboxed.

use crate::{checks::Level, metas::MetaKind, resource::FileKind, workspace::Workspace};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs, io,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Debug, Clone, Serialize)]
pub struct PackIssue {
    pub level: Level,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CopyFile {
    pub source: PathBuf,
    pub destination: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackPlan {
    pub name: String,
    pub copies: Vec<CopyFile>,
    /// Destination relative path to generated text, including separately retained metas.
    pub metas: BTreeMap<String, String>,
    pub manifest: String,
    pub issues: Vec<PackIssue>,
}

impl PackPlan {
    pub fn has_errors(&self) -> bool {
        self.issues.iter().any(|i| i.level == Level::Error)
    }
    fn issue(&mut self, level: Level, text: String) {
        self.issues.push(PackIssue { level, text });
    }
}

/// FiveM wildcards, case-folded: when carrying declarations over, matching too much is harmless.
fn matches(pattern: &str, path: &str) -> bool {
    crate::checks::fivem_match(&pattern.to_ascii_lowercase(), &path.to_ascii_lowercase())
}

fn quote(s: &str) -> String {
    format!(
        "'{}'",
        s.replace('\\', "\\\\")
            .replace('\'', "\\'")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
    )
}

fn collision(
    p: &mut PackPlan,
    seen: &mut HashMap<String, String>,
    key: String,
    owner: &str,
    consequence: &str,
) {
    if let Some(first) = seen.get(&key) {
        p.issue(
            Level::Error,
            format!("Duplicate {key} in {first} and {owner}. {consequence}"),
        );
    } else {
        seen.insert(key, owner.into());
    }
}

/// Plan a pack without writes. Repeated resource indices are ignored.
pub fn plan(ws: &Workspace, resources: &[usize], name: &str) -> PackPlan {
    let mut p = PackPlan {
        name: name.into(),
        copies: vec![],
        metas: BTreeMap::new(),
        manifest: String::new(),
        issues: vec![],
    };
    let mut selected = HashSet::new();
    let mut streams: HashMap<String, PathBuf> = HashMap::new();
    let mut ids = HashMap::new();
    let mut blocks: BTreeMap<MetaKind, BTreeMap<String, String>> = BTreeMap::new();
    let mut extras: BTreeMap<MetaKind, BTreeMap<String, String>> = BTreeMap::new();
    let mut declarations = BTreeSet::new();
    let mut scripts = Vec::new();
    let mut prefixes = HashSet::new();
    let mut vehicle_models = HashSet::new();
    for &ri in resources {
        if !selected.insert(ri) {
            continue;
        }
        let Some(r) = ws.resources.get(ri) else {
            p.issue(
                Level::Error,
                format!("Resource index {ri} does not exist; it was excluded."),
            );
            continue;
        };
        if r.is_escrowed() {
            p.issue(Level::Error, format!("{} was excluded: Asset Escrow is bound to its resource name, so its encrypted files cannot work in this pack.", r.name));
            continue;
        }
        // Named after the source resource; a second copy of the same name gets its index too.
        let mut prefix = format!("data/{}", r.name);
        if !prefixes.insert(prefix.to_ascii_lowercase()) {
            prefix = format!("data/{}_{ri}", r.name);
            prefixes.insert(prefix.to_ascii_lowercase());
        }
        let mut remap = HashMap::new();
        for m in &r.metas {
            if let Some(e) = &m.error {
                p.issue(Level::Error, format!("{}/{} was left out because its XML cannot be read: {e}. Its settings will be missing.", r.name, m.rel));
                continue;
            }
            for repair in &m.repairs {
                p.issue(
                    Level::Info,
                    format!("{}/{}: {repair} before merging.", r.name, m.rel),
                );
            }
            let d = &m.data;
            for v in &d.vehicles {
                collision(
                    &mut p,
                    &mut ids,
                    format!("spawn name {}", v.model_name.to_ascii_lowercase()),
                    &r.name,
                    "Only one car definition will win.",
                );
            }
            for h in &d.handling {
                collision(
                    &mut p,
                    &mut ids,
                    format!("handling name {}", h.handling_name.to_ascii_lowercase()),
                    &r.name,
                    "Cars may use the wrong handling.",
                );
            }
            for k in &d.kits {
                if let Some(id) = k.id {
                    collision(
                        &mut p,
                        &mut ids,
                        format!("mod kit id {id}"),
                        &r.name,
                        "Mod shop options may disappear or belong to another car.",
                    );
                }
            }
            for (kind, entries) in [("siren", &d.sirens), ("light", &d.lights)] {
                for e in entries {
                    if let Some(id) = e.id {
                        collision(
                            &mut p,
                            &mut ids,
                            format!("{kind} id {id}"),
                            &r.name,
                            "Cars may use the wrong lights or sirens.",
                        );
                    }
                }
            }
            let containers: &[&str] = match m.kind {
                MetaKind::Vehicles => &["InitDatas", "txdRelationships"],
                MetaKind::Carcols => &["Kits", "Lights", "Sirens"],
                MetaKind::Carvariations => &["variationData"],
                MetaKind::Handling => &["HandlingData"],
                _ => &[],
            };
            let dest = if containers.is_empty() {
                format!("{prefix}/{}", m.rel)
            } else {
                format!("data/{}", m.kind.label())
            };
            remap.insert(m.rel.to_ascii_lowercase(), dest.clone());
            if let Some(label) = m.kind.data_file_type() {
                declarations.insert((label.to_string(), dest.clone()));
            }
            if containers.is_empty() {
                p.metas.insert(dest, m.text.clone());
                continue;
            }
            // Copy typed item spans, including all nested fields, verbatim.
            let groups = blocks.entry(m.kind).or_default();
            macro_rules! append {
                ($tag:literal, $items:expr) => {
                    for item in $items {
                        let out = groups.entry($tag.into()).or_default();
                        out.push_str(&m.text[item.span.clone()]);
                        out.push('\n');
                    }
                };
            }
            // FiveM has one definition per spawn name. Keep the same first-input
            // winner as streamed files, rather than emitting ambiguous duplicates.
            for item in &d.vehicles {
                if vehicle_models.insert(item.model_name.to_ascii_lowercase()) {
                    let out = groups.entry("InitDatas".into()).or_default();
                    out.push_str(&m.text[item.span.clone()]);
                    out.push('\n');
                }
            }
            append!("txdRelationships", &d.txd_relationships);
            append!("Kits", &d.kits);
            append!("Lights", &d.lights);
            append!("Sirens", &d.sirens);
            append!("variationData", &d.variations);
            append!("HandlingData", &d.handling);
            // Preserve root settings such as residentTxd as well.
            if let Some(doc) = crate::xml::parse(&m.text) {
                for node in doc.root_element().children().filter(|n| n.is_element()) {
                    let tag = node.tag_name().name();
                    if containers.contains(&tag) {
                        continue;
                    }
                    let raw = &m.text[node.range()];
                    let old = extras
                        .entry(m.kind)
                        .or_default()
                        .entry(tag.into())
                        .or_insert_with(|| raw.into());
                    if old != raw {
                        p.issue(Level::Warning, format!("{}/{} has a different {tag} root setting. The first value was kept; check it before starting the pack.", r.name, m.rel));
                    }
                }
            }
        }
        for f in &r.files {
            let src = r.path_of(f);
            // Outside stream/ FiveM never streams a file (e.g. backups), so neither does the pack;
            // loose downloads without a manifest are the exception, their models are meant to be.
            if f.in_stream || (r.manifest.is_none() && f.kind.is_streamed()) {
                if let Some(first) = streams.get(&f.name_lower) {
                    match (fs::read(first), fs::read(&src)) {
                        (Ok(a), Ok(b)) if a == b => {},
                        (Ok(_), Ok(_)) => p.issue(Level::Error, format!("Stream file {} has different content in {} and {}. FiveM streams by filename; only the first copy was kept, so the other car may look wrong.", f.name_lower, first.display(), src.display())),
                        _ => p.issue(Level::Error, format!("Cannot compare stream file {}. Only the first copy was kept; check the source files.", src.display())),
                    }
                    continue;
                }
                streams.insert(f.name_lower.clone(), src.clone());
                p.copies.push(CopyFile {
                    source: src,
                    destination: format!("stream/{}", f.name_lower),
                });
                continue;
            }
            if r.metas.iter().any(|m| m.rel == f.rel) {
                continue;
            }
            if f.name_lower == "fxmanifest.lua" || f.name_lower == "__resource.lua" {
                continue;
            }
            let server = r
                .manifest
                .as_ref()
                .is_some_and(|m| m.server_scripts.iter().any(|s| matches(s, &f.rel)));
            let code = f.kind == FileKind::Lua
                || [".js", ".dll", ".cs"]
                    .iter()
                    .any(|ext| f.name_lower.ends_with(ext));
            if code {
                let label = !server
                    && f.kind == FileKind::Lua
                    && fs::read_to_string(&src)
                        .is_ok_and(|s| !crate::labels::scan_lua(&s).is_empty());
                if label {
                    let dest = format!("{prefix}/{}", f.rel);
                    scripts.push(dest.clone());
                    p.copies.push(CopyFile {
                        source: src,
                        destination: dest,
                    });
                } else {
                    p.issue(Level::Warning, format!("{}/{} was left out: server scripts and other code are not merged. Features provided by that script will be missing.", r.name, f.rel));
                }
                continue;
            }
            let dest = format!("{prefix}/{}", f.rel);
            remap.insert(f.rel.to_ascii_lowercase(), dest.clone());
            p.copies.push(CopyFile {
                source: src,
                destination: dest,
            });
        }
        if let Some(man) = &r.manifest {
            let mut seen_declarations = HashSet::new();
            for df in &man.data_files {
                if !seen_declarations
                    .insert((df.kind.to_ascii_uppercase(), df.path.to_ascii_lowercase()))
                {
                    continue;
                }
                // FiveM audio declarations refer to a logical .dat path or an AWC
                // directory rather than the actual .dat151.rel/.dat54.rel files.
                let suffix = match df.kind.as_str() {
                    "AUDIO_GAMEDATA" => Some("151.rel"),
                    "AUDIO_SOUNDDATA" => Some("54.rel"),
                    "AUDIO_SYNTHDATA" => Some("10.rel"),
                    _ => None,
                };
                let mut found: Vec<_> = remap
                    .iter()
                    .filter(|(rel, _)| matches(&df.path, rel))
                    .map(|(_, dest)| dest.clone())
                    .collect();
                if let Some(suffix) = suffix {
                    if remap
                        .keys()
                        .any(|rel| matches(&format!("{}{suffix}", df.path), rel))
                    {
                        found.push(format!("{prefix}/{}", df.path));
                    }
                } else if df.kind == "AUDIO_WAVEPACK" {
                    let directory =
                        format!("{}/", df.path.trim_end_matches('/').to_ascii_lowercase());
                    if remap.keys().any(|rel| rel.starts_with(&directory)) {
                        found.push(format!("{prefix}/{}", df.path.trim_end_matches('/')));
                    }
                }
                if found.is_empty() {
                    p.issue(Level::Warning, format!("{}/{} ({}) matches no file in that resource, so it was left out of the pack. It couldn't have been loading before either.", r.name, df.path, df.kind));
                }
                for dest in found {
                    declarations.insert((df.kind.clone(), dest));
                }
            }
            for dep in &man.dependencies {
                p.issue(Level::Warning, format!("{} depends on {dep}. Dependencies are not copied; keep required resources running separately.", r.name));
            }
            for script in man
                .server_scripts
                .iter()
                .chain(&man.shared_scripts)
                .chain(&man.client_scripts)
            {
                if script.starts_with('@') {
                    p.issue(Level::Warning, format!("{}/{} was left out: external scripts are not merged. Features provided by that script will be missing.", r.name, script));
                }
            }
        }
    }
    for (kind, groups) in blocks {
        let (root, tags): (&str, &[&str]) = match kind {
            MetaKind::Vehicles => (
                "CVehicleModelInfo__InitDataList",
                &["InitDatas", "txdRelationships"],
            ),
            MetaKind::Carcols => ("CVehicleModelInfoVarGlobal", &["Kits", "Lights", "Sirens"]),
            MetaKind::Carvariations => ("CVehicleModelInfoVariation", &["variationData"]),
            MetaKind::Handling => ("CHandlingDataMgr", &["HandlingData"]),
            _ => unreachable!(),
        };
        let mut text = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<{root}>\n");
        if let Some(values) = extras.get(&kind) {
            for raw in values.values() {
                text.push_str(raw);
                text.push('\n');
            }
        }
        for tag in tags {
            text.push_str(&format!(
                "<{tag}>\n{}</{tag}>\n",
                groups.get(*tag).map(String::as_str).unwrap_or("")
            ));
        }
        text.push_str(&format!("</{root}>\n"));
        p.metas.insert(format!("data/{}", kind.label()), text);
    }
    p.manifest =
        "-- Pack generated by GarageKit.\nfx_version 'cerulean'\ngame 'gta5'\n\nfiles {\n".into();
    let files: BTreeSet<_> = p
        .metas
        .keys()
        .cloned()
        .chain(
            p.copies
                .iter()
                .map(|f| f.destination.clone())
                .filter(|s| !s.starts_with("stream/")),
        )
        .collect();
    for file in files {
        p.manifest.push_str(&format!("    {},\n", quote(&file)));
    }
    p.manifest.push_str("}\n");
    for (kind, path) in declarations {
        p.manifest
            .push_str(&format!("data_file {} {}\n", quote(&kind), quote(&path)));
    }
    if !scripts.is_empty() {
        p.manifest.push_str("client_scripts {\n");
        for s in scripts {
            p.manifest.push_str(&format!("    {},\n", quote(&s)));
        }
        p.manifest.push_str("}\n");
    }
    p.issues.sort_by_key(|i| i.level);
    p
}

fn safe_relative(s: &str) -> bool {
    !s.is_empty()
        && !s.contains('\\')
        && !s.contains(':')
        && Path::new(s)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

/// Write to a temporary sibling and rename at completion. Error issues block applying; warnings are advisory.
/// Existing nonempty output directories are never replaced.
pub fn apply(plan: &PackPlan, out_dir: &Path) -> io::Result<()> {
    if plan.has_errors() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            plan.issues
                .iter()
                .filter(|i| i.level == Level::Error)
                .map(|i| i.text.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    }
    let mut paths = HashSet::from(["fxmanifest.lua".to_string()]);
    for dest in plan
        .metas
        .keys()
        .chain(plan.copies.iter().map(|f| &f.destination))
    {
        if !safe_relative(dest) || !paths.insert(dest.to_ascii_lowercase()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Pack destinations must be unique relative paths",
            ));
        }
    }
    fn check_output(path: &Path) -> io::Result<()> {
        match fs::symlink_metadata(path) {
            Ok(m) if m.file_type().is_symlink() || !m.is_dir() => Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Output is not an ordinary empty directory",
            )),
            Ok(_) if fs::read_dir(path)?.next().is_some() => Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Output directory is not empty; refusing to overwrite it",
            )),
            Ok(_) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    }
    check_output(out_dir)?;
    let parent = out_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let temp = loop {
        let temp = parent.join(format!(
            ".garagekit-pack-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::create_dir(&temp) {
            Ok(()) => break temp,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = (|| {
        for copy in &plan.copies {
            let dest = temp.join(&copy.destination);
            fs::create_dir_all(dest.parent().unwrap())?;
            fs::copy(&copy.source, dest)?;
        }
        for (rel, text) in &plan.metas {
            let dest = temp.join(rel);
            fs::create_dir_all(dest.parent().unwrap())?;
            fs::write(dest, text)?;
        }
        fs::write(temp.join("fxmanifest.lua"), &plan.manifest)?;
        check_output(out_dir)?;
        if out_dir.exists() {
            fs::remove_dir(out_dir)?;
        }
        fs::rename(&temp, out_dir)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metas;

    fn fixture(root: &Path, name: &str, id: u32) {
        let r = root.join(name);
        fs::create_dir_all(r.join("stream/mods")).unwrap();
        fs::write(r.join("fxmanifest.lua"), "client_script 'labels.lua'\nserver_script 'server.lua'\ndata_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'").unwrap();
        fs::write(r.join("vehicles.meta"), format!("<CVehicleModelInfo__InitDataList><residentTxd>vehshare</residentTxd><InitDatas><Item><modelName>{name}</modelName></Item></InitDatas><txdRelationships><Item><parent>vehshare</parent><child>{name}</child></Item></txdRelationships></CVehicleModelInfo__InitDataList>")).unwrap();
        fs::write(r.join("carcols.meta"), format!("<CVehicleModelInfoVarGlobal><Kits><Item><kitName>{name}_kit</kitName><id value=\"{id}\"/></Item></Kits><Lights><Item><id value=\"{id}\"/></Item></Lights><Sirens><Item><id value=\"{id}\"/></Item></Sirens></CVehicleModelInfoVarGlobal>")).unwrap();
        fs::write(r.join("carvariations.meta"), format!("<CVehicleModelInfoVariation><variationData><Item><modelName>{name}</modelName></Item></variationData></CVehicleModelInfoVariation>")).unwrap();
        fs::write(r.join("handling.meta"), format!("<CHandlingDataMgr><HandlingData><Item type=\"CHandlingData\"><handlingName>{name}</handlingName><fMass value=\"1234\"/></Item></HandlingData></CHandlingDataMgr>")).unwrap();
        fs::write(r.join(format!("stream/mods/{name}.yft")), b"RSC7").unwrap();
        fs::write(
            r.join("labels.lua"),
            format!("AddTextEntry('{name}', 'Nice car')"),
        )
        .unwrap();
        fs::write(
            r.join("server.lua"),
            "AddTextEntry('server', 'Must not copy')",
        )
        .unwrap();
    }

    #[test]
    fn duplicate_spawn_definitions_keep_first_once() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fixture(t.path(), "beta", 2);
        fs::copy(
            t.path().join("alpha/vehicles.meta"),
            t.path().join("beta/vehicles.meta"),
        )
        .unwrap();
        let p = plan(&Workspace::load(t.path()), &[0, 1], "pack");
        assert!(p.issues.iter().any(|i| i.text.contains("spawn name alpha")));
        let meta = metas::read("vehicles.meta", p.metas["data/vehicles.meta"].as_bytes());
        assert_eq!(meta.data.vehicles.len(), 1);
        assert_eq!(meta.data.vehicles[0].model_name, "alpha");
    }

    #[test]
    fn merges_and_reparses_all_items_and_manifest() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fixture(t.path(), "beta", 2);
        let ws = Workspace::load(t.path());
        let p = plan(&ws, &[0, 1, 0], "pack");
        assert!(
            !p.issues.iter().any(|i| i.level == Level::Error),
            "{:?}",
            p.issues
        );
        assert_eq!(p.metas.len(), 4);
        for (rel, text) in &p.metas {
            let m = metas::read(rel, text.as_bytes());
            assert!(m.error.is_none());
            match m.kind {
                MetaKind::Vehicles => {
                    assert_eq!(m.data.vehicles.len(), 2);
                    assert_eq!(m.data.txd_relationships.len(), 2);
                    assert!(text.contains("<residentTxd>vehshare</residentTxd>"));
                }
                MetaKind::Carcols => {
                    assert_eq!(m.data.kits.len(), 2);
                    assert_eq!(m.data.lights.len(), 2);
                    assert_eq!(m.data.sirens.len(), 2);
                }
                MetaKind::Carvariations => assert_eq!(m.data.variations.len(), 2),
                MetaKind::Handling => assert_eq!(m.data.handling.len(), 2),
                _ => panic!("unexpected kind"),
            }
        }
        let m = crate::manifest::parse("fxmanifest.lua", &p.manifest);
        assert_eq!(m.data_files.len(), 4);
        assert_eq!(m.client_scripts.len(), 2);
        assert!(m.server_scripts.is_empty());
        assert!(p.copies.iter().any(|f| f.destination == "stream/alpha.yft"));
        let out = t.path().join("output");
        apply(&p, &out).unwrap();
        assert_eq!(
            fs::read_to_string(out.join("fxmanifest.lua")).unwrap(),
            p.manifest
        );
        assert_eq!(fs::read(out.join("stream/alpha.yft")).unwrap(), b"RSC7");
    }

    #[test]
    fn stream_conflicts_and_identical_duplicates() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fixture(t.path(), "beta", 2);
        let a = t.path().join("alpha/stream/shared.ytd");
        let b = t.path().join("beta/stream/SHARED.ytd");
        fs::write(&a, b"one").unwrap();
        fs::write(&b, b"two").unwrap();
        let p = plan(&Workspace::load(t.path()), &[0, 1], "pack");
        assert!(p.has_errors());
        let out = t.path().join("refused");
        assert!(
            apply(&p, &out)
                .unwrap_err()
                .to_string()
                .contains("different content")
        );
        assert!(!out.exists());
        assert!(
            p.issues
                .iter()
                .any(|i| i.text.contains("different content"))
        );
        fs::write(b, b"one").unwrap();
        let p = plan(&Workspace::load(t.path()), &[0, 1], "pack");
        assert!(
            !p.issues
                .iter()
                .any(|i| i.text.contains("different content"))
        );
        assert_eq!(
            p.copies
                .iter()
                .filter(|f| f.destination == "stream/shared.ytd")
                .count(),
            1
        );
    }

    #[test]
    fn excludes_both_forms_of_escrow() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fixture(t.path(), "beta", 2);
        fs::write(
            t.path().join("alpha/stream/mods/alpha.yft"),
            b"FXAPencrypted",
        )
        .unwrap();
        fs::write(t.path().join("beta/.fxap"), b"").unwrap();
        let p = plan(&Workspace::load(t.path()), &[0, 1], "pack");
        assert!(p.copies.is_empty() && p.metas.is_empty());
        assert_eq!(
            p.issues
                .iter()
                .filter(|i| i.text.contains("was excluded"))
                .count(),
            2
        );
    }

    #[test]
    fn reports_colliding_names_and_ids() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fixture(t.path(), "beta", 1);
        fs::copy(
            t.path().join("alpha/vehicles.meta"),
            t.path().join("beta/vehicles.meta"),
        )
        .unwrap();
        fs::copy(
            t.path().join("alpha/handling.meta"),
            t.path().join("beta/handling.meta"),
        )
        .unwrap();
        let p = plan(&Workspace::load(t.path()), &[0, 1], "pack");
        for term in [
            "spawn name",
            "handling name",
            "mod kit id",
            "siren id",
            "light id",
        ] {
            assert!(
                p.issues
                    .iter()
                    .any(|i| i.level == Level::Error && i.text.contains(term)),
                "{term}"
            );
        }
    }

    #[test]
    fn refuses_nonempty_output_and_cleans_failed_copy() {
        let t = tempfile::tempdir().unwrap();
        let mut p = plan(&Workspace::default(), &[], "pack");
        let out = t.path().join("output");
        fs::create_dir(&out).unwrap();
        fs::write(out.join("mine"), "keep me").unwrap();
        assert_eq!(
            apply(&p, &out).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(out.join("mine")).unwrap(), "keep me");
        p.copies.push(CopyFile {
            source: t.path().join("missing"),
            destination: "stream/a.yft".into(),
        });
        let absent = t.path().join("absent");
        assert!(apply(&p, &absent).is_err());
        assert!(!absent.exists());
        assert_eq!(fs::read_dir(t.path()).unwrap().count(), 1);
    }

    #[test]
    fn retains_layouts_and_unknown_meta_declarations() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fs::write(
            t.path().join("alpha/layouts.meta"),
            "<CVehicleMetadataMgr><VehicleLayoutInfos/></CVehicleMetadataMgr>",
        )
        .unwrap();
        fs::write(t.path().join("alpha/effects.meta"), "<Effects/>").unwrap();
        fs::write(
            t.path().join("alpha/fxmanifest.lua"),
            "data_file 'VFXVEHICLEINFO_FILE' 'effects.meta'",
        )
        .unwrap();
        let p = plan(&Workspace::load(t.path()), &[0], "pack");
        assert!(p.metas.contains_key("data/alpha/layouts.meta"));
        assert!(
            p.manifest
                .contains("data_file 'VEHICLE_LAYOUTS_FILE' 'data/alpha/layouts.meta'")
        );
        assert!(
            p.manifest
                .contains("data_file 'VFXVEHICLEINFO_FILE' 'data/alpha/effects.meta'")
        );
    }

    #[test]
    fn carries_audio_logical_paths_and_wave_directories() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        let r = t.path().join("alpha");
        fs::create_dir_all(r.join("audio")).unwrap();
        fs::create_dir_all(r.join("sfx/dlc_car")).unwrap();
        for name in [
            "car_game.dat151.rel",
            "car_sounds.dat54.rel",
            "car_amp.dat10.rel",
        ] {
            fs::write(r.join("audio").join(name), b"audio").unwrap();
        }
        fs::write(r.join("sfx/dlc_car/car.awc"), b"waves").unwrap();
        fs::write(r.join("fxmanifest.lua"), "data_file 'AUDIO_GAMEDATA' 'audio/car_game.dat'\ndata_file 'AUDIO_SOUNDDATA' 'audio/car_sounds.dat'\ndata_file 'AUDIO_SYNTHDATA' 'audio/car_amp.dat'\ndata_file 'AUDIO_WAVEPACK' 'sfx/dlc_car'").unwrap();
        let p = plan(&Workspace::load(t.path()), &[0], "pack");
        for (kind, path) in [
            ("AUDIO_GAMEDATA", "audio/car_game.dat"),
            ("AUDIO_SOUNDDATA", "audio/car_sounds.dat"),
            ("AUDIO_SYNTHDATA", "audio/car_amp.dat"),
            ("AUDIO_WAVEPACK", "sfx/dlc_car"),
        ] {
            assert!(
                p.manifest
                    .contains(&format!("data_file '{kind}' 'data/alpha/{path}'"))
            );
        }
        assert!(!p.issues.iter().any(|i| i.text.contains("matches no file")));
    }
}
