//! Narrow, backed-up vehicle metadata edits. Reload the workspace after a successful edit.
use crate::{metas, storage::WriteBatch, workspace::Workspace, xml};
use serde::Serialize;
use std::{
    fs, io,
    path::{Path, PathBuf},
};
#[derive(Debug, Clone, Serialize)]
pub struct FixReport {
    pub file: PathBuf,
    pub backup: Option<PathBuf>,
    pub old_sound: Option<String>,
    pub new_sound: String,
    pub changed: bool,
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
pub fn repair_batch(root: &Path) -> WriteBatch {
    WriteBatch::new(&root.join(".garagekit-recovery"))
}

/// Change exactly one car's audioNameHash. Refuses stale workspaces, repaired/non-UTF8
/// XML, ambiguous fields, escrow, and linked paths. Backup is the exact original bytes.
/// Sound must be a plain name/hash token; this does not assert that the sound exists.
pub fn set_audio_name(ws: &Workspace, car: usize, sound: &str) -> io::Result<FixReport> {
    let mut batch = repair_batch(&ws.root);
    let report = prepare_sound(&mut batch, ws, car, sound)?;
    if report.changed {
        ws.resources[ws.vehicles[car].entry.res].verify_current()?;
    }
    batch.commit()?;
    Ok(report)
}

pub fn prepare_sound(batch: &mut WriteBatch, ws: &Workspace, car: usize, sound: &str) -> io::Result<FixReport> {
    if sound.is_empty()
        || sound.len() > 256
        || !sound
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(invalid(
            "sound must be a nonempty name containing letters, digits or underscores",
        ));
    }
    let v = ws
        .vehicles
        .get(car)
        .ok_or_else(|| invalid("car index is out of range"))?;
    let r = ws
        .resources
        .get(v.entry.res)
        .ok_or_else(|| invalid("resource index is out of range"))?;
    let m = r
        .metas
        .get(v.entry.meta)
        .ok_or_else(|| invalid("meta index is out of range"))?;
    let entry = m
        .data
        .vehicles
        .get(v.entry.idx)
        .ok_or_else(|| invalid("vehicle entry is out of range"))?;
    let (path, original) = editable_meta(r, m)?;
    let text = std::str::from_utf8(&original).map_err(|_| invalid("metadata is not UTF-8"))?;
    let doc = xml::parse(text).ok_or_else(|| invalid("metadata cannot be parsed"))?;
    let node = doc
        .descendants()
        .find(|n| n.is_element() && n.range() == entry.span)
        .ok_or_else(|| invalid("vehicle span no longer matches"))?;
    let fields: Vec<_> = node
        .children()
        .filter(|n| n.has_tag_name("audioNameHash"))
        .collect();
    if fields.len() > 1 {
        return Err(invalid("multiple audioNameHash fields in this car"));
    }
    let old_sound = entry.audio_name.clone();
    let report = |backup, changed| FixReport {
        file: path.clone(),
        backup,
        old_sound: old_sound.clone(),
        new_sound: sound.into(),
        changed,
    };
    if fields.first().is_some_and(|n| n.text() == Some(sound)) {
        return Ok(report(None, false));
    }
    let element = format!("<audioNameHash>{sound}</audioNameHash>");
    let (range, replacement) = if let Some(field) = fields.first() {
        if field.children().any(|n| n.is_element()) || field.attributes().len() > 0 {
            return Err(invalid(
                "audioNameHash has unexpected attributes or child elements",
            ));
        }
        (field.range(), element)
    } else {
        let model = node
            .children()
            .find(|n| n.has_tag_name("modelName"))
            .ok_or_else(|| invalid("car has no modelName"))?;
        let at = model.range().end;
        let line_start = text[..model.range().start]
            .rfind('\n')
            .map(|p| p + 1)
            .unwrap_or(0);
        let indent = &text[line_start..model.range().start];
        let separator = if indent.chars().all(|c| c == ' ' || c == '\t') {
            format!(
                "{}{}",
                if text.contains("\r\n") { "\r\n" } else { "\n" },
                indent
            )
        } else {
            String::new()
        };
        (at..at, format!("{separator}{element}"))
    };
    let mut edited = text.to_owned();
    edited.replace_range(range.clone(), &replacement);
    // Exact prefix/suffix equality proves that no byte outside the one replacement changed.
    if edited[..range.start] != text[..range.start]
        || edited[range.start + replacement.len()..] != text[range.end..]
    {
        return Err(invalid("edit changed unrelated bytes"));
    }
    let parsed = metas::read(&m.rel, edited.as_bytes());
    if parsed.error.is_some()
        || !parsed.repairs.is_empty()
        || parsed.data.vehicles.len() != m.data.vehicles.len()
        || parsed
            .data
            .vehicles
            .get(v.entry.idx)
            .and_then(|e| e.audio_name.as_deref())
            != Some(sound)
    {
        return Err(invalid("edited metadata failed verification"));
    }
    let backup = batch.add(path.clone(), Some(original), edited.into_bytes(), None)?;
    Ok(report(backup, true))
}

/// The file of meta `m` in resource `r` if GarageKit may edit it: clean XML, inside its
/// resource, no links, not escrowed, and byte-for-byte what was loaded. Returns its path and bytes.
fn editable_meta(r: &crate::resource::Resource, m: &metas::MetaFile) -> io::Result<(PathBuf, Vec<u8>)> {
    if let Some(e) = &r.inventory_error {
        return Err(invalid(&format!("Incomplete resource scan ({e}). Reload before editing.")));
    }
    if r.is_escrowed() {
        return Err(invalid("refusing a locked (escrowed) resource"));
    }
    if m.error.is_some() || !m.repairs.is_empty() {
        return Err(invalid(
            "refusing unreadable or repaired XML; reload a clean file first",
        ));
    }
    let path = r.root.join(&m.rel);
    let root = r.root.canonicalize()?;
    if !path.canonicalize()?.starts_with(&root) {
        return Err(invalid("meta path escapes the resource"));
    }
    let mut ancestor = path.as_path();
    while ancestor != r.root {
        if fs::symlink_metadata(ancestor)?.file_type().is_symlink() {
            return Err(invalid("refusing linked file or directory"));
        }
        ancestor = ancestor
            .parent()
            .ok_or_else(|| invalid("invalid resource path"))?;
    }
    if r.files.iter().any(|f| f.rel == m.rel && f.escrowed) {
        return Err(invalid("refusing escrowed metadata"));
    }
    let original = fs::read(&path)?;
    if fs::metadata(&path)?.permissions().readonly() {
        return Err(invalid("file is read-only, nothing was changed"));
    }
    if original.starts_with(b"FXAP") {
        return Err(invalid("refusing escrowed metadata"));
    }
    if original != m.text.as_bytes() {
        return Err(invalid(
            "file changed since load, or its encoding was normalized; reload a clean UTF-8 file",
        ));
    }
    Ok((path, original))
}

/// One livery file to optimize: the file, its resource folder (backups go there, outside
/// `stream/`) and its path inside the resource.
#[derive(Debug, Clone)]
pub struct LiveryFile {
    pub path: PathBuf,
    pub resource_root: PathBuf,
    pub rel: String,
    stamp: crate::cache::Stamp,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct OptimizeReport {
    /// (file, memory before, memory after)
    pub optimized: Vec<(PathBuf, u32, u32)>,
    /// (file, why it was left as it was)
    pub skipped: Vec<(PathBuf, String)>,
    pub backups: Vec<PathBuf>,
}

/// The car's oversized liveries as [`LiveryFile`]s, ready for [`optimize_liveries`] (which can run
/// on another thread).
pub fn livery_files(ws: &Workspace, car: usize) -> Vec<LiveryFile> {
    let Some(v) = ws.vehicles.get(car) else { return vec![] };
    crate::checks::oversized_liveries(ws, v).into_iter()
        .filter_map(|l| livery_target(ws, car, l.file).ok()).collect()
}

/// A streamed model may be referenced by more than one car or defined by
/// multiple resources. A single-car operation cannot choose an owner for it.
pub fn livery_target(ws: &Workspace, car: usize, file: crate::workspace::FileRef) -> io::Result<LiveryFile> {
    let vehicle = ws.vehicles.get(car).ok_or_else(|| invalid("unknown vehicle"))?;
    let r = ws.resources.get(file.res).ok_or_else(|| invalid("unknown livery resource"))?;
    let f = r.files.get(file.file).ok_or_else(|| invalid("unknown livery file"))?;
    if r.is_escrowed() || ws.resources[vehicle.res].is_escrowed() {
        return Err(invalid("the resource is escrowed"));
    }
    if r.inventory_error.is_some() || ws.resources[vehicle.res].inventory_error.is_some() {
        return Err(invalid("the resource scan is incomplete. Reload before editing liveries"));
    }
    if !vehicle.mods.iter().any(|m| m.file == Some(file) && m.mod_type.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("VMT_LIVERY_MOD"))) {
        return Err(invalid("the selected file is not a livery for this car"));
    }
    if ws.stream_index.get(&f.name_lower).is_some_and(|all| all.len() != 1) {
        return Err(invalid(&format!("{} has multiple stream copies. Resolve them before editing.", f.name_lower)));
    }
    if let Some((_, other)) = ws.vehicles.iter().enumerate().find(|(i, v)| *i != car &&
        (v.mods.iter().any(|m| m.file == Some(file) || m.model_name.eq_ignore_ascii_case(f.stem_lower()))
            || v.model.eq_ignore_ascii_case(f.stem_lower()))) {
        return Err(invalid(&format!("{} is also used by {}. Split the shared livery before editing.", f.name_lower, other.model)));
    }
    Ok(LiveryFile { path: r.path_of(f), resource_root: r.root.clone(), rel: f.rel.clone(), stamp: f.stamp() })
}

