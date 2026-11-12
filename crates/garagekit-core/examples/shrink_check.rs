//! Real-data guard for `formats::shrink`: every livery `.yft` under a folder (read only) whose
//! graphics memory is over FiveM's 16 MiB is shrunk into a temp folder, then CodeWalker
//! (GARAGEKIT_CODEWALKER_ORACLE --dds) must open it and export every texture with the size, mip
//! count and pixel bytes GarageKit wrote. Run with --release.
//! usage: shrink_check <folder> [--min-cases N]
use garagekit_core::formats::{self, GraphicsMode, Resource, shrink};
use std::{fs, path::Path, process::Command};

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() && !ft.is_symlink() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("yft")) && p.to_string_lossy().to_lowercase().contains("livery") {
            out.push(p);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let root = args.get(1).expect("usage: shrink_check <folder> [--min-cases N]");
    let min_cases: usize = args.iter().position(|a| a == "--min-cases").and_then(|i| args.get(i + 1)).and_then(|n| n.parse().ok()).unwrap_or(1);
    let oracle = std::env::var("GARAGEKIT_CODEWALKER_ORACLE").expect("set GARAGEKIT_CODEWALKER_ORACLE");
    let tmp = std::env::temp_dir().join(format!("gk_shrink_{}", std::process::id()));
    let mut files = Vec::new();
    walk(Path::new(root), &mut files);
    let (mut cases, mut ok, mut refused, mut failures, mut lossless) = (0, 0, 0, 0, 0);
    let mut sizes = std::collections::BTreeMap::new();
    for (i, path) in files.iter().enumerate() {
        let Ok(bytes) = fs::read(path) else { continue };
        if formats::is_escrow(&bytes) || shrink::graphics_memory(&bytes).map_or(true, |g| g <= shrink::FIVEM_LIMIT) {
            continue;
        }
        cases += 1;
        let (out, report) = match shrink::shrink_textures(&bytes, shrink::FIVEM_LIMIT) {
            Ok(r) => r,
            Err(e) => {
                refused += 1;
                println!("REFUSED {}: {e}", path.display());
                continue;
            }
        };
        *sizes.entry((report.old_graphics >> 20, report.new_graphics >> 20)).or_insert(0) += 1;
        let case = tmp.join(format!("case{i}"));
        fs::create_dir_all(&case).unwrap();
        let yft = case.join(path.file_name().unwrap());
        fs::write(&yft, &out).unwrap();
        let dds_dir = case.join("dds");
        let run = Command::new(&oracle).arg("--dds").arg(&yft).arg(&dds_dir).output().expect("run oracle");
        let res = Resource::from_bytes(&out, GraphicsMode::Load).unwrap();
        let gfx = res.graphics.as_deref().unwrap();
        let mut verdict = String::new();
        if !run.status.success() {
            verdict = format!("CodeWalker could not open it: {}", String::from_utf8_lossy(&run.stderr).lines().next().unwrap_or(""));
        } else {
            for t in formats::yft_textures(&res).unwrap() {
                let Ok(d) = fs::read(dds_dir.join(format!("{}.dds", t.name_or_empty()))) else {
                    verdict = format!("CodeWalker exported no {}", t.name_or_empty());
                    break;
                };
                let u32_at = |o: usize| u32::from_le_bytes(d[o..o + 4].try_into().unwrap());
                let (dh, dw, dm) = (u32_at(12), u32_at(16), u32_at(28).max(1));
                let payload = &d[if &d[84..88] == b"DX10" { 148 } else { 128 }..];
                if (dw, dh, dm) != (t.width as u32, t.height as u32, t.mips as u32) {
                    verdict = format!("{}: CodeWalker sees {dw}x{dh} m{dm}, header says {}x{} m{}", t.name_or_empty(), t.width, t.height, t.mips);
                    break;
                }
                if t.data_ptr >= 0x6000_0000 {
                    let ours = &gfx[(t.data_ptr - 0x6000_0000) as usize..][..t.data_bytes as usize];
                    if payload != ours {
                        verdict = format!("{}: CodeWalker's pixels differ ({} vs {} bytes)", t.name_or_empty(), payload.len(), ours.len());
                        break;
                    }
                }
            }
        }
        let was_lossless = report.resized.iter().all(|r| (r.1.0 as f64 / r.2.0 as f64).log2().fract() == 0.0 && r.1.0.is_power_of_two());
        if verdict.is_empty() {
            ok += 1;
            if was_lossless {
                lossless += 1;
            }
            if ok <= 3 {
                println!("OK {} {} MiB -> {} MiB {:?}", path.display(), report.old_graphics >> 20, report.new_graphics >> 20, report.resized);
            }
        } else {
            failures += 1;
            println!("FAIL {}: {verdict}", path.display());
        }
        let _ = fs::remove_dir_all(&case);
    }
    let _ = fs::remove_dir_all(&tmp);
    println!("SUMMARY livery_files={} oversized={cases} shrunk_and_codewalker_identical={ok} (kept own mip levels: {lossless}) refused={refused} failures={failures} sizes_MiB(old,new)={sizes:?}", files.len());
    if failures > 0 || refused > 0 || ok < min_cases {
        println!("FAILED: needed {min_cases} CodeWalker-identical cases, no refusals and no failures");
        std::process::exit(1);
    }
}
