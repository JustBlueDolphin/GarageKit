//! Compare our stats against CodeWalker oracle JSONL: `cargo run --release --example oracle_diff -- oracle.jsonl`
use std::path::Path;

use garagekit_core::read_stats;
use rayon::prelude::*;
use serde_json::Value;

fn main() {
    let file = std::env::args().nth(1).expect("usage: oracle_diff <oracle.jsonl>");
    let text = std::fs::read_to_string(file).unwrap();
    let lines: Vec<Value> = text.lines().filter(|l| !l.trim().is_empty()).map(|l| serde_json::from_str(l).unwrap()).collect();
    let bad: Vec<String> = lines
        .par_iter()
        .filter_map(|want| {
            let path = want["path"].as_str()?;
            let got = serde_json::to_value(read_stats(Path::new(path))?).unwrap();
            // Error messages differ between tools; only the status must agree.
            let (mut g, mut w) = (got.clone(), want.clone());
            if w["status"] == "error" {
                g.as_object_mut()?.remove("error");
                w.as_object_mut()?.remove("error");
            }
            (g != w).then(|| format!("{path}\n  want {w}\n  got  {g}"))
        })
        .collect();
    for b in bad.iter().take(20) {
        println!("{b}");
    }
    println!("{} files, {} mismatches", lines.len(), bad.len());
    std::process::exit(if bad.is_empty() { 0 } else { 1 });
}