/// Stage one shrink, retaining its backup outside stream/.
pub fn prepare_livery(batch: &mut WriteBatch, f: &LiveryFile) -> io::Result<(u32, u32, PathBuf)> {
    use garagekit_core::formats::shrink::{FIVEM_LIMIT, shrink_textures};
    crate::storage::check_path(&f.path)?;
    if f.resource_root.join(&f.rel) != f.path || crate::cache::Stamp::of(&fs::metadata(&f.path)?) != f.stamp {
        return Err(invalid("the livery changed since the scan. Reload before shrinking it"));
    }
    let original = fs::read(&f.path)?;
    let (shrunk, r) = shrink_textures(&original, FIVEM_LIMIT).map_err(|e| invalid(&e.to_string()))?;
    let backup = f.resource_root.join(".garagekit-livery").join(batch.directory.file_name().unwrap()).join("backups").join(format!("{}.bak", f.rel));
    batch.add(f.path.clone(), Some(original), shrunk, Some(backup.clone()))?;
    Ok((r.old_graphics, r.new_graphics, backup))
}

/// The standalone optimizer handles each requested file independently.
/// Desktop reviews use prepare_livery to commit all selected edits together.
pub fn optimize_liveries(files: &[LiveryFile]) -> OptimizeReport {
    let mut report = OptimizeReport::default();
    for f in files {
        let mut batch = repair_batch(&f.resource_root);
        match prepare_livery(&mut batch, f).and_then(|info| batch.commit().map(|()| info)) {
            Ok((old, new, backup)) => {
                report.optimized.push((f.path.clone(), old, new));
                report.backups.push(backup);
            }
            Err(e) => report.skipped.push((f.path.clone(), e.to_string())),
        }
    }
    report
}

/// Lines added to a resource's manifest (or a new `fxmanifest.lua`) so the game reads metas it
/// skips today. Make one with [`manifest_edit`]; [`apply_manifest_edit`] writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestEdit {
    pub path: PathBuf,
    /// The manifest as read; `None` when the resource has none and a new one is made.
    pub original: Option<String>,
    /// What is appended (or, for a new manifest, the whole file).
    pub added: String,
}

/// The metas of a resource the game would skip: no matching `data_file` line, or missing from
/// `files { }`. Without a manifest, every readable meta the game loads. Locked (escrowed)
/// resources and unreadable manifests are left alone, so they give none.
pub fn unregistered_metas(res: &crate::resource::Resource) -> Vec<usize> {
    if res.inventory_error.is_some() || res.is_escrowed() {
        return vec![];
    }
    match &res.manifest {
        None => (0..res.metas.len()).filter(|&i| res.metas[i].kind.data_file_type().is_some() && res.metas[i].error.is_none()).collect(),
        Some(man) if man.unreadable.is_some() => vec![],
        Some(_) => (0..res.metas.len()).filter(|&i| crate::checks::meta_problem(res, i).is_some()).collect(),
    }
}

