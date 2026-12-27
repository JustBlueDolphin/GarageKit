//! Plain-English health checks, the "why doesn't my car work" list.
//!
//! The scan only sees the folder it was given, not the game's own archives, so anything not
//! found here may still be a base-game asset: those cases are worded as "fine if…".

use crate::manifest::normalize_rel;
use crate::resource::Resource;
use crate::workspace::{Vehicle, Workspace};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum Level {
    /// Breaks the car in game.
    Error,
    /// Works, but something is off.
    Warning,
    /// Worth knowing.
    Info,
}

#[derive(Debug, Clone, Serialize)]
pub struct Issue {
    pub level: Level,
    pub text: String,
    /// What GarageKit can do about it, when it can.
    pub fix: Option<Fix>,
}

/// A fix the app offers next to an issue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Fix {
    /// `fixes::optimize_liveries` on the car's oversized liveries.
    OptimizeLiveries,
    /// `fixes::manifest_edit` adds the missing `files { }` / `data_file` lines for the metas.
    RegisterMetas,
    /// `fixes::manifest_edit` writes a new `fxmanifest.lua` for a resource that has none.
    CreateManifest,
    /// `fixes::copy_skips`: stop counting a resource that is a copy of another (no file changes).
    SkipCopy,
}

impl Issue {
    fn with_fix(mut self, fix: Fix) -> Issue {
        self.fix = Some(fix);
        self
    }
}

fn issue(level: Level, text: impl Into<String>) -> Issue {
    Issue { level, text: text.into(), fix: None }
}

/// FiveM's manifest wildcards: `**` spans folders, `*` and `?` stay inside one, case-sensitive.
/// A path without wildcards is a plain file lookup, case-insensitive on Windows hosts.
/// A livery `.yft` whose memory (what FiveM reports) is over its 16 MiB warning line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OversizedLivery {
    pub file: crate::workspace::FileRef,
    pub path: std::path::PathBuf,
    pub memory: u32,
}

/// The car's livery files (`VMT_LIVERY_MOD` parts) over 16 MiB of memory, each once. Reads only
/// each file's 16-byte header.
pub fn oversized_liveries(ws: &Workspace, v: &Vehicle) -> Vec<OversizedLivery> {
    use garagekit_core::formats::{HeaderPeek, peek_header, shrink::FIVEM_LIMIT};
    let mut out: Vec<OversizedLivery> = Vec::new();
    for m in &v.mods {
        let Some(f) = m.file else { continue };
        if !m.mod_type.as_deref().is_some_and(|t| t.eq_ignore_ascii_case("VMT_LIVERY_MOD")) || out.iter().any(|o| o.file == f) {
            continue;
        }
        let path = ws.file_path(f);
        if let Ok(HeaderPeek::Rsc7 { system_size, graphics_size, .. }) = peek_header(&path) {
            let memory = system_size.max(graphics_size);
            if memory > FIVEM_LIMIT {
                out.push(OversizedLivery { file: f, path, memory });
            }
        }
    }
    out
}

pub fn fivem_match(pattern: &str, path: &str) -> bool {
    let p = normalize_rel(pattern);
    if !p.contains(['*', '?']) {
        return p.eq_ignore_ascii_case(path);
    }
    wild(p.as_bytes(), path.as_bytes())
}

#[derive(Clone, Copy, PartialEq)]
enum Tok {
    Lit(u8),
    /// `?`
    One,
    /// `*`
    Star,
    /// `**`
    Deep,
}

