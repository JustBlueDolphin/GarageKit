//! Vehicle resource packing, laid out like the big vehicle packs (Gabz style):
//!
//! ```text
//! <name>/                      or <name>_a_to_m, <name>_n_to_z, ... when split
//!   fxmanifest.lua             data_file 'VEHICLE_METADATA_FILE' 'data/**/vehicles.meta', ...
//!   data/[car]/                that car's metas (as they were) and its label script
//!   stream/[car]/model/        the car itself
//!   stream/[car]/liveries/     its livery mod parts
//!   stream/[car]/modparts/     its other tuning parts
//!   vehicle_spawn_names.txt
//! <name>_audio/                every engine sound of the set
//!   audioconfig/               audio data, merged so the set uses few of FiveM's audio slots
//!   sfx/dlc_<sound>/           wavepacks
//! ```
//!
//! One folder per input resource, named after its car. Planning reads files but never writes.
//! Conflicts are errors that block writing; warnings are advisory. Label Lua is copied verbatim.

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

/// One resource the pack set writes.
#[derive(Debug, Clone, Serialize)]
pub struct PackPlan {
    /// Folder and `ensure` name.
    pub name: String,
    pub copies: Vec<CopyFile>,
    /// Destination relative path to generated text (metas, spawn name list).
    pub metas: BTreeMap<String, String>,
    /// Destination relative path to generated binary files (merged audio data).
    #[serde(skip)]
    pub binaries: BTreeMap<String, Vec<u8>>,
    pub manifest: String,
    /// Spawn names this resource adds (empty for the audio resource).
    pub cars: Vec<String>,
}

impl PackPlan {
    fn new(name: String) -> Self {
        PackPlan { name, copies: vec![], metas: BTreeMap::new(), binaries: BTreeMap::new(), manifest: String::new(), cars: vec![] }
    }
}

/// Everything one "Build" writes: the vehicle packs and, when there are sounds, `<name>_audio`.
#[derive(Debug, Clone, Serialize)]
pub struct PackSet {
    pub name: String,
    pub packs: Vec<PackPlan>,
    pub issues: Vec<PackIssue>,
}

impl PackSet {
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
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'").replace('\n', "\\n").replace('\r', "\\r"))
}

/// Two resources defining one name or ID is only a conflict when the definitions differ; an identical
/// copy (the same car in two packs) loads the same data either way. Whitespace is ignored.
fn collision(set: &mut PackSet, seen: &mut HashMap<String, (String, String)>, key: String, owner: &str, body: &str, consequence: &str) {
    let body: String = body.split_whitespace().collect();
    match seen.get(&key) {
        Some((first, b)) if *b != body => set.issue(Level::Error, format!("Duplicate {key} in {first} and {owner}, defined differently. {consequence}")),
        Some(_) => {}
        None => {
            seen.insert(key, (owner.into(), body));
        }
    }
}

fn span_text<'a>(text: &'a str, span: &std::ops::Range<usize>) -> &'a str {
    text.get(span.clone()).unwrap_or("")
}

/// Metas loaded through a wildcard on their standard file name, in manifest order.
const GLOBBED: [MetaKind; 7] = [
    MetaKind::Layouts,
    MetaKind::Handling,
    MetaKind::Vehicles,
    MetaKind::Carcols,
    MetaKind::Carvariations,
    MetaKind::DlcText,
    MetaKind::ContentUnlocks,
];

/// Audio data declarations: (type, file suffix after the logical `.dat` path, short name).
const AUDIO_DATA: [(&str, &str, &str); 3] =
    [("AUDIO_GAMEDATA", "151.rel", "game"), ("AUDIO_SOUNDDATA", "54.rel", "sounds"), ("AUDIO_SYNTHDATA", "10.rel", "amp")];

fn is_audio(kind: &str) -> bool {
    kind.eq_ignore_ascii_case("AUDIO_WAVEPACK") || AUDIO_DATA.iter().any(|(k, _, _)| kind.eq_ignore_ascii_case(k))
}

fn folder_name(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c.to_ascii_lowercase() } else { '_' }).collect()
}

fn base_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

/// A destination not used yet, adding `_2`, `_3`... before the extension.
fn unique(used: &mut HashSet<String>, dest: String) -> String {
    if used.insert(dest.to_ascii_lowercase()) {
        return dest;
    }
    let (stem, ext) = match dest.rfind('.').filter(|&i| i > dest.rfind('/').map_or(0, |s| s + 1)) {
        Some(i) => (&dest[..i], &dest[i..]),
        None => (dest.as_str(), ""),
    };
    (2..).map(|n| format!("{stem}_{n}{ext}")).find(|d| used.insert(d.to_ascii_lowercase())).unwrap()
}

/// One input resource: one `[car]` folder in a vehicle pack.
struct Unit {
    folder: String,
    cars: Vec<String>,
    copies: Vec<CopyFile>,
    texts: Vec<(String, String)>,
    /// Declarations not covered by the wildcards.
    declarations: Vec<(String, String)>,
    lua: bool,
    bytes: u64,
}

struct AudioData {
    kind: &'static str,
    file_name: String,
    source: PathBuf,
    /// `<file>.datNN.nametable`: object names, which GarageKit reads to link sounds by name.
    nametable: Option<PathBuf>,
}

struct WaveFile {
    rest: String,
    source: PathBuf,
}