fn lua_string(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

/// What to add so the game reads `metas` (indices into `res.metas`): one block per meta with its
/// `files { }` entry and `data_file` line, only where missing, so the blocks for several metas
/// are exactly the blocks for each one. What is missing is judged from the manifest as it is on
/// disk now. A resource without a manifest gets a new `fxmanifest.lua` (`metas` may then be
/// empty). Reads the current manifest; writes nothing.
pub fn manifest_edit(res: &crate::resource::Resource, metas: &[usize]) -> io::Result<ManifestEdit> {
    use crate::checks::fivem_match;
    if res.inventory_error.is_some() {
        return Err(invalid("the resource scan is incomplete. Reload before editing the manifest"));
    }
    if res.is_escrowed() {
        return Err(invalid("refusing a locked (escrowed) resource"));
    }
    let man = res.manifest.as_ref();
    if man.is_some_and(|m| m.unreadable.is_some()) {
        return Err(invalid("the manifest can't be read"));
    }
    let (path, original) = match man {
        Some(m) => {
            let path = res.root.join(&m.file_name);
            let text = fs::read_to_string(&path).map_err(|e| invalid(&format!("can't read {}: {e}", m.file_name)))?;
            (path, Some(text))
        }
        None => (res.root.join("fxmanifest.lua"), None),
    };
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("fxmanifest.lua").to_string();
    // Lua allows nothing after a top-level `return`, so appending would break such a manifest.
    if original.as_deref().is_some_and(|o| o.lines().any(|l| l.trim_start().starts_with("return") && !l.trim_start()[6..].starts_with(|c: char| c.is_alphanumeric() || c == '_'))) {
        return Err(invalid(&format!("{name} has a return line, so lines can't be added after it; add them by hand")));
    }
    let now = original.as_deref().map(|o| crate::manifest::parse(&name, o));
    let mut added = String::new();
    match &original {
        None => added += "fx_version 'cerulean'\ngame 'gta5'\n",
        Some(o) if !o.is_empty() && !o.ends_with('\n') => added.push('\n'),
        Some(_) => {}
    }
    let mut any = false;
    let mut seen = vec![];
    for &i in metas {
        let m = res.metas.get(i).ok_or_else(|| invalid("meta index is out of range"))?;
        let kind = m.kind.data_file_type().ok_or_else(|| invalid("not a meta the game reads"))?;
        let registered = now.as_ref().is_some_and(|man| man.data_files.iter().any(|d| d.kind.eq_ignore_ascii_case(kind) && fivem_match(&d.path, &m.rel)));
        let packaged = now.as_ref().is_some_and(|man| man.files.iter().any(|f| fivem_match(f, &m.rel)));
        if (registered && packaged) || seen.contains(&i) {
            continue;
        }
        seen.push(i);
        any = true;
        added += "\n-- Added by GarageKit, so the game reads this meta\n";
        if !packaged {
            added += &format!("files {{\n    {},\n}}\n", lua_string(&m.rel));
        }
        if !registered {
            added += &format!("data_file {} {}\n", lua_string(kind), lua_string(&m.rel));
        }
    }
    if original.is_some() && !any {
        return Err(invalid("nothing to add: the game already reads these metas"));
    }
    if original.as_deref().is_some_and(|o| o.contains("\r\n")) {
        added = added.replace('\n', "\r\n");
    }
    // The result must parse and register every meta asked for.
    let full = format!("{}{added}", original.as_deref().unwrap_or(""));
    let parsed = crate::manifest::parse(&name, &full);
    for &i in metas {
        let m = &res.metas[i];
        let kind = m.kind.data_file_type().unwrap_or_default();
        let ok = parsed.data_files.iter().any(|d| d.kind.eq_ignore_ascii_case(kind) && fivem_match(&d.path, &m.rel)) && parsed.files.iter().any(|f| fivem_match(f, &m.rel));
        if !ok {
            return Err(invalid(&format!("the new manifest would still not load {}", m.rel)));
        }
    }
    Ok(ManifestEdit { path, original, added })
}

/// Writes a [`ManifestEdit`]: the old manifest is copied to `<manifest>.<time>.bak` first, and the
/// new one replaces it only if the file still holds what was read. A new manifest is never
/// written over an existing file. Returns the backup.
pub fn apply_manifest_edit(edit: &ManifestEdit) -> io::Result<Option<PathBuf>> {
    let parent = edit.path.parent().ok_or_else(|| invalid("invalid manifest location"))?;
    let mut batch = repair_batch(parent);
    let backup = prepare_manifest(&mut batch, edit)?;
    batch.commit()?;
    Ok(backup)
}

pub fn prepare_manifest(batch: &mut WriteBatch, edit: &ManifestEdit) -> io::Result<Option<PathBuf>> {
    let contents = format!("{}{}", edit.original.as_deref().unwrap_or_default(), edit.added);
    batch.add(edit.path.clone(), edit.original.as_ref().map(|s| s.as_bytes().to_vec()), contents.into_bytes(), None)
}

#[cfg(test)]
mod manifest_tests {
    use super::*;
    use crate::resource::load_resource;

    fn res(dir: &Path, manifest: Option<&str>) -> crate::resource::Resource {
        let r = dir.join("car");
        fs::create_dir_all(r.join("data")).unwrap();
        if let Some(m) = manifest {
            fs::write(r.join("fxmanifest.lua"), m).unwrap();
        }
        fs::write(r.join("data/vehicles.meta"), "<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>gkcar</modelName></Item></InitDatas></CVehicleModelInfo__InitDataList>").unwrap();
        fs::write(r.join("data/handling.meta"), "<CHandlingDataMgr><HandlingData><Item type=\"CHandlingData\"><handlingName>GKCAR</handlingName></Item></HandlingData></CHandlingDataMgr>").unwrap();
        load_resource(dir, &r)
    }

    #[test]
    fn registers_only_what_is_missing_and_backs_up() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = "fx_version 'cerulean'\r\ngame 'gta5'\r\nfiles { 'data/vehicles.meta' }\r\ndata_file 'VEHICLE_METADATA_FILE' 'data/vehicles.meta'";
        let r = res(dir.path(), Some(manifest));
        let todo = unregistered_metas(&r);
        assert_eq!(todo.iter().map(|&i| r.metas[i].rel.as_str()).collect::<Vec<_>>(), ["data/handling.meta"]);
        let edit = manifest_edit(&r, &todo).unwrap();
        assert!(edit.added.contains("data_file 'HANDLING_FILE' 'data/handling.meta'\r\n"), "{}", edit.added);
        assert!(edit.added.starts_with("\r\n"), "keeps the last line intact");
        assert!(!edit.added.contains("VEHICLE_METADATA_FILE"), "already registered");
        let backup = apply_manifest_edit(&edit).unwrap().unwrap();
        assert_eq!(fs::read_to_string(backup).unwrap(), manifest);
        let again = load_resource(dir.path(), &r.root);
        assert!(unregistered_metas(&again).is_empty(), "the game reads both metas now");
        // A second apply of the same edit is refused: the file no longer holds what was read.
        assert!(apply_manifest_edit(&edit).is_err());
    }

    #[test]
    fn creates_a_manifest_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let r = res(dir.path(), None);
        let todo = unregistered_metas(&r);
        assert_eq!(todo.len(), 2);
        let edit = manifest_edit(&r, &todo).unwrap();
        assert!(edit.original.is_none() && edit.added.starts_with("fx_version 'cerulean'\ngame 'gta5'\n"));
        assert_eq!(apply_manifest_edit(&edit).unwrap(), None);
        let again = load_resource(dir.path(), &r.root);
        assert!(again.manifest.is_some() && unregistered_metas(&again).is_empty());
        assert!(apply_manifest_edit(&edit).is_err(), "never written over an existing file");
    }

    #[test]
    fn several_metas_are_the_single_blocks_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let r = res(dir.path(), Some("fx_version 'cerulean'\n"));
        let both = manifest_edit(&r, &[0, 1]).unwrap().added;
        let one = |i| manifest_edit(&r, &[i]).unwrap().added;
        assert_eq!(both, format!("{}{}", one(0), one(1)));
        // A return line ends the chunk in Lua: refused.
        fs::write(r.root.join("fxmanifest.lua"), "fx_version 'cerulean'\nreturn {}\n").unwrap();
        assert!(manifest_edit(&r, &[0]).unwrap_err().to_string().contains("return line"));
        fs::write(r.root.join("fxmanifest.lua"), "fx_version 'cerulean'\nreturned_value = 1\n").unwrap();
        assert!(manifest_edit(&r, &[0]).is_ok(), "only the keyword counts");
    }

    #[test]
    fn quotes_and_refusals() {
        assert_eq!(lua_string(r"a'b\c"), r"'a\'b\\c'");
        let dir = tempfile::tempdir().unwrap();
        let r = res(dir.path(), Some("fx_version 'cerulean'\nfiles { 'data/*.meta' }\ndata_file 'HANDLING_FILE' 'data/handling.meta'\ndata_file 'VEHICLE_METADATA_FILE' 'data/vehicles.meta'\n"));
        assert!(unregistered_metas(&r).is_empty(), "wildcards count");
        assert!(manifest_edit(&r, &[0, 1]).is_err(), "nothing to add");
        fs::write(r.root.join(".fxap"), b"FXAP").unwrap();
        let locked = load_resource(dir.path(), &r.root);
        assert!(unregistered_metas(&locked).is_empty() && manifest_edit(&locked, &[]).is_err());
    }
}

/// What an [`IdChange`] changes: a numeric ID, or a name two different definitions share.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum IdKind {
    Kit,
    Siren,
    Light,
    /// A `handlingName`; cars point at it with `handlingId`.
    HandlingName,
    /// A `kitName`; cars list it in carvariations' `kits`.
    KitName,
}

impl IdKind {
    pub fn noun(self) -> &'static str {
        match self {
            IdKind::Kit | IdKind::KitName => "mod kit",
            IdKind::Siren => "siren setting",
            IdKind::Light => "light setting",
            IdKind::HandlingName => "handling",
        }
    }

    /// A new name rather than a new number.
    pub fn is_name(self) -> bool {
        matches!(self, IdKind::HandlingName | IdKind::KitName)
    }

    /// The element of the block that holds what changes.
    pub(crate) fn tag(self) -> &'static str {
        match self {
            IdKind::Kit | IdKind::Siren | IdKind::Light => "id",
            IdKind::HandlingName => "handlingName",
            IdKind::KitName => "kitName",
        }
    }
}

/// A clash GarageKit can settle by giving blocks new IDs or names: different kits, sirens, lights
/// or handlings that share one, or an ID the game can't use. Identical copies (Info) and siren IDs
/// that only need a siren limit remover (a warning) are left alone.
pub fn id_fix_kind(c: &crate::conflicts::Conflict) -> Option<IdKind> {
    use crate::conflicts::ConflictKind as K;
    if c.level == crate::checks::Level::Info {
        return None;
    }
    match c.kind {
        K::ModKitId | K::ModKitRange => Some(IdKind::Kit),
        K::SirenId => Some(IdKind::Siren),
        K::SirenRange if c.level == crate::checks::Level::Error => Some(IdKind::Siren),
        K::LightId | K::LightRange => Some(IdKind::Light),
        K::HandlingName => Some(IdKind::HandlingName),
        K::ModKitName => Some(IdKind::KitName),
        _ => None,
    }
}

/// One block in one resource that gets a new ID or name, with the cars of that resource that
/// point at it (kits are found by name, so a new kit ID needs no car change).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdChange {
    pub kind: IdKind,
    pub res: usize,
    /// The kit, setting or handling name.
    pub name: String,
    pub old: String,
    pub new: String,
    /// What the block clashed with, in words.
    pub reason: String,
    /// Each changed line, before and after.
    pub preview: String,
    /// (meta, byte range in its loaded text, replacement)
    edits: Vec<(usize, std::ops::Range<usize>, String)>,
}

/// One block a conflict points at.
struct Block {
    res: usize,
    meta: usize,
    span: std::ops::Range<usize>,
    name: String,
    /// The ID or name that changes, as written.
    raw: Option<String>,
    /// Blocks in one group are the same definition and move together.
    group: String,
}

fn locate(ws: &Workspace, kind: IdKind, key: &str, p: &crate::conflicts::Place) -> Option<Block> {
    let r = ws.resources.get(p.res)?;
    let meta = r.metas.iter().position(|m| m.rel == p.file)?;
    let m = &r.metas[meta];
    let d = &m.data;
    let span = p.definition_span.clone()?;
    // The byte range identifies the element. Also verify its value against the
    // finding, so mismatched workspace data cannot silently retarget a repair.
    let (name, raw) = match kind {
        IdKind::Kit | IdKind::KitName => {
            let k = d.kits.iter().find(|k| k.span == span)?;
            let raw = if kind == IdKind::Kit { k.id_raw.as_ref()? } else { &k.kit_name };
            if !raw.eq_ignore_ascii_case(key) && !(kind == IdKind::Kit && k.id.is_some_and(|id| id.to_string() == key)) {
                return None;
            }
            (k.kit_name.clone(), Some(raw.clone()))
        }
        IdKind::HandlingName => {
            let h = d.handling.iter().find(|h| h.span == span && h.handling_name.eq_ignore_ascii_case(key))?;
            (h.handling_name.clone(), Some(h.handling_name.clone()))
        }
        IdKind::Siren | IdKind::Light => {
            let blocks = if kind == IdKind::Siren { &d.sirens } else { &d.lights };
            let b = blocks.iter().find(|b| b.span == span && b.id.is_some_and(|id| id.to_string() == key))?;
            (b.name.clone().unwrap_or_else(|| "unnamed".into()), Some(key.to_string()))
        }
    };
    // Group only definitions the scanner actually considers equivalent.
    // Different sirens can have the same display name, including "unnamed".
    let group = crate::conflicts::canonical(m.text.get(span.clone())?);
    Some(Block { res: p.res, meta, span, name, raw, group })
}

