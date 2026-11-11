use garagekit_meta::{metas::MetaKind, resource};
fn main() {
    let root = std::env::args().nth(1).expect("root");
    let t = std::time::Instant::now();
    let all = resource::load_all(std::path::Path::new(&root));
    let files: usize = all.iter().map(|r| r.files.len()).sum();
    let metas: usize = all.iter().map(|r| r.metas.len()).sum();
    let mut kinds = std::collections::BTreeMap::new();
    let (mut errs, mut reps, mut veh, mut kits, mut esc) = (0, 0, 0, 0, 0);
    for r in &all {
        if r.is_escrowed() { esc += 1; }
        for m in &r.metas {
            *kinds.entry(format!("{:?}", m.kind)).or_insert(0) += 1;
            if let Some(e) = &m.error { errs += 1; if errs <= 8 { println!("ERR {}/{}: {}", r.name, m.rel, e); } }
            if !m.repairs.is_empty() { reps += 1; if reps <= 8 { println!("REPAIR {}/{}: {:?}", r.name, m.rel, m.repairs); } }
            veh += m.data.vehicles.len(); kits += m.data.kits.len();
            if m.kind == MetaKind::Other && reps + errs < 3 { println!("OTHER {}/{} root={}", r.name, m.rel, m.root_element); }
        }
        if r.manifest.is_none() { println!("NO MANIFEST: {}", r.root.display()); }
    }
    println!("resources={} escrowed={} files={files} metas={metas} errors={errs} repaired={reps} vehicles={veh} kits={kits} kinds={kinds:?} in {:?}", all.len(), esc, t.elapsed());
}
