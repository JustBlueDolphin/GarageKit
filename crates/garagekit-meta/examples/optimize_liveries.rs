//! Optimize every oversized livery of every car under a folder (writes, with backups):
//! `optimize_liveries <folder>`. Prints what changed.
use garagekit_meta::{fixes, workspace::Workspace};

fn main() {
    let root = std::env::args().nth(1).expect("usage: optimize_liveries <folder>");
    let ws = Workspace::load(std::path::Path::new(&root));
    let mut files: Vec<fixes::LiveryFile> = Vec::new();
    for car in 0..ws.vehicles.len() {
        for f in fixes::livery_files(&ws, car) {
            if !files.iter().any(|g| g.path == f.path) {
                files.push(f);
            }
        }
    }
    println!("{} oversized liveries", files.len());
    let r = fixes::optimize_liveries(&files);
    for (p, old, new) in &r.optimized {
        println!("OK {} {} MiB -> {} MiB", p.display(), old >> 20, new >> 20);
    }
    for (p, why) in &r.skipped {
        println!("SKIPPED {}: {why}", p.display());
    }
    println!("SUMMARY optimized={} skipped={} backups={}", r.optimized.len(), r.skipped.len(), r.backups.len());
}