/// The byte range of `raw` inside the `tag` child of the element at `span`: `<tag value="raw"`
/// or `<tag>raw</tag>`. `None` when it isn't written exactly like that once.
pub(crate) fn value_range(text: &str, span: &std::ops::Range<usize>, tag: &str, raw: &str) -> Option<std::ops::Range<usize>> {
    if !plain_value(raw) {
        return None;
    }
    let doc = xml::parse(text)?;
    let el = doc.descendants().find(|n| n.is_element() && n.range() == *span)?;
    let mut kids = el.children().filter(|n| n.has_tag_name(tag));
    let child = kids.next()?;
    if kids.next().is_some() {
        return None;
    }
    let r = child.range();
    let inner = &text[r.clone()];
    for (open, close) in [("\"", "\""), (">", "<")] {
        let needle = format!("{open}{raw}{close}");
        let mut hits = inner.match_indices(&needle);
        if let (Some((at, _)), None) = (hits.next(), hits.next()) {
            let start = r.start + at + open.len();
            return Some(start..start + raw.len());
        }
    }
    None
}

/// The byte range of `raw` in the `<kits><Item>raw</Item>` of the variation at `span`, when it is listed once.
fn kit_item_range(text: &str, span: &std::ops::Range<usize>, raw: &str) -> Option<std::ops::Range<usize>> {
    if !plain_value(raw) {
        return None;
    }
    let doc = xml::parse(text)?;
    let el = doc.descendants().find(|n| n.is_element() && n.range() == *span)?;
    let mut lists = el.children().filter(|n| n.has_tag_name("kits"));
    let list = lists.next()?;
    if lists.next().is_some() {
        return None;
    }
    let mut items = list.children().filter(|n| n.has_tag_name("Item") && n.text().map(str::trim) == Some(raw));
    let item = items.next()?;
    if items.next().is_some() {
        return None;
    }
    let r = item.range();
    let needle = format!(">{raw}<");
    let mut hits = text[r.clone()].match_indices(&needle);
    match (hits.next(), hits.next()) {
        (Some((at, _)), None) => Some(r.start + at + 1..r.start + at + 1 + raw.len()),
        _ => None,
    }
}

/// A value whose replacement can't reach outside its quotes or element (`875444_` is fine).
fn plain_value(v: &str) -> bool {
    !v.is_empty() && !v.contains(['"', '\'', '<', '>', '&', '\r', '\n'])
}

/// The line around `range` (at most ~60 characters each side), before and after replacing it with `new`.
fn line_change(text: &str, range: &std::ops::Range<usize>, new: &str) -> String {
    let mut start = text[..range.start].rfind('\n').map_or(0, |i| i + 1).max(range.start.saturating_sub(60));
    let mut end = text[range.end..].find(['\r', '\n']).map_or(text.len(), |i| range.end + i).min(range.end + 60);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let pre = if start == 0 || text.as_bytes()[start - 1] == b'\n' { "" } else { "…" };
    let post = if end == text.len() || matches!(text.as_bytes()[end], b'\r' | b'\n') { "" } else { "…" };
    let (head, tail) = (&text[start..range.start], &text[range.end..end]);
    let before = format!("{head}{}{tail}", &text[range.clone()]);
    let after = format!("{head}{new}{tail}");
    format!("- {pre}{}{post}\n+ {pre}{}{post}", before.trim(), after.trim())
}

/// IDs a kind uses anywhere in the folder (definitions and, for sirens and lights, references).
pub(crate) fn used_ids(ws: &Workspace, kind: IdKind) -> std::collections::HashSet<u64> {
    let mut used = std::collections::HashSet::new();
    for m in ws.resources.iter().flat_map(|r| &r.metas) {
        let d = &m.data;
        match kind {
            IdKind::Kit => used.extend(d.kits.iter().filter_map(|k| k.id)),
            IdKind::Siren => {
                used.extend(d.sirens.iter().filter_map(|b| b.id));
                used.extend(d.variations.iter().filter_map(|v| v.siren_settings));
            }
            IdKind::Light => {
                used.extend(d.lights.iter().filter_map(|b| b.id));
                used.extend(d.variations.iter().filter_map(|v| v.light_settings));
            }
            IdKind::HandlingName | IdKind::KitName => {}
        }
    }
    used
}

/// A free ID like `old`. Kits: from 50000 up (or above the folder's highest, if higher), far from the
/// base game's low IDs; FiveM allows up to 65535.
/// Sirens and lights are one byte unless a limit remover is used, so a byte ID gets the highest
/// free one below 255 (the base game's own IDs are low; GarageKit doesn't know them exactly).
pub(crate) fn free_id(used: &std::collections::HashSet<u64>, kind: IdKind, old: Option<u64>) -> Option<u64> {
    let top = used.iter().copied().filter(|&i| i < 65535).max().unwrap_or(0);
    let free = |i: &u64| !used.contains(i);
    match kind {
        IdKind::Kit => ((top + 1).max(50_000)..=65535).chain((1..=top.max(49_999)).rev()).find(free),
        IdKind::Siren if old.is_some_and(|o| o > 255 && o < 65535) => (top.max(255) + 1..65535).find(free),
        _ => (1..=254).rev().find(free),
    }
}

/// `name_2` (or `…_2_modkit` for a kit called `…_modkit`), with the first number not taken.
pub(crate) fn free_name(taken: &std::collections::HashSet<String>, name: &str) -> String {
    let (stem, tail) = match name.len().checked_sub(7) {
        Some(at) if name.is_char_boundary(at) && name[at..].eq_ignore_ascii_case("_modkit") => (&name[..at], &name[at..]),
        _ => (name, ""),
    };
    (2..).map(|n| format!("{stem}_{n}{tail}")).find(|c| !taken.contains(&c.to_ascii_lowercase())).unwrap_or_default()
}

