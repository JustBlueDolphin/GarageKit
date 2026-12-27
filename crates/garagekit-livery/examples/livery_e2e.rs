//! Run with: cargo run -p garagekit-livery --example livery_e2e -- [resource-folder]
//! The source resource is read only; all edits occur in a temporary directory.
use garagekit_core::formats::{self, GraphicsMode, Resource};
use garagekit_livery::*;
use garagekit_meta::{checks, workspace::Workspace};
use std::{
    fs,
    path::{Path, PathBuf},
};
fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        if e.file_type()?.is_symlink() {
            continue;
        }
        if e.file_type()?.is_dir() {
            copy_tree(&e.path(), &dst.join(e.file_name()))?;
        } else {
            fs::copy(e.path(), dst.join(e.file_name()))?;
        }
    }
    Ok(())
}
fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let source = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var("GARAGEKIT_TEST_LIVERY_CAR").expect(
                "usage: <car resource with YFT liveries> (or set GARAGEKIT_TEST_LIVERY_CAR)",
            ))
        });
    let tmp = tempfile::tempdir()?;
    let input = tmp.path().join("input");
    copy_tree(&source, &input)?;
    println!("Read-only source: {}", source.display());
    println!("Temporary fixture: {}", tmp.path().display());
    let ws = Workspace::load(&input);
    let originals: Vec<_> = ws
        .resources
        .iter()
        .flat_map(|r| {
            r.files.iter().map(|f| {
                let p = r.root.join(&f.rel);
                (p.clone(), fs::read(p).unwrap())
            })
        })
        .collect();
    let cars = list_cars(&ws);
    let car = cars
        .into_iter()
        .find(|c| {
            c.liveries
                .iter()
                .any(|l| !l.escrowed && !l.textures.is_empty())
        })
        .ok_or("No readable YFT livery found; pass a resource folder containing one")?;
    let template = car
        .liveries
        .iter()
        .position(|l| !l.escrowed && !l.textures.is_empty())
        .unwrap();
    let texture = car.liveries[template].textures[0]
        .name_or_empty()
        .to_string();
    let baseline: Vec<_> = checks::vehicle_issues(&ws, &ws.vehicles[car.car_index])
        .into_iter()
        .map(|i| i.text)
        .collect();
    let naming = naming::Naming::for_car(&ws, &car, template);
    let new_name = naming.model_name();
    let mut images = Vec::new();
    for (i, color) in [[220, 40, 80, 255], [32, 200, 96, 255]]
        .into_iter()
        .enumerate()
    {
        let p = tmp.path().join(format!("art{i}.png"));
        image::RgbaImage::from_pixel(32, 24, image::Rgba(color)).save(&p)?;
        images.push(p);
    }
    for mode in [false, true] {
        let output = tmp.path().join("export");
        let mut job = Job {
            workspace: &ws,
            car: car.clone(),
            template_livery: template,
            template_texture: texture.clone(),
            items: vec![
                Item {
                    image_path: images[0].clone(),
                    save_as: SaveAs::New {
                        model_name: new_name.clone(),
                    },
                    shop_name: "GarageKit New".into(),
                    label: Some("GARAGEKIT_E2E_NEW".into()),
                },
                Item {
                    image_path: images[1].clone(),
                    save_as: SaveAs::Replace {
                        existing_livery: template,
                    },
                    shop_name: "GarageKit Replacement".into(),
                    label: None,
                },
            ],
            output: if mode {
                Output::IntoResource
            } else {
                Output::NewFolder(output.clone())
            },
            save_dds: true,
        };
        if !mode {
            // Empty destinations are valid. The export must never touch the source.
            fs::create_dir(&output)?;
            if let Some(label) = &car.liveries[template].label {
                job.items[1].label = Some(label.clone());
                assert!(
                    !check(&job).is_ok(),
                    "a replacement must not reuse a registered shop key"
                );
                job.items[1].label = None;
            }
            let mut shared = Workspace::load(&input);
            let mut other = shared.vehicles[car.car_index].clone();
            other.model = "second_vehicle".to_owned();
            shared.vehicles.push(other);
            let shared_job = Job {
                workspace: &shared,
                car: car.clone(),
                template_livery: template,
                template_texture: texture.clone(),
                items: job.items.clone(),
                output: Output::IntoResource,
                save_dds: false,
            };
            assert!(
                !check(&shared_job).is_ok(),
                "shared stream files cannot be replaced"
            );
            println!("Verified an empty destination, shared file rejection and label ownership");
        }
        let validation = check(&job);
        assert!(validation.is_ok(), "{validation:?}");
        let report = make(&job, &mut |p, s| println!("{:.0}% {s}", p * 100.))?;
        let scan = Workspace::load(if mode { &input } else { &output });
        let v = scan
            .vehicles
            .iter()
            .find(|v| v.model == car.model_name)
            .ok_or("Output car missing")?;
        for (name, expected) in [
            (&new_name, [220u8, 40, 80, 255]),
            (&car.liveries[template].model_name, [32u8, 200, 96, 255]),
        ] {
            let m = v
                .mods
                .iter()
                .find(|m| m.model_name == *name)
                .ok_or("Mod kit entry missing")?;
            let file = m.file.ok_or("Livery not streamed")?;
            assert!(scan.file_path(file).exists());
            let label = m.label.as_deref().unwrap();
            let actual = scan.labels.get(label).unwrap_or(label);
            assert!(actual.starts_with("GarageKit"), "Unresolved label {actual}");
            let bytes = fs::read(scan.file_path(file))?;
            let r = Resource::from_bytes(&bytes, GraphicsMode::Load)?;
            let ts = formats::yft_textures(&r)?;
            let t = ts
                .iter()
                .find(|t| t.name_or_empty() == name.as_str())
                .or_else(|| ts.iter().find(|t| t.name_or_empty() == texture))
                .ok_or("Replaced texture missing")?;
            let (_, _, pixels) = formats::decode_rgba(&r, t, 0)?;
            let error: f64 = pixels
                .chunks_exact(4)
                .map(|p| {
                    (0..4)
                        .map(|c| (p[c] as f64 - expected[c] as f64).abs())
                        .sum::<f64>()
                })
                .sum::<f64>()
                / pixels.len() as f64;
            assert!(error < 12., "Decoded artwork differs: mean error {error}");
            println!(
                "Verified {name}: streamed, kit, label, decoded artwork (mean error {error:.2})"
            );
        }
        let new_issues: Vec<_> = checks::vehicle_issues(&scan, v)
            .into_iter()
            .filter(|i| !baseline.contains(&i.text))
            .collect();
        assert!(new_issues.is_empty(), "New car issues: {new_issues:?}");
        if mode {
            assert!(report.backups.len() >= 2);
            let receipt = report
                .instructions_path
                .parent()
                .unwrap()
                .join("RESTORE.txt");
            let guide = fs::read_to_string(receipt)?;
            assert!(guide.contains("Completed."));
            let mut removed = 0;
            for p in report.written.iter().filter(|p| {
                p.starts_with(&input) && !p.starts_with(report.instructions_path.parent().unwrap())
            }) {
                if !originals.iter().any(|(path, _)| path == p) {
                    assert!(guide.contains(&format!("REMOVE new file {}", p.display())));
                    fs::remove_file(p)?;
                    removed += 1;
                }
            }
            assert_eq!(removed, 1);
            for b in &report.backups {
                assert!(b.exists());
                let rel =
                    b.strip_prefix(report.instructions_path.parent().unwrap().join("backups"))?;
                let original = input.join(rel.to_string_lossy().strip_suffix(".bak").unwrap());
                let bytes = &originals
                    .iter()
                    .find(|(p, _)| *p == original)
                    .ok_or("Backup did not match an original file")?
                    .1;
                assert_eq!(
                    &fs::read(b)?,
                    bytes,
                    "Backup must preserve the original bytes"
                );
                assert!(guide.contains(&format!("RESTORE {}", original.display())));
                assert!(guide.contains(&format!("FROM {}", b.display())));
                fs::copy(b, &original)?;
            }
            let restored = Workspace::load(&input);
            assert_eq!(
                restored
                    .resources
                    .iter()
                    .map(|r| r.files.len())
                    .sum::<usize>(),
                originals.len()
            );
            for (p, bytes) in &originals {
                assert_eq!(&fs::read(p)?, bytes, "Undo did not restore {}", p.display());
            }
            println!("Verified complete undo including newly added models");
        } else {
            assert!(
                !check(&job).is_ok(),
                "An existing output folder must be refused"
            );
            assert!(make(&job, &mut |_, _| {}).is_err());
            for (p, bytes) in &originals {
                assert_eq!(&fs::read(p)?, bytes, "Export changed its source");
            }
        }
        println!(
            "PASS {}: {} written, {} backups; no new vehicle issues",
            if mode { "IntoResource" } else { "NewFolder" },
            report.written.len(),
            report.backups.len()
        );
    }
    println!("PASS - verified both output modes on a disposable copy.");
    Ok(())
}
