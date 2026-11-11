//! Write stats JSONL (stats-schema.md) for every .yft/.ytd under a folder:
//! `cargo run --release -p garagekit-core --example dump_stats -- <root> <out.jsonl>`
//!
//! Directory symlinks/junctions are not followed, so a pack linked into
//! several places is listed once.
use std::fs;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use garagekit_core::{AssetKind, read_stats};
use rayon::prelude::*;

fn is_reparse_point(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn collect(root: &Path, out: &mut Vec<PathBuf>, skipped: &mut usize, errors: &mut usize) {
    let Ok(rd) = fs::read_dir(root) else {
        *errors += 1;
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            *errors += 1;
            continue;
        };
        if meta.is_dir() || (meta.file_type().is_symlink() && path.is_dir()) {
            if is_reparse_point(&meta) {
                *skipped += 1;
            } else {
                collect(&path, out, skipped, errors);
            }
        } else if AssetKind::from_path(&path).is_some() {
            out.push(path);
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(root), Some(out_path)) = (args.next(), args.next()) else {
        eprintln!("usage: dump_stats <root> <out.jsonl>");
        std::process::exit(2);
    };
    let t0 = Instant::now();
    let (mut files, mut skipped, mut errors) = (Vec::new(), 0usize, 0usize);
    collect(Path::new(&root), &mut files, &mut skipped, &mut errors);
    let t_walk = t0.elapsed();

    let mut lines: Vec<(String, String)> = files
        .par_iter()
        .filter_map(|p| read_stats(p))
        .map(|s| (s.path.clone(), serde_json::to_string(&s).expect("stats serialize")))
        .collect();
    lines.sort();

    let mut w = BufWriter::new(fs::File::create(&out_path).expect("create output"));
    for (_, l) in &lines {
        writeln!(w, "{l}").expect("write output");
    }
    w.flush().expect("flush output");

    let total = t0.elapsed();
    let secs = (total - t_walk).as_secs_f64().max(1e-9);
    eprintln!(
        "{} files (walk {:.1}s, skipped {skipped} linked dirs, {errors} unreadable), parsed in {:.1}s = {:.0} files/s -> {out_path}",
        lines.len(),
        t_walk.as_secs_f64(),
        secs,
        lines.len() as f64 / secs
    );
}
