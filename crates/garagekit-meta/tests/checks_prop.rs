//! Property tests for checks.rs: the glob matcher against a reference, and the issue list against
//! ground truth from generated resource trees.

mod common;

use common::*;
use garagekit_meta::checks::{Level, fivem_match, resource_issues, vehicle_issues};
use garagekit_meta::manifest::normalize_rel;
use garagekit_meta::workspace::Workspace;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::Instant;

// ---- the matcher -------------------------------------------------------------------------

/// The original backtracking matcher, kept as the oracle: obviously right, hopelessly slow.
fn ref_wild(p: &[u8], s: &[u8]) -> bool {
    match p {
        [] => s.is_empty(),
        [b'*', b'*', rest @ ..] => (0..=s.len()).any(|i| ref_wild(rest, &s[i..])) || rest.strip_prefix(b"/").is_some_and(|r| ref_wild(r, s)),
        [b'*', rest @ ..] => (0..=s.len()).take_while(|&i| i == 0 || s[i - 1] != b'/').any(|i| ref_wild(rest, &s[i..])),
        [b'?', rest @ ..] => s.first().is_some_and(|&c| c != b'/') && ref_wild(rest, &s[1..]),
        [c, rest @ ..] => s.first() == Some(c) && ref_wild(rest, &s[1..]),
    }
}

/// Independent normaliser: peel prefixes until none applies.
fn ref_normalize(p: &str) -> String {
    let mut p = p.trim().replace('\\', "/");
    while let Some(r) = p.strip_prefix('/').or_else(|| p.strip_prefix("./")).or_else(|| p.strip_prefix(' ')) {
        p = r.to_string();
    }
    p
}

fn ref_match(pattern: &str, path: &str) -> bool {
    let p = ref_normalize(pattern);
    if !p.contains(['*', '?']) {
        return p.eq_ignore_ascii_case(path);
    }
    ref_wild(p.as_bytes(), path.as_bytes())
}

fn all_strings(alphabet: &[char], max_len: usize) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut layer = vec![String::new()];
    for _ in 0..max_len {
        layer = layer.iter().flat_map(|s| alphabet.iter().map(move |c| format!("{s}{c}"))).collect();
        out.extend(layer.iter().cloned());
    }
    out
}

#[test]
fn matcher_agrees_with_reference_on_every_small_case() {
    let patterns = all_strings(&['a', 'b', 'A', '/', '*', '?', '.'], 4);
    let paths = all_strings(&['a', 'b', 'A', '/', '.'], 5);
    let mut n = 0;
    for p in &patterns {
        for s in &paths {
            assert_eq!(fivem_match(p, s), ref_match(p, s), "pattern {p:?} path {s:?}");
            n += 1;
        }
    }
    eprintln!("{n} exhaustive matcher cases");
}

#[test]
fn matcher_agrees_with_reference_on_random_longer_cases() {
    let mut rng = Rng::new(seed() ^ 0x77);
    let pat_alpha = ["a", "b", "/", "*", "**", "?", ".", "/**/", "*.meta", "data/", "\\", "./", "x"];
    let path_alpha = ["a", "b", "/", ".", "data/", ".meta", "data", "x", "A"];
    let n = env_usize("GK_FUZZ_N", 150_000);
    for _ in 0..n {
        let p: String = (0..rng.below(9)).map(|_| *rng.pick(&pat_alpha)).collect();
        let s: String = (0..rng.below(12)).map(|_| *rng.pick(&path_alpha)).collect();
        assert_eq!(fivem_match(&p, &s), ref_match(&p, &s), "pattern {p:?} path {s:?}");
    }
}

