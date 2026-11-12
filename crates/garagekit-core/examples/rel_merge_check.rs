//! Real-data guard for audio `.rel` merging. All `*.dat151.rel`, `*.dat54.rel` and `*.dat10.rel`
//! files under a folder (read only) are merged into one file per type, in a temp folder; files that
//! define an object differently from an earlier one are left out, as the pack manager would refuse
//! them. CodeWalker (GARAGEKIT_CODEWALKER_ORACLE --relitems) must then read every item of every
//! merged input with identical XML, and the same container names and reference hashes.
//! usage: rel_merge_check <folder>    (run with --release)
use garagekit_core::formats::rel;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() && !ft.is_symlink() {
            walk(&p, out);
        } else {
            let n = p.file_name().unwrap().to_string_lossy().to_ascii_lowercase();
            if [".dat151.rel", ".dat54.rel", ".dat10.rel"].iter().any(|s| n.ends_with(s)) {
                out.push(p);
            }
        }
    }
}

#[derive(Default)]
struct View {
    names: BTreeSet<String>,
    refs: BTreeMap<String, usize>,
    packs: BTreeMap<String, usize>,
    items: BTreeMap<String, String>,
}

fn view(oracle: &str, file: &Path) -> Option<View> {
    let out = Command::new(oracle).arg("--relitems").arg(file).output().expect("run oracle");
    if !out.status.success() {
        return None;
    }
    let mut v = View::default();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.splitn(2, '\t');
        let (tag, rest) = (parts.next().unwrap_or(""), parts.next().unwrap_or("").to_string());
        match tag {
            "NAME" => {
                v.names.insert(rest);
            }
            "REF" => *v.refs.entry(rest).or_default() += 1,
            "PACK" => *v.packs.entry(rest).or_default() += 1,
            "ITEM" => {
                let (hash, body) = rest.split_once('\t').unwrap();
                v.items.insert(hash.to_string(), body.to_string());
            }
            _ => {}
        }
    }
    Some(v)
}

fn main() {
    let root = std::env::args().nth(1).expect("usage: rel_merge_check <folder>");
    let oracle = std::env::var("GARAGEKIT_CODEWALKER_ORACLE").expect("set GARAGEKIT_CODEWALKER_ORACLE");
    let mut files = Vec::new();
    walk(Path::new(&root), &mut files);
    let tmp_dir = std::env::temp_dir().join(format!("gk_rel_merge_{}", std::process::id()));
    fs::create_dir_all(&tmp_dir).unwrap();
    let mut failures = 0;
    for kind in rel::MERGEABLE {
        // Byte-identical copies of one file (the same sound in several resources) count once.
        let mut seen = HashSet::new();
        let mut inputs: Vec<(String, rel::RelFile, PathBuf)> = Vec::new();
        let mut unreadable = 0;
        for p in &files {
            let b = fs::read(p).unwrap();
            let Ok(f) = rel::parse(&b) else { continue };
            if f.kind != kind || !seen.insert(b) {
                continue;
            }
            if view(&oracle, p).is_none() {
                unreadable += 1;
            } else {
                inputs.push((p.display().to_string(), f, p.clone()));
            }
        }
        if inputs.is_empty() {
            continue;
        }
        let pairs: Vec<_> = inputs.iter().map(|(l, f, _)| (l.clone(), f.clone())).collect();
        let groups = rel::group(&pairs);
        let (mut items_in, mut items_out, mut dupes, mut bad, mut bad_tables) = (0, 0, 0, Vec::new(), 0);
        for (g, members) in groups.iter().enumerate() {
            let part: Vec<_> = members.iter().map(|&i| pairs[i].clone()).collect();
            let (merged, report) = rel::merge(&part).unwrap();
            let out = tmp_dir.join(format!("merged{g}.dat{kind}.rel"));
            fs::write(&out, rel::write(&merged)).unwrap();
            let Some(m) = view(&oracle, &out) else {
                println!("dat{kind} group {g}: CodeWalker cannot read the merged file");
                failures += 1;
                continue;
            };
            let (mut want_refs, mut want_packs, mut want_names) = (BTreeMap::new(), BTreeMap::new(), BTreeSet::new());
            for &i in members {
                let p = &inputs[i].2;
                let v = view(&oracle, p).unwrap();
                for (k, n) in v.refs {
                    *want_refs.entry(k).or_insert(0) += n;
                }
                for (k, n) in v.packs {
                    *want_packs.entry(k).or_insert(0) += n;
                }
                want_names.extend(v.names);
                for (hash, body) in &v.items {
                    if m.items.get(hash) != Some(body) {
                        bad.push(format!("{} item {hash}", p.display()));
                    }
                }
                items_in += inputs[i].1.items.len();
            }
            items_out += merged.items.len();
            dupes += report.identical_duplicates;
            if m.refs != want_refs || m.packs != want_packs || m.names != want_names || m.items.len() != merged.items.iter().map(|i| i.hash).collect::<HashSet<_>>().len() {
                println!("  dat{kind} group {g}: refs={} packs={} names={} cw_items={} our_items={} unique_hashes={}", m.refs == want_refs, m.packs == want_packs, m.names == want_names, m.items.len(), merged.items.len(), merged.items.iter().map(|i| i.hash).collect::<HashSet<_>>().len());
                bad_tables += 1;
            }
        }
        println!(
            "dat{kind}: {} files ({unreadable} more that CodeWalker cannot read alone) -> {} merged files; {items_in} items -> {items_out} ({dupes} identical duplicates); CodeWalker item mismatches={}, groups with table mismatches={bad_tables}",
            inputs.len(), groups.len(), bad.len()
        );
        for b in bad.iter().take(10) {
            println!("  MISMATCH {b}");
        }
        if !bad.is_empty() || bad_tables > 0 {
            failures += 1;
        }
    }
    let _ = fs::remove_dir_all(&tmp_dir);
    println!("SUMMARY failures={failures}");
    if failures > 0 {
        std::process::exit(1);
    }
}
