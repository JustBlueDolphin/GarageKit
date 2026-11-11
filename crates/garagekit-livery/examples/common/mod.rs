use garagekit_core::formats::{self, AssetKind, GraphicsMode, Resource};
use garagekit_livery::*;
use garagekit_meta::workspace::Workspace;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
};
pub fn oracle(dir: &Path, log: &mut fs::File) -> usize {
    let out = dir.join("oracle.jsonl");
    let exe = std::env::var("GARAGEKIT_CODEWALKER_ORACLE").expect("set GARAGEKIT_CODEWALKER_ORACLE to the CodeWalker oracle.exe");
    assert!(
        std::process::Command::new(exe)
            .arg(dir)
            .arg(&out)
            .status()
            .unwrap()
            .success()
    );
    let lines: BTreeMap<String, serde_json::Value> = fs::read_to_string(out)
        .unwrap()
        .lines()
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).unwrap();
            (v["path"].as_str().unwrap().to_string(), v)
        })
        .collect();
    let normalize = |v: &serde_json::Value| {
        let mut v = v.clone();
        for k in ["path", "name"] {
            v.as_object_mut().unwrap().remove(k);
        }
        if let Some(ts) = v["embedded_textures"].as_array_mut() {
            for t in ts {
                t.as_object_mut().unwrap().remove("name");
            }
        }
        v
    };
    let mut failures = 0;
    let mut checked = 0;
    for (p, v) in &lines {
        if p.ends_with("-template.yft") {
            continue;
        }
        checked += 1;
        let template = format!("{}-template.yft", p.trim_end_matches(".yft"));
        if v["status"] != "ok" || normalize(v) != normalize(&lines[&template]) {
            failures += 1;
            writeln!(log, "ORACLE_FAILURE {p}: {v} template={}", lines[&template]).unwrap();
        }
    }
    writeln!(log, "ORACLE checked={checked} failures={failures}").unwrap();
    failures
}
pub fn cheap(ws: &Workspace, cars: &[Car], art: &Path, root: &Path) {
    let run = tempfile::Builder::new()
        .prefix("cheap-")
        .tempdir_in(root)
        .unwrap();
    let check_only = std::env::args().any(|a| a == "--check-only");
    let extra_only = std::env::args().any(|a| a == "--unlinked-only");
    let mut log = fs::File::create(root.join(
        if std::env::args().any(|a| a == "--inventory-only") {
            "inventory-discovery-report.txt"
        } else if extra_only {
            "cheap-extra-report.txt"
        } else if check_only {
            "cheap-check-report.txt"
        } else {
            "cheap-report.txt"
        },
    ))
    .unwrap();
    let patch = fs::read("crates/garagekit-core/src/formats/patch.rs").unwrap();
    let head = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    writeln!(
        log,
        "HEAD={} core_patch_bytes={}",
        String::from_utf8_lossy(&head.stdout).trim(),
        patch.len()
    )
    .unwrap();
    let linked: BTreeSet<_> = cars
        .iter()
        .flat_map(|c| {
            c.liveries
                .iter()
                .filter_map(|l| l.file)
                .map(|f| (f.res, f.file))
        })
        .collect();
    let names: BTreeSet<_> = ws
        .resources
        .iter()
        .flat_map(|r| r.metas.iter())
        .flat_map(|m| m.data.kits.iter())
        .flat_map(|k| k.mods.iter())
        .filter(|m| m.mod_type.as_deref() == Some("VMT_LIVERY_MOD"))
        .map(|m| format!("{}.yft", m.model_name).to_ascii_lowercase())
        .collect();
    let mut expanded = if extra_only {
        Vec::new()
    } else {
        cars.to_vec()
    };
    let mut extras = 0;
    for (ri, r) in ws.resources.iter().enumerate() {
        for (fi, f) in r.files.iter().enumerate() {
            if f.kind != garagekit_meta::resource::FileKind::Yft
                || f.escrowed
                || linked.contains(&(ri, fi))
                || !(f.name_lower.contains("liv") || names.contains(&f.name_lower))
            {
                continue;
            }
            extras += 1;
            let mut c = cars
                .iter()
                .find(|c| ws.vehicles[c.car_index].res == ri)
                .unwrap_or(&cars[0])
                .clone();
            let loaded = fs::read(r.root.join(&f.rel))
                .map_err(|e| e.to_string())
                .and_then(|b| {
                    Resource::from_bytes(&b, GraphicsMode::Load).map_err(|e| e.to_string())
                })
                .and_then(|r| formats::yft_textures(&r).map_err(|e| e.to_string()));
            let (mut textures, issue) = match loaded {
                Ok(t) => (t, None),
                Err(e) => (Vec::new(), Some(e)),
            };
            textures.sort_by_key(|t| std::cmp::Reverse(u32::from(t.width) * u32::from(t.height)));
            c.liveries = vec![Livery {
                model_name: f.name_lower.trim_end_matches(".yft").into(),
                label: None,
                shop_name: "Unlinked template".into(),
                file: Some(garagekit_meta::workspace::FileRef { res: ri, file: fi }),
                escrowed: false,
                textures,
                issue,
            }];
            expanded.push(c);
        }
    }
    writeln!(log,"UNLINKED additional_files={extras}; check uses a valid representative car context for unlinked files; no make or metadata write is attempted").unwrap();
    let cars = &expanded;
    if std::env::args().any(|a| a == "--inventory-only") {
        let mut seen = BTreeSet::new();
        let mut formats = BTreeMap::new();
        let mut dimensions = BTreeMap::new();
        let mut resources = BTreeSet::new();
        let (mut gen9, mut odd) = (0, 0);
        for c in cars {
            for l in &c.liveries {
                if let Some(f) = l.file {
                    if l.escrowed || !seen.insert((f.res, f.file)) {
                        continue;
                    }
                    resources.insert(f.res);
                    if matches!(formats::peek_header(&ws.file_path(f)),Ok(formats::HeaderPeek::Rsc7{header,..}) if AssetKind::Yft.is_gen9_version(header.version))
                    {
                        gen9 += 1;
                    }
                    if let Some(t) = l.textures.first() {
                        *formats
                            .entry(t.format.friendly_name().to_string())
                            .or_insert(0) += 1;
                        *dimensions
                            .entry(format!("{}x{} mips={}", t.width, t.height, t.mips))
                            .or_insert(0) += 1;
                        if !t.width.is_power_of_two() || !t.height.is_power_of_two() {
                            odd += 1;
                        }
                    } else {
                        *formats.entry("no embedded texture".into()).or_insert(0) += 1;
                    }
                }
            }
        }
        let mut out = fs::File::create(root.join("inventory-report.txt")).unwrap();
        writeln!(out,"unique={} resources={} gen9={} non_power_of_two={} formats={formats:?}\nDIMENSIONS {dimensions:?}",seen.len(),resources.len(),gen9,odd).unwrap();
        return;
    }
    let mut seen = BTreeSet::new();
    let mut reasons = BTreeMap::<String, usize>::new();
    let (mut success, mut checks_ok, mut failures, mut patched) = (0, 0, 0, 0);
    for car in cars {
        for (li, l) in car.liveries.iter().enumerate() {
            let Some(f) = l.file else { continue };
            if l.escrowed || !seen.insert((f.res, f.file)) {
                continue;
            }
            let result = (|| -> std::result::Result<(), String> {
                let texture = l
                    .textures
                    .first()
                    .ok_or_else(|| l.issue.clone().unwrap_or("No embedded texture".into()))?;
                let job = Job {
                    workspace: ws,
                    car: car.clone(),
                    template_livery: li,
                    template_texture: texture.name_or_empty().into(),
                    items: vec![Item {
                        image_path: art.into(),
                        save_as: SaveAs::New {
                            model_name: format!("gkb{}", seen.len()),
                        },
                        shop_name: "Exhaustive".into(),
                        label: None,
                    }],
                    output: Output::NewFolder(run.path().join("validation")),
                    save_dds: false,
                };
                let c = check(&job);
                if !c.is_ok() {
                    return Err(format!("check {:?}", c.issues));
                }
                checks_ok += 1;
                if check_only {
                    success += 1;
                    return Ok(());
                }
                let source = fs::read(ws.file_path(f)).map_err(|e| e.to_string())?;
                let pixels =
                    [210, 50, 90, 255].repeat(texture.width as usize * texture.height as usize);
                let bytes = formats::replace_texture(
                    &source,
                    texture.name_or_empty(),
                    &pixels,
                    texture.width as u32,
                    texture.height as u32,
                    None,
                    None,
                )
                .map_err(|e| format!("patch {e}"))?;
                patched += 1;
                fs::write(run.path().join(format!("{}.yft", seen.len())), &bytes).unwrap();
                fs::write(
                    run.path().join(format!("{}-template.yft", seen.len())),
                    &source,
                )
                .unwrap();
                let a = Resource::from_bytes(&source, GraphicsMode::Load).unwrap();
                let b = Resource::from_bytes(&bytes, GraphicsMode::Load).unwrap();
                let ats = formats::yft_textures(&a).unwrap();
                let bts = formats::yft_textures(&b).unwrap();
                if serde_json::to_value(formats::stats_from_bytes(
                    String::new(),
                    AssetKind::Yft,
                    &source,
                ))
                .unwrap()
                    != serde_json::to_value(formats::stats_from_bytes(
                        String::new(),
                        AssetKind::Yft,
                        &bytes,
                    ))
                    .unwrap()
                {
                    failures += 1;
                    return Err("stats changed".into());
                }
                for (at, bt) in ats.iter().zip(&bts) {
                    if at.name_or_empty() != texture.name_or_empty() {
                        let mut x = vec![0; at.data_bytes as usize];
                        let mut y = vec![0; bt.data_bytes as usize];
                        a.reader().read_into(at.data_ptr, &mut x).unwrap();
                        b.reader().read_into(bt.data_ptr, &mut y).unwrap();
                        if x != y {
                            failures += 1;
                            return Err("unrelated texture bytes changed".into());
                        }
                    } else {
                        for mip in 0..bt.mips {
                            if bt.gen9_format.is_none()
                                && mip
                                    >= formats::encode::max_mips(
                                        bt.width as u32,
                                        bt.height as u32,
                                        bt.format,
                                    )
                            {
                                continue;
                            }
                            let (_, _, rgba) =
                                formats::decode_rgba(&b, bt, mip).map_err(|e| e.to_string())?;
                            if rgba.chunks_exact(4).any(|p| {
                                p.iter()
                                    .zip(match bt.format {
                                        formats::TextureFormat::A8 => [255, 255, 255, 255],
                                        formats::TextureFormat::L8 => [102, 102, 102, 255],
                                        _ => [210, 50, 90, 255],
                                    })
                                    .any(|(a, b)| (*a as i16 - b as i16).abs() > 16)
                            }) {
                                failures += 1;
                                return Err(format!(
                                    "incorrect pixels mip={mip} texture={} {}x{} {:?} mips={} sample={:?}",
                                    texture.name_or_empty(),
                                    texture.width,
                                    texture.height,
                                    texture.format,
                                    texture.mips,
                                    &rgba[..4]
                                ));
                            }
                        }
                    }
                }
                fs::write(run.path().join(format!("{}.yft", seen.len())), bytes).unwrap();
                fs::write(
                    run.path().join(format!("{}-template.yft", seen.len())),
                    source,
                )
                .unwrap();
                success += 1;
                Ok(())
            })();
            if let Err(e) = result {
                *reasons.entry(e.clone()).or_default() += 1;
                writeln!(log, "REFUSAL {}: {e}", ws.file_path(f).display()).unwrap();
            }
            if seen.len() % 100 == 0 {
                eprintln!(
                    "cheap files={} patched={success} failures={failures}",
                    seen.len()
                );
                log.flush().unwrap();
            }
        }
    }
    let oracle_fail = if check_only {
        0
    } else {
        oracle(run.path(), &mut log)
    };
    writeln!(log,"SUMMARY unique={} checks_ok={checks_ok} patched={patched} validated={success} failures={failures} oracle_failures={oracle_fail} core_changed={}",seen.len(),fs::read("crates/garagekit-core/src/formats/patch.rs").unwrap()!=patch).unwrap();
    for (r, n) in reasons {
        writeln!(log, "REASON count={n} {r}").unwrap();
    }
}
