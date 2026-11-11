mod common;
// Real-data destructive testing on temporary copies only. Run with --release.
use garagekit_core::formats::{self, AssetKind, GraphicsMode, Resource};
use garagekit_livery::*;
use garagekit_meta::{checks, workspace::Workspace};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    hash::{Hash, Hasher},
    io::Write,
    path::{Path, PathBuf},
};
fn files(p: &Path) -> BTreeMap<PathBuf, u64> {
    fn walk(p: &Path, o: &mut BTreeMap<PathBuf, u64>) {
        for e in fs::read_dir(p).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, o)
            } else {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                fs::read(&p).unwrap().hash(&mut h);
                o.insert(p, h.finish());
            }
        }
    }
    let mut o = BTreeMap::new();
    walk(p, &mut o);
    o
}
fn issues(w: &Workspace, model: &str) -> BTreeSet<String> {
    w.vehicles
        .iter()
        .filter(|v| v.model == model)
        .flat_map(|v| checks::vehicle_issues(w, v))
        .filter(|i| i.level != checks::Level::Info)
        .map(|mut i| {
            for resource in &w.resources {
                let root = resource.root.to_string_lossy();
                i.text = i
                    .text
                    .replace(root.as_ref(), "<resource>")
                    .replace(&root.replace('\\', "/"), "<resource>");
            }
            format!(
                "{:?}:{}",
                i.level,
                i.text
                    .split_once(".meta")
                    .map(|(_, s)| s)
                    .unwrap_or(&i.text)
            )
        })
        .collect()
}
fn stats(b: &[u8]) -> serde_json::Value {
    strip_names(serde_json::to_value(formats::stats_from_bytes(String::new(), AssetKind::Yft, b)).unwrap())
}
/// The template's stats as the maker should leave them: the replaced texture at `writable_size`.
fn written_stats(source: &[u8], texture: &str) -> serde_json::Value {
    let mut v = serde_json::to_value(formats::stats_from_bytes(String::new(), AssetKind::Yft, source)).unwrap();
    expect_written_size(&mut v, source, texture);
    strip_names(v)
}
/// Set the replaced texture's size fields in a stats/oracle line of the template to what the
/// maker writes (`writable_size`); unchanged for ordinary templates.
fn expect_written_size(v: &mut serde_json::Value, source: &[u8], texture: &str) {
    let res = Resource::from_bytes(source, GraphicsMode::Load).unwrap();
    let infos = formats::yft_textures(&res).unwrap();
    if let Some(t) = infos.iter().find(|t| t.name_or_empty().eq_ignore_ascii_case(texture))
        && let Some((w, h, mips)) = formats::writable_size(t)
        && (w, h, mips) != (t.width as u32, t.height as u32, t.mips)
    {
        let slot = w as u64 * t.format.bits_per_pixel().unwrap() as u64 / 8 * h as u64;
        let bytes: u64 = (0..mips).map(|l| slot >> (2 * l)).sum();
        for e in v["embedded_textures"].as_array_mut().into_iter().flatten() {
            if e["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(texture)) {
                e["width"] = w.into();
                e["height"] = h.into();
                e["mips"] = mips.into();
                e["data_bytes"] = bytes.into();
            }
        }
    }
}
fn strip_names(mut v: serde_json::Value) -> serde_json::Value {
    v.as_object_mut().unwrap().remove("name");
    if let Some(ts) = v["embedded_textures"].as_array_mut() {
        for t in ts {
            t.as_object_mut().unwrap().remove("name");
        }
    }
    v
}
fn main() {
    let root = std::env::temp_dir().join("gk_mass");
    fs::create_dir_all(&root).unwrap();
    let run = tempfile::Builder::new()
        .prefix("livery-")
        .tempdir_in(&root)
        .unwrap();
    let args: Vec<_> = std::env::args().collect();
    let shard = args
        .iter()
        .position(|a| a == "--shard")
        .map(|i| args[i + 1].parse::<usize>().unwrap());
    let recheck = args.iter().any(|a| a == "--recheck-failures");
    let failed: BTreeSet<String> = if recheck {
        (0..4)
            .flat_map(|n| {
                fs::read_to_string(root.join(format!("matrix-report-{n}.txt")))
                    .unwrap()
                    .lines()
                    .filter_map(|line| {
                        line.strip_prefix("FAIL car=")
                            .and_then(|s| s.split_once(" scenario="))
                            .map(|(m, _)| m.to_string())
                    })
                    .collect::<Vec<_>>()
            })
            .collect()
    } else {
        BTreeSet::new()
    };
    let logpath = root.join(shard.map(|s| format!("matrix-report-{s}.txt")).unwrap_or(
        if recheck {
            "matrix-recheck-report.txt".into()
        } else {
            "livery-report.txt".into()
        },
    ));
    let mut log = fs::File::create(&logpath).unwrap();
    let mut ws = Workspace::load(Path::new(&std::env::var("GARAGEKIT_TEST_SERVER").expect("set GARAGEKIT_TEST_SERVER to a FiveM resources folder")));
    if recheck {
        ws.vehicles.retain(|v| failed.contains(&v.model));
    }
    let cars = list_cars(&ws);
    writeln!(
        log,
        "resources={} vehicles={} livery_cars={}",
        ws.resources.len(),
        ws.vehicles.len(),
        cars.len()
    )
    .unwrap();
    let mut art = Vec::new();
    for (n, (w, h)) in [(1000, 700), (4097, 13), (1, 1)].into_iter().enumerate() {
        let p = run.path().join(format!("art{n}.png"));
        image::RgbaImage::from_fn(w, h, |x, y| {
            image::Rgba([
                210,
                50,
                90,
                if (x / 17 + y / 17) % 3 == 0 { 0 } else { 255 },
            ])
        })
        .save(&p)
        .unwrap();
        art.push(p);
    }
    let jpg = run.path().join("art.jpg");
    image::RgbImage::from_pixel(113, 79, image::Rgb([210, 50, 90]))
        .save(&jpg)
        .unwrap();
    art.push(jpg);
    let psd = run.path().join("art.psd");
    let mut b = b"8BPS".to_vec();
    b.extend(1u16.to_be_bytes());
    b.extend([0; 6]);
    b.extend(4u16.to_be_bytes());
    b.extend(1u32.to_be_bytes());
    b.extend(1u32.to_be_bytes());
    b.extend(8u16.to_be_bytes());
    b.extend(3u16.to_be_bytes());
    for _ in 0..3 {
        b.extend(0u32.to_be_bytes());
    }
    b.extend(0u16.to_be_bytes());
    b.extend([210, 50, 90, 255]);
    fs::write(&psd, b).unwrap();
    art.push(psd);
    if !std::env::args().any(|a| a == "--matrix-only") {
        common::cheap(&ws, &cars, &art[3], &root);
    }
    if std::env::args().any(|a| a == "--cheap-only") {
        return;
    }
    let oracle = run.path().join("oracle");
    fs::create_dir(&oracle).unwrap();
    let mut pairs = Vec::new();
    let (mut jobs, mut failures, mut eligible, mut generated, mut rejected) = (0, 0, 0, 0, 0);
    let mut represented = BTreeSet::new();
    let mut selected = 0;
    for (ci, car) in cars.iter().enumerate() {
        let Some(ti) = car
            .liveries
            .iter()
            .position(|l| !l.escrowed && l.file.is_some() && !l.textures.is_empty())
        else {
            continue;
        };
        eligible += 1;
        let mut reasons = Vec::new();
        if represented.insert(ws.vehicles[car.car_index].res) {
            reasons.push("resource");
        }
        for l in car.liveries.iter().filter(|l| !l.escrowed) {
            if let Some(f) = l.file {
                let path = ws.file_path(f);
                if Resource::from_bytes(&fs::read(&path).unwrap(), GraphicsMode::Skip)
                    .is_ok_and(|r| AssetKind::Yft.is_gen9_version(r.header.version))
                {
                    reasons.push("gen9");
                }
                if f.res != ws.vehicles[car.car_index].res || f.res != car.kit.res {
                    reasons.push("split");
                }
            }
            if l.textures
                .first()
                .is_some_and(|t| t.format != formats::TextureFormat::Dxt5)
            {
                reasons.push("format");
            }
            if l.textures.first().is_some_and(|t| {
                !t.width.is_power_of_two()
                    || !t.height.is_power_of_two()
                    || (t.mips == 0 || t.mips as u32 > (t.width.max(t.height) as u32).ilog2() + 1)
            }) {
                reasons.push("layout");
            }
        }
        if recheck {
            reasons.push("recheck");
        }
        if reasons.is_empty() {
            continue;
        }
        if shard.is_some_and(|s| {
            ci % 4 != s || (args.iter().any(|a| a == "--skip-first-two") && ci < 2)
        }) {
            continue;
        }
        reasons.sort();
        reasons.dedup();
        selected += 1;
        writeln!(
            log,
            "SELECT car={} resource={} reasons={reasons:?}",
            car.model_name,
            ws.resources[ws.vehicles[car.car_index].res].root.display()
        )
        .unwrap();
        for scenario in 0..4 {
            let case = run.path().join(format!("case{ci}"));
            fs::create_dir_all(&case).unwrap();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(
                || -> std::result::Result<(), String> {
                    let mut ids = BTreeSet::from([ws.vehicles[car.car_index].res, car.kit.res]);
                    for l in &car.liveries {
                        if let Some(f) = l.file {
                            ids.insert(f.res);
                        }
                    }
                    if scenario == 0 || fs::read_dir(&case).unwrap().next().is_none() {
                        for id in ids {
                            let r = &ws.resources[id];
                            let dest = case.join(format!("r{id}"));
                            for f in &r.files {
                                let p = dest.join(&f.rel);
                                fs::create_dir_all(p.parent().unwrap())
                                    .map_err(|e| e.to_string())?;
                                fs::copy(r.root.join(&f.rel), p).map_err(|e| e.to_string())?;
                            }
                        }
                    }
                    let mut local = Workspace::load(&case);
                    local.vehicles.retain(|v| v.model == car.model_name);
                    let c = list_cars(&local)
                        .into_iter()
                        .find(|c| {
                            c.model_name == car.model_name
                                && c.liveries
                                    .iter()
                                    .any(|l| l.model_name == car.liveries[ti].model_name)
                        })
                        .ok_or("copied car missing")?;
                    let ti = c
                        .liveries
                        .iter()
                        .position(|l| l.model_name == car.liveries[ti].model_name)
                        .unwrap();
                    let texture = c.liveries[ti].textures[0].name_or_empty().to_string();
                    let source = fs::read(local.file_path(c.liveries[ti].file.unwrap())).unwrap();
                    let baseline = issues(&local, &c.model_name);
                    let items = vec![
                        Item {
                            image_path: art[(ci + scenario) % art.len()].clone(),
                            save_as: if scenario == 2 {
                                SaveAs::Replace {
                                    existing_livery: ti,
                                }
                            } else {
                                SaveAs::New {
                                    model_name: if scenario == 1 {
                                        format!("gkmass_{ci}")
                                    } else {
                                        String::new()
                                    },
                                }
                            },
                            shop_name: "Mass artwork".into(),
                            label: None,
                        },
                        Item {
                            image_path: art[(ci + scenario + 1) % art.len()].clone(),
                            save_as: if scenario == 2 {
                                SaveAs::New {
                                    model_name: String::new(),
                                }
                            } else {
                                SaveAs::Replace {
                                    existing_livery: ti,
                                }
                            },
                            shop_name: "Mass replace".into(),
                            label: None,
                        },
                    ];
                    let mut job = Job {
                        workspace: &local,
                        car: c.clone(),
                        template_livery: ti,
                        template_texture: texture,
                        items,
                        output: if scenario >= 2 {
                            Output::NewFolder(case.join("output"))
                        } else {
                            Output::IntoResource
                        },
                        save_dds: scenario % 2 == 1,
                    };
                    let valid = check(&job);
                    if !valid.is_ok() {
                        return Err(format!("check: {valid:?}"));
                    }
                    // Negative validation is read-only and must explain its refusal.
                    let original = job.items.clone();
                    job.items[0].image_path = case.join("missing.png");
                    let ck = check(&job);
                    assert!(!ck.is_ok());
                    rejected += 1;
                    job.items = original.clone();
                    job.items[0].save_as = SaveAs::New {
                        model_name: c.liveries[ti].model_name.clone(),
                    };
                    assert!(!check(&job).is_ok());
                    rejected += 1;
                    job.items = original;
                    let old = job.car.liveries[ti].escrowed;
                    job.car.liveries[ti].escrowed = true;
                    assert!(!check(&job).is_ok());
                    rejected += 1;
                    job.car.liveries[ti].escrowed = old;
                    let before = files(&case);
                    let report = make(&job, &mut |_, _| {}).map_err(|e| e.to_string())?;
                    jobs += 1;
                    let output = match &job.output {
                        Output::IntoResource => case.clone(),
                        Output::NewFolder(p) => p.clone(),
                    };
                    let after = Workspace::load(&output);
                    let new = issues(&after, &c.model_name);
                    let extra: Vec<_> = new.difference(&baseline).collect();
                    if !extra.is_empty() {
                        writeln!(
                            log,
                            "ISSUES {} scenario {} {:?}",
                            c.model_name, scenario, extra
                        )
                        .unwrap();
                    }
                    let targets = check(&job); // stale metadata may now reject; pre-write names below come from first validation.
                    drop(targets);
                    for (item, status) in job.items.iter().zip(valid.items) {
                        let name = status.model_name.unwrap();
                        let v = after
                            .vehicles
                            .iter()
                            .find(|v| v.model == c.model_name)
                            .ok_or("output car missing")?;
                        let part = v
                            .mods
                            .iter()
                            .find(|m| {
                                m.model_name == name
                                    && m.mod_type.as_deref() == Some("VMT_LIVERY_MOD")
                            })
                            .ok_or("new livery missing")?;
                        let f = part.file.ok_or("stream missing")?;
                        let label = part.label.as_deref().unwrap_or("");
                        if after.labels.get(label).unwrap_or(label) != item.shop_name {
                            return Err(format!("label unresolved: {label}"));
                        }
                        let path = after.file_path(f);
                        let bytes = fs::read(&path).unwrap();
                        if stats(&bytes) != written_stats(&source, &job.template_texture) {
                            return Err(format!("model stats changed: {}", path.display()));
                        }
                        let a = Resource::from_bytes(&source, GraphicsMode::Load).unwrap();
                        let b = Resource::from_bytes(&bytes, GraphicsMode::Load).unwrap();
                        let ats = formats::yft_textures(&a).unwrap();
                        let bts = formats::yft_textures(&b).unwrap();
                        for (index, (at, bt)) in ats.iter().zip(&bts).enumerate() {
                            let (_, _, pixels) =
                                formats::decode_rgba(&b, bt, 0).map_err(|e| e.to_string())?;
                            if at.name_or_empty() == job.template_texture {
                                let mut expected = imaging::resize(
                                    &imaging::load(&item.image_path).unwrap(),
                                    bt.width as u32,
                                    bt.height as u32,
                                );
                                for p in expected.pixels_mut() {
                                    match at.format {
                                        formats::TextureFormat::A8 => {
                                            p[0] = 255;
                                            p[1] = 255;
                                            p[2] = 255;
                                        }
                                        formats::TextureFormat::L8 => {
                                            let l = ((p[0] as u32 * 77
                                                + p[1] as u32 * 150
                                                + p[2] as u32 * 29)
                                                >> 8)
                                                as u8;
                                            *p = image::Rgba([l, l, l, 255]);
                                        }
                                        formats::TextureFormat::X8R8G8B8 => p[3] = 255,
                                        _ => {}
                                    }
                                }
                                let mut sum = 0u64;
                                let mut n = 0;
                                for (got, want) in pixels.chunks_exact(4).zip(expected.pixels()) {
                                    for ch in 0..4 {
                                        if ch == 3 || want[3] > 32 {
                                            sum += (got[ch] as i32 - want[ch] as i32).unsigned_abs()
                                                as u64;
                                            n += 1;
                                        }
                                    }
                                }
                                if sum as f64 / n as f64 > 28.0 {
                                    return Err(format!(
                                        "artwork mismatch texture {index}: MAE {}",
                                        sum as f64 / n as f64
                                    ));
                                }
                            } else {
                                for mip in 0..at.mips {
                                    if formats::decode_rgba(&a, at, mip).unwrap()
                                        != formats::decode_rgba(&b, bt, mip).unwrap()
                                    {
                                        return Err("other texture changed".into());
                                    }
                                }
                            }
                        }
                        let stem = format!("{ci}-{scenario}-{}", generated);
                        let op = oracle.join(format!("{stem}.yft"));
                        let tp = oracle.join(format!("{stem}-template.yft"));
                        fs::write(&op, bytes).unwrap();
                        fs::write(&tp, &source).unwrap();
                        pairs.push((op, tp, job.template_texture.clone()));
                        generated += 1;
                    }
                    for p in &report.written {
                        if p.extension().is_some_and(|s| s == "dds")
                            && p.parent()
                                == Some(
                                    report
                                        .instructions_path
                                        .parent()
                                        .unwrap()
                                        .join("dds")
                                        .as_path(),
                                )
                        {
                            let bytes = fs::read(p).unwrap();
                            assert_eq!(&bytes[..4], b"DDS ");
                            assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 124);
                            assert_eq!(u32::from_le_bytes(bytes[76..80].try_into().unwrap()), 32);
                            let t = &job.car.liveries[ti].textures[0];
                            let (tw, th, tm) = formats::writable_size(t).unwrap();
                            let u = |offset: usize| {
                                u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
                            };
                            assert_eq!((u(16), u(12), u(28)), (tw, th, tm as u32));
                            let mut length = if &bytes[84..88] == b"DX10" { 148 } else { 128 };
                            for mip in 0..tm {
                                let (w, h) = (
                                    (tw as usize >> mip).max(1),
                                    (th as usize >> mip).max(1),
                                );
                                let bpp = if u(84) == 0 {
                                    u(88) as usize
                                } else {
                                    t.format.bits_per_pixel().unwrap() as usize
                                };
                                length += if t.format.is_block_compressed() {
                                    w.div_ceil(4) * h.div_ceil(4) * bpp * 2
                                } else {
                                    w * h * bpp / 8
                                };
                            }
                            assert_eq!(bytes.len(), length);
                            imaging::load(p).unwrap();
                        }
                    }
                    if matches!(job.output, Output::IntoResource) {
                        let after = files(&case);
                        for (p, hash) in &before {
                            if after.get(p) != Some(hash) {
                                assert!(report.written.contains(p), "unreported changed file");
                                let content = fs::read(&p).unwrap();
                                drop(content);
                                assert!(
                                    report.backups.iter().any(|b| {
                                        let rel = p.file_name().unwrap().to_string_lossy();
                                        b.file_name().unwrap() == format!("{rel}.bak").as_str()
                                    }),
                                    "backup missing"
                                );
                            }
                        }
                    }
                    let previous = job.output.clone();
                    job.output = Output::NewFolder(case.clone());
                    assert!(!check(&job).is_ok());
                    rejected += 1;
                    job.output = previous;
                    if matches!(job.output, Output::IntoResource) {
                        for p in &report.written {
                            if before.contains_key(p) {
                                let mut restored = false;
                                for (id, r) in ws.resources.iter().enumerate() {
                                    if let Ok(rel) = p.strip_prefix(case.join(format!("r{id}"))) {
                                        fs::copy(r.root.join(rel), p).unwrap();
                                        restored = true;
                                        break;
                                    }
                                }
                                assert!(restored);
                            } else {
                                fs::remove_file(p).unwrap();
                            }
                        }
                        for p in &report.backups {
                            fs::remove_file(p).unwrap();
                        }
                    } else {
                        fs::remove_dir_all(case.join("output")).unwrap();
                    }
                    Ok(())
                },
            ))
            .unwrap_or_else(|panic| {
                Err(panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or("test assertion panicked".into()))
            });
            if let Err(e) = result {
                failures += 1;
                writeln!(log, "FAIL car={} scenario={scenario}: {e}", car.model_name).unwrap();
                fs::remove_dir_all(&case).unwrap();
                fs::create_dir(&case).unwrap();
            }
            if scenario == 3 {
                fs::remove_dir_all(&case).unwrap();
            }
            log.flush().unwrap();
            eprintln!(
                "livery car {ci}/{} scenario {scenario}, jobs={jobs} failures={failures}",
                cars.len()
            );
        }
    }
    let exe = std::env::var("GARAGEKIT_CODEWALKER_ORACLE").expect("set GARAGEKIT_CODEWALKER_ORACLE to the CodeWalker oracle.exe");
    let out = run.path().join("oracle.jsonl");
    let status = std::process::Command::new(exe)
        .arg(&oracle)
        .arg(&out)
        .status()
        .unwrap();
    assert!(status.success());
    let lines: BTreeMap<_, _> = fs::read_to_string(out)
        .unwrap()
        .lines()
        .map(|s| {
            let v: serde_json::Value = serde_json::from_str(s).unwrap();
            (v["path"].as_str().unwrap().to_string(), v)
        })
        .collect();
    let mut oracle_fail = 0;
    for (p, t, texture) in pairs {
        let key = |p: &Path| p.to_string_lossy().replace('\\', "/").to_lowercase();
        let a = &lines[&key(&p)];
        let mut b = lines[&key(&t)].clone();
        expect_written_size(&mut b, &fs::read(&t).unwrap(), &texture);
        let b = &b;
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
        if a["status"] != "ok" || normalize(a) != normalize(b) {
            oracle_fail += 1;
            writeln!(log, "ORACLE FAIL {}: {} vs {}", p.display(), a, b).unwrap();
        }
    }
    writeln!(log,"SUMMARY selected={selected} eligible={eligible} jobs={jobs} generated={generated} negative_checks={rejected} failures={failures} oracle_failures={oracle_fail}").unwrap();
    eprintln!("report {}", logpath.display());
    eprintln!("SUMMARY jobs={jobs} generated={generated} failures={failures} oracle_failures={oracle_fail}");
    if failures > 0 || oracle_fail > 0 {
        std::process::exit(1);
    }
}
