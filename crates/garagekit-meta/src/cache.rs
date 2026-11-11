//! On-disk cache of per-file scan results, so opening the same folder again skips work whose
//! input file hasn't changed. One file per scan root and kind (`<root hash>.<kind>.bin`).
//!
//! A cache can only ever save time, never change a result: an entry is used only when the
//! file's size, modified and created times all still match, and a cache file that is missing,
//! truncated, corrupted, too big, from another format version or for another root is ignored
//! as if it were empty.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use bincode::Options;

const MAGIC: &[u8; 4] = b"GKC1";
/// Container layout version (header and envelope), separate from each kind's [`Cached::VERSION`].
const CONTAINER: u32 = 1;
const HEADER: usize = 4 + 4 + 4 + 8 + 8;
/// Bigger cache files are neither written nor read.
pub const MAX_BYTES: u64 = 64 << 20;
/// Cache files for at most this many scan roots are kept; older ones are deleted on save.
pub const MAX_ROOTS: usize = 8;

/// A value worth caching per file.
pub trait Cached: Serialize + DeserializeOwned {
    /// File name part, lowercase letters only.
    const KIND: &'static str;
    /// Bump whenever the code that computes the value changes its output.
    const VERSION: u32;
}

/// What a file looked like when its entry was computed. Times are 100 ns ticks since the Unix
/// epoch (0 when the file system doesn't report them).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Stamp {
    pub size: u64,
    pub mtime: u64,
    pub created: u64,
}

impl Stamp {
    pub fn of(md: &fs::Metadata) -> Stamp {
        Stamp { size: md.len(), mtime: ticks(md.modified()), created: ticks(md.created()) }
    }
}

fn ticks(t: io::Result<SystemTime>) -> u64 {
    t.ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| (d.as_nanos() / 100) as u64).unwrap_or(0)
}

/// `%LOCALAPPDATA%\GarageKit\cache`, where the app keeps its caches.
pub fn default_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("GarageKit").join("cache"))
}

/// Paths compare case-insensitively with either slash, like Windows does.
fn norm(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/").to_lowercase()
}

fn fnv(b: &[u8]) -> u64 {
    b.iter().fold(0xcbf2_9ce4_8422_2325, |h, &x| (h ^ x as u64).wrapping_mul(0x100_0000_01b3))
}

fn opts() -> impl Options {
    bincode::DefaultOptions::new().with_limit(MAX_BYTES)
}

#[derive(Deserialize)]
struct Body<T> {
    root: String,
    entries: HashMap<String, (Stamp, T)>,
}

/// [`Body`] borrowed, for writing.
#[derive(Serialize)]
struct BodyRef<'a, T> {
    root: &'a str,
    entries: &'a HashMap<String, (Stamp, T)>,
}

/// Per-file values of one kind for one scan root.
pub struct FileCache<T> {
    root: String,
    entries: HashMap<String, (Stamp, T)>,
}

impl<T: Cached> FileCache<T> {
    pub fn new(root: &Path) -> Self {
        FileCache { root: norm(root), entries: HashMap::new() }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The value for `path` if it was computed from a file with exactly this stamp.
    pub fn get(&self, path: &Path, stamp: Stamp) -> Option<&T> {
        self.entries.get(&norm(path)).filter(|(s, _)| *s == stamp).map(|(_, v)| v)
    }

    pub fn insert(&mut self, path: &Path, stamp: Stamp, value: T) {
        self.entries.insert(norm(path), (stamp, value));
    }

    fn file_name(root: &str) -> String {
        format!("{:016x}.{}.bin", fnv(root.as_bytes()), T::KIND)
    }

    /// The cache for `root` from `dir`, or an empty one if there is none or it can't be trusted.
    pub fn load(dir: &Path, root: &Path) -> Self {
        let mut c = Self::new(root);
        let path = dir.join(Self::file_name(&c.root));
        if fs::metadata(&path).is_ok_and(|m| m.len() <= MAX_BYTES + HEADER as u64)
            && let Ok(bytes) = fs::read(&path)
            && let Some(body) = Self::decode(&bytes)
            && body.root == c.root
        {
            c.entries = body.entries;
        }
        c
    }

    fn decode(b: &[u8]) -> Option<Body<T>> {
        let word = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
        let long = |i: usize| u64::from_le_bytes(b[i..i + 8].try_into().unwrap());
        if b.len() < HEADER || &b[..4] != MAGIC || word(4) != CONTAINER || word(8) != T::VERSION {
            return None;
        }
        let body = &b[HEADER..];
        if long(12) != body.len() as u64 || long(20) != fnv(body) {
            return None;
        }
        opts().deserialize(body).ok()
    }

    /// Write the cache for its root into `dir` (temp file, then rename, so a crash leaves the old
    /// one), then delete the caches of all but the [`MAX_ROOTS`] most recently saved roots.
    /// Returns the bytes written, or 0 when the cache was too big to keep.
    pub fn save(&self, dir: &Path) -> io::Result<u64> {
        // The size limit is the only way serializing these types can fail.
        let Ok(body) = opts().serialize(&BodyRef { root: &self.root, entries: &self.entries }) else { return Ok(0) };
        let mut out = Vec::with_capacity(HEADER + body.len());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&CONTAINER.to_le_bytes());
        out.extend_from_slice(&T::VERSION.to_le_bytes());
        out.extend_from_slice(&(body.len() as u64).to_le_bytes());
        out.extend_from_slice(&fnv(&body).to_le_bytes());
        out.extend_from_slice(&body);
        fs::create_dir_all(dir)?;
        let path = dir.join(Self::file_name(&self.root));
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, &out)?;
        fs::rename(&tmp, &path)?;
        prune(dir);
        Ok(out.len() as u64)
    }
}