/// What GarageKit would change to settle `conflicts`: for each block that gets a new ID or name,
/// the change, or (what, why not). One side of each clash keeps its own: a locked one if there is
/// one, else the first. New IDs and names are free in the folder and differ from each other.
/// A block in several clashes is changed once. Reads only.
pub fn plan_id_changes(ws: &Workspace, conflicts: &[&crate::conflicts::Conflict]) -> Vec<Result<IdChange, (String, String)>> {
    use crate::conflicts::ConflictKind as K;
    let mut out: Vec<Result<IdChange, (String, String)>> = vec![];
    let mut used: std::collections::HashMap<u8, std::collections::HashSet<u64>> = std::collections::HashMap::new();
    let mut names: std::collections::HashMap<u8, std::collections::HashSet<String>> = std::collections::HashMap::new();
    let mut planned = std::collections::HashSet::new();
    // Text already being edited, per (resource, meta): apply_id_changes refuses overlapping edits.
    let mut taken: std::collections::HashMap<(usize, usize), Vec<std::ops::Range<usize>>> = Default::default();
    for c in conflicts {
        let Some(kind) = id_fix_kind(c) else { continue };
        let used = used.entry(kind as u8).or_insert_with(|| used_ids(ws, kind));
        let names = names.entry(kind as u8).or_insert_with(|| match kind {
            IdKind::HandlingName => ws.handling_index.keys().cloned().collect(),
            IdKind::KitName => ws.kit_index.keys().cloned().collect(),
            _ => Default::default(),
        });
        // Range findings also list the cars that use the ID; they follow their block.
        let blocks: Vec<Option<Block>> = c.places.iter().filter(|p| p.definition_span.is_some()).map(|p| locate(ws, kind, &c.key, p)).collect();
        if blocks.is_empty() || blocks.iter().any(Option::is_none) {
            out.push(Err((format!("{} {}", kind.noun(), c.key), "GarageKit couldn't find it in the files again; reload the folder".into())));
            continue;
        }
        let blocks: Vec<Block> = blocks.into_iter().flatten().collect();
        let locked = |b: &Block| {
            let r = &ws.resources[b.res];
            r.is_escrowed() || r.files.iter().any(|f| f.rel == r.metas[b.meta].rel && f.escrowed)
        };
        let mut groups: Vec<&str> = vec![];
        for b in &blocks {
            if !groups.contains(&b.group.as_str()) {
                groups.push(&b.group);
            }
        }
        let range = matches!(c.kind, K::ModKitRange | K::SirenRange | K::LightRange);
        let keep = if range { None } else { Some(blocks.iter().find(|b| locked(b)).map_or(groups[0], |b| b.group.as_str())) };
        for g in groups.iter().filter(|g| Some(**g) != keep) {
            let mine: Vec<&Block> = blocks.iter().filter(|b| b.group == *g).collect();
            let new = if kind.is_name() {
                mine[0].raw.as_deref().map(|raw| free_name(names, raw))
            } else {
                let old_num = mine[0].raw.as_deref().and_then(|r| r.parse::<u64>().ok());
                free_id(used, kind, old_num.or(c.key.parse().ok())).map(|n| n.to_string())
            };
            if let Some(n) = &new {
                match n.parse::<u64>() {
                    Ok(id) if !kind.is_name() => {
                        used.insert(id);
                    }
                    _ => {
                        names.insert(n.to_ascii_lowercase());
                    }
                }
            }
            // Identical copies of the block in one resource (a pack's carcols files) become one change.
            let mut grouped = std::collections::HashSet::new();
            let others: Vec<String> =
                blocks.iter().filter(|b| b.group != *g).map(|b| if kind.is_name() { ws.resources[b.res].name.clone() } else { format!("{} in {}", b.name, ws.resources[b.res].name) }).collect();
            for &b in &mine {
                if !grouped.insert(b.res) {
                    continue;
                }
                let members: Vec<_> = mine.iter().copied().filter(|block| block.res == b.res).collect();
                if members.iter().any(|o| planned.contains(&(kind, o.res, o.meta, o.span.start))) {
                    continue;
                }
                let r = &ws.resources[b.res];
                let what = format!("{} {} in {}", kind.noun(), b.name, r.name);
                let why = if members.iter().any(|m| locked(m)) {
                    Some("it's locked (escrow), so GarageKit can't change it".to_string())
                } else if let Some(o) = blocks.iter().find(|o| o.group != b.group && o.res != b.res && ws.resources[o.res].name.eq_ignore_ascii_case(&r.name)) {
                    Some(format!("it's in another copy of {}; FiveM starts only one resource of that name, so stop counting one copy instead (it's in {})", r.name, where_in(ws, o.res)))
                } else if new.is_none() {
                    Some("there is no free ID left".into())
                } else if new.as_deref().is_some_and(|n| !n.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')) {
                    Some("its name has characters GarageKit doesn't write (only letters, digits and _); rename it by hand".into())
                } else if b.raw.is_none() {
                    Some("it has no ID line to change; add one by hand".into())
                } else if kind != IdKind::Kit && blocks.iter().any(|o| o.group != b.group && o.res == b.res) {
                    Some(format!("both clashing definitions are in {}, so GarageKit can't tell which cars use which", r.name))
                } else {
                    None
                };
                if let Some(why) = why {
                    out.push(Err((what, why)));
                    continue;
                }
                let (new, raw) = (new.clone().unwrap(), b.raw.clone().unwrap());
                let mut preview = String::new();
                let mut edits = vec![];
                for block in &members {
                    let m = &r.metas[block.meta];
                    let Some(at) = block.raw.as_ref().and_then(|value| value_range(&m.text, &block.span, kind.tag(), value)) else { break };
                    if !preview.is_empty() { preview.push('\n'); }
                    preview += &format!("{}/{}\n{}", r.name, m.rel, line_change(&m.text, &at, &new));
                    edits.push((block.meta, at, new.clone()));
                }
                if edits.len() != members.len() {
                    out.push(Err((what, "one or more copies cannot be changed safely".into())));
                    continue;
                }
                // This resource's cars that point at the old ID or name follow it.
                // Cars elsewhere that use the old value would silently switch to the block that keeps it.
                // (Out-of-range values have no keeper: such references are already broken either way.)
                if let Some(o) = keep.and(ws.resources.iter().enumerate().find(|(ri, o)| !blocks.iter().any(|b| b.res == *ri) && o.metas.iter().any(|vm| !refs_to(kind, vm, &raw).is_empty()))) {
                    out.push(Err((what, format!("cars in {} use it too, and GarageKit only changes cars in the same resource", o.1.name))));
                    continue;
                }
                let mut refs_ok = true;
                for (mi, vm) in r.metas.iter().enumerate() {
                    for (at, model) in refs_to(kind, vm, &raw) {
                        let Some(at) = at else {
                            refs_ok = false;
                            continue;
                        };
                        preview += &format!("\n{}/{} ({model})\n{}", r.name, vm.rel, line_change(&vm.text, &at, &new));
                        edits.push((mi, at, new.clone()));
                    }
                }
                if !refs_ok {
                    out.push(Err((what, "a car's reference to it isn't written in a way GarageKit can change safely".into())));
                    continue;
                }
                // Every file it touches must pass the write checks now, so one odd file can't stop the rest.
                if let Some((rel, e)) = edits.iter().find_map(|(mi, ..)| editable_meta(r, &r.metas[*mi]).err().map(|e| (&r.metas[*mi].rel, e))) {
                    out.push(Err((what, format!("{rel} can't be edited safely ({e})"))));
                    continue;
                }
                if edits.iter().any(|(mi, at, _)| taken.get(&(b.res, *mi)).is_some_and(|t| t.iter().any(|t| t.start < at.end && at.start < t.end))) {
                    out.push(Err((what, "another change in this list edits the same line; apply the others, then fix this one again".into())));
                    continue;
                }
                for (mi, at, _) in &edits {
                    taken.entry((b.res, *mi)).or_default().push(at.clone());
                }
                let reason = match (keep, kind) {
                    (None, IdKind::Kit) => format!("ID {raw} is outside what FiveM supports (1 to 65535)"),
                    (None, IdKind::Siren) => format!("ID {raw} is reserved or too high (sirens need 1 to 254, or up to 65534 with a siren limit remover)"),
                    (None, _) => format!("ID {raw} is above 254, which the game can't store for lights"),
                    (Some(_), k) if k.is_name() => format!("{} {} a different {} with the same name", others.join(", "), if others.len() == 1 { "has" } else { "have" }, kind.noun()),
                    (Some(_), _) => format!("it shares ID {raw} with {}", others.join(", ")),
                };
                planned.extend(members.iter().map(|o| (kind, o.res, o.meta, o.span.start)));
                out.push(Ok(IdChange { kind, res: b.res, name: b.name.clone(), old: raw, new, reason, preview, edits }));
            }
        }
    }
    out
}

/// The places in `vm` where a car points at the block with this `raw` ID or name, with the car's model.
pub(crate) fn refs_to<'a>(kind: IdKind, vm: &'a metas::MetaFile, raw: &str) -> Vec<(Option<std::ops::Range<usize>>, &'a str)> {
    let mut found = vec![];
    match kind {
        IdKind::Kit => {}
        IdKind::Siren | IdKind::Light => {
            // A zero sirenSettings value means "no siren". It never points at
            // a reserved ID 0 definition, including when renaming in a pack.
            if kind == IdKind::Siren && raw == "0" {
                return found;
            }
            let tag = if kind == IdKind::Siren { "sirenSettings" } else { "lightSettings" };
            for v in &vm.data.variations {
                let id = if kind == IdKind::Siren { v.siren_settings } else { v.light_settings };
                if id.map(|i| i.to_string()).as_deref() == Some(raw) {
                    found.push((value_range(&vm.text, &v.span, tag, raw), v.model_name.as_str()));
                }
            }
        }
        IdKind::HandlingName => {
            for e in &vm.data.vehicles {
                if let Some(h) = e.handling_id.as_deref().filter(|h| h.trim().eq_ignore_ascii_case(raw)) {
                    found.push((value_range(&vm.text, &e.span, "handlingId", h.trim()), e.model_name.as_str()));
                }
            }
        }
        IdKind::KitName => {
            for v in &vm.data.variations {
                let mut matching = v.kits.iter().filter(|k| k.eq_ignore_ascii_case(raw));
                if let Some(k) = matching.next() {
                    // Never leave a second reference silently pointing at the old kit.
                    let at = if matching.next().is_none() { kit_item_range(&vm.text, &v.span, k) } else { None };
                    found.push((at, v.model_name.as_str()));
                }
            }
        }
    }
    found
}