#[test]
fn matcher_known_fivem_cases() {
    assert!(fivem_match("data/**/*.meta", "data/vehicles.meta"), "** also matches zero folders");
    assert!(fivem_match("**/*.meta", "a/b/c.meta"));
    assert!(fivem_match("**", "a/b/c"));
    assert!(fivem_match("stream/**", "stream/x/y.yft"));
    assert!(!fivem_match("stream/*", "stream/x/y.yft"));
    assert!(fivem_match("a/?/c", "a/b/c") && !fivem_match("a/?/c", "a//c"));
    assert!(fivem_match("/./Data//x.meta".replace("//", "/").as_str(), "data/x.meta"), "leading /./ is stripped");
    assert!(fivem_match("a/b.meta", "A/B.META"), "plain paths are case-insensitive");
    assert!(!fivem_match("a/*.meta", "A/B.meta"), "wildcard paths are case-sensitive");
}

#[test]
fn normalize_rel_is_idempotent_and_strips_all_prefixes() {
    for p in ["/./x", "./././x", "/./../x", ".//x", " /x", "\\.\\x", "..\\x", "x/./y", "./", "/", ".", "", "C:\\x\\y", "//server/share"] {
        let n = normalize_rel(p);
        assert_eq!(normalize_rel(&n), n, "{p:?} -> {n:?}");
        assert!(!n.starts_with('/') && !n.starts_with("./") && !n.contains('\\'), "{p:?} -> {n:?}");
        assert_eq!(n, ref_normalize(p), "{p:?}");
    }
    let mut rng = Rng::new(seed() ^ 0x78);
    let alpha = ["/", "./", "\\", ".", "a", " ", ".."];
    for _ in 0..50_000 {
        let p: String = (0..rng.below(10)).map(|_| *rng.pick(&alpha)).collect();
        let n = normalize_rel(&p);
        assert_eq!(normalize_rel(&n), n, "{p:?}");
        assert_eq!(n, ref_normalize(&p), "{p:?}");
    }
}

#[test]
fn matcher_survives_hostile_patterns() {
    let long_path = "a/".repeat(60) + "b.meta";
    let t = Instant::now();
    // Backtracking bombs: many stars against a path that almost matches.
    for p in ["*a".repeat(40) + "b", "**/".repeat(60) + "z", "*?".repeat(80) + "z", "a*".repeat(100) + "!"] {
        assert!(!fivem_match(&p, &long_path), "{p}");
        assert!(!fivem_match(&p, &"a".repeat(250)), "{p}");
    }
    // A megabyte of literals / wildcards must not recurse itself off the stack.
    for p in ["a".repeat(1_000_000), "*".repeat(1_000_000), "?".repeat(1_000_000), "**/".repeat(300_000)] {
        let _ = fivem_match(&p, &long_path);
    }
    let el = t.elapsed();
    assert!(el < limit() * 3, "hostile patterns took {el:?}");
}

// ---- the issue list ----------------------------------------------------------------------

struct Tree {
    /// Spawn names (lowercase) whose .yft sits under some discovered resource's root `stream/`.
    streamed: HashSet<String>,
    /// Every spawn name defined in a vehicles.meta.
    all: HashSet<String>,
}

fn put(root: &Path, rel: &str, content: &[u8]) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

