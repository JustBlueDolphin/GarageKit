use garagekit_meta::{conflicts::scan, workspace::Workspace};
use std::{collections::BTreeMap, path::Path, time::Instant};
fn main() {
    let root = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("GARAGEKIT_TEST_SERVER").ok())
        .expect("usage: <FiveM resources folder> (or set GARAGEKIT_TEST_SERVER)");
    assert!(
        Path::new(&root).is_dir(),
        "scan folder does not exist: {root}"
    );
    let ws = Workspace::load(Path::new(&root));
    let start = Instant::now();
    let found = scan(&ws);
    let elapsed = start.elapsed();
    println!(
        "{} resources, {} vehicles, {} conflicts; scan {:?}",
        ws.resources.len(),
        ws.vehicles.len(),
        found.len(),
        elapsed
    );
    let mut tally = BTreeMap::new();
    for c in &found {
        *tally
            .entry(format!("{:?} {:?}", c.level, c.kind))
            .or_insert(0) += 1;
    }
    for (key, n) in tally {
        println!("{key}: {n}");
    }
    let mut shown = BTreeMap::new();
    for c in &found {
        let n = shown.entry(c.kind).or_insert(0);
        if *n >= 2 {
            continue;
        }
        *n += 1;
        println!("\n{:?} {:?} {}: {}", c.level, c.kind, c.key, c.text);
        for p in c.places.iter().take(4) {
            println!(
                "  {} / {}:{} - {}",
                ws.resources[p.res].root.display(),
                p.file,
                p.line.unwrap_or(0),
                p.detail
            );
        }
        if c.places.len() > 4 {
            println!("  ... {} total places", c.places.len());
        }
    }
}
