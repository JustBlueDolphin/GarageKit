//! Real-data guard for `list_cars_cached`: same cars as a full-file read, cold and warm.
//! `cargo run --release -p garagekit-livery --example livery_cache_check -- <resources folder>`
use garagekit_core::formats::{self, GraphicsMode, Resource};
use garagekit_livery::{list_cars_cached, LiveryCache};
use garagekit_meta::workspace::Workspace;
use std::time::Instant;

fn main() {
    let root = std::path::PathBuf::from(std::env::args().nth(1).expect("resources folder"));
    let ws = Workspace::load(&root);
    let dir = tempfile::tempdir().unwrap();
    let t = Instant::now();
    let (cold, next) = list_cars_cached(&ws, None);
    println!("cold: {} cars in {:?}, {} cached liveries", cold.len(), t.elapsed(), next.len());
    next.save(dir.path()).unwrap();
    let t = Instant::now();
    let cache = LiveryCache::load(dir.path(), &root);
    let (warm, _) = list_cars_cached(&ws, Some(&cache));
    println!("warm: {} cars in {:?}", warm.len(), t.elapsed());
    assert_eq!(format!("{cold:?}"), format!("{warm:?}"), "warm differs from cold");
    // Reference: the old way, the whole file through the full loader.
    let (mut checked, mut bad) = (0, 0);
    for c in &cold {
        for l in &c.liveries {
            let (Some(f), None) = (l.file, &l.issue) else { continue };
            let b = std::fs::read(ws.file_path(f)).unwrap();
            let mut full = formats::yft_textures(&Resource::from_bytes(&b, GraphicsMode::Load).unwrap()).unwrap();
            let key = |t: &formats::TextureInfo| format!("{t:?}");
            full.sort_by_key(key);
            let mut got = l.textures.clone();
            got.sort_by_key(key);
            checked += 1;
            if format!("{full:?}") != format!("{got:?}") { bad += 1; eprintln!("MISMATCH {}", ws.file_path(f).display()); }
        }
    }
    println!("full-read reference: {checked} liveries, {bad} mismatches");
    assert_eq!(bad, 0);
}
