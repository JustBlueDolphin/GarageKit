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

use crate::{
    checks::{Level, fivem_match},
    storage::{check_output, publish_folder, same_file_contents},
    fixes::{self, IdKind},
    metas::{self, MetaFile, MetaKind},
    resource::{FileKind, Resource},
    workspace::Workspace,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs, io,
    path::{Component, Path, PathBuf},
};

#[derive(Debug, Clone, Serialize)]
pub struct PackIssue {
    pub level: Level,
    pub text: String,
    /// Ways to settle an error in the pack, the recommended one first. Empty for everything else.
    pub fixes: Vec<PackFix>,
}

/// A way to settle a pack error. Only the packed copy changes; the original resources never do.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub enum PackFix {
    /// Give the block in `res` a new ID or name in the pack; that resource's cars follow it.
    Rename { kind: IdKind, res: usize, resource: String, old: String, new: String },
    /// Build the pack without this resource.
    LeaveOut { res: usize, resource: String },
    /// Build anyway, as the error describes (the first copy wins, or the file stays out).
    Accept { key: String, label: String },
}

impl PackFix {
    /// What choosing it does, as a button label.
    pub fn label(&self) -> String {
        match self {
            PackFix::Rename { kind, resource, old, new, .. } => format!("Give {resource}'s {} {} {new} instead of {old}", kind.noun(), if kind.is_name() { "name" } else { "ID" }),
            PackFix::LeaveOut { resource, .. } => format!("Leave {resource} out"),
            PackFix::Accept { label, .. } => label.clone(),
        }
    }

    /// What it changed, once chosen.
    pub fn done(&self) -> String {
        match self {
            PackFix::Rename { kind, resource, old, new, .. } => format!("{resource}: {} {old} is {new} in the pack", kind.noun()),
            PackFix::LeaveOut { resource, .. } => format!("{resource} is left out"),
            PackFix::Accept { key, label } => format!("{key}: {}", label.to_lowercase()),
        }
    }

    /// The resource it changes or leaves out.
    pub fn res(&self) -> Option<usize> {
        match self {
            PackFix::Rename { res, .. } | PackFix::LeaveOut { res, .. } => Some(*res),
            PackFix::Accept { .. } => None,
        }
    }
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
    /// The chosen fixes that changed something in this plan.
    pub fixed: Vec<PackFix>,
    #[serde(skip)]
    inputs: Vec<PackInput>,
}

/// A resource can be updated or become escrowed while the check is on screen.
/// Keep only the file list and stamps, not another copy of its parsed metadata.
#[derive(Debug, Clone)]
struct PackInput {
    root: PathBuf,
    files: Vec<(String, crate::cache::Stamp)>,
}

impl PackInput {
    fn check(&self) -> io::Result<()> {
        crate::storage::check_path(&self.root)?;
        let changed = || io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} changed since the scan. Reload the resources and check the pack again.", self.root.display()),
        );
        if !fs::symlink_metadata(&self.root)?.is_dir() {
            return Err(changed());
        }
        let files = crate::resource::checked_inventory(&self.root)?;
        if files.iter().any(|f| f.escrowed || f.kind == FileKind::Fxap) {
            return Err(io::Error::new(io::ErrorKind::InvalidData,
                format!("{} is now escrowed. Reload and leave it out of the pack.", self.root.display())));
        }
        if files.len() != self.files.len() || files.iter().zip(&self.files).any(|(f, (rel, stamp))| f.rel != *rel || f.stamp() != *stamp) {
            return Err(changed());
        }
        Ok(())
    }
}

impl PackSet {
    pub fn has_errors(&self) -> bool {
        self.issues.iter().any(|i| i.level == Level::Error)
    }

    /// The recommended fix of every error that has one, each once.
    pub fn recommended(&self) -> Vec<PackFix> {
        let mut out: Vec<PackFix> = vec![];
        for f in self.issues.iter().filter(|i| i.level == Level::Error).filter_map(|i| i.fixes.first()) {
            if !out.contains(f) {
                out.push(f.clone());
            }
        }
        out
    }

    fn issue(&mut self, level: Level, text: String) {
        self.issues.push(PackIssue { level, text, fixes: vec![] });
    }

    /// An error with ways to settle it, or a warning when one of them, accepting it, was chosen.
    fn problem(&mut self, accepted: &HashSet<String>, text: String, fixes: Vec<PackFix>) {
        match fixes.iter().find(|f| matches!(f, PackFix::Accept { key, .. } if accepted.contains(key))) {
            Some(a) => {
                if !self.fixed.contains(a) {
                    self.fixed.push(a.clone());
                }
                self.issue(Level::Warning, format!("{text} Packed anyway, as you chose."));
            }
            None => self.issues.push(PackIssue { level: Level::Error, text, fixes }),
        }
    }
}

/// Loose downloads do not have a manifest yet. For a resource with one,
/// never turn a backup or dormant data file into an active definition.
fn active_meta(r: &Resource, mi: usize) -> bool {
    let Some(man) = &r.manifest else { return true };
    let m = &r.metas[mi];
    if m.kind.data_file_type().is_some() {
        return crate::checks::meta_problem(r, mi).is_none();
    }
    man.files.iter().any(|p| fivem_match(p, &m.rel))
        && man.data_files.iter().any(|d| !is_audio(&d.kind) && fivem_match(&d.path, &m.rel))
}

pub fn client_label_candidate(r: &Resource, rel: &str) -> bool {
    r.manifest.as_ref().is_some_and(|m|
        m.client_scripts.iter().any(|p| fivem_match(p, rel))
            && !m.server_scripts.iter().chain(&m.shared_scripts).any(|p| fivem_match(p, rel)))
}

/// A reference with no matching local provider could belong to either side
/// of a clash. Do not guess which provider a third resource intended.
fn can_rename(ws: &Workspace, kind: IdKind, old: &str) -> bool {
    if kind == IdKind::Kit {
        return true;
    }
    ws.resources.iter().all(|r| {
        let active = || r.metas.iter().enumerate().filter(|(i, _)| active_meta(r, *i)).map(|(_, m)| m);
        !active().any(|m| !fixes::refs_to(kind, m, old).is_empty()) || active().any(|m| match kind {
            IdKind::KitName => m.data.kits.iter().any(|k| k.kit_name.eq_ignore_ascii_case(old)),
            IdKind::HandlingName => m.data.handling.iter().any(|h| h.handling_name.eq_ignore_ascii_case(old)),
            IdKind::Siren => m.data.sirens.iter().any(|b| b.id.is_some_and(|i| i.to_string() == old)),
            IdKind::Light => m.data.lights.iter().any(|b| b.id.is_some_and(|i| i.to_string() == old)),
            IdKind::Kit => unreachable!(),
        })
    })
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'").replace('\n', "\\n").replace('\r', "\\r"))
}

/// The resource that defined `key` first, when `body` (from resource `ri`) defines it differently.
/// Two resources defining one name or ID is only a conflict when the definitions differ; an identical
/// copy (the same car in two packs) loads the same data either way. Whitespace is ignored.
fn clash(seen: &mut HashMap<String, (usize, String)>, key: &str, ri: usize, body: &str) -> Option<usize> {
    match seen.get(key) {
        Some((first, b)) if b != body && crate::conflicts::canonical(b) != crate::conflicts::canonical(body) => Some(*first),
        Some(_) => None,
        None => {
            seen.insert(key.into(), (ri, body.to_owned()));
            None
        }
    }
}

