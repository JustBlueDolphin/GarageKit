//! Print the joined car list and an issue tally: `cargo run --release --example cars -- <addons folder>`
use garagekit_meta::{checks::vehicle_issues, workspace::Workspace};
use std::collections::BTreeMap;

fn main() {
    let root = std::env::args().nth(1).expect("root");
    let t = std::time::Instant::now();
    let ws = Workspace::load(std::path::Path::new(&root));
    let n = ws.vehicles.len();
    let c = |f: fn(&garagekit_meta::workspace::Vehicle) -> bool| ws.vehicles.iter().filter(|v| f(v)).count();
    println!(
        "{n} cars in {:?}: named {}, handling {}, kits {}, yft {}, ytd {}, mods {} ({} with file), labels {}",
        t.elapsed(),
        c(|v| v.display_name.is_some()),
        c(|v| v.handling.is_some()),
        c(|v| v.kits.iter().any(|k| k.kit.is_some())),
        c(|v| v.files.yft.is_some()),
        c(|v| v.files.ytd.is_some()),
        ws.vehicles.iter().map(|v| v.mods.len()).sum::<usize>(),
        ws.vehicles.iter().flat_map(|v| &v.mods).filter(|m| m.file.is_some()).count(),
        ws.labels.len(),
    );
    for v in ws.vehicles.iter().step_by((n / 12).max(1)) {
        println!("  {:<16} {:<28} make={:<12} res={} mods={}", v.model, ws.nice_name(v), v.make.as_deref().unwrap_or("-"), ws.resources[v.res].name, v.mods.len());
    }
    // Group issues by their wording with names and numbers stripped.
    let mut tally: BTreeMap<(String, String), (usize, String)> = BTreeMap::new();
    for v in &ws.vehicles {
        for i in vehicle_issues(&ws, v) {
            let key: String = i.text.split_whitespace().filter(|w| w.chars().all(|c| c.is_ascii_lowercase() || c == ',' || c == '.')).take(8).collect::<Vec<_>>().join(" ");
            let e = tally.entry((format!("{:?}", i.level), key)).or_insert((0, format!("{}: {}", v.model, i.text)));
            e.0 += 1;
        }
    }
    for ((l, _), (n, ex)) in &tally {
        println!("{l:7} x{n:<4} {}", ex.chars().take(200).collect::<String>());
    }
}