/// Glob match as an NFA run over the path: O(pattern x path) time and no recursion, so a hostile
/// manifest (`*a*a*a*a*b`, or a megabyte of literals) can't blow up the backtracking or the stack.
/// `**` also matches zero folders: `a/**/b` matches `a/b`.
fn wild(p: &[u8], s: &[u8]) -> bool {
    let mut toks = Vec::with_capacity(p.len());
    let mut i = 0;
    while i < p.len() {
        toks.push(match p[i] {
            b'*' if p.get(i + 1) == Some(&b'*') => {
                i += 1;
                Tok::Deep
            }
            b'*' => Tok::Star,
            b'?' => Tok::One,
            c => Tok::Lit(c),
        });
        i += 1;
    }
    // Every literal and `?` eats a character (bar the `/` of `**/`, which may match nothing), so a
    // long pattern can't match a short path.
    let min_len = toks.iter().enumerate().filter(|&(k, t)| matches!(t, Tok::Lit(_) | Tok::One) && !(k > 0 && toks[k - 1] == Tok::Deep && *t == Tok::Lit(b'/'))).count();
    if min_len > s.len() {
        return false;
    }
    let n = toks.len();
    // States 0..=n are "about to match toks[k]"; n+1+k is "inside the `**` at k, having eaten something".
    // Only a fresh `**` may skip its following `/` (matching zero folders), hence the second kind.
    let close = |set: &mut [bool]| {
        for k in 0..n {
            match toks[k] {
                Tok::Star if set[k] => set[k + 1] = true,
                Tok::Deep => {
                    if set[k] {
                        set[k + 1] = true;
                        if toks.get(k + 1) == Some(&Tok::Lit(b'/')) {
                            set[k + 2] = true;
                        }
                    }
                    if set[n + 1 + k] {
                        set[k + 1] = true;
                    }
                }
                _ => {}
            }
        }
    };
    let (mut cur, mut next) = (vec![false; 2 * n + 1], vec![false; 2 * n + 1]);
    cur[0] = true;
    close(&mut cur);
    for &c in s {
        next.fill(false);
        for k in 0..n {
            match toks[k] {
                Tok::Lit(x) if x == c && cur[k] => next[k + 1] = true,
                Tok::One if c != b'/' && cur[k] => next[k + 1] = true,
                Tok::Star if c != b'/' && cur[k] => next[k] = true,
                Tok::Deep if cur[k] || cur[n + 1 + k] => next[n + 1 + k] = true,
                _ => {}
            }
        }
        close(&mut next);
        std::mem::swap(&mut cur, &mut next);
        if !cur.iter().any(|&b| b) {
            return false;
        }
    }
    cur[n]
}

/// Why FiveM wouldn't load this meta, as far as a static read of the manifest can tell.
/// `None` when it's fine, not a vehicle meta, or there is no manifest.
pub fn meta_problem(res: &Resource, meta: usize) -> Option<String> {
    let m = &res.metas[meta];
    let want = m.kind.data_file_type()?;
    // An unopenable manifest is reported once by `resource_issues`, not as "no data_file line" per meta.
    let man = res.manifest.as_ref().filter(|m| m.unreadable.is_none())?;
    let registered = man.data_files.iter().any(|d| d.kind.eq_ignore_ascii_case(want) && fivem_match(&d.path, &m.rel));
    let packaged = man.files.iter().any(|f| fivem_match(f, &m.rel));
    match (registered, packaged) {
        (true, true) => None,
        (false, _) => Some(format!(
            "{}/{} has no matching {want} data_file line in {}, so the game most likely never reads it.",
            res.name, m.rel, man.file_name
        )),
        (true, false) => Some(format!(
            "{}/{} isn't in the files {{ }} list of {}, so players never download it and the game can't read it.",
            res.name, m.rel, man.file_name
        )),
    }
}