/// Reports a clash on `key` between `first` and `ri`, with ways to settle it in the pack.
#[allow(clippy::too_many_arguments)]
fn clash_error(set: &mut PackSet, ws: &Workspace, accepted: &HashSet<String>, key: String, first: usize, ri: usize, consequence: &str, rename: Option<PackFix>) {
    let (a, b) = (&ws.resources[first].name, &ws.resources[ri].name);
    let leave = |res: usize, name: &String| PackFix::LeaveOut { res, resource: name.clone() };
    if first == ri {
        // Alone, the resource already loads this way.
        set.problem(accepted, format!("Duplicate {key} in {b}, defined differently twice. {consequence}"), vec![leave(ri, b)]);
    } else {
        let fixes = rename.into_iter().chain([leave(ri, b), leave(first, a)]).collect();
        set.problem(accepted, format!("Duplicate {key} in {a} and {b}, defined differently. {consequence}"), fixes);
    }
}

/// A resource's metas with `renames` (kind, old, new) made, read again: `None` for a meta they don't
/// touch. `None` when they touch nothing, or something can't be changed safely or reads back differently.
fn edited_metas(r: &Resource, renames: &[(IdKind, String, String)]) -> Option<Vec<Option<MetaFile>>> {
    let mut out = vec![];
    for (mi, m) in r.metas.iter().enumerate() {
        if !active_meta(r, mi) {
            out.push(None);
            continue;
        }
        let mut edits: Vec<(std::ops::Range<usize>, &str)> = vec![];
        if m.error.is_none() {
            let d = &m.data;
            for (kind, old, new) in renames {
                let blocks: Vec<(&std::ops::Range<usize>, &str)> = match kind {
                    IdKind::Kit => d.kits.iter().filter_map(|k| k.id_raw.as_deref().filter(|raw| raw == old).map(|raw| (&k.span, raw))).collect(),
                    IdKind::Siren | IdKind::Light => {
                        let blocks = if *kind == IdKind::Siren { &d.sirens } else { &d.lights };
                        blocks.iter().filter(|b| b.id.is_some_and(|i| i.to_string() == *old)).map(|b| (&b.span, old.as_str())).collect()
                    }
                    IdKind::HandlingName => d.handling.iter().filter(|h| h.handling_name.eq_ignore_ascii_case(old)).map(|h| (&h.span, h.handling_name.as_str())).collect(),
                    IdKind::KitName => d.kits.iter().filter(|k| k.kit_name.eq_ignore_ascii_case(old)).map(|k| (&k.span, k.kit_name.as_str())).collect(),
                };
                for (span, raw) in blocks {
                    edits.push((fixes::value_range(&m.text, span, kind.tag(), raw)?, new));
                }
                for (at, _) in fixes::refs_to(*kind, m, old) {
                    edits.push((at?, new));
                }
            }
        }
        if edits.is_empty() {
            out.push(None);
            continue;
        }
        edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.start));
        if edits.windows(2).any(|w| w[1].0.end > w[0].0.start) || edits.iter().any(|(_, new)| new.is_empty() || !new.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')) {
            return None;
        }
        let mut text = m.text.clone();
        for (range, new) in &edits {
            text.replace_range(range.clone(), new);
        }
        let again = metas::read(&m.rel, text.as_bytes());
        let (a, b) = (&again.data, &m.data);
        let same = a.kits.len() == b.kits.len()
            && a.sirens.len() == b.sirens.len()
            && a.lights.len() == b.lights.len()
            && a.variations.len() == b.variations.len()
            && a.handling.len() == b.handling.len()
            && a.vehicles.len() == b.vehicles.len();
        if again.error.is_some() || !same {
            return None;
        }
        out.push(Some(again));
    }
    out.iter().any(Option::is_some).then_some(out)
}

/// Proposes new IDs and names that are free in the whole folder and in the pack's other changes.
struct Proposer<'a> {
    ws: &'a Workspace,
    /// New values the chosen fixes already use.
    chosen: Vec<(IdKind, String)>,
    used: HashMap<IdKind, HashSet<u64>>,
    names: Option<HashSet<String>>,
    /// One proposal per block, however many clashes it is in.
    made: HashMap<(IdKind, usize, String), Option<PackFix>>,
}

impl Proposer<'_> {
    fn rename(&mut self, kind: IdKind, ri: usize, old: &str) -> Option<PackFix> {
        let key = (kind, ri, old.to_string());
        if let Some(f) = self.made.get(&key) {
            return f.clone();
        }
        let fix = self.propose(kind, ri, old);
        self.made.insert(key, fix.clone());
        fix
    }

    fn propose(&mut self, kind: IdKind, ri: usize, old: &str) -> Option<PackFix> {
        let (ws, chosen) = (self.ws, &self.chosen);
        let r = ws.resources.get(ri)?;
        if !can_rename(ws, kind, old) { return None; }
        let new = if kind.is_name() {
            let names = self.names.get_or_insert_with(|| ws.handling_index.keys().chain(ws.kit_index.keys()).cloned().chain(chosen.iter().map(|(_, n)| n.to_ascii_lowercase())).collect());
            fixes::free_name(names, old)
        } else {
            let used = self.used.entry(kind).or_insert_with(|| {
                let mut u = fixes::used_ids(ws, kind);
                u.extend(chosen.iter().filter(|(k, _)| *k == kind).filter_map(|(_, n)| n.parse::<u64>().ok()));
                u
            });
            fixes::free_id(used, kind, old.parse().ok())?.to_string()
        };
        edited_metas(r, &[(kind, old.to_string(), new.clone())])?;
        match new.parse::<u64>() {
            Ok(id) if !kind.is_name() => {
                self.used.get_mut(&kind)?.insert(id);
            }
            _ => {
                self.names.as_mut()?.insert(new.to_ascii_lowercase());
            }
        }
        Some(PackFix::Rename { kind, res: ri, resource: r.name.clone(), old: old.into(), new })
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

fn declared_audio(pattern: &str, rel: &str, suffix: &str) -> bool {
    rel.to_ascii_lowercase().ends_with(suffix)
        && (fivem_match(pattern, &rel[..rel.len() - suffix.len()]) || fivem_match(pattern, rel))
}

fn wave_folder<'a>(pattern: &str, rel: &'a str) -> Option<&'a str> {
    let (folder, file) = rel.rsplit_once('/')?;
    (file.to_ascii_lowercase().ends_with(".awc") && fivem_match(pattern.trim_end_matches('/'), folder)).then_some(folder)
}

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

// Folder as published, resource of origin and the complete set of wave files.
type WavePack = (String, String, Vec<WaveFile>);
type WavePacks = BTreeMap<(String, usize), WavePack>;

/// A pack name is both a Windows folder and a single token in a FiveM ensure line.
pub fn valid_name(name: &str) -> bool {
    if !(1..=120).contains(&name.len()) || !name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')) {
        return false;
    }
    let upper = name.to_ascii_uppercase();
    !matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !(upper.len() == 4 && matches!(&upper[..3], "COM" | "LPT") && upper.as_bytes()[3].is_ascii_digit())
}

/// Plan a pack set without writes: the cars of `resources` split into `split` vehicle packs by
/// name (balanced by size), plus `<name>_audio` for their engine sounds. Repeated indices are ignored.
pub fn plan(ws: &Workspace, resources: &[usize], name: &str, split: usize) -> PackSet {
    plan_fixed(ws, resources, name, split, &[])
}

