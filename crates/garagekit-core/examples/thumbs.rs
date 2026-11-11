//! Dev check for texture decoding: `cargo run --release --example thumbs -- <folder> <out dir> [max files]`
//! decodes the largest texture of every non-escrowed .ytd under <folder> (at most 512 px on its long side) to a PNG.
use std::path::{Path, PathBuf};

use garagekit_core::formats::{GraphicsMode, Resource, decode_rgba, is_escrow, parse_ytd, pick_mip};

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("ytd")) {
            out.push(p);
        }
    }
}

fn thumb(path: &Path, out_dir: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if is_escrow(&bytes) {
        return Err("escrow".into());
    }
    let res = Resource::from_bytes(&bytes, GraphicsMode::Load).map_err(|e| e.to_string())?;
    let ytd = parse_ytd(&res).map_err(|e| e.to_string())?;
    let tex = ytd
        .dictionary
        .textures
        .iter()
        .max_by_key(|t| t.width as u32 * t.height as u32)
        .ok_or("no textures")?;
    let mip = pick_mip(tex, 512);
    let (w, h, rgba) = decode_rgba(&res, tex, mip).map_err(|e| e.to_string())?;
    let stem = path.file_stem().unwrap().to_string_lossy();
    let tag = if ytd.gen9 { "g9" } else { "g8" };
    let png = out_dir.join(format!("{tag}_{stem}_{}.png", tex.name_or_empty().replace(['/', '\\', ':'], "_")));
    let mut enc = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(&png).map_err(|e| e.to_string())?), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut wr| wr.write_image_data(&rgba)).map_err(|e| e.to_string())?;
    Ok(format!(
        "{tag} {} {}x{} mip{mip} ({} of {}) -> {}",
        tex.format.friendly_name(),
        w,
        h,
        tex.name_or_empty(),
        ytd.dictionary.textures.len(),
        png.display()
    ))
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(folder), Some(out)) = (args.next(), args.next()) else {
        eprintln!("usage: thumbs <folder> <out dir> [max files]");
        std::process::exit(2);
    };
    let max: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(usize::MAX);
    std::fs::create_dir_all(&out).unwrap();
    let mut files = Vec::new();
    collect(Path::new(&folder), &mut files);
    files.sort();
    let (mut ok, mut failed) = (0, 0);
    for f in files.iter().take(max) {
        match thumb(f, Path::new(&out)) {
            Ok(s) => {
                ok += 1;
                println!("{}: {s}", f.display());
            }
            Err(e) => {
                failed += 1;
                println!("{}: {e}", f.display());
            }
        }
    }
    println!("{ok} decoded, {failed} skipped/failed");
}