/// Plan a pack set without writes: the cars of `resources` split into `split` vehicle packs by
/// name (balanced by size), plus `<name>_audio` for their engine sounds. Repeated indices are ignored.
pub fn plan(ws: &Workspace, resources: &[usize], name: &str, split: usize) -> PackSet {
    let mut set = PackSet { name: name.into(), packs: vec![], issues: vec![] };
    let mut selected = HashSet::new();
    let mut ids = HashMap::new();
    let mut streams: HashMap<String, PathBuf> = HashMap::new();
    let mut folders = HashSet::new();
    let mut units: Vec<Unit> = Vec::new();
    let mut audio: Vec<AudioData> = Vec::new();
    // (folder name lowercase, input) -> (folder name, resource name, files)
    let mut waves: BTreeMap<(String, usize), (String, String, Vec<WaveFile>)> = BTreeMap::new();
    let mut dropped = 0usize;
    for &ri in resources {
        if !selected.insert(ri) {
            continue;
        }
        let Some(r) = ws.resources.get(ri) else {
            set.issue(Level::Error, format!("Resource index {ri} does not exist; it was excluded."));
            continue;
        };
        if r.escrowed_files().next().is_some() {
            set.issue(Level::Error, format!("{} was excluded: Asset Escrow is bound to its resource name, so its encrypted files cannot work in this pack.", r.name));
            continue;
        }
        // A key file with nothing encrypted (escrow can't encrypt audio, e.g. Gabz's sounds) could be
        // packed, but a bought resource is best left as its author shipped it.
        if r.has_fxap() {
            set.issue(Level::Info, format!("{} was kept as it is: it comes with an Asset Escrow key file, so GarageKit leaves it alone. Keep it running on its own; its sounds still count towards FiveM's audio limit (see Conflicts).", r.name));
            continue;
        }
        let cars: Vec<&str> = ws.vehicles.iter().filter(|v| v.res == ri).map(|v| v.model.as_str()).collect();
        let lower: HashSet<String> = cars.iter().map(|c| c.to_ascii_lowercase()).collect();
        // Named after the resource's main car (its shortest spawn name), like [gb_811s2].
        let main = cars.iter().min_by_key(|c| (c.len(), c.to_ascii_lowercase())).map(|c| folder_name(c)).unwrap_or_else(|| folder_name(&r.name));
        let mut folder = main.clone();
        let mut n = 2;
        while !folders.insert(folder.clone()) {
            folder = format!("{main}_{n}");
            n += 1;
        }
        let (mut liveries, mut parts) = (HashSet::new(), HashSet::new());
        for v in ws.vehicles.iter().filter(|v| v.res == ri) {
            for m in &v.mods {
                let file = format!("{}.yft", m.model_name.to_ascii_lowercase());
                if m.mod_type.as_deref().is_some_and(|t| t.eq_ignore_ascii_case("VMT_LIVERY_MOD")) {
                    liveries.insert(file);
                } else {
                    parts.insert(file);
                }
            }
        }
        let mut unit = Unit { folder: folder.clone(), cars: cars.iter().map(|c| c.to_string()).collect(), copies: vec![], texts: vec![], declarations: vec![], lua: false, bytes: 0 };
        let mut used = HashSet::new();
        let mut remap: HashMap<String, String> = HashMap::new();
        let mut per_kind: HashMap<MetaKind, usize> = HashMap::new();
        for m in &r.metas {
            if let Some(e) = &m.error {
                set.issue(Level::Error, format!("{}/{} was left out because its XML cannot be read: {e}. Its settings will be missing.", r.name, m.rel));
                continue;
            }
            for repair in &m.repairs {
                set.issue(Level::Info, format!("{}/{}: {repair} in the packed copy.", r.name, m.rel));
            }
            let d = &m.data;
            for v in &d.vehicles {
                collision(&mut set, &mut ids, format!("spawn name {}", v.model_name.to_ascii_lowercase()), &r.name, span_text(&m.text, &v.span), "Only one car definition will win.");
            }
            for h in &d.handling {
                collision(&mut set, &mut ids, format!("handling name {}", h.handling_name.to_ascii_lowercase()), &r.name, span_text(&m.text, &h.span), "Cars may use the wrong handling.");
            }
            for k in &d.kits {
                if let Some(id) = k.id {
                    collision(&mut set, &mut ids, format!("mod kit id {id}"), &r.name, span_text(&m.text, &k.span), "Mod shop options may disappear or belong to another car.");
                }
            }
            for (kind, entries) in [("siren", &d.sirens), ("light", &d.lights)] {
                for e in entries {
                    if let Some(id) = e.id {
                        collision(&mut set, &mut ids, format!("{kind} id {id}"), &r.name, span_text(&m.text, &e.span), "Cars may use the wrong lights or sirens.");
                    }
                }
            }
            let dest = if GLOBBED.contains(&m.kind) {
                let n = per_kind.entry(m.kind).or_default();
                *n += 1;
                // A second file of one kind goes in a numbered subfolder, still under the wildcard.
                let sub = if *n == 1 { String::new() } else { format!("{n}/") };
                unique(&mut used, format!("data/[{folder}]/{sub}{}", m.kind.label()))
            } else {
                // Keep its name, unless a wildcard would load it as something it isn't.
                let base = base_name(&m.rel);
                let base = if GLOBBED.iter().any(|k| base.eq_ignore_ascii_case(k.label())) { format!("other_{base}") } else { base.to_string() };
                let dest = unique(&mut used, format!("data/[{folder}]/{base}"));
                if let Some(t) = m.kind.data_file_type() {
                    unit.declarations.push((t.into(), dest.clone()));
                }
                dest
            };
            remap.insert(m.rel.to_ascii_lowercase(), dest.clone());
            unit.bytes += m.text.len() as u64;
            unit.texts.push((dest, m.text.clone()));
        }
        let decls = r.manifest.as_ref().map(|m| m.data_files.as_slice()).unwrap_or(&[]);
        for f in &r.files {
            if f.kind == FileKind::Fxap || f.name_lower == "fxmanifest.lua" || f.name_lower == "__resource.lua" || r.metas.iter().any(|m| m.rel == f.rel) {
                continue;
            }
            let src = r.path_of(f);
            let rel_lower = f.rel.to_ascii_lowercase();
            // Audio data and wavepacks go to the set's audio resource.
            let audio_data = |rel: &str| AUDIO_DATA.iter().find(|(k, s, _)| decls.iter().any(|d| d.kind.eq_ignore_ascii_case(k) && matches(&format!("{}{s}", d.path), rel)));
            if let Some(&(kind, _, _)) = audio_data(&f.rel) {
                let side = format!("{}nametable", &f.rel[..f.rel.len() - 3]);
                let nametable = r.files.iter().find(|n| n.rel.eq_ignore_ascii_case(&side)).map(|n| r.path_of(n));
                audio.push(AudioData { kind, file_name: base_name(&f.rel).to_string(), source: src, nametable });
                continue;
            }
            if f.kind == FileKind::AudioNametable && rel_lower.ends_with(".nametable") && audio_data(&format!("{}rel", &f.rel[..f.rel.len() - 9])).is_some() {
                continue;
            }
            if let Some(d) = decls.iter().find(|d| d.kind.eq_ignore_ascii_case("AUDIO_WAVEPACK") && rel_lower.starts_with(&format!("{}/", d.path.trim_end_matches('/').to_ascii_lowercase()))) {
                let dir_rel = d.path.trim_end_matches('/');
                let dir = base_name(dir_rel).to_string();
                waves
                    .entry((dir.to_ascii_lowercase(), ri))
                    .or_insert_with(|| (dir.clone(), r.name.clone(), vec![]))
                    .2
                    .push(WaveFile { rest: f.rel[dir_rel.len() + 1..].to_string(), source: src });
                continue;
            }
            // Outside stream/ FiveM never streams a file (e.g. backups), so neither does the pack;
            // loose downloads without a manifest are the exception, their models are meant to be.
            if f.in_stream || (r.manifest.is_none() && f.kind.is_streamed()) {
                if let Some(first) = streams.get(&f.name_lower) {
                    // Different sizes are different files, without reading either.
                    let same = match fs::metadata(first) {
                        Ok(m) if m.len() != f.size => Ok(false),
                        _ => fs::read(first).and_then(|a| fs::read(&src).map(|b| a == b)),
                    };
                    match same {
                        Ok(true) => {}
                        Ok(false) => set.issue(Level::Error, format!("Stream file {} has different content in {} and {}. FiveM streams by filename; only the first copy was kept, so the other car may look wrong.", f.name_lower, first.display(), src.display())),
                        Err(_) => set.issue(Level::Error, format!("Cannot compare stream file {}. Only the first copy was kept; check the source files.", src.display())),
                    }
                    continue;
                }
                streams.insert(f.name_lower.clone(), src.clone());
                let stem = f.name_lower.rsplit_once('.').map_or(f.name_lower.as_str(), |(s, _)| s);
                let model = stem.strip_suffix("_hi").or_else(|| stem.strip_suffix("+hi")).unwrap_or(stem);
                let class = if lower.contains(model) && matches!(f.kind, FileKind::Yft | FileKind::Ytd) {
                    "model/"
                } else if liveries.contains(&f.name_lower) {
                    "liveries/"
                } else if parts.contains(&f.name_lower) || matches!(f.kind, FileKind::Yft | FileKind::Ytd | FileKind::Ydr) {
                    // Linked parts and tuning textures aren't listed in the kit but belong with the parts.
                    "modparts/"
                } else {
                    ""
                };
                let dest = unique(&mut used, format!("stream/[{folder}]/{class}{}", f.name_lower));
                remap.insert(rel_lower, dest.clone());
                unit.bytes += f.size;
                unit.copies.push(CopyFile { source: src, destination: dest });
                continue;
            }
            let server = r.manifest.as_ref().is_some_and(|m| m.server_scripts.iter().any(|s| matches(s, &f.rel)));
            let code = f.kind == FileKind::Lua || [".js", ".dll", ".cs"].iter().any(|ext| f.name_lower.ends_with(ext));
            if code {
                let label = !server && f.kind == FileKind::Lua && fs::read_to_string(&src).is_ok_and(|s| !crate::labels::scan_lua(&s).is_empty());
                if label {
                    let dest = unique(&mut used, format!("data/[{folder}]/{}", base_name(&f.rel)));
                    unit.lua = true;
                    unit.bytes += f.size;
                    unit.copies.push(CopyFile { source: src, destination: dest });
                } else {
                    set.issue(Level::Warning, format!("{}/{} was left out: server scripts and other code are not merged. Features provided by that script will be missing.", r.name, f.rel));
                }
                continue;
            }
            // Other data files the manifest loads keep their place under the car's folder.
            if decls.iter().any(|d| !is_audio(&d.kind) && matches(&d.path, &f.rel)) {
                let dest = unique(&mut used, format!("data/[{folder}]/{}", f.rel));
                remap.insert(rel_lower, dest.clone());
                unit.bytes += f.size;
                unit.copies.push(CopyFile { source: src, destination: dest });
                continue;
            }
            dropped += 1;
        }
        if let Some(man) = &r.manifest {
            let mut seen = HashSet::new();
            for df in &man.data_files {
                if !seen.insert((df.kind.to_ascii_uppercase(), df.path.to_ascii_lowercase())) {
                    continue;
                }
                let found: Vec<String> = if let Some((_, suffix, _)) = AUDIO_DATA.iter().find(|(k, _, _)| df.kind.eq_ignore_ascii_case(k)) {
                    r.files.iter().filter(|f| matches(&format!("{}{suffix}", df.path), &f.rel)).map(|f| f.rel.clone()).collect()
                } else if df.kind.eq_ignore_ascii_case("AUDIO_WAVEPACK") {
                    let dir = format!("{}/", df.path.trim_end_matches('/').to_ascii_lowercase());
                    r.files.iter().filter(|f| f.rel.to_ascii_lowercase().starts_with(&dir)).map(|f| f.rel.clone()).take(1).collect()
                } else {
                    remap.iter().filter(|(rel, _)| matches(&df.path, rel)).map(|(_, dest)| dest.clone()).collect()
                };
                if found.is_empty() {
                    // Info: nothing changes in game, and old car packs often list files they never shipped.
                    set.issue(Level::Info, format!("{}/{} ({}) matches no file in that resource, so it was left out of the pack. It couldn't have been loading before either.", r.name, df.path, df.kind));
                    continue;
                }
                if is_audio(&df.kind) {
                    continue;
                }
                for dest in found {
                    let globbed = GLOBBED.iter().any(|k| dest.ends_with(&format!("/{}", k.label())));
                    if !globbed && !unit.declarations.iter().any(|(k, d)| k == &df.kind && d == &dest) {
                        unit.declarations.push((df.kind.clone(), dest));
                    }
                }
            }
            // `/assetpacks` only marks a resource that carries an escrow key, which a pack never copies.
            for dep in man.dependencies.iter().filter(|d| !d.eq_ignore_ascii_case("/assetpacks")) {
                set.issue(Level::Warning, format!("{} depends on {dep}. Dependencies are not copied; keep required resources running separately.", r.name));
            }
            for script in man.server_scripts.iter().chain(&man.shared_scripts).chain(&man.client_scripts) {
                if script.starts_with('@') {
                    set.issue(Level::Warning, format!("{}/{} was left out: external scripts are not merged. Features provided by that script will be missing.", r.name, script));
                }
            }
        }
        // A sound-only resource has nothing left for a vehicle pack.
        if !unit.copies.is_empty() || !unit.texts.is_empty() {
            units.push(unit);
        }
    }
    if dropped > 0 {
        set.issue(Level::Info, format!("{dropped} files FiveM never loads (readmes, previews, backups and the like) were left out."));
    }
    units.sort_by(|a, b| a.folder.cmp(&b.folder));
    let sizes: Vec<u64> = units.iter().map(|u| u.bytes).collect();
    let ranges = if units.is_empty() { vec![] } else { partition(&sizes, split.clamp(1, units.len())) };
    // Named by the letters they cover (name_a_to_m, name_n_to_z); when two would share a range
    // (cars that all start with "gst"), numbered instead (name_1, name_2).
    let letter = |u: &Unit| u.folder.chars().next().unwrap_or('x');
    let letters: Vec<String> = ranges.iter().map(|r| format!("{}_to_{}", letter(&units[r.start]), letter(&units[r.end - 1]))).collect();
    let distinct = letters.iter().collect::<HashSet<_>>().len() == letters.len();
    let mut unit_iter = units.into_iter();
    for (i, range) in ranges.iter().enumerate() {
        let chunk: Vec<Unit> = unit_iter.by_ref().take(range.len()).collect();
        let pack_name = match (ranges.len(), distinct) {
            (1, _) => name.to_string(),
            (_, true) => format!("{name}_{}", letters[i]),
            (_, false) => format!("{name}_{}", i + 1),
        };
        set.packs.push(vehicle_pack(pack_name, chunk));
    }
    if !audio.is_empty() || !waves.is_empty() {
        let p = audio_pack(&mut set, name, audio, waves);
        set.packs.push(p);
    }
    set.issues.sort_by_key(|i| i.level);
    set
}