/// Where a resource is, inside the scanned folder.
pub fn where_in(ws: &Workspace, res: usize) -> String {
    let r = &ws.resources[res];
    r.root.strip_prefix(&ws.root).unwrap_or(&r.root).to_string_lossy().replace('\\', "/")
}

/// Writes `changes` all together, or nothing: every file is checked and edited in memory first,
/// and only if all of them pass are they written, each backed up next to it. Returns the backups.
pub fn apply_id_changes(ws: &Workspace, changes: &[IdChange]) -> io::Result<Vec<PathBuf>> {
    let mut batch = repair_batch(&ws.root);
    let backups = prepare_id_changes(&mut batch, ws, changes)?;
    for ri in changes.iter().map(|c| c.res).collect::<std::collections::BTreeSet<_>>() {
        ws.resources.get(ri).ok_or_else(|| invalid("resource index is out of range"))?.verify_current()?;
    }
    batch.commit()?;
    Ok(backups)
}

pub fn prepare_id_changes(batch: &mut WriteBatch, ws: &Workspace, changes: &[IdChange]) -> io::Result<Vec<PathBuf>> {
    type Edits<'a> = Vec<(std::ops::Range<usize>, &'a str)>;
    let mut files = std::collections::BTreeMap::<(usize, usize), Edits<'_>>::new();
    for c in changes {
        for (meta, range, new) in &c.edits {
            files.entry((c.res, *meta)).or_default().push((range.clone(), new.as_str()));
        }
    }
    let mut ready = vec![];
    for ((res, meta), mut edits) in files {
        let r = ws.resources.get(res).ok_or_else(|| invalid("resource index is out of range"))?;
        let m = r.metas.get(meta).ok_or_else(|| invalid("meta index is out of range"))?;
        let (path, original) = editable_meta(r, m)?;
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        if edits.windows(2).any(|w| w[1].0.end > w[0].0.start) {
            return Err(invalid("two changes touch the same text"));
        }
        let mut edited = m.text.clone();
        for (range, new) in &edits {
            if !new.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') || !plain_value(new) || !plain_value(&m.text[range.clone()]) {
                return Err(invalid("an edit would change more than a name or number"));
            }
            edited.replace_range(range.clone(), new);
        }
        let (a, b) = (metas::read(&m.rel, edited.as_bytes()), &m.data);
        let same = a.data.kits.len() == b.kits.len()
            && a.data.sirens.len() == b.sirens.len()
            && a.data.lights.len() == b.lights.len()
            && a.data.variations.len() == b.variations.len()
            && a.data.handling.len() == b.handling.len()
            && a.data.vehicles.len() == b.vehicles.len();
        if a.error.is_some() || !a.repairs.is_empty() || !same {
            return Err(invalid(&format!("{}/{} didn't read back the same after the edit", r.name, m.rel)));
        }
        if let Some(backup) = batch.add(path, Some(original), edited.into_bytes(), None)? {
            ready.push(backup);
        }
    }
    Ok(ready)
}

/// A resource GarageKit can stop counting because it is a copy of another one. Nothing on disk changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopySkip {
    pub res: usize,
    pub of: usize,
    /// Same folder name: FiveM starts only one resource of a name, so the copy never runs beside it.
    pub same_name: bool,
    /// Both resources have the same name, complete file list and file contents.
    pub identical: bool,
    /// First mismatch or read failure, populated only for reviewed same-name folders.
    pub difference: Option<String>,
    /// Stream files it has, all also in `of` (or, for a same-name copy, its stream file count).
    pub files: usize,
}

/// Copies among clashing pairs of resources: of two with the same name, the one deeper in the
/// folder (FiveM starts only one per name); else one whose every stream file is also in the other.
pub fn copy_skips(ws: &Workspace, pairs: impl IntoIterator<Item = (usize, usize)>) -> Vec<CopySkip> {
    let mut candidates = copy_candidates(ws, pairs);
    for c in candidates.iter_mut().filter(|c| c.same_name) {
        let (a, b) = (&ws.resources[c.res], &ws.resources[c.of]);
        if let Some(e) = a.inventory_error.as_ref().or(b.inventory_error.as_ref()) {
            c.difference = Some(format!("Incomplete scan ({e})."));
            continue;
        }
        // Compare the inventory before opening large models. A name match
        // alone says nothing about which version the server starts.
        if let Some(f) = a.files.iter().zip(&b.files).find(|(x, y)| x.rel != y.rel)
            .map(|(x, _)| x).or_else(|| a.files.get(b.files.len())).or_else(|| b.files.get(a.files.len()))
        {
            c.difference = Some(format!("The file lists differ at {}.", f.rel));
            continue;
        }
        c.difference = a.files.iter().zip(&b.files).find_map(|(x, y)| {
            if x.size != y.size {
                return Some(format!("{} differs in size.", x.rel));
            }
            match crate::storage::same_file_contents(&a.path_of(x), &b.path_of(y)) {
                Ok(true) => None,
                Ok(false) => Some(format!("{} differs in content.", x.rel)),
                Err(_) => Some(format!("Unable to compare {}.", x.rel)),
            }
        });
        c.identical = !a.files.is_empty() && c.difference.is_none();
    }
    candidates
}

/// Cheap inventory-only candidates. Equality remains unconfirmed until copy_skips.
pub fn copy_candidates(ws: &Workspace, pairs: impl IntoIterator<Item = (usize, usize)>) -> Vec<CopySkip> {
    use std::collections::HashSet;
    let depth = |r: usize| ws.resources[r].root.strip_prefix(&ws.root).map_or(usize::MAX, |p| p.components().count());
    let streams = |r: usize| -> HashSet<&str> { ws.resources[r].files.iter().filter(|f| f.in_stream && f.kind.is_streamed()).map(|f| f.name_lower.as_str()).collect() };
    let mut out: Vec<CopySkip> = vec![];
    let mut seen = HashSet::new();
    for (a, b) in pairs {
        let (a, b) = (a.min(b), a.max(b));
        if a == b || b >= ws.resources.len() || !seen.insert((a, b)) {
            continue;
        }
        let deeper = |a: usize, b: usize| if (depth(b), b) > (depth(a), a) { (b, a) } else { (a, b) };
        let (sa, sb) = (streams(a), streams(b));
        let pick = if ws.resources[a].name.eq_ignore_ascii_case(&ws.resources[b].name) {
            let (skip, of) = deeper(a, b);
            Some((skip, of, true))
        } else if !sa.is_empty() && sa == sb {
            let (skip, of) = deeper(a, b);
            Some((skip, of, false))
        } else if !sa.is_empty() && sa.is_subset(&sb) {
            Some((a, b, false))
        } else if !sb.is_empty() && sb.is_subset(&sa) {
            Some((b, a, false))
        } else {
            None
        };
        if let Some((res, of, same_name)) = pick
            && !out.iter().any(|c| c.res == res || (c.res == of && c.of == res))
        {
            out.push(CopySkip { res, of, same_name, identical: false, difference: None, files: streams(res).len() });
        }
    }
    out
}

/// Pairs of different resources that one clash puts side by side.
pub fn clash_pairs(c: &crate::conflicts::Conflict) -> Vec<(usize, usize)> {
    let mut res: Vec<usize> = c.places.iter().map(|p| p.res).collect();
    res.sort_unstable();
    res.dedup();
    res.iter().enumerate().flat_map(|(i, &a)| res[i + 1..].iter().map(move |&b| (a, b))).collect()
}

#[cfg(test)]
mod id_tests {
    use super::*;
    use crate::conflicts::{ConflictKind, scan};

    fn carcols(kits: &[(&str, &str)], sirens: &[(&str, u32)]) -> String {
        let kits: String = kits.iter().map(|(n, id)| format!("\n    <Item>\n      <kitName>{n}</kitName>\n      <id value=\"{id}\" />\n    </Item>")).collect();
        let sirens: String = sirens.iter().map(|(n, id)| format!("\n    <Item>\n      <id value=\"{id}\"/>\n      <name>{n}</name>\n    </Item>")).collect();
        format!("<CVehicleModelInfoVarGlobal>\n  <Kits>{kits}\n  </Kits>\n  <Sirens>{sirens}\n  </Sirens>\n</CVehicleModelInfoVarGlobal>\n")
    }

    fn car(dir: &Path, name: &str, carcols_xml: &str, siren: u32) {
        let r = dir.join(name);
        fs::create_dir_all(&r).unwrap();
        fs::write(r.join("fxmanifest.lua"), "files { 'carcols.meta', 'carvariations.meta' }\ndata_file 'CARCOLS_FILE' 'carcols.meta'\ndata_file 'VEHICLE_VARIATION_FILE' 'carvariations.meta'\n").unwrap();
        fs::write(r.join("carcols.meta"), carcols_xml).unwrap();
        fs::write(
            r.join("carvariations.meta"),
            format!("<CVehicleModelInfoVariation>\r\n  <variationData>\r\n    <Item>\r\n      <modelName>{name}</modelName>\r\n      <sirenSettings value=\"{siren}\" />\r\n    </Item>\r\n  </variationData>\r\n</CVehicleModelInfoVariation>\r\n"),
        )
        .unwrap();
    }

