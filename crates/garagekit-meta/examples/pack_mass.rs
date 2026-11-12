//! Seeded pack integration stress test. All writes live in a temporary directory.
use garagekit_meta::{
    checks::{self, Level},
    manifest, pack,
    workspace::Workspace,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
};
fn problems(w: &Workspace) -> BTreeMap<String, BTreeSet<String>> {
    w.vehicles
        .iter()
        .map(|v| {
            (
                v.key.clone(),
                checks::vehicle_issues(w, v)
                    .into_iter()
                    .filter(|i| i.level != Level::Info)
                    .map(|i| {
                        format!(
                            "{:?}:{}",
                            i.level,
                            i.text
                                .split_once(".meta")
                                .map(|(_, s)| s)
                                .unwrap_or(&i.text)
                                .split(" (")
                                .next()
                                .unwrap()
                        )
                    })
                    .collect(),
            )
        })
        .collect()
}
fn main() {
    let root = std::env::temp_dir().join("gk_mass");
    fs::create_dir_all(&root).unwrap();
    let run = tempfile::Builder::new()
        .prefix("pack-")
        .tempdir_in(&root)
        .unwrap();
    let mut log = fs::File::create(root.join("pack-report.txt")).unwrap();
    let ws = Workspace::load(Path::new(&std::env::var("GARAGEKIT_TEST_SERVER").expect("set GARAGEKIT_TEST_SERVER to a FiveM resources folder")));
    let candidates: Vec<_> = ws
        .resources
        .iter()
        .enumerate()
        .filter(|(i, r)| {
            !r.is_escrowed()
                && (ws.vehicles.iter().any(|v| v.res == *i) || r.files.iter().any(|f| f.in_stream))
        })
        .map(|(i, _)| i)
        .collect();
    let mut seed = 0x6a09e667f3bcc909u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as usize
    };
    let (mut failures, mut warnings, mut conflicts, mut copied, mut cars) = (0, 0, 0, 0, 0);
    writeln!(
        log,
        "resources={} vehicles={} candidates={} seed=6a09e667f3bcc909",
        ws.resources.len(),
        ws.vehicles.len(),
        candidates.len()
    )
    .unwrap();
    for case in 0..200 {
        let count = 2 + next() % 7;
        let mut ids = BTreeSet::new();
        while ids.len() < count {
            ids.insert(candidates[next() % candidates.len()]);
        }
        // Force known duplicate and split-resource families into the first scenarios.
        if case < 4 {
            let forced: Vec<_> = candidates
                .iter()
                .copied()
                .filter(|i| {
                    let r = &ws.resources[*i];
                    if case < 2 {
                        r.root.to_string_lossy().to_ascii_lowercase().contains("gb")
                    } else {
                        !ws.vehicles.iter().any(|v| v.res == *i)
                    }
                })
                .take(4)
                .collect();
            ids.extend(forced);
            while ids.len() > 8 {
                let last = *ids.last().unwrap();
                ids.remove(&last);
            }
        }
        let ids: Vec<_> = ids.into_iter().collect();
        let selected = Workspace::from_resources(
            &ws.root,
            ids.iter().map(|i| ws.resources[*i].clone()).collect(),
        );
        let baseline = problems(&selected);
        // Every third case is split into two or three packs.
        let split = 1 + case % 3;
        let plan = pack::plan(&ws, &ids, "masspack", split);
        conflicts += plan
            .issues
            .iter()
            .filter(|i| i.level == Level::Error)
            .count();
        let out = run.path().join("output");
        if plan.has_errors() {
            assert!(pack::apply(&plan, &out).is_err());
            assert!(!out.exists());
            writeln!(
                log,
                "EXPECTED_REFUSAL case={case} ids={ids:?}: {:?}",
                plan.issues
                    .iter()
                    .filter(|i| i.level == Level::Error)
                    .collect::<Vec<_>>()
            )
            .unwrap();
            continue;
        }
        let result = (|| -> Result<(), String> {
            pack::apply(&plan, &out).map_err(|e| e.to_string())?;
            assert!(pack::apply(&plan, &out).is_err());
            let vehicle_packs = plan.packs.iter().filter(|p| !p.name.ends_with("_audio")).count();
            let with_cars = ws.vehicles.iter().any(|v| ids.contains(&v.res));
            if with_cars && (vehicle_packs == 0 || vehicle_packs > split) {
                return Err(format!("asked for {split} vehicle packs, got {vehicle_packs}"));
            }
            let got = Workspace::load(&out);
            cars += got.vehicles.len();
            for p in &plan.packs {
                copied += p.copies.len();
                for copy in &p.copies {
                    assert_eq!(fs::read(&copy.source).unwrap(), fs::read(out.join(&p.name).join(&copy.destination)).unwrap());
                }
            }
            let expected: BTreeSet<_> = ws
                .vehicles
                .iter()
                .filter(|v| ids.contains(&v.res))
                .map(|v| v.key.clone())
                .collect();
            let actual: BTreeSet<_> = got.vehicles.iter().map(|v| v.key.clone()).collect();
            if expected != actual {
                return Err(format!(
                    "car sets differ: missing {:?} extra {:?}",
                    expected.difference(&actual),
                    actual.difference(&expected)
                ));
            }
            let mut counts = BTreeMap::new();
            for v in &got.vehicles {
                *counts.entry(v.key.clone()).or_insert(0) += 1;
            }
            for (model, n) in counts {
                if n > 1 {
                    failures += 1;
                    writeln!(
                        log,
                        "DUPLICATE case={case} model={model} count={n} reported={}",
                        plan.issues
                            .iter()
                            .any(|i| i.text.contains(&format!("spawn name {model}")))
                    )
                    .unwrap();
                }
            }
            let new = problems(&got);
            for (model, issues) in new {
                let empty = BTreeSet::new();
                let old = baseline.get(&model).unwrap_or(&empty);
                let extra: Vec<_> = issues.difference(old).collect();
                if !extra.is_empty() {
                    warnings += 1;
                    failures += 1;
                    writeln!(log, "NEW_ISSUES case={case} model={model}: {extra:?}").unwrap();
                }
            }
            for p in &plan.packs {
                let root = out.join(&p.name);
                let parsed = manifest::parse("fxmanifest.lua", &p.manifest);
                for d in parsed.data_files {
                    if !d.path.contains(['*', '?'])
                        && !root.join(&d.path).is_file()
                        && !root.join(format!("{}151.rel", d.path)).is_file()
                        && !root.join(format!("{}54.rel", d.path)).is_file()
                        && !root.join(format!("{}10.rel", d.path)).is_file()
                        && !root.join(&d.path).is_dir()
                    {
                        return Err(format!("{}: missing data_file {}", p.name, d.path));
                    }
                }
            }
            // Delete a temporary source between planning and applying, never a real source.
            let mut broken = plan.clone();
            let source = run.path().join("vanishing.bin");
            fs::write(&source, b"gone").unwrap();
            let last = broken.packs.len() - 1;
            broken.packs[last].copies.push(pack::CopyFile {
                source: source.clone(),
                destination: "vanishing.bin".into(),
            });
            fs::remove_file(source).unwrap();
            let failout = run.path().join("failed");
            assert!(pack::apply(&broken, &failout).is_err());
            assert!(!failout.exists() || fs::read_dir(&failout).unwrap().next().is_none(), "a failed set leaves nothing behind");
            assert!(!fs::read_dir(run.path()).unwrap().any(|e| {
                e.unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".garagekit-pack-")
            }));
            Ok(())
        })();
        if let Err(e) = result {
            failures += 1;
            writeln!(log, "FAIL case={case} ids={ids:?}: {e}").unwrap();
        }
        if out.exists() {
            fs::remove_dir_all(&out).unwrap();
        }
        log.flush().unwrap();
        eprintln!("pack {case}/200 failures={failures} new_issue_cars={warnings}");
    }
    writeln!(log,"SUMMARY cases=200 failures={failures} new_issue_cars={warnings} reported_conflicts={conflicts} copies={copied} cars={cars}").unwrap();
}
