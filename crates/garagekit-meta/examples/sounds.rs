use garagekit_meta::{sounds::SoundIndex, workspace::Workspace};
use std::{collections::BTreeMap, path::Path, time::Instant};
fn main() {
    let root = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("GARAGEKIT_TEST_SERVER").ok())
        .expect("usage: <FiveM resources folder> (or set GARAGEKIT_TEST_SERVER)");
    assert!(Path::new(&root).is_dir());
    let ws = Workspace::load(Path::new(&root));
    let start = Instant::now();
    let index = SoundIndex::build(&ws);
    let built = start.elapsed();
    let found = index.scan(&ws);
    println!(
        "{} resources, {} cars, {} indexed names; build {:?}, total {:?}; {} unreadable audio files",
        ws.resources.len(),
        ws.vehicles.len(),
        index.names.len(),
        built,
        start.elapsed(),
        index.unreadable.len()
    );
    for (car, v) in ws
        .vehicles
        .iter()
        .enumerate()
        .filter(|(_, v)| v.key == "gb811s2")
    {
        let info = index.effective_sound(&ws, car);
        println!(
            "Verified {} / {}: {:?}; {} findings, {} warnings, {} suggestions",
            ws.resources[v.res].root.display(),
            info.name,
            info.source,
            info.issues.len(),
            info.issues
                .iter()
                .filter(|f| f.level == garagekit_meta::checks::Level::Warning)
                .count(),
            info.issues
                .iter()
                .filter(|f| f.suggested_sound.is_some())
                .count()
        );
    }
    let mut tally = BTreeMap::new();
    for f in &found {
        *tally
            .entry(format!("{:?} {:?}", f.level, f.kind))
            .or_insert(0) += 1;
    }
    for (key, n) in tally {
        println!("{key}: {n}");
    }
    let mut shown = BTreeMap::new();
    for f in found {
        let n = shown.entry(f.kind).or_insert(0);
        if *n >= 3 {
            continue;
        }
        *n += 1;
        println!("{:?} {}: {}", f.kind, ws.vehicles[f.car].model, f.text);
        for p in f.places.iter().take(3) {
            println!(
                "  {} / {}:{}",
                ws.resources[p.res].root.display(),
                p.file,
                p.line.unwrap_or(0)
            );
        }
    }
}