/// A random scan root: resources in categories, cars whose .yft lands in all kinds of places, only
/// some of which FiveM would stream. Ground truth is recorded as it is built.
fn build(root: &Path, rng: &mut Rng) -> Tree {
    let mut t = Tree { streamed: HashSet::new(), all: HashSet::new() };
    let names = ["adder", "Zentorno", "mycar", "car_01", "weird name", "ünï", "a.b", "X"];
    for r in 0..1 + rng.below(4) {
        let cat = if rng.chance(50) { "[cars]/" } else { "" };
        let res = format!("{cat}res{r}");
        put(root, &format!("{res}/fxmanifest.lua"), b"files { 'data/*.meta' }\ndata_file 'VEHICLE_METADATA_FILE' 'data/vehicles.meta'");
        let models: Vec<&str> = (0..1 + rng.below(3)).map(|_| *rng.pick(&names)).collect();
        let items: String = models.iter().map(|m| format!("<Item><modelName> {m} </modelName><handlingId>H</handlingId></Item>")).collect();
        put(root, &format!("{res}/data/vehicles.meta"), format!("<CVehicleModelInfo__InitDataList><InitDatas>{items}</InitDatas></CVehicleModelInfo__InitDataList>").as_bytes());
        for m in &models {
            t.all.insert(m.to_ascii_lowercase());
            let file = if rng.chance(30) { format!("{}.yft", m.to_ascii_uppercase()) } else { format!("{m}.yft") };
            // (relative location inside the resource, does FiveM stream it?)
            let places: [(String, bool); 9] = [
                (format!("stream/{file}"), true),
                (format!("stream/a/b/c/{file}"), true),
                (format!("Stream/{file}"), true),
                (format!("stream/target/{file}"), true),
                (format!("stream/node_modules/.git/{file}"), true),
                (format!("backup/stream/{file}"), false),
                (format!("data/{file}"), false),
                (format!("nested/fxmanifest.lua\0nested/stream/{file}"), false), // a resource inside a resource
                (format!("{file}.txt"), false),
            ];
            for _ in 0..rng.below(3) {
                let (place, streamed) = rng.pick(&places).clone();
                for part in place.split('\0') {
                    put(root, &format!("{res}/{part}"), b"RSC7");
                }
                if streamed {
                    t.streamed.insert(m.to_ascii_lowercase());
                }
            }
        }
    }
    t
}

fn fingerprint(ws: &Workspace) -> Vec<String> {
    let mut out = Vec::new();
    for v in &ws.vehicles {
        for i in vehicle_issues(ws, v) {
            out.push(format!("{}|{:?}|{}", v.key, i.level, i.text));
        }
    }
    for r in &ws.resources {
        for i in resource_issues(r) {
            out.push(format!("{}|{:?}|{}", r.name, i.level, i.text));
        }
    }
    out
}

fn run_issue_props(n: usize) {
    let mut rng = Rng::new(seed() ^ 0x99);
    for case in 0..n {
        let d = tempfile::tempdir().unwrap();
        let tree = build(d.path(), &mut rng);
        let ws = Workspace::load(d.path());
        let again = Workspace::load(d.path());
        assert_eq!(fingerprint(&ws), fingerprint(&again), "case {case}: issues differ between two loads of the same folder");
        assert_eq!(ws.vehicles.iter().map(|v| (&v.key, v.res)).collect::<Vec<_>>(), again.vehicles.iter().map(|v| (&v.key, v.res)).collect::<Vec<_>>(), "case {case}: car order");
        for v in &ws.vehicles {
            let issues = vehicle_issues(&ws, v);
            assert!(issues.windows(2).all(|w| w[0].level <= w[1].level), "case {case}: {} not sorted by level: {:?}", v.key, issues.iter().map(|i| i.level).collect::<Vec<_>>());
            assert!(issues.iter().all(|i| !i.text.trim().is_empty()));
            let claims_missing = issues.iter().any(|i| i.level == Level::Error && i.text.contains("isn't in any resource's stream folder"));
            let streamed = tree.streamed.contains(&v.key);
            assert!(tree.all.contains(&v.key));
            assert_eq!(v.files.yft.is_some(), streamed, "case {case}: {} yft found={} but really streamed={streamed}", v.key, v.files.yft.is_some());
            assert_eq!(claims_missing, !streamed, "case {case}: {} claims_missing={claims_missing} streamed={streamed}\n{:?}", v.key, issues);
        }
        // Every model in a meta became a car (the same name in two resources is two entries).
        let defined: HashSet<&str> = ws.vehicles.iter().map(|v| v.key.as_str()).collect();
        assert_eq!(defined.len(), tree.all.len(), "case {case}");
    }
}

#[test]
fn issues_are_deterministic_sorted_and_truthful_about_stream() {
    run_issue_props(env_usize("GK_FUZZ_N", 40).min(120));
}

#[test]
#[ignore = "long run"]
fn issues_property_long() {
    run_issue_props(env_usize("GK_FUZZ_N", 1_500));
}