/// Problems with a resource as a whole, including metas too broken to yield any car.
pub fn resource_issues(res: &Resource) -> Vec<Issue> {
    let mut out = Vec::new();
    if let Some(e) = &res.inventory_error {
        out.push(issue(Level::Error, format!("The scan of {} is incomplete ({e}). Close any app locking the files and reload before making changes.", res.name)));
    }
    match &res.manifest {
        None => {
            let i = issue(Level::Warning, format!("{} has no fxmanifest.lua, so FiveM won't start it. It looks like a loose download.", res.name));
            out.push(if res.is_escrowed() { i } else { i.with_fix(Fix::CreateManifest) });
        }
        Some(man) if man.unreadable.is_some() => out.push(issue(
            Level::Error,
            format!("{}/{} exists but can't be opened ({}), so FiveM can't start the resource.", res.name, man.file_name, man.unreadable.as_deref().unwrap_or("")),
        )),
        Some(man) => {
            for d in &man.data_files {
                // Audio entries name "x_game.dat" for "x_game.dat151.rel", and wavepacks name a folder.
                let p = normalize_rel(&d.path).to_ascii_lowercase();
                let found = res.files.iter().any(|f| fivem_match(&d.path, &f.rel) || (!p.contains(['*', '?']) && f.rel.to_ascii_lowercase().starts_with(&p)));
                if !found {
                    out.push(issue(Level::Warning, format!("{}/{} line {}: data_file {} points at \"{}\", but no such file exists.", res.name, man.file_name, d.line, d.kind, d.path)));
                }
            }
        }
    }
    for m in &res.metas {
        if let Some(e) = &m.error {
            out.push(issue(Level::Error, format!("{}/{} can't be read ({e}). The game will reject it too, so nothing in it loads.", res.name, m.rel)));
        } else if let Some(first) = m.repairs.first() {
            out.push(issue(Level::Warning, format!("{}/{} has XML mistakes ({first}). GarageKit read around them, but the game may not.", res.name, m.rel)));
        }
    }
    out
}

/// "[category]/name", so two copies of the same resource can be told apart.
fn where_is(r: &Resource) -> String {
    if r.category.is_empty() { r.name.clone() } else { format!("{}/{}", r.category, r.name) }
}

/// "Remove this part" style names: `null`, `x_remove`, `bumper_stock`...
fn placeholder(name: &str) -> bool {
    name.split(['_', '-']).any(|t| ["null", "remove", "stock", "none", "delete", "empty"].contains(&t))
}

fn list(names: &[String]) -> String {
    let shown = names.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
    if names.len() > 5 { format!("{shown} and {} more", names.len() - 5) } else { shown }
}

/// The texture dictionary the car uses, or one of its txdRelationships parents, if any is streamed.
fn texture_found(ws: &Workspace, txd: &str) -> bool {
    let mut t = txd.to_ascii_lowercase();
    for _ in 0..16 {
        if ws.stream_index.contains_key(&format!("{t}.ytd")) {
            return true;
        }
        match ws.txd_parents.get(&t) {
            Some(p) => t = p.clone(),
            None => return false,
        }
    }
    false
}