    #[test]
    fn clashing_ids_get_free_ones_and_cars_follow() {
        let dir = tempfile::tempdir().unwrap();
        car(dir.path(), "a_first", &carcols(&[("a_kit", "801")], &[("a_lights", 40)]), 40);
        car(dir.path(), "b_second", &carcols(&[("b_kit", "801"), ("big_kit", "70000"), ("typo_kit", "875444_")], &[("b_lights", 40)]), 40);
        let ws = Workspace::load(dir.path());
        let conflicts = scan(&ws);
        let fixable: Vec<_> = conflicts.iter().filter(|c| id_fix_kind(c).is_some()).collect();
        assert_eq!(fixable.len(), 4, "{fixable:#?}");
        let plan: Vec<IdChange> = plan_id_changes(&ws, &fixable).into_iter().map(|c| c.unwrap()).collect();
        assert_eq!(plan.len(), 4);
        // The first resource keeps its IDs; the second's kit and siren move; the big kit comes down.
        assert!(plan.iter().all(|c| ws.resources[c.res].name == "b_second"));
        let new_ids: std::collections::HashSet<&str> = plan.iter().map(|c| c.new.as_str()).collect();
        assert_eq!(new_ids.len(), 4);
        let kits: Vec<&str> = plan.iter().filter(|c| c.kind == IdKind::Kit).map(|c| c.new.as_str()).collect();
        assert_eq!(kits, ["50000", "50001", "50002"], "kits start high, away from the base game's IDs");
        let siren = plan.iter().find(|c| c.kind == IdKind::Siren).unwrap();
        assert_eq!(siren.new, "254");
        assert!(siren.preview.contains("+ <sirenSettings value=\"254\" />"), "{}", siren.preview);
        // A one-line file shows only the text around the change.
        let one_line = format!("<a>{}<id value=\"7\"/>{}</a>", "x".repeat(200), "y".repeat(200));
        let at = one_line.find('7').unwrap();
        let shown = line_change(&one_line, &(at..at + 1), "8");
        assert!(shown.len() < 300 && shown.starts_with("- …") && shown.contains("
+ …") && shown.contains("<id value=\"8\"/>"), "{shown}");
        let backups = apply_id_changes(&ws, &plan).unwrap();
        assert_eq!(backups.len(), 2, "carcols.meta and carvariations.meta");
        let again = Workspace::load(dir.path());
        assert!(scan(&again).iter().all(|c| id_fix_kind(c).is_none()), "{:#?}", scan(&again));
        let vars = fs::read_to_string(dir.path().join("b_second/carvariations.meta")).unwrap();
        assert!(vars.contains("<sirenSettings value=\"254\" />\r\n"), "CRLF and layout kept: {vars}");
        // Applying the same plan again is refused: the files changed since they were read.
        assert!(apply_id_changes(&ws, &plan).is_err());
    }

    #[test]
    fn shared_names_are_renamed_with_their_cars() {
        let dir = tempfile::tempdir().unwrap();
        for (res, mass) in [("a_first", "1400.0"), ("b_second", "900.0")] {
            let r = dir.path().join(res);
            fs::create_dir_all(&r).unwrap();
            fs::write(r.join("fxmanifest.lua"), "files { 'vehicles.meta', 'handling.meta', 'carcols.meta', 'carvariations.meta' }\ndata_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'\ndata_file 'HANDLING_FILE' 'handling.meta'\ndata_file 'CARCOLS_FILE' 'carcols.meta'\ndata_file 'VEHICLE_VARIATION_FILE' 'carvariations.meta'\n").unwrap();
            fs::write(r.join("vehicles.meta"), format!("<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>{res}</modelName><handlingId>SHARED</handlingId></Item></InitDatas></CVehicleModelInfo__InitDataList>")).unwrap();
            fs::write(r.join("handling.meta"), format!("<CHandlingDataMgr><HandlingData><Item type=\"CHandlingData\"><handlingName>SHARED</handlingName><fMass value=\"{mass}\" /></Item></HandlingData></CHandlingDataMgr>")).unwrap();
            fs::write(r.join("carcols.meta"), format!("<CVehicleModelInfoVarGlobal><Kits><Item><kitName>900_same_modkit</kitName><id value=\"{}\" /></Item></Kits><Lights><Item><id value=\"1249\"/><name>{res}</name></Item></Lights></CVehicleModelInfoVarGlobal>", if res == "a_first" { 900 } else { 901 })).unwrap();
            fs::write(r.join("carvariations.meta"), format!("<CVehicleModelInfoVariation><variationData><Item><modelName>{res}</modelName><kits><Item>900_same_modkit</Item></kits><lightSettings value=\"1249\" /></Item></variationData></CVehicleModelInfoVariation>")).unwrap();
        }
        let ws = Workspace::load(dir.path());
        let conflicts = scan(&ws);
        let fixable: Vec<_> = conflicts.iter().filter(|c| id_fix_kind(c).is_some()).collect();
        let plan: Vec<IdChange> = plan_id_changes(&ws, &fixable).into_iter().map(|c| c.unwrap()).collect();
        let of = |k: IdKind| plan.iter().filter(|c| c.kind == k).collect::<Vec<_>>();
        assert_eq!(of(IdKind::HandlingName).len(), 1);
        assert_eq!(of(IdKind::HandlingName)[0].new, "SHARED_2");
        assert_eq!(of(IdKind::KitName)[0].new, "900_same_2_modkit");
        // Both lights are out of range: each gets its own byte ID, once, even though they also clash with each other.
        let lights: std::collections::HashSet<_> = of(IdKind::Light).iter().map(|c| c.new.clone()).collect();
        assert_eq!(lights.len(), 2, "{plan:#?}");
        apply_id_changes(&ws, &plan).unwrap();
        let again = Workspace::load(dir.path());
        assert!(scan(&again).iter().all(|c| id_fix_kind(c).is_none()), "{:#?}", scan(&again));
        let b = dir.path().join("b_second");
        assert!(fs::read_to_string(b.join("vehicles.meta")).unwrap().contains("<handlingId>SHARED_2</handlingId>"));
        assert!(fs::read_to_string(b.join("carvariations.meta")).unwrap().contains("<Item>900_same_2_modkit</Item>"));
        let car = again.vehicles.iter().find(|v| v.model == "b_second").unwrap();
        assert_eq!(again.handling(car.handling.unwrap()).handling_name, "SHARED_2", "the car still finds its handling");
    }

    #[test]
    fn copies_are_found_by_name_or_by_their_files() {
        let dir = tempfile::tempdir().unwrap();
        let res = |path: &str, files: &[&str]| {
            let r = dir.path().join(path);
            fs::create_dir_all(r.join("stream")).unwrap();
            fs::write(r.join("fxmanifest.lua"), "").unwrap();
            for f in files {
                fs::write(r.join("stream").join(f), b"RSC7").unwrap();
            }
        };
        res("packs/cars", &["a.yft", "b.yft"]);
        res("ref/old/cars", &["a.yft", "b.yft"]);
        res("one_car", &["a.yft"]);
        res("other", &["z.yft"]);
        let ws = Workspace::load(dir.path());
        let at = |p: &str| ws.resources.iter().position(|r| r.root.ends_with(p)).unwrap();
        let (packs, deep, one, other) = (at("packs/cars"), at("ref/old/cars"), at("one_car"), at("other"));
        let skips = copy_skips(&ws, [(packs, deep), (one, packs), (other, packs)]);
        let compare = || copy_skips(&Workspace::load(dir.path()), [(packs, deep)]).remove(0);
        fs::write(dir.path().join("ref/old/cars/stream/a.yft"), b"RSC8").unwrap();
        let compared = compare();
        assert!(!compared.identical, "same names and sizes do not prove equal contents");
        assert!(compared.difference.unwrap().contains("stream/a.yft"));
        fs::write(dir.path().join("ref/old/cars/stream/a.yft"), b"RSC7").unwrap();
        fs::write(dir.path().join("ref/old/cars/fxmanifest.lua"), "-- different").unwrap();
        assert!(!compare().identical, "manifests also matter");
        assert!(compare().difference.unwrap().contains("fxmanifest.lua"));
        fs::write(dir.path().join("ref/old/cars/zz.txt"), "extra").unwrap();
        assert!(compare().difference.unwrap().contains("zz.txt"));
        assert_eq!(skips, [CopySkip { res: deep, of: packs, same_name: true, identical: true, difference: None, files: 2 }, CopySkip { res: one, of: packs, same_name: false, identical: false, difference: None, files: 1 }]);
    }

