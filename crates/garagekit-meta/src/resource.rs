//! Finds FiveM resources under a folder and inventories their files.

use crate::cache::{ScanCache, Stamp};
use crate::manifest::{self, Manifest};
use crate::metas::{self, MetaFile};
use rayon::prelude::*;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum FileKind {
    Yft,
    Ytd,
    Ydr,
    Ybn,
    Ymt,
    Meta,
    Lua,
    AudioRel,
    AudioNametable,
    Awc,
    Fxap,
    Other,
}

impl FileKind {
    pub fn from_name(name: &str) -> FileKind {
        let lower = name.to_ascii_lowercase();
        let ext = lower.rsplit('.').next().unwrap_or("");
        match ext {
            "yft" => FileKind::Yft,
            "ytd" => FileKind::Ytd,
            "ydr" => FileKind::Ydr,
            "ybn" => FileKind::Ybn,
            "ymt" => FileKind::Ymt,
            "meta" | "xml" => FileKind::Meta,
            "lua" => FileKind::Lua,
            "rel" => FileKind::AudioRel,
            "nametable" => FileKind::AudioNametable,
            "awc" => FileKind::Awc,
            "fxap" => FileKind::Fxap,
            _ => FileKind::Other,
        }
    }

    /// Files FiveM streams by file name from `stream/`.
    pub fn is_streamed(self) -> bool {
        matches!(self, FileKind::Yft | FileKind::Ytd | FileKind::Ydr | FileKind::Ybn | FileKind::Ymt)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ResFile {
    /// Relative to the resource root, forward slashes, original case.
    pub rel: String,
    /// File name, lowercase (FiveM matches stream files by this).
    pub name_lower: String,
    pub size: u64,
    pub kind: FileKind,
    /// Starts with "FXAP": encrypted by FiveM Asset Escrow.
    pub escrowed: bool,
    /// Under the resource's root `stream/` folder (any depth below it).
    pub in_stream: bool,
    /// Modified and created times, 100 ns ticks since the Unix epoch (0 if unknown).
    pub mtime: u64,
    pub created: u64,
}

impl ResFile {
    /// File name without extension, lowercase.
    pub fn stem_lower(&self) -> &str {
        self.name_lower.rsplit_once('.').map(|(s, _)| s).unwrap_or(&self.name_lower)
    }

    /// Size and times, for checking a cached result is still about this file.
    pub fn stamp(&self) -> Stamp {
        Stamp { size: self.size, mtime: self.mtime, created: self.created }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Resource {
    /// Folder name (what `ensure` uses).
    pub name: String,
    pub root: PathBuf,
    /// Category folders between the scan root and the resource, e.g. "[cars]/[gom]".
    pub category: String,
    pub manifest: Option<Manifest>,
    pub files: Vec<ResFile>,
    /// A failed directory, timestamp or file-header read makes this inventory
    /// useful for inspection, but insufficient to authorize a write.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inventory_error: Option<String>,
    pub metas: Vec<MetaFile>,
    pub total_bytes: u64,
}

impl Resource {
    pub fn escrowed_files(&self) -> impl Iterator<Item = &ResFile> {
        self.files.iter().filter(|f| f.escrowed)
    }
    pub fn has_fxap(&self) -> bool {
        self.files.iter().any(|f| f.kind == FileKind::Fxap)
    }
    pub fn is_escrowed(&self) -> bool {
        self.has_fxap() || self.files.iter().any(|f| f.escrowed)
    }
    pub fn path_of(&self, f: &ResFile) -> PathBuf {
        self.root.join(&f.rel)
    }

    /// Recheck an unlocked resource on the writer thread before using scanned
    /// ownership, manifest or stream information to modify or export it.
    pub fn verify_current(&self) -> std::io::Result<()> {
        crate::storage::check_path(&self.root)?;
        if let Some(e) = &self.inventory_error {
            return Err(std::io::Error::other(format!("Incomplete scan of {} ({e}). Reload the folder.", self.name)));
        }
        let files = checked_inventory(&self.root)?;
        if self.is_escrowed() || files.iter().any(|f| f.escrowed || f.kind == FileKind::Fxap) {
            return Err(std::io::Error::other(format!("{} is escrowed. Leave it unchanged.", self.name)));
        }
        if !self.root.is_dir() || files.len() != self.files.len() || files.iter().zip(&self.files).any(|(a, b)| a.rel != b.rel || a.stamp() != b.stamp()) {
            return Err(std::io::Error::other(format!("{} changed since the scan. Reload and review it again.", self.name)));
        }
        Ok(())
    }
}

const MANIFESTS: [&str; 2] = ["fxmanifest.lua", "__resource.lua"];
const SKIP_DIRS: &[&str] = &[".git", "node_modules", "target", "__MACOSX", ".vs", ".garagekit-livery", ".garagekit-recovery"];

/// A real file or folder at `p`, not a symlink or junction to somewhere else: a resource must not
/// be able to pull in (or even probe) things outside its own tree.
fn is_real(p: &Path, dir: bool) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| if dir { m.is_dir() } else { m.is_file() })
}

fn manifest_in(dir: &Path) -> Option<PathBuf> {
    MANIFESTS.iter().map(|m| dir.join(m)).find(|p| is_real(p, false))
}

/// A folder with no manifest that still looks like a car someone downloaded: a `stream`
/// folder, or .yft files next to vehicle metas.
fn looks_like_loose_resource(dir: &Path) -> bool {
    if is_real(&dir.join("stream"), true) {
        return true;
    }
    let Ok(rd) = fs::read_dir(dir) else { return false };
    let mut has_yft = false;
    let mut has_meta = false;
    for e in rd.flatten() {
        let n = e.file_name().to_string_lossy().to_ascii_lowercase();
        has_yft |= n.ends_with(".yft");
        has_meta |= n == "vehicles.meta" || n == "carcols.meta";
    }
    has_yft && has_meta
}

/// Every resource root under `root` (or `root` itself if it is one). Doesn't look inside a
/// resource for more resources: FiveM wouldn't load them either.
pub fn find_resource_roots(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut walker = WalkDir::new(root).follow_links(false).into_iter();
    while let Some(entry) = walker.next() {
        let Ok(entry) = entry else { continue };
        if !entry.file_type().is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy();
        let dir = entry.path();
        let has_manifest = manifest_in(dir).is_some();
        // A folder that has a manifest is a resource whatever it's called (`target`, `.vs`...).
        if !has_manifest && entry.depth() > 0 && SKIP_DIRS.iter().any(|s| name.eq_ignore_ascii_case(s)) {
            walker.skip_current_dir();
            continue;
        }
        if has_manifest || (!name.eq_ignore_ascii_case("stream") && looks_like_loose_resource(dir)) {
            out.push(dir.to_path_buf());
            walker.skip_current_dir();
        }
    }
    out
}

pub fn rel_path(base: &Path, p: &Path) -> String {
    p.strip_prefix(base).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

fn read_head(path: &Path) -> std::io::Result<[u8; 4]> {
    use std::io::Read;
    let mut buf = [0u8; 4];
    fs::File::open(path)?.read_exact(&mut buf)?;
    Ok(buf)
}

/// Inventory one resource: every file, the manifest, and every vehicle meta parsed.
pub fn load_resource(scan_root: &Path, root: &Path) -> Resource {
    load_resource_cached(scan_root, root, None)
}

/// [`load_resource`], taking FXAP head checks from `cache` for files that haven't changed.
pub fn load_resource_cached(scan_root: &Path, root: &Path, cache: Option<&ScanCache>) -> Resource {
    let name = root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let category = root
        .parent()
        .map(|p| rel_path(scan_root, p))
        .filter(|c| !c.is_empty() && !c.starts_with(".."))
        .unwrap_or_default();
    let manifest = manifest_in(root).and_then(|p| {
        let file_name = p.file_name()?.to_string_lossy().into_owned();
        Some(match fs::read(&p) {
            Ok(bytes) => manifest::parse(&file_name, &String::from_utf8_lossy(&bytes)),
            // Present but unopenable: say so, don't pretend there is no manifest.
            Err(e) => Manifest { file_name, unreadable: Some(e.to_string()), ..Default::default() },
        })
    });

    let (files, inventory_error) = inventory(root, cache);
    let total_bytes = files.iter().map(|f| f.size).sum();
    let metas = files
        .par_iter()
        .filter(|f| f.kind == FileKind::Meta && !f.escrowed && !f.in_stream && f.size < 64 * 1024 * 1024)
        .filter_map(|f| {
            let m = match fs::read(root.join(&f.rel)) {
                Ok(raw) => metas::read(&f.rel, &raw),
                Err(e) => metas::unreadable(&f.rel, &e.to_string()),
            };
            // .xml files that aren't vehicle metas (configs etc.) are noise.
            (m.kind != metas::MetaKind::Other || f.name_lower.ends_with(".meta")).then_some(m)
        })
        .collect();

    Resource { name, root: root.to_path_buf(), category, manifest, files, inventory_error, metas, total_bytes }
}

/// A writer must have freshly verified the inventory and every escrow marker.
pub(crate) fn checked_inventory(root: &Path) -> std::io::Result<Vec<ResFile>> {
    let (files, error) = inventory(root, None);
    if let Some(e) = error {
        return Err(std::io::Error::other(format!("Cannot verify every file in {} ({e}). Close other apps and reload.", root.display())));
    }
    Ok(files)
}

fn inventory(root: &Path, cache: Option<&ScanCache>) -> (Vec<ResFile>, Option<String>) {
    let mut found = Vec::new();
    let error = std::sync::OnceLock::new();
    let mut walker = WalkDir::new(root).follow_links(false).into_iter();
    while let Some(entry) = walker.next() {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                error.get_or_init(|| e.to_string());
                continue;
            }
        };
        if entry.file_type().is_dir() {
            // Skip tool folders, but never inside stream/: FiveM streams whatever is there, at any depth.
            if entry.depth() > 0
                && SKIP_DIRS.iter().any(|s| entry.file_name().to_string_lossy().eq_ignore_ascii_case(s))
                && !rel_path(root, entry.path()).to_ascii_lowercase().starts_with("stream/")
            {
                walker.skip_current_dir();
            }
            continue;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let rel = rel_path(root, entry.path());
        let name_lower = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let kind = FileKind::from_name(&name_lower);
        // Free on Windows: the directory listing already carries size and times.
        let stamp = entry.metadata().map(|m| Stamp::of(&m)).unwrap_or_else(|e| {
            error.get_or_init(|| format!("{rel}: {e}"));
            Stamp::default()
        });
        let size = stamp.size;
        // FiveM streams everything under the resource's own root stream/ folder, at any depth.
        let in_stream = rel.to_ascii_lowercase().starts_with("stream/");
        let f = ResFile { rel, name_lower, size, kind, escrowed: false, in_stream, mtime: stamp.mtime, created: stamp.created };
        found.push((f, entry.into_path()));
    }
    // Opening every file for its first bytes is most of a scan's time; use every core.
    found.par_iter_mut().for_each(|(f, path)| {
        let cached = cache.and_then(|c| c.get(path, f.stamp())).map(|e| e.escrowed);
        f.escrowed = cached.unwrap_or_else(|| {
            if f.kind == FileKind::Fxap || f.size < 4 { return false; }
            match read_head(path) {
                Ok(head) => &head == b"FXAP",
                Err(e) => {
                    error.get_or_init(|| format!("{}: {e}", f.rel));
                    false
                }
            }
        });
    });
    let mut files: Vec<ResFile> = found.into_iter().map(|(f, _)| f).collect();
    files.sort_by_cached_key(|f| f.rel.to_ascii_lowercase());
    (files, error.into_inner())
}

pub fn load_all(scan_root: &Path) -> Vec<Resource> {
    load_all_cached(scan_root, None)
}

pub fn load_all_cached(scan_root: &Path, cache: Option<&ScanCache>) -> Vec<Resource> {
    let roots = find_resource_roots(scan_root);
    let mut res: Vec<Resource> = roots.par_iter().map(|r| load_resource_cached(scan_root, r, cache)).collect();
    res.sort_by_cached_key(|r| (r.category.to_ascii_lowercase(), r.name.to_ascii_lowercase()));
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_resources_and_files() {
        let t = tempfile::tempdir().unwrap();
        let car = t.path().join("[cars]").join("mycar");
        fs::create_dir_all(car.join("stream/mods")).unwrap();
        fs::create_dir_all(car.join("data")).unwrap();
        fs::write(car.join("fxmanifest.lua"), "fx_version 'cerulean'\ndata_file 'VEHICLE_METADATA_FILE' 'data/vehicles.meta'").unwrap();
        fs::write(car.join("data/vehicles.meta"), "<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>mycar</modelName></Item></InitDatas></CVehicleModelInfo__InitDataList>").unwrap();
        fs::write(car.join("stream/mycar.yft"), b"RSC7....").unwrap();
        fs::write(car.join("stream/mods/mycar_liv1.yft"), b"FXAP....").unwrap();
        // Loose download without a manifest.
        let loose = t.path().join("downloaded");
        fs::create_dir_all(loose.join("stream")).unwrap();
        // Nested resource inside a resource is ignored.
        fs::create_dir_all(car.join("nested")).unwrap();
        fs::write(car.join("nested/fxmanifest.lua"), "").unwrap();

        let all = load_all(t.path());
        assert_eq!(all.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), vec!["downloaded", "mycar"]);
        let r = &all[1];
        assert_eq!(r.category, "[cars]");
        assert!(r.manifest.is_some());
        assert_eq!(r.metas.len(), 1);
        assert_eq!(r.metas[0].data.vehicles[0].model_name, "mycar");
        let liv = r.files.iter().find(|f| f.name_lower == "mycar_liv1.yft").unwrap();
        assert!(liv.escrowed && liv.in_stream && liv.kind == FileKind::Yft);
        assert!(r.is_escrowed());
        assert!(all[0].manifest.is_none());
    }
}
