// Real-data check for templates with unusual legacy mip layouts (2056, 4000, 6000 px).
// Every such embedded texture under GARAGEKIT_TEST_SERVER (read only) is rewritten at
// `writable_size` into a temp folder, then CodeWalker (GARAGEKIT_CODEWALKER_ORACLE --dds) exports
// it again: its size, mip count and pixel bytes must equal what GarageKit encoded.
// Run with --release.
use garagekit_core::formats::{self, GraphicsMode, Resource};
use std::{fs, path::{Path, PathBuf}, process::Command};

fn yfts(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() && !ft.is_symlink() {
            yfts(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("yft")) {
            out.push(p);
        }
    }
}

/// A test card: gradients, a grid and soft alpha, so every mip has detail.
fn image(w: u32, h: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let grid = if (x / 64 + y / 64) % 2 == 0 { 40 } else { 0 };
            v.extend_from_slice(&[(x * 255 / w) as u8, (y * 255 / h) as u8, (128 + grid) as u8, (255 - (x * 64 / w)) as u8]);
        }
    }
    v
}

fn main() {
    let server = std::env::var("GARAGEKIT_TEST_SERVER").expect("set GARAGEKIT_TEST_SERVER");
    let oracle = std::env::var("GARAGEKIT_CODEWALKER_ORACLE").expect("set GARAGEKIT_CODEWALKER_ORACLE");
    let tmp = tempfile::tempdir().unwrap();
    let mut files = Vec::new();
    yfts(Path::new(&server), &mut files);
    let (mut odd, mut written, mut refused, mut cw_ok, mut failures) = (0, 0, 0, 0, 0);
    for (i, path) in files.iter().enumerate() {
        let Ok(bytes) = fs::read(path) else { continue };
        if formats::is_escrow(&bytes) {
            continue;
        }
        let Ok(res) = Resource::from_bytes(&bytes, GraphicsMode::Load) else { continue };
        let Ok(textures) = formats::yft_textures(&res) else { continue };
        for t in textures {
            let own = (t.width as u32, t.height as u32, t.mips);
            let Some(size) = formats::writable_size(&t) else {
                if t.gen9_format.is_none() && t.mips > 0 && t.data_ptr != 0 {
                    refused += 1;
                    println!("REFUSED {} {} {}x{} mips={}", path.display(), t.name_or_empty(), t.width, t.height, t.mips);
                }
                continue;
            };
            if size == own {
                continue;
            }
            odd += 1;
            let (w, h, mips) = size;
            let rgba = image(w, h);
            let out = match formats::replace_texture(&bytes, t.name_or_empty(), &rgba, w, h, None, None) {
                Ok(o) => o,
                Err(e) => {
                    failures += 1;
                    println!("FAIL write {} {}: {e}", path.display(), t.name_or_empty());
                    continue;
                }
            };
            written += 1;
            let case = tmp.path().join(format!("case{i}_{odd}"));
            fs::create_dir_all(&case).unwrap();
            let yft = case.join(path.file_name().unwrap());
            fs::write(&yft, &out).unwrap();
            let dds_dir = case.join("dds");
            let run = Command::new(&oracle).arg("--dds").arg(&yft).arg(&dds_dir).output().expect("run oracle");
            let dds = dds_dir.join(format!("{}.dds", t.name_or_empty()));
            let verdict = if !run.status.success() {
                format!("CodeWalker could not open it: {}", String::from_utf8_lossy(&run.stderr).trim())
            } else if let Ok(d) = fs::read(&dds) {
                let u32_at = |o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap());
                let (dh, dw, dm) = (u32_at(12), u32_at(16), u32_at(28).max(1));
                let data = &d[if &d[84..88] == b"DX10" { 148 } else { 128 }..];
                let expected = formats::encode_texture(&rgba, w, h, t.format, mips).unwrap();
                if (dw, dh, dm) != (w, h, mips as u32) {
                    format!("CodeWalker sees {dw}x{dh} with {dm} mips, expected {w}x{h} with {mips}")
                } else if data != expected.as_slice() {
                    format!("CodeWalker's pixel data differs ({} bytes vs {} expected)", data.len(), expected.len())
                } else {
                    String::new()
                }
            } else {
                "CodeWalker exported no texture with that name".into()
            };
            if verdict.is_empty() {
                cw_ok += 1;
                println!("OK   {}x{} mips={} -> {w}x{h} mips={mips}  {}", own.0, own.1, own.2, path.display());
            } else {
                failures += 1;
                println!("FAIL {} {}: {verdict}", path.display(), t.name_or_empty());
            }
        }
    }
    println!("SUMMARY yft_files={} odd_textures={odd} written={written} codewalker_identical={cw_ok} refused={refused} failures={failures}", files.len());
    // A regression that refuses or loses cases must not pass quietly: `--min-cases N` is the
    // number of odd textures the server is known to have (38 on the reference server).
    let args: Vec<String> = std::env::args().collect();
    let min_cases: usize = args.iter().position(|a| a == "--min-cases").and_then(|i| args.get(i + 1)).and_then(|n| n.parse().ok()).unwrap_or(1);
    if failures > 0 || refused > 0 || cw_ok < min_cases {
        println!("FAILED: needed {min_cases} CodeWalker-identical cases and no refusals");
        std::process::exit(1);
    }
}