/// Contiguous ranges, `n` of them (each non-empty, `1 <= n <= sizes.len()`), cut where the
/// running size passes each n-th of the total.
fn partition(sizes: &[u64], n: usize) -> Vec<std::ops::Range<usize>> {
    let total: u64 = sizes.iter().sum::<u64>().max(1);
    let mut out = Vec::new();
    let (mut start, mut acc) = (0, 0u64);
    for (i, &s) in sizes.iter().enumerate() {
        acc += s;
        let packs_after = n - out.len() - 1;
        let units_after = sizes.len() - i - 1;
        if packs_after > 0 && (acc * n as u64 >= total * (out.len() as u64 + 1) || units_after == packs_after) {
            out.push(start..i + 1);
            start = i + 1;
        }
    }
    out.push(start..sizes.len());
    out
}

fn vehicle_pack(name: String, units: Vec<Unit>) -> PackPlan {
    let mut p = PackPlan::new(name);
    let mut declarations = Vec::new();
    let mut lua = false;
    for u in units {
        p.cars.extend(u.cars);
        p.copies.extend(u.copies);
        p.metas.extend(u.texts);
        declarations.extend(u.declarations);
        lua |= u.lua;
    }
    p.cars.sort_by_key(|c| c.to_ascii_lowercase());
    let mut m = "-- Pack generated by GarageKit.\nfx_version 'cerulean'\ngame 'gta5'\nlua54 'yes'\n\n".to_string();
    for kind in GLOBBED {
        if p.metas.keys().any(|k| k.ends_with(&format!("/{}", kind.label()))) {
            m.push_str(&format!("data_file {} {}\n", quote(kind.data_file_type().unwrap()), quote(&format!("data/**/{}", kind.label()))));
        }
    }
    for (kind, dest) in &declarations {
        m.push_str(&format!("data_file {} {}\n", quote(kind), quote(dest)));
    }
    m.push_str("\nfiles {\n    'data/**/*.meta',\n");
    let extra: BTreeSet<&String> = p
        .copies
        .iter()
        .map(|c| &c.destination)
        .chain(p.metas.keys())
        .filter(|d| d.starts_with("data/") && !d.ends_with(".lua") && !d.ends_with(".meta"))
        .collect();
    for d in extra {
        m.push_str(&format!("    {},\n", quote(d)));
    }
    m.push_str("}\n");
    if lua {
        m.push_str("\nclient_script 'data/**/*.lua'\n");
    }
    p.manifest = m;
    if !p.cars.is_empty() {
        p.metas.insert("vehicle_spawn_names.txt".into(), p.cars.join("\n") + "\n");
    }
    p
}