/// What the folder scan keeps per file: the FXAP head check and, for .lua files, the labels
/// found in them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ScanEntry {
    pub escrowed: bool,
    pub labels: Option<Vec<(String, String)>>,
}

impl Cached for ScanEntry {
    const KIND: &'static str = "scan";
    /// Bump when the FXAP rule (`resource::load_resource`) or `labels::scan_lua` change.
    const VERSION: u32 = 1;
}

pub type ScanCache = FileCache<ScanEntry>;

/// Keep the cache files of the [`MAX_ROOTS`] roots saved most recently; only files named like
/// ours are ever deleted.
fn prune(dir: &Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut roots: HashMap<String, (SystemTime, Vec<PathBuf>)> = HashMap::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let mut parts = name.split('.');
        let (Some(hash), Some(kind), Some("bin"), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else { continue };
        if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) || !kind.bytes().all(|b| b.is_ascii_lowercase()) {
            continue;
        }
        let t = e.metadata().and_then(|m| m.modified()).unwrap_or(UNIX_EPOCH);
        let r = roots.entry(hash.to_string()).or_insert((UNIX_EPOCH, Vec::new()));
        r.0 = r.0.max(t);
        r.1.push(e.path());
    }
    let mut by_age: Vec<_> = roots.into_values().collect();
    by_age.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, files) in by_age.into_iter().skip(MAX_ROOTS) {
        for f in files {
            let _ = fs::remove_file(f);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
    struct V(String);
    impl Cached for V {
        const KIND: &'static str = "test";
        const VERSION: u32 = 7;
    }
    #[derive(Serialize, Deserialize)]
    struct W(String);
    impl Cached for W {
        const KIND: &'static str = "test";
        const VERSION: u32 = 8;
    }

    const S: Stamp = Stamp { size: 3, mtime: 10, created: 20 };

    fn saved(dir: &Path, root: &str) -> PathBuf {
        let mut c = FileCache::<V>::new(Path::new(root));
        c.insert(Path::new("C:\\Mods\\Car\\A.yft"), S, V("a".into()));
        assert!(c.save(dir).unwrap() > 0);
        dir.join(FileCache::<V>::file_name(&norm(Path::new(root))))
    }

    #[test]
    fn roundtrip_and_stamp_must_match() {
        let t = tempfile::tempdir().unwrap();
        saved(t.path(), "C:/Mods");
        let c = FileCache::<V>::load(t.path(), Path::new("c:\\mods"));
        assert_eq!(c.get(Path::new("c:/mods/car/a.yft"), S), Some(&V("a".into())));
        for other in [Stamp { size: 4, ..S }, Stamp { mtime: 11, ..S }, Stamp { created: 21, ..S }] {
            assert_eq!(c.get(Path::new("c:/mods/car/a.yft"), other), None);
        }
    }

    #[test]
    fn untrustworthy_files_are_ignored() {
        let t = tempfile::tempdir().unwrap();
        let file = saved(t.path(), "C:/Mods");
        let good = fs::read(&file).unwrap();
        let load = || FileCache::<V>::load(t.path(), Path::new("C:/Mods")).len();
        assert_eq!(load(), 1);
        // Every single flipped byte and every truncation is caught.
        for i in 0..good.len() {
            let mut bad = good.clone();
            bad[i] ^= 0x55;
            fs::write(&file, &bad).unwrap();
            assert_eq!(load(), 0, "flipped byte {i}");
        }
        for cut in [0, 3, HEADER - 1, HEADER, good.len() - 1] {
            fs::write(&file, &good[..cut]).unwrap();
            assert_eq!(load(), 0, "cut at {cut}");
        }
        // Another format version of the same kind.
        fs::write(&file, &good).unwrap();
        assert_eq!(FileCache::<W>::load(t.path(), Path::new("C:/Mods")).len(), 0);
        // Oversized files aren't even read.
        let mut huge = good.clone();
        huge.resize((MAX_BYTES + HEADER as u64 + 1) as usize, 0);
        fs::write(&file, &huge).unwrap();
        assert_eq!(load(), 0);
        // A hash collision (file of another root under our name) is not trusted either.
        fs::write(&file, &good).unwrap();
        let other = t.path().join(FileCache::<V>::file_name("c:/elsewhere"));
        fs::copy(&file, &other).unwrap();
        assert_eq!(FileCache::<V>::load(t.path(), Path::new("C:/Elsewhere")).len(), 0);
    }

    #[test]
    fn oversized_cache_is_not_written() {
        let t = tempfile::tempdir().unwrap();
        let mut c = FileCache::<V>::new(Path::new("C:/Big"));
        c.insert(Path::new("C:/Big/x"), S, V("x".repeat((MAX_BYTES + 1) as usize)));
        assert_eq!(c.save(t.path()).unwrap(), 0);
        assert_eq!(fs::read_dir(t.path()).unwrap().count(), 0);
    }

    #[test]
    fn keeps_only_the_newest_roots() {
        let t = tempfile::tempdir().unwrap();
        fs::write(t.path().join("notes.txt"), "not ours").unwrap();
        for i in 0..MAX_ROOTS + 3 {
            saved(t.path(), &format!("C:/Root{i}"));
            // Distinct modified times even on coarse clocks.
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let left: Vec<String> = fs::read_dir(t.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left.len(), MAX_ROOTS + 1, "{left:?}");
        assert!(left.contains(&"notes.txt".to_string()));
        for i in 3..MAX_ROOTS + 3 {
            assert_eq!(FileCache::<V>::load(t.path(), Path::new(&format!("C:/Root{i}"))).len(), 1, "root {i} kept");
        }
        assert_eq!(FileCache::<V>::load(t.path(), Path::new("C:/Root0")).len(), 0);
    }
}
