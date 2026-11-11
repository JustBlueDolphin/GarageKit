//! Pack manager example: `pack <scan root> <out dir> [--dry-run] <resource>...`
use garagekit_meta::{checks::Level, pack, workspace::Workspace};
use std::{env, io, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = env::args().skip(1);
    let usage = "usage: pack <scan root> <out dir> [--dry-run] <resource name>...";
    let root = PathBuf::from(args.next().ok_or(usage)?);
    let out = PathBuf::from(args.next().ok_or(usage)?);
    let rest: Vec<_> = args.collect();
    let dry = rest.iter().any(|a| a == "--dry-run");
    let names: Vec<_> = rest.iter().filter(|a| a.as_str() != "--dry-run").collect();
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
    let p = pack::plan(&ws, &indices, name);
    for i in &p.issues {
        println!("{:?}: {}", i.level, i.text);
    }
    println!(
        "{} copies, {} meta files; {} errors, {} warnings, {} notes.",
        p.copies.len(),
        p.metas.len(),
        p.issues.iter().filter(|i| i.level == Level::Error).count(),
        p.issues
            .iter()
            .filter(|i| i.level == Level::Warning)
            .count(),
        p.issues.iter().filter(|i| i.level == Level::Info).count()
    );
    if dry {
        println!("Dry run: no files written.");
    } else {
        pack::apply(&p, &out)?;
        println!("Wrote {}", out.display());
    }
    Ok(())
}