/// `<name>_audio`: every wavepack, plus the audio data merged per kind. FiveM loads each audio data
/// file into one of about 175 slots per kind, so merged files keep a big set under the limit.
fn audio_pack(set: &mut PackSet, name: &str, audio: Vec<AudioData>, waves: BTreeMap<(String, usize), (String, String, Vec<WaveFile>)>) -> PackPlan {
    use garagekit_core::formats::rel;
    let mut p = PackPlan::new(format!("{name}_audio"));
    let stem = folder_name(name);
    let mut declarations: Vec<(String, String)> = Vec::new();
    let mut used = HashSet::new();
    for (kind, suffix, short) in AUDIO_DATA {
        let these: Vec<&AudioData> = audio.iter().filter(|a| a.kind == kind).collect();
        if these.is_empty() {
            continue;
        }
        let mut inputs = Vec::new();
        let mut single: Vec<&AudioData> = Vec::new();
        for a in &these {
            match fs::read(&a.source).map_err(|e| e.to_string()).and_then(|b| rel::parse(&b).map_err(|e| e.to_string())) {
                Ok(f) => inputs.push((a.source.display().to_string(), f, *a)),
                Err(e) => {
                    set.issue(Level::Warning, format!("{} was kept as its own audio file because it can't be read ({e}). It still uses one of FiveM's audio slots.", a.source.display()));
                    single.push(a);
                }
            }
        }
        let pairs: Vec<(String, rel::RelFile)> = inputs.iter().map(|(l, f, _)| (l.clone(), f.clone())).collect();
        let groups = rel::group(&pairs);
        if inputs.len() >= 2 && groups.len() < inputs.len() {
            let mut dupes = 0;
            for (g, members) in groups.iter().enumerate() {
                let part: Vec<_> = members.iter().map(|&i| pairs[i].clone()).collect();
                let (m, report) = rel::merge(&part).expect("rel::group only forms groups rel::merge accepts");
                dupes += report.identical_duplicates;
                let no = if g == 0 { String::new() } else { format!("_{:02}", g + 1) };
                let logical = format!("audioconfig/{stem}_{short}{no}.dat");
                used.insert(format!("{logical}{suffix}").to_ascii_lowercase());
                p.binaries.insert(format!("{logical}{suffix}"), rel::write(&m));
                // The members' name lists, joined (each is NUL-terminated names).
                let mut names = Vec::new();
                for &i in members {
                    if let Some(bytes) = inputs[i].2.nametable.as_ref().and_then(|n| fs::read(n).ok()) {
                        names.extend_from_slice(&bytes);
                        if names.last().is_some_and(|&b| b != 0) {
                            names.push(0);
                        }
                    }
                }
                if !names.is_empty() {
                    p.binaries.insert(format!("{logical}{}nametable", &suffix[..suffix.len() - 3]), names);
                }
                declarations.push((kind.into(), logical));
            }
            let n = inputs.len();
            let made = groups.len();
            let mut text = format!("Merged {n} {short} audio files into {made}, so the set uses {made} of FiveM's audio slots for them instead of {n}. FiveM loads only about {} add-on audio files of each kind.", crate::conflicts::AUDIO_FILE_LIMIT);
            if made > 1 {
                text.push_str(" Some of them define the same sound differently, so those stay in separate files, in their original order.");
            }
            if dupes > 0 {
                text.push_str(&format!(" {dupes} sound objects were defined identically more than once and are kept once."));
            }
            set.issue(Level::Info, text);
        } else {
            single.extend(inputs.iter().map(|(_, _, a)| *a));
        }
        let mut seen_bytes: HashMap<String, Vec<u8>> = HashMap::new();
        for a in single {
            let bytes = fs::read(&a.source).unwrap_or_default();
            if seen_bytes.get(&a.file_name.to_ascii_lowercase()).is_some_and(|b| *b == bytes) {
                continue;
            }
            seen_bytes.insert(a.file_name.to_ascii_lowercase(), bytes);
            // A clashing name goes in a numbered subfolder, keeping the file name the game knows it by.
            let mut dest = format!("audioconfig/{}", a.file_name);
            let mut n = 2;
            while !used.insert(dest.to_ascii_lowercase()) {
                dest = format!("audioconfig/{n}/{}", a.file_name);
                n += 1;
            }
            declarations.push((kind.into(), dest.strip_suffix(suffix).unwrap_or(&dest).to_string()));
            if let Some(side) = &a.nametable {
                let side_dest = format!("{}nametable", &dest[..dest.len() - 3]);
                p.copies.push(CopyFile { source: side.clone(), destination: side_dest });
            }
            p.copies.push(CopyFile { source: a.source.clone(), destination: dest });
        }
    }
    // Wavepacks are found by folder name; two different ones with one name can't both load.
    let mut kept: BTreeMap<String, (String, String, Vec<WaveFile>)> = BTreeMap::new();
    for ((base, _), wave) in waves {
        match kept.get(&base) {
            None => {
                kept.insert(base, wave);
            }
            Some(first) => {
                let same = first.2.len() == wave.2.len()
                    && wave.2.iter().all(|w| first.2.iter().any(|f| f.rest.eq_ignore_ascii_case(&w.rest) && fs::read(&f.source).ok() == fs::read(&w.source).ok()));
                if !same {
                    set.issue(Level::Error, format!("{} and {} both have a wavepack named {} with different sounds. The game loads wavepacks by name, so only the first was kept and the other car may sound wrong.", first.1, wave.1, wave.0));
                }
            }
        }
    }
    for (_, (dir, _, files)) in kept {
        for w in files {
            p.copies.push(CopyFile { source: w.source, destination: format!("sfx/{dir}/{}", w.rest) });
        }
        declarations.push(("AUDIO_WAVEPACK".into(), format!("sfx/{dir}")));
    }
    let mut m = "-- Engine sounds packed by GarageKit.\nfx_version 'cerulean'\ngame 'gta5'\n\nfiles {\n    'audioconfig/**/*.rel',\n    'audioconfig/**/*.nametable',\n    'sfx/**/*.awc',\n}\n\n".to_string();
    for kind in AUDIO_DATA.iter().map(|k| k.0).chain(["AUDIO_WAVEPACK"]) {
        let mut these: Vec<&String> = declarations.iter().filter(|(k, _)| k == kind).map(|(_, d)| d).collect();
        these.sort();
        for d in these {
            m.push_str(&format!("data_file {} {}\n", quote(kind), quote(d)));
        }
    }
    p.manifest = m;
    p
}

