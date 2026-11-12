//! Real-data guard for the audio `.rel` reader/writer: every `*.dat151.rel`, `*.dat54.rel` and
//! `*.dat10.rel` under a folder (read only) must parse and write back byte-identical.
//! usage: rel_roundtrip <folder>
use garagekit_core::formats::rel;
use std::{fs, path::Path};

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() && !ft.is_symlink() {
            walk(&p, out);
        } else {
            let n = p.file_name().unwrap().to_string_lossy().to_ascii_lowercase();
            if [".dat151.rel", ".dat54.rel", ".dat10.rel"].iter().any(|s| n.ends_with(s)) {
                out.push(p);
            }
        }
    }
}

fn main() {
    let root = std::env::args().nth(1).expect("usage: rel_roundtrip <folder>");
    let mut files = Vec::new();
    walk(Path::new(&root), &mut files);
    let (mut ok, mut failed) = (0, 0);
    let mut kinds = std::collections::BTreeMap::new();
    for p in &files {
        let b = fs::read(p).unwrap();
        match rel::parse(&b) {
            Ok(f) if rel::write(&f) == b => {
                ok += 1;
                *kinds.entry(f.kind).or_insert(0) += 1;
            }
            Ok(_) => {
                failed += 1;
                println!("DIFFERS {}", p.display());
            }
            Err(e) => {
                failed += 1;
                println!("FAIL {}: {e}", p.display());
            }
        }
    }
    println!("SUMMARY files={} identical={ok} failed={failed} kinds={kinds:?}", files.len());
    if failed > 0 {
        std::process::exit(1);
    }
}