/// [`plan`], with the chosen `fixes` (from the issues of an earlier plan) made in the packed copy.
/// The original resources are never changed. Fixes that no longer apply are ignored.
pub fn plan_fixed(ws: &Workspace, resources: &[usize], name: &str, split: usize, chosen: &[PackFix]) -> PackSet {
    let mut set = PackSet { name: name.into(), packs: vec![], issues: vec![], fixed: vec![], inputs: vec![] };
    if !valid_name(name) {
        set.issue(Level::Error, "Use 1–120 letters, numbers, hyphens or underscores. Avoid Windows device names like CON and LPT1.".into());
        return set;
    }
    let accepted: HashSet<String> = chosen.iter().filter_map(|f| if let PackFix::Accept { key, .. } = f { Some(key.clone()) } else { None }).collect();
    let mut renames: HashMap<usize, Vec<(IdKind, String, String)>> = HashMap::new();
    for f in chosen {
        if let PackFix::Rename { kind, res, old, new, .. } = f {
            renames.entry(*res).or_default().push((*kind, old.clone(), new.clone()));
        }
    }
    let mut prop = Proposer {
        ws,
        chosen: chosen.iter().filter_map(|f| if let PackFix::Rename { kind, new, .. } = f { Some((*kind, new.clone())) } else { None }).collect(),
        used: HashMap::new(),
        names: None,
        made: HashMap::new(),
    };
    let mut selected = HashSet::new();
    let mut ids = HashMap::new();
    let mut streams: HashMap<String, (PathBuf, usize)> = HashMap::new();
    let mut folders = HashSet::new();
    let mut units: Vec<Unit> = Vec::new();
    let mut audio: Vec<AudioData> = Vec::new();
    // (folder name lowercase, input) -> (folder name, resource name, files)
    let mut waves = WavePacks::new();
    let mut dropped = 0usize;
    for &ri in resources {
        if !selected.insert(ri) {
            continue;
        }
        let Some(r) = ws.resources.get(ri) else {
            set.problem(&accepted, format!("Resource index {ri} does not exist; it was excluded."), vec![PackFix::LeaveOut { res: ri, resource: format!("resource #{ri}") }]);
            continue;
        };
        let leave = PackFix::LeaveOut { res: ri, resource: r.name.clone() };
        if chosen.contains(&leave) {
            set.fixed.push(leave);
            set.issue(Level::Info, format!("{} was left out of the pack, as you chose.", r.name));
            continue;
        }
        // The picker normally filters these out. An explicit selection must not
        // copy even the unencrypted files of a locked resource, including audio.
        if r.is_escrowed() {
            set.problem(&accepted, format!("{} is escrowed. Leave it out of this pack and keep it running separately.", r.name), vec![leave]);
            continue;
        }
        if let Some(error) = r.manifest.as_ref().and_then(|m| m.unreadable.as_ref()) {
            set.problem(&accepted, format!("{} has an unreadable manifest ({error}). Repair it before packing.", r.name), vec![leave]);
            continue;
        }
        if let Some(e) = &r.inventory_error {
            set.problem(&accepted, format!("The scan of {} is incomplete ({e}). Close other apps and reload before packing.", r.name), vec![leave]);
            continue;
        }
        set.inputs.push(PackInput {
            root: r.root.clone(),
            files: r.files.iter().map(|f| (f.rel.clone(), f.stamp())).collect(),
        });
        let active: Vec<_> = r.metas.iter().enumerate().map(|(i, _)| active_meta(r, i)).collect();
        let cars: Vec<&str> = ws.vehicles.iter().filter(|v| v.res == ri && active[v.entry.meta]).map(|v| v.model.as_str()).collect();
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
        let mut range_issues = HashSet::new();
        // The chosen renames that still apply, made together in this resource's packed metas.
        let mine: Vec<(IdKind, String, String)> = renames.get(&ri).map(|v| v.iter().filter(|r1| can_rename(ws, r1.0, &r1.1) && edited_metas(r, std::slice::from_ref(*r1)).is_some()).cloned().collect()).unwrap_or_default();
        let edited = if mine.is_empty() { None } else { edited_metas(r, &mine) };
        if edited.is_some() {
            for (kind, old, new) in &mine {
                set.fixed.push(PackFix::Rename { kind: *kind, res: ri, resource: r.name.clone(), old: old.clone(), new: new.clone() });
                set.issue(Level::Info, format!("{}: {} {old} is {new} in the pack, and its cars there follow it. The original files are unchanged.", r.name, kind.noun()));
            }
        }
        for (mi, m) in r.metas.iter().enumerate() {
            if !active[mi] {
                set.issue(Level::Warning, format!("{}/{} was left out because its manifest does not load it. Register it first if needed.", r.name, m.rel));
                continue;
            }
            if let Some(e) = &m.error {
                let anyway = PackFix::Accept { key: format!("{}/{}", r.name, m.rel), label: "Pack without that file".into() };
                set.problem(&accepted, format!("{}/{} was left out because its XML cannot be read: {e}. Its settings will be missing.", r.name, m.rel), vec![anyway, leave.clone()]);
                continue;
            }
            for repair in &m.repairs {
                set.issue(Level::Info, format!("{}/{}: {repair} in the packed copy.", r.name, m.rel));
            }
            let m = edited.as_ref().and_then(|e| e[mi].as_ref()).unwrap_or(m);
            let d = &m.data;
            // Check the effective values, after any packed-copy repairs. A
            // reference alone must never cause a replacement ID to be invented.
            let mut range = |kind: IdKind, raw: &str, severity: Level| {
                if !range_issues.insert((kind, raw.to_owned())) { return; }
                let what = format!("{}/{} uses {} ID {raw}", r.name, m.rel, kind.noun());
                if severity == Level::Warning {
                    set.issue(severity, format!("{what}. Every client needs support for extended siren IDs."));
                    return;
                }
                let range = match kind {
                    IdKind::Kit => "0–65535",
                    IdKind::Siren => "1–254, or 256–65534 on compatible clients",
                    _ => "0–255",
                };
                let fixes = prop.rename(kind, ri, raw).into_iter().chain([leave.clone()]).collect();
                set.problem(&accepted, format!("{what}, outside the supported range ({range}). Review it before packing."), fixes);
            };
            for k in &d.kits {
                if let Some(raw) = &k.id_raw && crate::conflicts::invalid_kit_id(k.id) {
                    range(IdKind::Kit, raw, Level::Error);
                }
            }
            for (kind, entries) in [(IdKind::Siren, &d.sirens), (IdKind::Light, &d.lights)] {
                let siren = kind == IdKind::Siren;
                let defs = entries.iter().filter_map(|b| b.id).map(|id| (id, true));
                let refs = d.variations.iter().filter_map(|v| if siren { v.siren_settings } else { v.light_settings }).map(|id| (id, false));
                for (id, definition) in defs.chain(refs) {
                    if let Some(level) = crate::conflicts::setting_level(siren, id, definition) {
                        range(kind, &id.to_string(), level);
                    }
                }
            }
            for v in &d.vehicles {
                let key = format!("spawn name {}", v.model_name.to_ascii_lowercase());
                if let Some(first) = clash(&mut ids, &key, ri, span_text(&m.text, &v.span)) {
                    clash_error(&mut set, ws, &accepted, key, first, ri, "Only one car definition will win.", None);
                }
            }
            for v in &d.variations {
                let key = format!("variation for {}", v.model_name.to_ascii_lowercase());
                if let Some(first) = clash(&mut ids, &key, ri, span_text(&m.text, &v.span)) {
                    clash_error(&mut set, ws, &accepted, key, first, ri, "Cars may use the wrong mods or settings.", None);
                }
            }
            for h in &d.handling {
                let key = format!("handling name {}", h.handling_name.to_ascii_lowercase());
                if let Some(first) = clash(&mut ids, &key, ri, span_text(&m.text, &h.span)) {
                    let fix = if first == ri { None } else { prop.rename(IdKind::HandlingName, ri, &h.handling_name) };
                    clash_error(&mut set, ws, &accepted, key, first, ri, "Cars may use the wrong handling.", fix);
                }
            }
            for k in &d.kits {
                let key = format!("mod kit name {}", k.kit_name.to_ascii_lowercase());
                if let Some(first) = clash(&mut ids, &key, ri, span_text(&m.text, &k.span)) {
                    let fix = if first == ri { None } else { prop.rename(IdKind::KitName, ri, &k.kit_name) };
                    clash_error(&mut set, ws, &accepted, key, first, ri, "Cars may use the wrong mod kit.", fix);
                }
                if let Some(id) = k.id {
                    let key = format!("mod kit id {id}");
                    if let Some(first) = clash(&mut ids, &key, ri, span_text(&m.text, &k.span)) {
                        let fix = if first == ri { None } else { k.id_raw.as_deref().and_then(|raw| prop.rename(IdKind::Kit, ri, raw)) };
                        clash_error(&mut set, ws, &accepted, key, first, ri, "Mod shop options may disappear or belong to another car.", fix);
                    }
                }
            }
            for (kind, word, entries) in [(IdKind::Siren, "siren", &d.sirens), (IdKind::Light, "light", &d.lights)] {
                for e in entries {
                    if let Some(id) = e.id {
                        let key = format!("{word} id {id}");
                        if let Some(first) = clash(&mut ids, &key, ri, span_text(&m.text, &e.span)) {
                            let fix = if first == ri { None } else { prop.rename(kind, ri, &id.to_string()) };
                            clash_error(&mut set, ws, &accepted, key, first, ri, "Cars may use the wrong lights or sirens.", fix);
                        }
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
            remap.insert(m.rel.clone(), dest.clone());
            unit.bytes += m.text.len() as u64;
            unit.texts.push((dest, m.text.clone()));
        }
        let decls = r.manifest.as_ref().map(|m| m.data_files.as_slice()).unwrap_or(&[]);
        let listed = |rel: &str| r.manifest.as_ref().is_some_and(|m| m.files.iter().any(|p| fivem_match(p, rel)));
        for f in &r.files {
            if f.kind == FileKind::Fxap || f.name_lower == "fxmanifest.lua" || f.name_lower == "__resource.lua" || r.metas.iter().any(|m| m.rel == f.rel) {
                continue;
            }
            if crate::storage::is_backup_or_staged(&f.name_lower) {
                set.issue(Level::Info, format!("{}/{} was left out as a backup or temporary file.", r.name, f.rel));
                continue;
            }
            let src = r.path_of(f);
            let rel_lower = f.rel.to_ascii_lowercase();
            // Audio data and wavepacks go to the set's audio resource.
            let audio_data = |rel: &str| AUDIO_DATA.iter().find(|(k, s, _)| decls.iter().any(|d| d.kind.eq_ignore_ascii_case(k) && listed(rel) && declared_audio(&d.path, rel, s)));
            if let Some(&(kind, _, _)) = audio_data(&f.rel) {
                let side = format!("{}nametable", &f.rel[..f.rel.len() - 3]);
                let nametable = r.files.iter().find(|n| listed(&n.rel) && n.rel.eq_ignore_ascii_case(&side)).map(|n| r.path_of(n));
                audio.push(AudioData { kind, file_name: f.name_lower.clone(), source: src, nametable });
                continue;
            }
            if f.kind == FileKind::AudioNametable && rel_lower.ends_with(".nametable") && audio_data(&format!("{}rel", &f.rel[..f.rel.len() - 9])).is_some() {
                continue;
            }
            if listed(&f.rel) && let Some(dir_rel) = decls.iter()
                .filter(|d| d.kind.eq_ignore_ascii_case("AUDIO_WAVEPACK")).find_map(|d| wave_folder(&d.path, &f.rel)) {
                let dir = base_name(dir_rel).to_ascii_lowercase();
                waves.entry((dir.clone(), ri)).or_insert_with(|| (dir, r.name.clone(), vec![]))
                    .2.push(WaveFile { rest: f.name_lower.clone(), source: src });
                continue;
            }
            // Outside stream/ FiveM never streams a file (e.g. backups), so neither does the pack;
            // loose downloads without a manifest are the exception, their models are meant to be.
            if f.in_stream || (r.manifest.is_none() && f.kind.is_streamed()) {
                if let Some((first, first_res)) = streams.get(&f.name_lower) {
                    // Different sizes are different files, without reading either.
                    let same = match fs::metadata(first) {
                        Ok(m) if m.len() != f.size => Ok(false),
                        _ => same_file_contents(first, &src),
                    };
                    let fixes = || {
                        let keep = PackFix::Accept { key: format!("stream file {}", f.name_lower), label: "Keep the first copy".into() };
                        let other = PackFix::LeaveOut { res: *first_res, resource: ws.resources[*first_res].name.clone() };
                        vec![keep, leave.clone(), other]
                    };
                    match same {
                        Ok(true) => {}
                        Ok(false) => set.problem(&accepted, format!("Stream file {} has different content in {} and {}. FiveM streams by filename; only the first copy was kept, so the other car may look wrong.", f.name_lower, first.display(), src.display()), fixes()),
                        Err(e) => set.problem(&accepted, format!("Cannot compare stream file {} ({e}). Check the source files.", src.display()), vec![leave.clone()]),
                    }
                    continue;
                }
                streams.insert(f.name_lower.clone(), (src.clone(), ri));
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
                remap.insert(f.rel.clone(), dest.clone());
                unit.bytes += f.size;
                unit.copies.push(CopyFile { source: src, destination: dest });
                continue;
            }
            let code = f.kind == FileKind::Lua || [".js", ".dll", ".cs"].iter().any(|ext| f.name_lower.ends_with(ext));
            if code {
                let label = f.kind == FileKind::Lua && client_label_candidate(r, &f.rel) && fs::read_to_string(&src).is_ok_and(|s| !crate::labels::scan_lua(&s).is_empty());
                if label {
                    let dest = unique(&mut used, format!("data/[{folder}]/{}", f.name_lower));
                    set.issue(Level::Info, format!("{}/{} stays active as {dest}. Review the entire client script, including any code besides labels.", r.name, f.rel));
                    unit.lua = true;
                    unit.bytes += f.size;
                    unit.copies.push(CopyFile { source: src, destination: dest });
                } else {
                    set.issue(Level::Warning, format!("{}/{} was left out: only registered client label scripts are merged. Other script features will be missing.", r.name, f.rel));
                }
                continue;
            }
            // Other data files the manifest loads keep their place under the car's folder.
            if listed(&f.rel) && decls.iter().any(|d| !is_audio(&d.kind) && fivem_match(&d.path, &f.rel)) {
                let dest = unique(&mut used, format!("data/[{folder}]/{}", f.rel));
                remap.insert(f.rel.clone(), dest.clone());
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
                    r.files.iter().filter(|f| listed(&f.rel) && declared_audio(&df.path, &f.rel, suffix)).map(|f| f.rel.clone()).collect()
                } else if df.kind.eq_ignore_ascii_case("AUDIO_WAVEPACK") {
                    r.files.iter().filter(|f| listed(&f.rel) && wave_folder(&df.path, &f.rel).is_some()).map(|f| f.rel.clone()).take(1).collect()
                } else {
                    remap.iter().filter(|(rel, _)| fivem_match(&df.path, rel)).map(|(_, dest)| dest.clone()).collect()
                };
                if found.is_empty() {
                    set.issue(if is_audio(&df.kind) { Level::Warning } else { Level::Info },
                        format!("{}/{} ({}) matches no file listed for download and was left out of the pack.", r.name, df.path, df.kind));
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
        let p = audio_pack(&mut set, &accepted, name, audio, waves);
        set.packs.push(p);
    }
    if set.packs.is_empty() && !set.has_errors() {
        set.issue(Level::Error, "Nothing to pack. Select an unlocked resource with car or sound files.".into());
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
fn audio_pack(set: &mut PackSet, accepted: &HashSet<String>, name: &str, audio: Vec<AudioData>, waves: WavePacks) -> PackPlan {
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
                Ok(f) if format!("{}.rel", f.kind) != suffix || f.data.len() < 4 => {
                    set.issue(Level::Error, format!("{} is invalid for {kind} (expected {suffix} with a data header, found type {} with {} data bytes). Fix the audio file or leave its resource out.", a.source.display(), f.kind, f.data.len()));
                }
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
                let (m, report) = match rel::merge(&part) {
                    Ok(result) => result,
                    Err(e) => {
                        set.issue(Level::Error, format!("Cannot merge {kind} from {}: {e}", part.iter().map(|(path, _)| path.as_str()).collect::<Vec<_>>().join(", ")));
                        continue;
                    }
                };
                dupes += report.identical_duplicates;
                let no = if g == 0 { String::new() } else { format!("_{:02}", g + 1) };
                let logical = format!("audioconfig/{stem}_{short}{no}.dat");
                used.insert(format!("{logical}{suffix}").to_ascii_lowercase());
                p.binaries.insert(format!("{logical}{suffix}"), rel::write(&m));
                // The members' name lists, joined (each is NUL-terminated names).
                let mut names = Vec::new();
                for &i in members {
                    if let Some(side) = inputs[i].2.nametable.as_ref() {
                        let bytes = match fs::read(side) {
                            Ok(bytes) => bytes,
                            Err(e) => {
                                set.issue(Level::Error, format!("Cannot read {}: {e}", side.display()));
                                continue;
                            }
                        };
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
        let mut seen_files: HashMap<&str, &AudioData> = HashMap::new();
        for a in single {
            if let Some(previous) = seen_files.get(a.file_name.as_str())
                && same_file_contents(&previous.source, &a.source).unwrap_or(false)
                && match (&previous.nametable, &a.nametable) {
                    (Some(x), Some(y)) => same_file_contents(x, y).unwrap_or(false),
                    (None, None) => true,
                    _ => false,
                } {
                continue;
            }
            seen_files.insert(&a.file_name, a);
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
    let mut kept: BTreeMap<String, (usize, WavePack)> = BTreeMap::new();
    for ((base, ri), wave) in waves {
        match kept.get(&base) {
            None => {
                kept.insert(base, (ri, wave));
            }
            Some((first_res, first)) => {
                let same = first.2.len() == wave.2.len()
                    && wave.2.iter().all(|w| first.2.iter().any(|f| f.rest.eq_ignore_ascii_case(&w.rest) && same_file_contents(&f.source, &w.source).unwrap_or(false)));
                if !same {
                    let fixes = vec![
                        PackFix::Accept { key: format!("wavepack {base}"), label: "Keep the first copy".into() },
                        PackFix::LeaveOut { res: ri, resource: wave.1.clone() },
                        PackFix::LeaveOut { res: *first_res, resource: first.1.clone() },
                    ];
                    set.problem(accepted, format!("{} and {} both have a wavepack named {} with different sounds. The game loads wavepacks by name, so only the first was kept and the other car may sound wrong.", first.1, wave.1, wave.0), fixes);
                }
            }
        }
    }
    for (_, (_, (dir, _, files))) in kept {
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

/// Rescan the actual staged output, including the manifests, before publishing any folder.
fn verify_staged(set: &PackSet, stage: &Path) -> io::Result<()> {
    use crate::conflicts::ConflictKind::*;
    let ws = Workspace::load(stage);
    let invalid = |why: String| io::Error::new(io::ErrorKind::InvalidData, why);
    if ws.resources.len() != set.packs.len() || ws.vehicles.len() != set.packs.iter().map(|p| p.cars.len()).sum::<usize>() {
        return Err(invalid("The staged car or resource count does not match the checked pack.".into()));
    }
    for r in &ws.resources {
        if r.inventory_error.is_some() || r.is_escrowed() || r.manifest.as_ref().is_none_or(|m| m.unreadable.is_some()) {
            return Err(invalid(format!("Cannot verify staged resource {}. Check its manifest and escrow status.", r.name)));
        }
        for (i, m) in r.metas.iter().enumerate() {
            if m.error.is_some() || !active_meta(r, i) {
                return Err(invalid(format!("Cannot verify staged metadata {}/{}.", r.name, m.rel)));
            }
        }
    }
    for c in crate::conflicts::scan(&ws) {
        let duplicate = matches!(c.kind, ModKitId | ModKitName | SirenId | LightId | SpawnName | HandlingName | VariationName);
        let invalid_id = matches!(c.kind, ModKitRange | SirenRange | LightRange);
        if (c.level != Level::Info && duplicate) || (c.level == Level::Error && invalid_id) {
            return Err(invalid(format!("Unresolved conflict in the staged pack for {}. {}", c.key, c.text)));
        }
    }
    Ok(())
}

/// Finish and verify the entire set first. A late publishing error reports every
/// completed folder. Never recursively delete a directory another program can use.
pub fn apply(set: &PackSet, parent: &Path) -> io::Result<Vec<PathBuf>> {
    apply_with(set, parent, |_, _| {})
}

fn apply_with(set: &PackSet, parent: &Path, mut before_publish: impl FnMut(usize, &Path)) -> io::Result<Vec<PathBuf>> {
    if set.has_errors() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            set.issues.iter().filter(|i| i.level == Level::Error).map(|i| i.text.as_str()).collect::<Vec<_>>().join("\n"),
        ));
    }
    if set.packs.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Nothing to pack"));
    }
    // Check every selected resource before creating the first output folder.
    for input in &set.inputs {
        input.check()?;
    }
    let mut names = HashSet::new();
    for p in &set.packs {
        if !safe_relative(&p.name) || p.name.contains('/') || !names.insert(p.name.to_ascii_lowercase()) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Pack names must be unique folder names"));
        }
        check_output(&parent.join(&p.name))?;
    }
    let absolute = std::path::absolute(parent)?;
    let actual = absolute.ancestors().find(|p| p.exists())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Choose an accessible output drive."))?.canonicalize()?;
    for input in &set.inputs {
        if actual.starts_with(input.root.canonicalize()?) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Choose an output folder outside the selected resources."));
        }
    }
    fs::create_dir_all(parent)?;
    crate::storage::check_path(parent)?;
    let stage = tempfile::Builder::new().prefix(".garagekit-pack-").tempdir_in(parent)?;
    for p in &set.packs {
        write_pack(p, &stage.path().join(&p.name))?;
    }
    verify_staged(set, stage.path())?;
    for input in &set.inputs {
        input.check()?;
    }
    for p in &set.packs {
        check_output(&parent.join(&p.name))?;
    }
    let mut written: Vec<PathBuf> = Vec::new();
    for p in &set.packs {
        let out = parent.join(&p.name);
        before_publish(written.len(), &out);
        if let Err(e) = publish_folder(&stage.path().join(&p.name), &out) {
            let done = written.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ");
            let recovery = if done.is_empty() { "No folders were published.".into() } else {
                format!("The set is incomplete. Keep these completed folders out of your server until you rebuild: {done}.")
            };
            return Err(io::Error::new(e.kind(), format!("Could not publish {} ({e}). {recovery}", out.display())));
        }
        written.push(out);
    }
    Ok(written)
}

/// Only write into a newly created, private staging folder.
fn write_pack(plan: &PackPlan, stage: &Path) -> io::Result<()> {
    let mut paths = HashSet::from(["fxmanifest.lua".to_string()]);
    for dest in plan.metas.keys().chain(plan.binaries.keys()).chain(plan.copies.iter().map(|f| &f.destination)) {
        if !safe_relative(dest) || !paths.insert(dest.to_ascii_lowercase()) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "Pack destinations must be unique relative paths"));
        }
    }
    fs::create_dir(stage)?;
    for copy in &plan.copies {
        let dest = stage.join(&copy.destination);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::copy(&copy.source, dest)?;
    }
    for (rel, text) in &plan.metas {
        let dest = stage.join(rel);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::write(dest, text)?;
    }
    for (rel, bytes) in &plan.binaries {
        let dest = stage.join(rel);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::write(dest, bytes)?;
    }
    fs::write(stage.join("fxmanifest.lua"), &plan.manifest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metas;

    /// A car resource: one car with a livery and a bumper in its kit, a label script and a server script.
    fn fixture(root: &Path, name: &str, id: u32) {
        let r = root.join(name);
        fs::create_dir_all(r.join("stream/mods")).unwrap();
        fs::write(r.join("fxmanifest.lua"), "client_script 'labels.lua'\nserver_script 'server.lua'\nfiles { '*.meta' }\ndata_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'\ndata_file 'CARCOLS_FILE' 'carcols.meta'\ndata_file 'VEHICLE_VARIATION_FILE' 'carvariations.meta'\ndata_file 'HANDLING_FILE' 'handling.meta'").unwrap();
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
    fn checked_names_are_safe_for_windows_and_ensure() {
        for bad in ["", ".", "..", "../escape", "a\\b", "a b", "AUX", "con", "cOm1", "LPT9", "NUL", "pRn", "💡", &"a".repeat(121)] {
            assert!(!valid_name(bad), "{bad}");
        }
        for good in ["cars_01", "PRN-test", "LPT10", "com", &"b".repeat(120)] {
            assert!(valid_name(good), "{good}");
        }
        let src = tempfile::tempdir().unwrap();
        fixture(src.path(), "car", 1);
        let ws = Workspace::load(src.path());
        assert!(plan(&ws, &[0], "AUX", 1).has_errors());
        let inside = src.path().join("car/new/inside");
        assert!(apply(&plan(&ws, &[0], "cars", 1), &inside).is_err());
        assert!(!src.path().join("car/new").exists(), "validation must precede folder creation");
    }

    #[test]
    fn a_late_split_failure_keeps_foreign_files_and_lists_finished_outputs() {
        let src = tempfile::tempdir().unwrap();
        let dest = tempfile::tempdir().unwrap();
        fixture(src.path(), "alpha", 1);
        fixture(src.path(), "bravo", 2);
        let set = plan(&Workspace::load(src.path()), &[0, 1], "cars", 2);
        assert_eq!(set.packs.len(), 2);
        let first = dest.path().join(&set.packs[0].name);
        let second = dest.path().join(&set.packs[1].name);
        let error = apply_with(&set, dest.path(), |index, out| {
            if index == 1 {
                fs::write(first.join("user.txt"), "keep the first").unwrap();
                fs::create_dir(out).unwrap();
                fs::write(out.join("user.txt"), "keep the second").unwrap();
            }
        }).unwrap_err().to_string();
        assert!(error.contains("incomplete") && error.contains(&set.packs[0].name) && error.contains(&set.packs[1].name), "{error}");
        assert_eq!(fs::read_to_string(first.join("user.txt")).unwrap(), "keep the first");
        assert_eq!(fs::read_to_string(second.join("user.txt")).unwrap(), "keep the second");
        assert!(first.join("fxmanifest.lua").is_file());
        assert!(!second.join("fxmanifest.lua").exists());
        assert_eq!(fs::read_dir(dest.path()).unwrap().count(), 2);
    }

    #[test]
    fn pack_comparison_ignores_xml_formatting_but_respects_spaces_in_data() {
        let mut seen = HashMap::new();
        assert_eq!(clash(&mut seen, "x", 2, "<Item><name>A B</name></Item>"), None);
        assert_eq!(clash(&mut seen, "x", 3, "<Item>\n  <name>A B</name>\n</Item>"), None);
        assert_eq!(clash(&mut seen, "x", 4, "<Item><name>AB</name></Item>"), Some(2));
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
    fn clashes_are_fixed_in_the_packed_copy_only() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fixture(t.path(), "beta", 1);
        let edit = |f: &str, from: &str, to: &str| {
            let p = t.path().join("beta").join(f);
            let text = fs::read_to_string(&p).unwrap();
            assert!(text.contains(from), "{f}: {from}");
            fs::write(&p, text.replacen(from, to, 1)).unwrap();
        };
        // beta's kit, siren and handling clash with alpha's; its car points at the siren and the handling.
        edit("carcols.meta", "<Sirens><Item><id value=\"1\"/>", "<Sirens><Item><id value=\"1\"/><x/>");
        edit("handling.meta", "<handlingName>beta</handlingName><fMass value=\"1234\"/>", "<handlingName>alpha</handlingName><fMass value=\"999\"/>");
        edit("vehicles.meta", "<modelName>beta</modelName>", "<modelName>beta</modelName><handlingId>alpha</handlingId>");
        edit("carvariations.meta", "<modelName>beta</modelName>", "<modelName>beta</modelName><sirenSettings value=\"1\"/>");
        let originals: Vec<String> = ["carcols.meta", "handling.meta", "vehicles.meta", "carvariations.meta"].iter().map(|f| fs::read_to_string(t.path().join("beta").join(f)).unwrap()).collect();
        let ws = Workspace::load(t.path());
        let set = plan(&ws, &[0, 1], "pack", 1);
        assert_eq!(errors(&set).len(), 3, "{:?}", set.issues);
        let fixes = set.recommended();
        let renamed: BTreeSet<(String, String)> = fixes
            .iter()
            .map(|f| match f {
                PackFix::Rename { res: 1, old, new, .. } => (old.clone(), new.clone()),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(renamed, BTreeSet::from([("1".into(), "50000".into()), ("1".into(), "254".into()), ("alpha".into(), "alpha_2".into())]));
        let fixed = plan_fixed(&ws, &[0, 1], "pack", 1, &fixes);
        assert!(errors(&fixed).is_empty(), "{:?}", fixed.issues);
        assert_eq!(fixed.fixed.len(), 3);
        let p = &fixed.packs[0];
        let carcols = &p.metas["data/[beta]/carcols.meta"];
        assert!(carcols.contains("<id value=\"50000\"/>") && carcols.contains("<id value=\"254\"/><x/>"), "{carcols}");
        assert!(p.metas["data/[beta]/handling.meta"].contains("<handlingName>alpha_2</handlingName>"));
        assert!(p.metas["data/[beta]/vehicles.meta"].contains("<handlingId>alpha_2</handlingId>"));
        assert!(p.metas["data/[beta]/carvariations.meta"].contains("<sirenSettings value=\"254\"/>"));
        assert_eq!(p.metas["data/[alpha]/carcols.meta"], fs::read_to_string(t.path().join("alpha/carcols.meta")).unwrap(), "the first keeps its own");
        let now: Vec<String> = ["carcols.meta", "handling.meta", "vehicles.meta", "carvariations.meta"].iter().map(|f| fs::read_to_string(t.path().join("beta").join(f)).unwrap()).collect();
        assert_eq!(now, originals, "the originals are never changed");
        let out = tempfile::tempdir().unwrap();
        apply(&fixed, out.path()).unwrap();
        let again = Workspace::load(out.path());
        let beta = again.vehicles.iter().find(|v| v.model == "beta").unwrap();
        assert!(crate::checks::vehicle_issues(&again, beta).iter().all(|i| i.level != Level::Error));
        // A fix that no longer applies (the clash is gone) is ignored.
        let alone = plan_fixed(&ws, &[1], "pack", 1, &fixes);
        assert!(alone.fixed.iter().all(|f| matches!(f, PackFix::Rename { .. })));
    }

    #[test]
    fn errors_can_be_accepted_or_left_out() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fixture(t.path(), "beta", 2);
        fs::write(t.path().join("alpha/stream/shared.ytd"), b"one").unwrap();
        fs::write(t.path().join("beta/stream/shared.ytd"), b"two").unwrap();
        let ws = Workspace::load(t.path());
        let set = plan(&ws, &[0, 1], "pack", 1);
        let e = set.issues.iter().find(|i| i.level == Level::Error).unwrap();
        assert!(matches!(&e.fixes[0], PackFix::Accept { key, .. } if key == "stream file shared.ytd"), "{:?}", e.fixes);
        assert!(e.fixes.contains(&PackFix::LeaveOut { res: 1, resource: "beta".into() }));
        let kept = plan_fixed(&ws, &[0, 1], "pack", 1, &e.fixes[..1]);
        assert!(errors(&kept).is_empty(), "{:?}", kept.issues);
        assert!(kept.issues.iter().any(|i| i.level == Level::Warning && i.text.contains("Packed anyway")));
        assert_eq!(kept.fixed, e.fixes[..1]);
        let without = plan_fixed(&ws, &[0, 1], "pack", 1, &[PackFix::LeaveOut { res: 1, resource: "beta".into() }]);
        assert!(errors(&without).is_empty());
        assert_eq!(without.packs[0].cars, ["alpha"]);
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
        assert_eq!(errors(&set).len(), 2);
        for name in ["alpha", "beta"] {
            assert!(set.issues.iter().any(|i| i.level == Level::Error && i.text.starts_with(&format!("{name} is escrowed"))
                && matches!(i.fixes.as_slice(), [PackFix::LeaveOut { .. }])));
        }
        assert_eq!(set.packs.len(), 1);
        assert_eq!(set.packs[0].cars, ["gamma"]);
        let output = tempfile::tempdir().unwrap();
        assert!(apply(&set, output.path()).is_err());
        assert_eq!(fs::read_dir(output.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_resource_that_becomes_escrowed_or_changes_after_the_check_stops_the_entire_build() {
        for (path, bytes, reason) in [
            ("beta/.fxap", "", "escrowed"),
            ("beta/stream/beta.yft", "FXAP protected", "escrowed"),
            ("beta/stream/beta.yft", "RSC7 updated after preview", "changed"),
        ] {
            let t = tempfile::tempdir().unwrap();
            fixture(t.path(), "alpha", 1);
            fixture(t.path(), "beta", 2);
            let set = plan(&Workspace::load(t.path()), &[0, 1], "checked", 2);
            assert!(!set.has_errors(), "{:?}", set.issues);
            fs::write(t.path().join(path), bytes).unwrap();
            let output = tempfile::tempdir().unwrap();
            let err = apply(&set, output.path()).unwrap_err();
            assert!(err.to_string().contains(reason), "{err}");
            assert_eq!(fs::read_dir(output.path()).unwrap().count(), 0);
            assert_eq!(fs::read(t.path().join(path)).unwrap(), bytes.as_bytes());
        }
    }

    #[test]
    fn empty_selection_never_reports_a_successful_build() {
        let t = tempfile::tempdir().unwrap();
        let mut set = plan(&Workspace::load(t.path()), &[], "empty", 1);
        assert!(set.has_errors());
        set.issues.clear(); // Even a manually constructed empty plan must be refused by the writer.
        assert!(apply(&set, t.path()).is_err());
        assert_eq!(fs::read_dir(t.path()).unwrap().count(), 0);
    }

    #[test]
    fn keeps_layouts_and_other_declared_files() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fs::write(t.path().join("alpha/layouts.meta"), "<CVehicleMetadataMgr><VehicleLayoutInfos/></CVehicleMetadataMgr>").unwrap();
        fs::write(t.path().join("alpha/effects.meta"), "<Effects/>").unwrap();
        fs::write(t.path().join("alpha/fxmanifest.lua"), "files { '*.meta' }\ndata_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'\ndata_file 'VEHICLE_LAYOUTS_FILE' 'layouts.meta'\ndata_file 'VFXVEHICLEINFO_FILE' 'effects.meta'\ndata_file 'DLC_ITYP_REQUEST' 'stream/props.ytyp'\ndata_file 'AUDIO_GAMEDATA' 'missing_game.dat'").unwrap();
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
    fn pack_checks_match_range_findings_and_keep_fixes_in_the_copy() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 210626);
        let vars = t.path().join("alpha/carvariations.meta");
        let xml = fs::read_to_string(&vars).unwrap().replace("</kits>", "</kits><sirenSettings value=\"210626\"/><lightSettings value=\"210626\"/>");
        fs::write(&vars, &xml).unwrap();
        let cols = t.path().join("alpha/carcols.meta");
        let original = fs::read(&cols).unwrap();
        let ws = Workspace::load(t.path());
        let planned = plan(&ws, &[0], "demo", 1);
        assert_eq!(errors(&planned).len(), 3, "{:?}", planned.issues);
        let choices = planned.recommended();
        assert_eq!(choices.len(), 3);
        assert!(choices.iter().all(|f| matches!(f, PackFix::Rename { old, .. } if old == "210626")));
        let out = tempfile::tempdir().unwrap();
        assert!(apply(&planned, out.path()).is_err());
        let fixed = plan_fixed(&ws, &[0], "demo", 1, &choices);
        assert!(!fixed.has_errors(), "{:?}", fixed.issues);
        apply(&fixed, out.path()).unwrap();
        let written = Workspace::load(out.path());
        assert!(!crate::conflicts::scan(&written).iter().any(|c| c.level == Level::Error));
        let data = fs::read_to_string(out.path().join("demo/data/[alpha]/carvariations.meta")).unwrap();
        assert!(!data.contains("210626"));
        assert_eq!(fs::read(&cols).unwrap(), original);
        assert_eq!(fs::read_to_string(&vars).unwrap(), xml);
    }

    #[test]
    fn unowned_range_errors_never_invent_a_setting_and_extended_sirens_stay_warnings() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 17);
        let path = t.path().join("alpha/carvariations.meta");
        let xml = fs::read_to_string(&path).unwrap();
        for (value, error, warning) in [(0, false, false), (254, false, false), (255, true, false), (256, false, true), (65534, false, true), (65535, true, false)] {
            fs::write(&path, xml.replace("</kits>", &format!("</kits><sirenSettings value=\"{value}\"/>"))).unwrap();
            let set = plan(&Workspace::load(t.path()), &[0], "cars", 1);
            assert_eq!(set.has_errors(), error, "value {value}, {:?}", set.issues);
            assert_eq!(set.issues.iter().any(|i| i.level == Level::Warning && i.text.contains("extended siren")), warning);
            assert!(set.recommended().iter().all(|f| matches!(f, PackFix::LeaveOut { .. })));
        }
    }

    #[test]
    fn colliding_kit_names_rename_references_and_reject_ambiguous_owners() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 7);
        fixture(t.path(), "beta", 8);
        let rename = |file: &str, old: &str| {
            let path = t.path().join(file);
            fs::write(&path, fs::read_to_string(&path).unwrap().replace(old, "ALPHA_kit")).unwrap();
        };
        rename("beta/carcols.meta", "beta_kit");
        rename("beta/carvariations.meta", "beta_kit");
        let ws = Workspace::load(t.path());
        let bad = plan(&ws, &[0, 1], "pack", 2);
        assert!(bad.has_errors());
        let choices = bad.recommended();
        assert!(matches!(choices.as_slice(), [PackFix::Rename { kind: IdKind::KitName, .. }]), "{choices:?}");
        let fixed = plan_fixed(&ws, &[0, 1], "pack", 2, &choices);
        let out = tempfile::tempdir().unwrap();
        apply(&fixed, out.path()).unwrap();
        let again = Workspace::load(out.path());
        assert_eq!(again.kit_index.len(), 2);
        assert!(crate::conflicts::scan(&again).iter().all(|c| !matches!(c.kind, crate::conflicts::ConflictKind::ModKitName | crate::conflicts::ConflictKind::MissingModKit)));
        assert!(fs::read_to_string(t.path().join("beta/carvariations.meta")).unwrap().contains("ALPHA_kit"));
        // A third resource without its own definition now refers to the shared name.
        fixture(t.path(), "third", 9);
        rename("third/carvariations.meta", "third_kit");
        let blocked = plan_fixed(&Workspace::load(t.path()), &[0, 1], "pack", 1, &choices);
        assert!(blocked.has_errors());
        assert!(blocked.fixed.is_empty());
        assert!(blocked.recommended().iter().all(|f| matches!(f, PackFix::LeaveOut { .. })));
    }

    #[test]
    fn stale_acceptance_cannot_publish_conflicting_spawn_definitions() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fixture(t.path(), "beta", 2);
        let path = t.path().join("beta/vehicles.meta");
        fs::write(&path, fs::read_to_string(&path).unwrap().replacen("beta</modelName>", "alpha</modelName><gameName>Other</gameName>", 1)).unwrap();
        let chosen = PackFix::Accept { key: "spawn name alpha".into(), label: "Old choice".into() };
        let set = plan_fixed(&Workspace::load(t.path()), &[0, 1], "pack", 1, &[chosen]);
        assert!(set.has_errors());
        assert!(set.issues.iter().flat_map(|i| &i.fixes).all(|f| !matches!(f, PackFix::Accept { .. })));
        let out = tempfile::tempdir().unwrap();
        assert!(apply(&set, out.path()).is_err());
        assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);
    }

    #[test]
    fn only_active_metas_and_client_scripts_enter_the_pack() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        let r = t.path().join("alpha");
        fs::copy(r.join("vehicles.meta"), r.join("unused.meta")).unwrap();
        for spare in [".gk-stage-interrupted", ".gk-old-file", "paint.yft.bak"] {
            fs::write(r.join("stream").join(spare), b"unrelated").unwrap();
        }
        for name in ["spare.lua", "shared.lua", "LABEL.LUA"] {
            fs::copy(r.join("labels.lua"), r.join(name)).unwrap();
        }
        let mixed = "AddTextEntry('CAR', 'Car')\nprint('also client code')\n";
        fs::write(r.join("labels.lua"), mixed).unwrap();
        fs::write(r.join("spare.lua"), "AddTextEntry('SPARE', 'Old')\nprint('must stay inactive')").unwrap();
        let man = r.join("fxmanifest.lua");
        fs::write(&man, fs::read_to_string(&man).unwrap() + "\nshared_script 'shared.lua'\nclient_script 'shared.lua'\nclient_script 'label.lua'\n").unwrap();
        let set = plan(&Workspace::load(t.path()), &[0], "pack", 1);
        assert_eq!(set.packs[0].cars, ["alpha"]);
        let out = tempfile::tempdir().unwrap();
        apply(&set, out.path()).unwrap();
        let written = Workspace::load(out.path());
        let res = &written.resources[0];
        assert_eq!(res.metas.len(), 4);
        assert_eq!(written.vehicles.len(), 1);
        let scripts: BTreeSet<_> = res.files.iter().filter(|f| f.kind == FileKind::Lua && f.name_lower != "fxmanifest.lua").map(|f| f.name_lower.as_str()).collect();
        assert_eq!(scripts, BTreeSet::from(["label.lua", "labels.lua"]));
        assert!(res.files.iter().filter(|f| scripts.contains(f.name_lower.as_str())).all(|f| client_label_candidate(res, &f.rel)));
        assert_eq!(fs::read_to_string(res.root.join("data/[alpha]/labels.lua")).unwrap(), mixed);
        assert!(set.issues.iter().any(|i| i.text.contains("alpha/labels.lua stays active")));
        assert!(set.issues.iter().any(|i| i.text.contains("alpha/spare.lua was left out")));
        assert!(!res.files.iter().any(|f| crate::storage::is_backup_or_staged(&f.name_lower)));
    }

    #[test]
    fn audio_validates_actual_kind_and_header_before_merging() {
        use garagekit_core::formats::rel;
        let t = tempfile::tempdir().unwrap();
        sound_resource(t.path(), "one", 1, 1);
        sound_resource(t.path(), "two", 2, 2);
        let file = t.path().join("two/audioconfig/two_game.dat151.rel");
        let mut audio = rel::parse(&fs::read(&file).unwrap()).unwrap();
        for kind in [54, 151] {
            audio.kind = kind;
            if kind == 151 {
                audio.data.clear();
                audio.items.clear();
                audio.hash_offsets.clear();
                audio.pack_offsets.clear();
            }
            fs::write(&file, rel::write(&audio)).unwrap();
            let set = plan(&Workspace::load(t.path()), &[0, 1], "pack", 1);
            assert!(errors(&set).iter().any(|e| e.contains("two_game.dat151.rel") && e.contains("AUDIO_GAMEDATA")), "{:?}", set.issues);
        }
    }

    #[test]
    fn audio_preserves_wildcard_wavepacks_and_normalizes_output_extensions() {
        let t = tempfile::tempdir().unwrap();
        sound_resource(t.path(), "v8a", 1, 1);
        let r = t.path().join("v8a");
        let man = r.join("fxmanifest.lua");
        fs::write(&man, fs::read_to_string(&man).unwrap().replace("sfx/dlc_v8a", "sfx/dlc_*").replace("sfx/**/*.awc", "sfx/**/*")).unwrap();
        fs::write(r.join("sfx/dlc_v8a/readme.txt"), "spare").unwrap();
        for (a, b) in [("sfx/dlc_v8a/v8a.awc", "sfx/dlc_v8a/V8A.AWC"), ("audioconfig/v8a_game.dat151.rel", "audioconfig/V8A_GAME.DAT151.REL")] {
            fs::rename(r.join(a), r.join(b)).unwrap();
        }
        let set = plan(&Workspace::load(t.path()), &[0], "pack", 1);
        let a = &set.packs[0];
        assert!(a.manifest.contains("data_file 'AUDIO_GAMEDATA' 'audioconfig/v8a_game.dat'"));
        assert!(a.manifest.contains("data_file 'AUDIO_WAVEPACK' 'sfx/dlc_v8a'"));
        assert!(a.copies.iter().any(|c| c.destination == "sfx/dlc_v8a/v8a.awc"));
        assert!(!a.copies.iter().any(|c| c.destination.ends_with(".txt")));
    }

    #[test]
    fn a_bad_second_manifest_fails_the_entire_staged_set() {
        let t = tempfile::tempdir().unwrap();
        fixture(t.path(), "alpha", 1);
        fixture(t.path(), "beta", 2);
        let mut set = plan(&Workspace::load(t.path()), &[0, 1], "pack", 2);
        set.packs[1].manifest.clear();
        let out = tempfile::tempdir().unwrap();
        let empty = out.path().join(&set.packs[0].name);
        fs::create_dir(&empty).unwrap();
        assert!(apply(&set, out.path()).is_err());
        assert!(empty.is_dir());
        assert_eq!(fs::read_dir(&empty).unwrap().count(), 0);
        assert_eq!(fs::read_dir(out.path()).unwrap().count(), 1);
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