fn safe_relative(s: &str) -> bool {
    !s.is_empty() && !s.contains('\\') && !s.contains(':') && Path::new(s).components().all(|c| matches!(c, Component::Normal(_)))
}

fn check_output(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() || !m.is_dir() => Err(io::Error::new(io::ErrorKind::AlreadyExists, "Output is not an ordinary empty directory")),
        Ok(_) if fs::read_dir(path)?.next().is_some() => Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} is not empty; refusing to overwrite it", path.display()))),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Write every pack of the set into `parent/<pack name>`, all or nothing. Error issues block
/// writing; existing nonempty folders are never replaced.
pub fn apply(set: &PackSet, parent: &Path) -> io::Result<Vec<PathBuf>> {
    if set.has_errors() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            set.issues.iter().filter(|i| i.level == Level::Error).map(|i| i.text.as_str()).collect::<Vec<_>>().join("\n"),
        ));
    }
    let mut names = HashSet::new();
    for p in &set.packs {
        if !safe_relative(&p.name) || p.name.contains('/') || !names.insert(p.name.to_ascii_lowercase()) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Pack names must be unique folder names"));
        }
        check_output(&parent.join(&p.name))?;
    }
    let mut written = Vec::new();
    for p in &set.packs {
        let out = parent.join(&p.name);
        if let Err(e) = write_pack(p, &out) {
            for done in &written {
                let _ = fs::remove_dir_all(done);
            }
            return Err(e);
        }
        written.push(out);
    }
    Ok(written)
}