pub fn vehicle_issues(ws: &Workspace, v: &Vehicle) -> Vec<Issue> {
    let mut out = Vec::new();
    let e = ws.vehicle_entry(v);

    if v.files.yft.is_none() {
        out.push(issue(Level::Error, format!("{}.yft isn't in any resource's stream folder. Unless it's a base-game model, the car can't spawn.", v.key)));
    }
    let txd = e.txd_name.as_deref().unwrap_or(&v.model);
    if v.files.ytd.is_none() && !texture_found(ws, txd) {
        out.push(issue(Level::Warning, format!("No texture dictionary {txd}.ytd (or a parent from txdRelationships) in these resources. Fine if it's a base-game one; otherwise the car is untextured unless its textures are inside the .yft.")));
    }
    match (&e.handling_id, v.handling) {
        (Some(h), None) => out.push(issue(Level::Warning, format!("Its handling \"{h}\" isn't in these resources. Fine if it's a base-game handling (like ADDER); otherwise it won't drive properly."))),
        (None, _) => out.push(issue(Level::Warning, "vehicles.meta gives it no handlingId.")),
        (Some(h), Some(_)) => {
            let defs: Vec<String> = ws.handling_index.get(&h.to_ascii_lowercase()).into_iter().flatten().map(|r| where_is(&ws.resources[r.res])).collect();
            if defs.len() > 1 {
                out.push(issue(Level::Warning, format!("Handling \"{h}\" is defined {} times ({}). The game uses whichever loads last, which may not be the one shown here.", defs.len(), defs.join(", "))));
            }
        }
    }
    if v.variation.is_none() {
        out.push(issue(Level::Warning, "No carvariations.meta entry in these resources, so it has no custom paint colours, lights or mod kit."));
    }
    for k in v.kits.iter().filter(|k| k.kit.is_none() && !["0_default_modkit", "0_bike_modkit"].contains(&k.name.to_ascii_lowercase().as_str())) {
        out.push(issue(Level::Warning, format!("Mod kit \"{}\" isn't in these resources' carcols.meta. Fine if it's a base-game kit; otherwise its mods won't show in the shop.", k.name)));
    }

    // Parts named after this car should ship with it; the rest may be base-game parts or placeholders.
    let mut missing: Vec<String> = v.mods.iter().filter(|m| m.file.is_none()).map(|m| m.model_name.to_ascii_lowercase()).collect();
    missing.sort_unstable();
    missing.dedup();
    let (own, other): (Vec<String>, Vec<String>) = missing.into_iter().partition(|n| n.starts_with(&v.key) && !placeholder(n));
    if !own.is_empty() {
        out.push(issue(Level::Warning, format!("{} mod part(s) have no .yft file: {}. Those options will be invisible in the shop.", own.len(), list(&own))));
    }
    if !other.is_empty() {
        out.push(issue(Level::Info, format!("{} mod part(s) aren't in these resources: {}. Fine if they're base-game parts or \"remove part\" options.", other.len(), list(&other))));
    }

    let big = oversized_liveries(ws, v);
    if !big.is_empty() {
        let worst = big.iter().map(|l| l.memory).max().unwrap_or(0) >> 20;
        out.push(issue(Level::Warning, format!("{} {} use up to {worst} MiB of memory each. FiveM warns about anything over 16 MiB (\"Oversized assets can and WILL lead to streaming issues\") and they can fail to show in game. Optimize liveries shrinks them to fit; a backup is made first.", big.len(), if big.len() == 1 { "livery" } else { "liveries" })).with_fix(Fix::OptimizeLiveries));
    }

    let mut metas = vec![(v.entry.res, v.entry.meta)];
    metas.extend(v.handling.map(|h| (h.res, h.meta)));
    metas.extend(v.variation.map(|h| (h.res, h.meta)));
    metas.extend(v.kits.iter().filter_map(|k| k.kit).map(|k| (k.res, k.meta)));
    metas.sort_unstable();
    metas.dedup();
    for (ri, mi) in metas {
        if let Some(p) = meta_problem(&ws.resources[ri], mi) {
            let i = issue(Level::Error, p);
            out.push(if ws.resources[ri].is_escrowed() { i } else { i.with_fix(Fix::RegisterMetas) });
        }
    }

    let dupes: Vec<String> = ws.vehicles.iter().filter(|o| o.key == v.key && o.entry != v.entry).map(|o| where_is(&ws.resources[o.res])).collect();
    if !dupes.is_empty() {
        let i = issue(Level::Warning, format!("This spawn name is also defined in: {}. Only one definition is used.", dupes.join(", ")));
        let pairs = ws.vehicles.iter().filter(|o| o.key == v.key && o.res != v.res).map(|o| (v.res, o.res));
        out.push(if crate::fixes::copy_skips(ws, pairs).is_empty() { i } else { i.with_fix(Fix::SkipCopy) });
    }
    // A same-size copy is almost certainly the same file; different sizes are a real conflict.
    let own_files = [v.files.yft, v.files.yft_hi, v.files.ytd, v.files.ytd_hi];
    for f in own_files.into_iter().flatten() {
        let me = ws.file(f);
        let clash: Vec<String> = ws.stream_index[&me.name_lower]
            .iter()
            .filter(|&&r| r != f && ws.file(r).size != me.size)
            .map(|r| format!("{} ({})", where_is(&ws.resources[r.res]), ws.file(*r).rel))
            .collect();
        if !clash.is_empty() {
            out.push(issue(Level::Warning, format!("A different {} is also streamed by {}. Only one copy is used, and which one depends on start order.", me.name_lower, clash.join(", "))));
        }
    }

    let locked = own_files.into_iter().flatten().chain(v.mods.iter().filter_map(|m| m.file)).filter(|&f| ws.file(f).escrowed).count();
    if locked > 0 {
        out.push(issue(Level::Info, format!("{locked} of this car's files are encrypted with FiveM Asset Escrow, so their contents can't be inspected. They only load on a server whose Keymaster account owns them.")));
    }
    out.sort_by_key(|i| i.level);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn wildcards_follow_fivem() {
        assert!(fivem_match("data/*.meta", "data/vehicles.meta"));
        assert!(!fivem_match("data/*.meta", "data/sub/vehicles.meta"));
        assert!(!fivem_match("data/*.meta", "data/VEHICLES.META"));
        assert!(fivem_match("data/**/*.meta", "data/vehicles.meta"));
        assert!(fivem_match("data/**/*.meta", "data/a/b/vehicles.meta"));
        assert!(fivem_match("./Data\\Vehicles.meta", "data/vehicles.meta"));
        assert!(fivem_match("data/car?.meta", "data/car1.meta"));
        assert!(!fivem_match("data/[ab].meta", "data/a.meta"));
    }

    #[test]
    fn flags_unloaded_metas_and_resource_problems() {
        let t = tempfile::tempdir().unwrap();
        let r = t.path().join("bar");
        fs::create_dir_all(r.join("stream")).unwrap();
        fs::create_dir_all(r.join("data")).unwrap();
        fs::create_dir_all(r.join("backup/stream")).unwrap();
        // vehicles.meta: registered and packaged. handling.meta: registered, not packaged.
        // carcols.meta: not registered. broken.meta: unreadable.
        fs::write(
            r.join("fxmanifest.lua"),
            "files { 'data/*.meta' }\ndata_file 'VEHICLE_METADATA_FILE' 'data/vehicles.meta'\ndata_file 'HANDLING_FILE' 'tuning/handling.meta'\ndata_file 'CARCOLS_FILE' 'gone.meta'",
        )
        .unwrap();
        fs::write(r.join("data/vehicles.meta"), "<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>bar</modelName><handlingId>BARH</handlingId><txdName>bar_child</txdName></Item></InitDatas><txdRelationships><Item><parent>bar_shared</parent><child>bar_child</child></Item></txdRelationships></CVehicleModelInfo__InitDataList>").unwrap();
        fs::create_dir_all(r.join("tuning")).unwrap();
        fs::write(r.join("tuning/handling.meta"), "<CHandlingDataMgr><HandlingData><Item><handlingName>BARH</handlingName></Item></HandlingData></CHandlingDataMgr>").unwrap();
        fs::write(r.join("data/broken.meta"), "<CVehicleModelInfo__InitDataList><InitDatas><Item a=b>").unwrap();
        fs::write(r.join("stream/bar_shared.ytd"), b"RSC7").unwrap();
        fs::write(r.join("backup/stream/bar.yft"), b"RSC7").unwrap();

        let ws = Workspace::load(t.path());
        let res = &ws.resources[0];
        assert!(!res.files.iter().find(|f| f.rel == "backup/stream/bar.yft").unwrap().in_stream);
        let text: Vec<String> = vehicle_issues(&ws, &ws.vehicles[0]).into_iter().map(|i| i.text).collect();
        assert!(text.iter().any(|t| t.contains("handling.meta isn't in the files")), "{text:?}");
        assert!(!text.iter().any(|t| t.contains("vehicles.meta")), "{text:?}");
        assert!(text.iter().any(|t| t.starts_with("bar.yft isn't in any")), "{text:?}");
        assert!(!text.iter().any(|t| t.contains("texture dictionary")), "parent txd should count: {text:?}");
        let rtext: Vec<String> = resource_issues(res).into_iter().map(|i| i.text).collect();
        assert!(rtext.iter().any(|t| t.contains("\"gone.meta\", but no such file")), "{rtext:?}");
        assert!(rtext.iter().any(|t| t.contains("broken.meta can't be read")), "{rtext:?}");
    }
}
