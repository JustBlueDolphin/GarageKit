//! Pack manager example: `pack <scan root> <out dir> [--dry-run] [--split N] <resource>...`
//! The pack set is named after `<out dir>`'s last folder and written next to it.
use garagekit_meta::{checks::Level, pack, workspace::Workspace};
use std::{env, io, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let usage = "usage: pack <scan root> <out dir> [--dry-run] [--split N] <resource name>...";
    let root = PathBuf::from(args.next().ok_or(usage)?);
    let out = PathBuf::from(args.next().ok_or(usage)?);
    let rest: Vec<_> = args.collect();
    let dry = rest.iter().any(|a| a == "--dry-run");
    let split: usize = rest.iter().position(|a| a == "--split").and_then(|i| rest.get(i + 1)).and_then(|n| n.parse().ok()).unwrap_or(1);
    let skip: Vec<usize> = rest.iter().position(|a| a == "--split").map(|i| vec![i, i + 1]).unwrap_or_default();
    let names: Vec<_> = rest.iter().enumerate().filter(|(i, a)| a.as_str() != "--dry-run" && !skip.contains(i)).map(|(_, a)| a).collect();
    if names.is_empty() {
        return Err(usage.into());
    }
    let ws = Workspace::load(&root);
    println!(
        "Scanned {} resources and {} cars.",
        ws.resources.len(),
        ws.vehicles.len()
    );
    let mut indices = Vec::new();
    for name in names {
        let found: Vec<_> = ws
            .resources
            .iter()
            .enumerate()
            .filter(|(_, r)| r.name.eq_ignore_ascii_case(name))
            .map(|(i, _)| i)
            .collect();
        if found.len() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "Resource {name} matched {} folders; use a unique resource name.",
                    found.len()
                ),
            )
            .into());
        }
        indices.push(found[0]);
    }
    let name = out
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("carpack");
    let set = pack::plan(&ws, &indices, name, split);
    for i in &set.issues {
        println!("{:?}: {}", i.level, i.text);
    }
    for p in &set.packs {
        println!("{}: {} cars, {} copies, {} generated files", p.name, p.cars.len(), p.copies.len(), p.metas.len() + p.binaries.len());
    }
    let count = |l: Level| set.issues.iter().filter(|i| i.level == l).count();
    println!("{} errors, {} warnings, {} notes.", count(Level::Error), count(Level::Warning), count(Level::Info));
    if dry {
        println!("Dry run: no files written.");
    } else {
        let parent = out.parent().unwrap_or(std::path::Path::new("."));
        for dir in pack::apply(&set, parent)? {
            println!("Wrote {}", dir.display());
        }
    }
    Ok(())
}
