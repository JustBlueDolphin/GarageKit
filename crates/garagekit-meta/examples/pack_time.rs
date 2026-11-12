//! How long checking a pack of every resource in a folder takes: `pack_time <folder>`.
use garagekit_meta::{pack, workspace::Workspace};
fn main() {
    let root = std::env::args().nth(1).expect("usage: pack_time <folder>");
    let ws = Workspace::load(std::path::Path::new(&root));
    // Like the app's "Select all": unlocked resources, one copy per name.
    let mut names = std::collections::HashSet::new();
    let all: Vec<usize> = (0..ws.resources.len()).filter(|&i| !ws.resources[i].is_escrowed() && names.insert(ws.resources[i].name.to_ascii_lowercase())).collect();
    let t = std::time::Instant::now();
    let set = pack::plan(&ws, &all, "everything", 4);
    let errors = set.issues.iter().filter(|i| i.level == garagekit_meta::checks::Level::Error).count();
    println!("{} resources -> {} packs, {} issues ({errors} errors) in {:.1} s", all.len(), set.packs.len(), set.issues.len(), t.elapsed().as_secs_f64());
    let mut kinds = std::collections::BTreeMap::new();
    for i in &set.issues {
        let key: String = i.text.split_whitespace().take(3).collect::<Vec<_>>().join(" ");
        *kinds.entry((format!("{:?}", i.level), key)).or_insert(0) += 1;
    }
    for ((l, k), n) in &kinds {
        println!("{n:>4} {l} {k}");
    }
}
