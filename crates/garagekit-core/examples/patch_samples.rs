//! Patch a sample of real livery .yft files with a generated image and check the results.
//! `cargo run --release --example patch_samples -- ROOT_DIR OUT_DIR [per_layout]`
//! Reads the originals only; writes `OUT_DIR/plain/*.yft`, `OUT_DIR/renamed/*.yft` and a few PNGs.
use std::collections::BTreeMap;
use std::path::PathBuf;

use garagekit_core::formats::{GraphicsMode, Resource, decode_rgba, replace_texture, yft_textures};
use garagekit_core::{AssetKind, stats_from_bytes};
use rayon::prelude::*;
use serde_json::Value;

/// Gradient background, text-like stripes, a half-transparent band and a transparent corner.
fn test_image(w: u32, h: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let stripe = (y * 24 / h) % 3 == 1 && (x * 64 / w) % 5 < 3 && fx > 0.15 && fx < 0.85;
            let a = if fx < 0.12 && fy < 0.12 { 0 } else if (0.9..0.95).contains(&fy) { 128 } else { 255 };
            let px = if stripe { [250, 250, 250, a] } else { [(fx * 255.0) as u8, (fy * 200.0) as u8, (255.0 - fx * 200.0) as u8, a] };
            v.extend(px);
        }
    }
    v
}

fn main() {
    let mut args = std::env::args().skip(1);
    let root = args.next().expect("root dir");
    let out = PathBuf::from(args.next().expect("out dir"));
    let per: usize = args.next().map_or(2, |s| s.parse().unwrap());
    let mut paths = Vec::new();
    let mut stack = vec![PathBuf::from(root)];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            let name = p.file_name().unwrap().to_string_lossy().to_lowercase();
            if p.is_dir() {
                stack.push(p);
            } else if name.ends_with(".yft") && name.contains("liv") {
                paths.push(p);
            }
        }
    }
    paths.sort();
    let stats: Vec<Value> = paths
        .par_iter()
        .filter_map(|p| garagekit_core::read_stats(p).map(|s| serde_json::to_value(s).unwrap()))
        .collect();
    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for v in stats {
        let path = v["path"].as_str().unwrap();
        // read_stats lowercases the path; find the real one again
        if v["status"] != "ok" {
            continue;
        }
        let tex = v["embedded_textures"].as_array().unwrap();
        let Some(t) = tex.iter().max_by_key(|t| t["data_bytes"].as_u64()) else { continue };
        let key = format!(
            "gen9={} {}x{} {} mips{} extra{} arr{} cloth{}",
            v["gen9"], t["width"], t["height"], t["format"], t["mips"], tex.len() - 1, v["drawable_array"], v["has_cloth_drawable"]
        );
        let g = groups.entry(key).or_default();
        let cap = if v["gen9"] == true { usize::MAX } else { per };
        if g.len() < cap {
            g.push(path.to_string());
        }
    }
    let files: Vec<(String, String)> = groups.iter().flat_map(|(k, v)| v.iter().map(move |p| (k.clone(), p.clone()))).collect();
    println!("{} layouts, {} files", groups.len(), files.len());
    for d in ["orig", "plain", "renamed", "short"] {
        std::fs::create_dir_all(out.join(d)).unwrap();
    }

    let results: Vec<String> = files
        .par_iter()
        .enumerate()
        .map(|(n, (layout, path))| {
            let bytes = std::fs::read(path).unwrap();
            std::fs::write(out.join("orig").join(format!("{n:03}_{}", std::path::Path::new(path).file_name().unwrap().to_string_lossy())), &bytes).unwrap();
            let res = Resource::from_bytes(&bytes, GraphicsMode::Load).unwrap();
            let texs = yft_textures(&res).unwrap();
            let t = texs.iter().max_by_key(|t| t.data_bytes).unwrap();
            let (w, h, name) = (t.width as u32, t.height as u32, t.name_or_empty().to_string());
            let img = test_image(w, h);
            let stem = std::path::Path::new(path).file_stem().unwrap().to_string_lossy().to_string();
            let mut line = format!("{n:3} [{layout}] {stem}:");
            for (dir, rename) in [("plain", false), ("renamed", true), ("short", true)] {
                let started = std::time::Instant::now();
                let (new_tex, new_frag) = if dir == "short" { ("liv_5", "pack:/liv_5") } else { ("car_livery_5", "pack:/car_livery_5") };
                let r = replace_texture(&bytes, &name, &img, w, h, rename.then_some(new_tex), rename.then_some(new_frag));
                match r {
                    Err(e) => line += &format!("\n      {dir}: REFUSED {e}"),
                    Ok(new) => {
                        std::fs::write(out.join(dir).join(format!("{n:03}_{stem}.yft")), &new).unwrap();
                        // Independent re-read.
                        let r2 = Resource::from_bytes(&new, GraphicsMode::Load).unwrap();
                        let t2s = yft_textures(&r2).unwrap();
                        assert_eq!(t2s.len(), texs.len());
                        let want = if rename { new_tex } else { name.as_str() };
                        let mut same_others = 0;
                        for (a, b) in texs.iter().zip(&t2s) {
                            if a.name_or_empty().eq_ignore_ascii_case(&name) {
                                // pixel check
                                let (_, _, dec) = decode_rgba(&r2, b, 0).unwrap();
                                let mae: f64 = img.iter().zip(&dec).map(|(&p, &q)| (p as f64 - q as f64).abs()).sum::<f64>() / img.len() as f64;
                                assert!(b.name_or_empty() == want, "name {:?}", b.name_or_empty());
                                line += &format!("\n      {dir}: ok in {:?}, {} -> {} bytes, mean abs err {mae:.2}", started.elapsed(), bytes.len(), new.len());
                                if n % 7 == 0 && dir == "plain" {
                                    // pick the mip nearest 512
                                    let m = garagekit_core::formats::pick_mip(b, 512);
                                    let (mw, mh, d) = decode_rgba(&r2, b, m).unwrap();
                                    let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(out.join(format!("{n:03}_{stem}.png"))).unwrap()), mw, mh);
                                    enc.set_color(png::ColorType::Rgba);
                                    enc.set_depth(png::BitDepth::Eight);
                                    enc.write_header().unwrap().write_image_data(&d).unwrap();
                                }
                            } else {
                                assert_eq!(a.name_or_empty(), b.name_or_empty());
                                let (da, db) = (decode_rgba(&res, a, 0), decode_rgba(&r2, b, 0));
                                assert_eq!(da.is_ok(), db.is_ok());
                                if let (Ok(da), Ok(db)) = (da, db) {
                                    assert!(da == db, "other texture {:?} changed", a.name_or_empty());
                                }
                                same_others += 1;
                            }
                        }
                        if !rename {
                            let kind = AssetKind::Yft;
                            let (a, b) = (stats_from_bytes(String::new(), kind, &bytes), stats_from_bytes(String::new(), kind, &new));
                            assert_eq!(serde_json::to_string(&a).unwrap(), serde_json::to_string(&b).unwrap(), "stats changed");
                        }
                        line += &format!("; {same_others} other textures identical");
                    }
                }
            }
            line
        })
        .collect();
    for r in &results {
        println!("{r}");
    }
}