/// Write one resource to a temporary sibling and rename it into place when complete.
fn write_pack(plan: &PackPlan, out_dir: &Path) -> io::Result<()> {
    let mut paths = HashSet::from(["fxmanifest.lua".to_string()]);
    for dest in plan.metas.keys().chain(plan.binaries.keys()).chain(plan.copies.iter().map(|f| &f.destination)) {
        if !safe_relative(dest) || !paths.insert(dest.to_ascii_lowercase()) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Pack destinations must be unique relative paths"));
        }
    }
    check_output(out_dir)?;
    let parent = out_dir.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let temp = loop {
        let temp = parent.join(format!(".garagekit-pack-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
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
        for (rel, bytes) in &plan.binaries {
            let dest = temp.join(rel);
            fs::create_dir_all(dest.parent().unwrap())?;
            fs::write(dest, bytes)?;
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

    /// A car resource: one car with a livery and a bumper in its kit, a label script and a server script.
    fn fixture(root: &Path, name: &str, id: u32) {
        let r = root.join(name);
        fs::create_dir_all(r.join("stream/mods")).unwrap();
        fs::write(r.join("fxmanifest.lua"), "client_script 'labels.lua'\nserver_script 'server.lua'\ndata_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'").unwrap();
        fs::write(r.join("vehicles.meta"), format!("<CVehicleModelInfo__InitDataList><residentTxd>vehshare</residentTxd><InitDatas><Item><modelName>{name}</modelName></Item></InitDatas><txdRelationships><Item><parent>vehshare</parent><child>{name}</child></Item></txdRelationships></CVehicleModelInfo__InitDataList>")).unwrap();
        fs::write(r.join("carcols.meta"), format!("<CVehicleModelInfoVarGlobal><Kits><Item><kitName>{name}_kit</kitName><id value=\"{id}\"/><visibleMods><Item><modelName>{name}_livery_1</modelName><type>VMT_LIVERY_MOD</type></Item><Item><modelName>{name}_bumf</modelName><type>VMT_BUMPER_F</type></Item></visibleMods></Item></Kits><Lights><Item><id value=\"{id}\"/></Item></Lights><Sirens><Item><id value=\"{id}\"/></Item></Sirens></CVehicleModelInfoVarGlobal>")).unwrap();
        fs::write(r.join("carvariations.meta"), format!("<CVehicleModelInfoVariation><variationData><Item><modelName>{name}</modelName><kits><Item>{name}_kit</Item></kits></Item></variationData></CVehicleModelInfoVariation>")).unwrap();
        fs::write(r.join("handling.meta"), format!("<CHandlingDataMgr><HandlingData><Item type=\"CHandlingData\"><handlingName>{name}</handlingName><fMass value=\"1234\"/></Item></HandlingData></CHandlingDataMgr>")).unwrap();
        for file in [format!("{name}.yft"), format!("{name}_hi.yft"), format!("{name}.ytd"), format!("mods/{name}_livery_1.yft"), format!("mods/{name}_bumf.yft"), format!("mods/{name}_extra.ydr")] {
            fs::write(r.join("stream").join(&file), format!("RSC7 {file}")).unwrap();
        }
        fs::write(r.join("labels.lua"), format!("AddTextEntry('{name}', 'Nice car')")).unwrap();
        fs::write(r.join("server.lua"), "AddTextEntry('server', 'Must not copy')").unwrap();
        fs::write(r.join("readme.txt"), "thanks for buying").unwrap();
    }

    fn sound_resource(root: &Path, name: &str, item_hash: u32, byte: u8) {
        use garagekit_core::formats::rel::{RelFile, RelItem, write};
        let r = root.join(name);
        fs::create_dir_all(r.join("audioconfig")).unwrap();
        fs::create_dir_all(r.join(format!("sfx/dlc_{name}"))).unwrap();
        for (kind, file) in [(151, "game.dat151"), (54, "sounds.dat54")] {
            let mut data = vec![1, 2, 3, 0];
            data.extend_from_slice(&[byte; 12]);
            let f = RelFile { kind, data, names: vec![format!("DLC_{name}\\{name}")], items: vec![RelItem { hash: item_hash, offset: 4, length: 12 }], hash_offsets: vec![12], pack_offsets: vec![16] };
            fs::write(r.join(format!("audioconfig/{name}_{file}.rel")), write(&f)).unwrap();
            fs::write(r.join(format!("audioconfig/{name}_{file}.nametable")), format!("{name}\0")).unwrap();
        }
        fs::write(r.join(format!("sfx/dlc_{name}/{name}.awc")), format!("waves {byte}")).unwrap();
        fs::write(r.join("fxmanifest.lua"), format!("fx_version 'cerulean'\ngame 'gta5'\nfiles {{ 'audioconfig/*', 'sfx/**/*.awc' }}\ndata_file 'AUDIO_GAMEDATA' 'audioconfig/{name}_game.dat'\ndata_file 'AUDIO_SOUNDDATA' 'audioconfig/{name}_sounds.dat'\ndata_file 'AUDIO_WAVEPACK' 'sfx/dlc_{name}'\n")).unwrap();
    }

    fn errors(set: &PackSet) -> Vec<&str> {
        set.issues.iter().filter(|i| i.level == Level::Error).map(|i| i.text.as_str()).collect()
    }

    #[test]
    fn lays_out_one_folder_per_car_like_the_big_packs() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fixture(t.path(), "beta", 2);
        let set = plan(&Workspace::load(t.path()), &[0, 1, 0], "pack", 1);
        assert!(errors(&set).is_empty(), "{:?}", set.issues);
        assert_eq!(set.packs.len(), 1);
        let p = &set.packs[0];
        assert_eq!(p.name, "pack");
        assert_eq!(p.cars, ["alpha", "beta"]);
        for kind in ["vehicles", "carcols", "carvariations", "handling"] {
            let text = &p.metas[&format!("data/[alpha]/{kind}.meta")];
            assert_eq!(text, &fs::read_to_string(t.path().join(format!("alpha/{kind}.meta"))).unwrap(), "metas are kept as they were");
        }
        let dests: BTreeSet<&str> = p.copies.iter().map(|c| c.destination.as_str()).collect();
        for d in [
            "stream/[alpha]/model/alpha.yft",
            "stream/[alpha]/model/alpha_hi.yft",
            "stream/[alpha]/model/alpha.ytd",
            "stream/[alpha]/liveries/alpha_livery_1.yft",
            "stream/[alpha]/modparts/alpha_bumf.yft",
            "stream/[alpha]/modparts/alpha_extra.ydr",
            "data/[alpha]/labels.lua",
        ] {
            assert!(dests.contains(d), "{d} missing from {dests:?}");
        }
        assert!(!dests.iter().any(|d| d.contains("server.lua") || d.contains("readme")));
        assert!(set.issues.iter().any(|i| i.text.starts_with("2 files FiveM never loads")), "{:?}", set.issues);
        assert_eq!(p.metas["vehicle_spawn_names.txt"], "alpha\nbeta\n");
        let m = crate::manifest::parse("fxmanifest.lua", &p.manifest);
        let globs: Vec<_> = m.data_files.iter().map(|d| (d.kind.as_str(), d.path.as_str())).collect();
        assert_eq!(
            globs,
            [
                ("HANDLING_FILE", "data/**/handling.meta"),
                ("VEHICLE_METADATA_FILE", "data/**/vehicles.meta"),
                ("CARCOLS_FILE", "data/**/carcols.meta"),
                ("VEHICLE_VARIATION_FILE", "data/**/carvariations.meta")
            ]
        );
        assert_eq!(m.client_scripts, ["data/**/*.lua"]);
        assert!(m.server_scripts.is_empty());
        let t2 = tempfile::tempdir().unwrap();
        let written = apply(&set, t2.path()).unwrap();
        assert_eq!(written, [t2.path().join("pack")]);
        let again = Workspace::load(t2.path());
        assert_eq!(again.vehicles.len(), 2);
        for v in &again.vehicles {
            let issues = crate::checks::vehicle_issues(&again, v);
            assert!(issues.iter().all(|i| i.level != Level::Error), "{issues:?}");
            assert_eq!(v.mods.iter().filter(|m| m.file.is_some()).count(), 2, "tuning parts still found");
        }
        for (rel, text) in &p.metas {
            if rel.ends_with(".meta") {
                assert!(metas::read(rel, text.as_bytes()).error.is_none());
            }
        }
    }

    #[test]
    fn splits_into_packs_named_by_their_range() {
        let t = tempfile::tempdir().unwrap();
        for (i, name) in ["alpha", "bravo", "mike", "zulu"].iter().enumerate() {
            fixture(t.path(), name, i as u32 + 1);
        }
        let ws = Workspace::load(t.path());
        let set = plan(&ws, &[0, 1, 2, 3], "cars", 2);
        assert!(errors(&set).is_empty(), "{:?}", set.issues);
        let names: Vec<_> = set.packs.iter().map(|p| (p.name.as_str(), p.cars.clone())).collect();
        assert_eq!(names, [("cars_a_to_b", vec!["alpha".to_string(), "bravo".into()]), ("cars_m_to_z", vec!["mike".to_string(), "zulu".into()])]);
        let four = plan(&ws, &[0, 1, 2, 3], "cars", 9);
        assert_eq!(four.packs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["cars_a_to_a", "cars_b_to_b", "cars_m_to_m", "cars_z_to_z"]);
        fixture(t.path(), "apex", 5);
        let ws = Workspace::load(t.path());
        let set = plan(&ws, &[0, 1, 2, 3, 4], "cars", 5);
        // "apex" and "alpha" would both make an a_to_a pack, so the packs are numbered instead.
        assert_eq!(set.packs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["cars_1", "cars_2", "cars_3", "cars_4", "cars_5"]);
        let out = tempfile::tempdir().unwrap();
        assert_eq!(apply(&set, out.path()).unwrap().len(), 5);
        assert_eq!(Workspace::load(out.path()).vehicles.len(), 5);
    }

    #[test]
    fn partition_is_contiguous_balanced_and_never_empty() {
        assert_eq!(partition(&[10, 10, 10, 10], 2), [0..2, 2..4]);
        assert_eq!(partition(&[100, 1, 1, 1], 2), [0..1, 1..4]);
        assert_eq!(partition(&[1, 1, 1, 100], 3), [0..2, 2..3, 3..4]);
        assert_eq!(partition(&[0, 0, 0], 3), [0..1, 1..2, 2..3]);
        assert_eq!(partition(&[5], 1), [0..1]);
    }

    #[test]
    fn sounds_go_to_one_audio_resource_with_merged_data() {
        use garagekit_core::formats::rel;
        let t = tempfile::tempdir().unwrap();
        sound_resource(t.path(), "v8a", 0x1111_1111, 7);
        sound_resource(t.path(), "v8b", 0x2222_2222, 9);
        fixture(t.path(), "car", 1);
        let set = plan(&Workspace::load(t.path()), &[0, 1, 2], "my_pack", 1);
        assert!(errors(&set).is_empty(), "{:?}", set.issues);
        let names: Vec<_> = set.packs.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["my_pack", "my_pack_audio"], "sound-only resources make no vehicle folder");
        assert!(!set.packs[0].copies.iter().any(|c| c.destination.contains("v8")));
        let a = &set.packs[1];
        let game = rel::parse(&a.binaries["audioconfig/my_pack_game.dat151.rel"]).unwrap();
        assert_eq!((game.items.len(), game.names.len()), (2, 2));
        assert_eq!(a.binaries["audioconfig/my_pack_game.dat151.nametable"], b"v8a\0v8b\0");
        let dests: BTreeSet<&str> = a.copies.iter().map(|c| c.destination.as_str()).collect();
        assert_eq!(dests, BTreeSet::from(["sfx/dlc_v8a/v8a.awc", "sfx/dlc_v8b/v8b.awc"]));
        for line in [
            "data_file 'AUDIO_GAMEDATA' 'audioconfig/my_pack_game.dat'",
            "data_file 'AUDIO_SOUNDDATA' 'audioconfig/my_pack_sounds.dat'",
            "data_file 'AUDIO_WAVEPACK' 'sfx/dlc_v8a'",
            "data_file 'AUDIO_WAVEPACK' 'sfx/dlc_v8b'",
        ] {
            assert!(a.manifest.contains(line), "{line}\n{}", a.manifest);
        }
        assert_eq!(a.manifest.matches("data_file 'AUDIO_GAMEDATA'").count(), 1);
        assert!(set.issues.iter().any(|i| i.text.starts_with("Merged 2 game audio files into 1")));
        let out = tempfile::tempdir().unwrap();
        apply(&set, out.path()).unwrap();
        let again = Workspace::load(out.path());
        let limit = crate::conflicts::scan(&again).into_iter().find(|c| c.kind == crate::conflicts::ConflictKind::AudioLimit && c.key.contains("game")).unwrap();
        assert!(limit.key.starts_with("1 game"), "{}", limit.key);
    }

    #[test]
    fn a_single_sound_keeps_its_files_and_names() {
        let t = tempfile::tempdir().unwrap();
        sound_resource(t.path(), "v8a", 0x1111_1111, 7);
        let set = plan(&Workspace::load(t.path()), &[0], "pack", 1);
        let a = &set.packs[0];
        let dests: BTreeSet<&str> = a.copies.iter().map(|c| c.destination.as_str()).collect();
        assert!(dests.is_superset(&BTreeSet::from(["audioconfig/v8a_game.dat151.rel", "audioconfig/v8a_game.dat151.nametable", "sfx/dlc_v8a/v8a.awc"])), "{dests:?}");
        assert!(a.manifest.contains("data_file 'AUDIO_GAMEDATA' 'audioconfig/v8a_game.dat'"));
        assert!(a.binaries.is_empty());
    }

    #[test]
    fn audio_defined_differently_stays_separate_in_order() {
        use garagekit_core::formats::rel;
        let t = tempfile::tempdir().unwrap();
        sound_resource(t.path(), "v8a", 0x1111_1111, 7);
        sound_resource(t.path(), "v8b", 0x1111_1111, 9);
        let set = plan(&Workspace::load(t.path()), &[0, 1], "pack", 1);
        assert!(set.packs[0].binaries.is_empty());
        assert_eq!(set.packs[0].manifest.matches("data_file 'AUDIO_GAMEDATA'").count(), 2);
        sound_resource(t.path(), "v8c", 0x3333_3333, 5);
        let set = plan(&Workspace::load(t.path()), &[0, 1, 2], "pack", 1);
        let a = &set.packs[0];
        let first = rel::parse(&a.binaries["audioconfig/pack_game.dat151.rel"]).unwrap();
        let second = rel::parse(&a.binaries["audioconfig/pack_game_02.dat151.rel"]).unwrap();
        assert_eq!((first.items.len(), second.items.len()), (2, 1));
        assert_eq!((first.data[4], second.data[4]), (7, 9), "the first definition stays first");
        assert!(set.issues.iter().any(|i| i.text.starts_with("Merged 3 game audio files into 2")));
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut out = vec![];
        for e in fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                out.extend(walk(&e.path()));
            } else {
                out.push(e.path());
            }
        }
        out
    }

    #[test]
    fn wavepacks_with_one_name_must_match() {
        let t = tempfile::tempdir().unwrap();
        sound_resource(t.path(), "v8a", 0x1111_1111, 7);
        for f in walk(&t.path().join("v8a")) {
            let dest = t.path().join("copy").join(f.strip_prefix(t.path().join("v8a")).unwrap());
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            fs::copy(&f, dest).unwrap();
        }
        let set = plan(&Workspace::load(t.path()), &[0, 1], "pack", 1);
        assert!(errors(&set).is_empty(), "identical copies are fine: {:?}", set.issues);
        assert_eq!(set.packs[0].copies.iter().filter(|c| c.destination.starts_with("sfx/")).count(), 1);
        fs::write(t.path().join("copy/sfx/dlc_v8a/v8a.awc"), "other waves").unwrap();
        let set = plan(&Workspace::load(t.path()), &[0, 1], "pack", 1);
        assert!(errors(&set).iter().any(|e| e.contains("wavepack named dlc_v8a")), "{:?}", set.issues);
    }

    #[test]
    fn duplicate_names_and_ids_are_errors_only_when_defined_differently() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fixture(t.path(), "beta", 1);
        // Identical copies (the same car in two resources) load the same data: not a conflict.
        for f in ["vehicles.meta", "handling.meta", "carcols.meta"] {
            fs::copy(t.path().join("alpha").join(f), t.path().join("beta").join(f)).unwrap();
        }
        let set = plan(&Workspace::load(t.path()), &[0, 1], "pack", 1);
        assert!(errors(&set).is_empty(), "{:?}", set.issues);
        // Defined differently: every kind is an error.
        let differ = |f: &str, from: &str, to: &str| {
            let p = t.path().join("beta").join(f);
            fs::write(&p, fs::read_to_string(&p).unwrap().replacen(from, to, 1)).unwrap();
        };
        differ("vehicles.meta", "</modelName>", "</modelName><gameName>OTHER</gameName>");
        differ("handling.meta", "1234", "999");
        differ("carcols.meta", "alpha_kit", "beta_kit");
        differ("carcols.meta", "<Lights><Item><id value=\"1\"/>", "<Lights><Item><id value=\"1\"/><x/>");
        differ("carcols.meta", "<Sirens><Item><id value=\"1\"/>", "<Sirens><Item><id value=\"1\"/><x/>");
        let set = plan(&Workspace::load(t.path()), &[0, 1], "pack", 1);
        for term in ["spawn name", "handling name", "mod kit id", "siren id", "light id"] {
            assert!(errors(&set).iter().any(|e| e.contains(term) && e.contains("defined differently")), "{term}: {:?}", set.issues);
        }
        let out = tempfile::tempdir().unwrap();
        assert!(apply(&set, out.path()).is_err());
        assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);
    }

    #[test]
    fn stream_conflicts_and_identical_duplicates() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fixture(t.path(), "beta", 2);
        fs::write(t.path().join("alpha/stream/shared.ytd"), b"one").unwrap();
        fs::write(t.path().join("beta/stream/SHARED.ytd"), b"two").unwrap();
        let set = plan(&Workspace::load(t.path()), &[0, 1], "pack", 1);
        assert!(errors(&set).iter().any(|e| e.contains("different content")));
        fs::write(t.path().join("beta/stream/SHARED.ytd"), b"one").unwrap();
        let set = plan(&Workspace::load(t.path()), &[0, 1], "pack", 1);
        assert!(errors(&set).is_empty());
        assert_eq!(set.packs[0].copies.iter().filter(|f| f.destination.ends_with("/shared.ytd")).count(), 1);
    }

    #[test]
    fn escrowed_resources_are_left_as_they_are() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fixture(t.path(), "beta", 2);
        fixture(t.path(), "gamma", 3);
        fs::write(t.path().join("alpha/stream/mods/alpha_bumf.yft"), b"FXAPencrypted").unwrap();
        fs::write(t.path().join("alpha/.fxap"), b"").unwrap();
        // Like Gabz's audio: a key file but nothing encrypted. Still left alone.
        fs::write(t.path().join("beta/.fxap"), b"").unwrap();
        let set = plan(&Workspace::load(t.path()), &[0, 1, 2], "pack", 1);
        let excluded: Vec<_> = set.issues.iter().filter(|i| i.text.contains("was excluded")).collect();
        assert_eq!(excluded.len(), 1);
        assert!(excluded[0].text.starts_with("alpha") && excluded[0].level == Level::Error);
        assert!(set.issues.iter().any(|i| i.level == Level::Info && i.text.starts_with("beta was kept as it is")));
        assert_eq!(set.packs.len(), 1);
        assert_eq!(set.packs[0].cars, ["gamma"]);
    }

    #[test]
    fn keeps_layouts_and_other_declared_files() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fs::write(t.path().join("alpha/layouts.meta"), "<CVehicleMetadataMgr><VehicleLayoutInfos/></CVehicleMetadataMgr>").unwrap();
        fs::write(t.path().join("alpha/effects.meta"), "<Effects/>").unwrap();
        fs::write(t.path().join("alpha/fxmanifest.lua"), "data_file 'VFXVEHICLEINFO_FILE' 'effects.meta'\ndata_file 'DLC_ITYP_REQUEST' 'stream/props.ytyp'\ndata_file 'AUDIO_GAMEDATA' 'missing_game.dat'").unwrap();
        fs::write(t.path().join("alpha/stream/props.ytyp"), b"ytyp").unwrap();
        let set = plan(&Workspace::load(t.path()), &[0], "pack", 1);
        let p = &set.packs[0];
        assert!(p.metas.contains_key("data/[alpha]/vehiclelayouts.meta"));
        for line in [
            "data_file 'VEHICLE_LAYOUTS_FILE' 'data/**/vehiclelayouts.meta'",
            "data_file 'VFXVEHICLEINFO_FILE' 'data/[alpha]/effects.meta'",
            "data_file 'DLC_ITYP_REQUEST' 'stream/[alpha]/props.ytyp'",
        ] {
            assert!(p.manifest.contains(line), "{line}\n{}", p.manifest);
        }
        assert!(set.issues.iter().any(|i| i.text.contains("missing_game.dat (AUDIO_GAMEDATA) matches no file")));
    }

    #[test]
    fn refuses_nonempty_output_and_cleans_failed_copy() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        let mut set = plan(&Workspace::load(t.path()), &[0], "pack", 1);
        let parent = tempfile::tempdir().unwrap();
        fs::create_dir(parent.path().join("pack")).unwrap();
        fs::write(parent.path().join("pack/mine"), "keep me").unwrap();
        assert_eq!(apply(&set, parent.path()).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(parent.path().join("pack/mine")).unwrap(), "keep me");
        set.packs.push(PackPlan::new("second".into()));
        set.packs[1].copies.push(CopyFile { source: t.path().join("missing"), destination: "stream/a.yft".into() });
        let fresh = tempfile::tempdir().unwrap();
        assert!(apply(&set, fresh.path()).is_err());
        assert_eq!(fs::read_dir(fresh.path()).unwrap().count(), 0, "a failed set leaves nothing behind");
    }
}