    #[test]
    fn a_packs_identical_copies_change_together() {
        let dir = tempfile::tempdir().unwrap();
        let r = dir.path().join("pack");
        fs::create_dir_all(&r).unwrap();
        let mut manifest = String::new();
        for car in ["one", "two"] {
            fs::create_dir_all(r.join(car)).unwrap();
            manifest += &format!("data_file 'CARCOLS_FILE' '{car}/carcols.meta'\ndata_file 'VEHICLE_VARIATION_FILE' '{car}/carvariations.meta'\n");
            fs::write(r.join(car).join("carcols.meta"), "<CVehicleModelInfoVarGlobal>\n  <Lights>\n    <Item>\n      <id value=\"1249\" />\n      <name>nation_default</name>\n    </Item>\n  </Lights>\n</CVehicleModelInfoVarGlobal>\n").unwrap();
            fs::write(r.join(car).join("carvariations.meta"), format!("<CVehicleModelInfoVariation><variationData><Item><modelName>{car}</modelName><lightSettings value=\"1249\" /></Item></variationData></CVehicleModelInfoVariation>")).unwrap();
        }
        fs::write(r.join("fxmanifest.lua"), format!("files {{ 'one/*.meta', 'two/*.meta' }}\n{manifest}")).unwrap();
        let ws = Workspace::load(dir.path());
        let conflicts = scan(&ws);
        let fixable: Vec<_> = conflicts.iter().filter(|c| id_fix_kind(c) == Some(IdKind::Light)).collect();
        let plan: Vec<IdChange> = plan_id_changes(&ws, &fixable).into_iter().map(|c| c.unwrap()).collect();
        assert_eq!(plan.len(), 1, "one change for both copies: {plan:#?}");
        assert_eq!(plan[0].edits.len(), 4, "two settings and two cars");
        let path = r.join("two/carcols.meta");
        let permissions = fs::metadata(&path).unwrap().permissions();
        let mut locked = permissions.clone();
        locked.set_readonly(true);
        fs::set_permissions(&path, locked).unwrap();
        let skipped = plan_id_changes(&ws, &fixable);
        fs::set_permissions(&path, permissions).unwrap();
        assert!(skipped.iter().all(Result::is_err), "no partial change may be offered: {skipped:#?}");
        apply_id_changes(&ws, &plan).unwrap();
        for car in ["one", "two"] {
            let new = &plan[0].new;
            assert!(fs::read_to_string(r.join(car).join("carcols.meta")).unwrap().contains(&format!("<id value=\"{new}\" />")));
            assert!(fs::read_to_string(r.join(car).join("carvariations.meta")).unwrap().contains(&format!("<lightSettings value=\"{new}\" />")));
        }
    }

    /// Two resources with siren 40; `extra` adds a third resource whose car uses siren 40 too.
    fn siren_clash(extra: bool) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for res in ["a_first", "b_second"] {
            let r = dir.path().join(res);
            fs::create_dir_all(&r).unwrap();
            fs::write(r.join("fxmanifest.lua"), "data_file 'CARCOLS_FILE' 'carcols.meta'\ndata_file 'VEHICLE_VARIATION_FILE' 'carvariations.meta'\n").unwrap();
            fs::write(r.join("carcols.meta"), format!("<CVehicleModelInfoVarGlobal><Sirens><Item><id value=\"40\"/><name>{res}</name></Item></Sirens></CVehicleModelInfoVarGlobal>")).unwrap();
            fs::write(r.join("carvariations.meta"), format!("<CVehicleModelInfoVariation><variationData><Item><modelName>{res}</modelName><sirenSettings value=\"40\" /></Item></variationData></CVehicleModelInfoVariation>")).unwrap();
        }
        if extra {
            let r = dir.path().join("c_cars");
            fs::create_dir_all(&r).unwrap();
            fs::write(r.join("fxmanifest.lua"), "data_file 'VEHICLE_VARIATION_FILE' 'carvariations.meta'\n").unwrap();
            fs::write(r.join("carvariations.meta"), "<CVehicleModelInfoVariation><variationData><Item><modelName>c_car</modelName><sirenSettings value=\"40\" /></Item></variationData></CVehicleModelInfoVariation>").unwrap();
        }
        dir
    }

    fn siren_plan(ws: &Workspace) -> Vec<Result<IdChange, (String, String)>> {
        let conflicts = scan(ws);
        plan_id_changes(ws, &conflicts.iter().filter(|c| id_fix_kind(c) == Some(IdKind::Siren)).collect::<Vec<_>>())
    }

    #[test]
    fn sirens_with_one_display_name_but_different_settings_are_separate_definitions() {
        let dir = siren_clash(false);
        for (res, speed) in [("a_first", 10), ("b_second", 20)] {
            let path = dir.path().join(res).join("carcols.meta");
            let original = fs::read_to_string(&path).unwrap();
            fs::write(path, original.replace(&format!("<name>{res}</name>"), &format!("<name>same</name><timeMultiplier value=\"{speed}\"/>"))).unwrap();
        }
        let ws = Workspace::load(dir.path());
        let plan: Vec<_> = siren_plan(&ws).into_iter().map(Result::unwrap).collect();
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].edits.len(), 2, "only its own car and settings change");
        apply_id_changes(&ws, &plan).unwrap();
        assert!(siren_plan(&Workspace::load(dir.path())).is_empty());
    }

    #[test]
    fn cars_in_other_resources_stop_a_change() {
        let dir = siren_clash(true);
        let plan = siren_plan(&Workspace::load(dir.path()));
        assert_eq!(plan.len(), 1);
        let (_, why) = plan[0].as_ref().unwrap_err();
        assert!(why.contains("cars in c_cars use it too"), "{why}");
    }

    #[test]
    fn a_failed_write_puts_back_what_was_written() {
        let dir = siren_clash(false);
        let ws = Workspace::load(dir.path());
        let plan: Vec<IdChange> = siren_plan(&ws).into_iter().map(Result::unwrap).collect();
        assert_eq!(plan[0].edits.len(), 2, "the setting and its car");
        let b = dir.path().join("b_second");
        let before = [fs::read(b.join("carcols.meta")).unwrap(), fs::read(b.join("carvariations.meta")).unwrap()];
        // The file written last can't be replaced, so the first one must be put back.
        let last = &ws.resources[plan[0].res].metas[plan[0].edits.iter().map(|e| e.0).max().unwrap()].rel;
        let locked = b.join(last);
        let mut perms = fs::metadata(&locked).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&locked, perms.clone()).unwrap();
        let e = apply_id_changes(&ws, &plan).unwrap_err();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        fs::set_permissions(&locked, perms).unwrap();
        assert!(e.to_string().contains("nothing was changed"), "{e}");
        assert_eq!([fs::read(b.join("carcols.meta")).unwrap(), fs::read(b.join("carvariations.meta")).unwrap()], before);
    }

    #[test]
    fn ambiguous_or_locked_blocks_are_not_changed() {
        let dir = tempfile::tempdir().unwrap();
        // Two different sirens with one ID in one resource: which car uses which is unknown.
        car(dir.path(), "same", &carcols(&[], &[("one", 50), ("two", 50)]), 50);
        let ws = Workspace::load(dir.path());
        let conflicts = scan(&ws);
        let c: Vec<_> = conflicts.iter().filter(|c| c.kind == ConflictKind::SirenId).collect();
        let plan = plan_id_changes(&ws, &c);
        assert!(!plan.is_empty() && plan.iter().all(|p| p.as_ref().is_err_and(|(_, why)| why.contains("can't tell"))), "{plan:?}");
        // A locked resource keeps its ID, and the other one moves.
        let dir = tempfile::tempdir().unwrap();
        car(dir.path(), "a_open", &carcols(&[("a_kit", "900")], &[]), 0);
        car(dir.path(), "b_locked", &carcols(&[("b_kit", "900")], &[]), 0);
        fs::write(dir.path().join("b_locked/.fxap"), b"FXAP").unwrap();
        let ws = Workspace::load(dir.path());
        let conflicts = scan(&ws);
        let c: Vec<_> = conflicts.iter().filter(|c| c.kind == ConflictKind::ModKitId).collect();
        let plan = plan_id_changes(&ws, &c);
        assert_eq!(plan.len(), 1);
        assert_eq!(ws.resources[plan[0].as_ref().unwrap().res].name, "a_open");
    }
}
