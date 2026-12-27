//! Seeded mutation fuzzing of the meta, manifest and label readers.
//!
//! Real files (see `common::corpus`) are mangled in the ways files from the wild get mangled,
//! then every reader must: not panic, not overflow the stack, finish inside the time budget, hand
//! out byte spans that are valid `&text[span]` slices, and give parse errors a line number.
//!
//! `cargo test -p garagekit-meta --test fuzz` runs a modest count; the `#[ignore]` ones run tens
//! of thousands: `cargo test --release -p garagekit-meta --test fuzz -- --ignored --nocapture`.
//! Override with GK_FUZZ_N / GK_FUZZ_SEED / GK_FUZZ_CORPUS; GK_FUZZ_TRACE=<file> records the case
//! in flight (useful when a stack overflow kills the process).

mod common;

use common::*;
use garagekit_meta::checks::{fivem_match, resource_issues, vehicle_issues};
use garagekit_meta::workspace::Workspace;
use garagekit_meta::labels::{self, LabelIndex};
use garagekit_meta::manifest;
use garagekit_meta::metas::{self, MetaFile};
use garagekit_meta::resource::{FileKind, ResFile, Resource};
use garagekit_meta::xml;
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Xml,
    Lua,
}

const XML_TOKENS: &[&str] = &[
    "<!--", "-->", "--", "<![CDATA[", "]]>", "<?xml version=\"1.0\"?>", "<?xml", "&", "&#", "&#x;", "&#xZZ;", "&amp;", "&bogus;", "<", ">", "</", "/>", "\"", "'", "=",
    "<!DOCTYPE x [<!ENTITY a \"b\">]>", "&a;", "\u{0}", "<Item>", "</Item>", "<Item/>", "<a b=1>", "</a>", "<![CDATA[ <Item> ]]>", "<!-- <Item> -->", "\u{feff}",
    "<modelName>", "</modelName>", "<Kits>", "</Kits>", " value=\"", "<a:b>", "<?pi ?>", "<!x>",
];
const LUA_TOKENS: &[&str] = &[
    "[[", "]]", "[=[", "]=]", "--[==[", "]==]", "--[[", "--", "'", "\"", "\\", "\\\n", "{", "}", "(", ")", ",", ";", "data_file", "files", "file", "data_file 'X' '../../x'",
    " 'C:\\abs\\x.meta' ", " '/etc/passwd' ", " '\\\\server\\share\\x' ", " '..\\..\\x' ", "**", "*", "?", "[ab]", "{a,b}", "\n", "\r\n", "\r", "AddTextEntry(", "AddTextEntryByHash(",
    "GetHashKey(", "`", "0x", ".. ", "'a' .. 'b'", "\u{feff}", "\u{0}", "\\z", "\\x41", "\\065", "data_file(", "files {{{{{{{{", "}}}}}}}}",
];

fn find_all(d: &[u8], needle: u8) -> Vec<usize> {
    d.iter().enumerate().filter(|&(_, &b)| b == needle).map(|(i, _)| i).collect()
}

fn splice(d: &mut Vec<u8>, at: usize, bytes: &[u8]) {
    let at = at.min(d.len());
    d.splice(at..at, bytes.iter().copied());
}

/// One random damage step; `log` collects what was done so a failure can be reproduced by reading it.
fn mutate(rng: &mut Rng, mut d: Vec<u8>, kind: Kind, log: &mut Vec<String>) -> Vec<u8> {
    for _ in 0..1 + rng.below(3) {
        let len = d.len();
        match rng.below(18) {
            0 => {
                let at = rng.below(len + 1);
                d.truncate(at);
                log.push(format!("truncate@{at}"));
            }
            1 if len > 0 => {
                let a = rng.below(len);
                let b = (a + 1 + rng.below(2000)).min(len);
                d.drain(a..b);
                log.push(format!("drop {a}..{b}"));
            }
            2 if len > 0 => {
                let a = rng.below(len);
                let b = (a + 1 + rng.below(4000)).min(len);
                let chunk = d[a..b].to_vec();
                let n = 1 + rng.below(60);
                let rep: Vec<u8> = chunk.iter().copied().cycle().take(chunk.len() * n).collect();
                splice(&mut d, b, &rep);
                log.push(format!("dup {a}..{b} x{n}"));
            }
            3 if len > 4 => {
                let (a, b) = (rng.below(len / 2), len / 2 + rng.below(len / 2));
                let (la, lb) = (rng.below(300).min(b - a), rng.below(300).min(len - b));
                let (x, y) = (d[a..a + la].to_vec(), d[b..b + lb].to_vec());
                let mut out = d[..a].to_vec();
                out.extend(&y);
                out.extend(&d[a + la..b]);
                out.extend(&x);
                out.extend(&d[b + lb..]);
                d = out;
                log.push(format!("swap {a}+{la} <-> {b}+{lb}"));
            }
            4 | 5 => {
                let toks = if kind == Kind::Xml { XML_TOKENS } else { LUA_TOKENS };
                let t = *rng.pick(toks);
                let at = rng.below(len + 1);
                splice(&mut d, at, t.as_bytes());
                log.push(format!("insert {t:?}@{at}"));
            }
            6 if len > 0 => {
                for _ in 0..1 + rng.below(8) {
                    let at = rng.below(len);
                    d[at] = *rng.pick(&[0xFF, 0xFE, 0xC0, 0x80, 0xE2, 0xF0, 0x00, b'<', b'>', b'&', b'\'', b'"', b'[', b']', b'-']);
                }
                log.push("byte-flips".into());
            }
            7 => {
                let how = rng.below(5);
                let text = String::from_utf8_lossy(&d).into_owned();
                d = match how {
                    0 => [&[0xEF, 0xBB, 0xBF][..], &d].concat(),
                    1 | 2 => {
                        let le = how == 1;
                        let mut o = if rng.chance(80) { if le { vec![0xFF, 0xFE] } else { vec![0xFE, 0xFF] } } else { vec![] };
                        for u in text.encode_utf16() {
                            o.extend(if le { u.to_le_bytes() } else { u.to_be_bytes() });
                        }
                        if rng.chance(30) {
                            o.push(0x41); // odd trailing byte
                        }
                        o
                    }
                    3 => {
                        let cut = rng.below(len + 1);
                        let mut o = d[..cut].to_vec();
                        o.extend([0xE2, 0x82]); // a UTF-8 sequence cut in half
                        o.extend(&d[cut..]);
                        o
                    }
                    _ => d.iter().flat_map(|&b| if b == b'\n' { vec![b'\r', b'\n'] } else { vec![b] }).collect(),
                };
                log.push(format!("encoding#{how}"));
            }
            8 => {
                let n = *rng.pick(&[1_000usize, 100_000, 1_500_000]);
                let blob = vec![*rng.pick(&[b'x', b'&', b'-', b'<', b'[', b']', b'\'', b'=', b'(']); n];
                let mut o = Vec::new();
                match kind {
                    Kind::Xml => {
                        o.extend(b" a=\"");
                        o.extend(&blob);
                        o.extend(b"\"");
                    }
                    Kind::Lua => {
                        o.extend(b" '");
                        o.extend(&blob);
                        o.extend(b"' ");
                    }
                }
                let gts = if kind == Kind::Xml { find_all(&d, b' ') } else { find_all(&d, b'\n') };
                let at = if gts.is_empty() { 0 } else { *rng.pick(&gts) };
                splice(&mut d, at, &o);
                log.push(format!("huge-value {n}B@{at}"));
            }
            9 => {
                let n = *rng.pick(&[100usize, 2_000, 10_000, 12_000, 60_000]);
                let (open, close): (&[u8], &[u8]) = if kind == Kind::Xml { (b"<a>", b"</a>") } else { (b"{", b"}") };
                let at = if rng.chance(50) { 0 } else { rng.below(len + 1) };
                let mut ins = open.repeat(n);
                let closed = rng.chance(40);
                if closed {
                    ins.extend(close.repeat(n));
                }
                splice(&mut d, at, &ins);
                log.push(format!("deep-nest {n} closed={closed}@{at}"));
            }
            10 if kind == Kind::Xml => {
                // Tag-level surgery: drop, duplicate or swap whole <...> tags.
                let lts = find_all(&d, b'<');
                if lts.len() > 3 {
                    let tag = |from: usize| -> Option<(usize, usize)> { d[from..].iter().position(|&b| b == b'>').map(|e| (from, from + e + 1)) };
                    let (i, j) = (rng.below(lts.len()), rng.below(lts.len()));
                    if let (Some((a1, a2)), Some((b1, b2))) = (tag(lts[i]), tag(lts[j])) {
                        let (a1, a2, b1, b2) = if a1 <= b1 { (a1, a2, b1, b2) } else { (b1, b2, a1, a2) };
                        match rng.below(3) {
                            0 => {
                                d.drain(a1..a2);
                                log.push(format!("drop-tag {a1}"));
                            }
                            1 => {
                                let t = d[a1..a2].to_vec();
                                splice(&mut d, a2, &t);
                                log.push(format!("dup-tag {a1}"));
                            }
                            _ if a2 <= b1 => {
                                let (x, y) = (d[a1..a2].to_vec(), d[b1..b2].to_vec());
                                let mut o = d[..a1].to_vec();
                                o.extend(&y);
                                o.extend(&d[a2..b1]);
                                o.extend(&x);
                                o.extend(&d[b2..]);
                                d = o;
                                log.push(format!("swap-tags {a1} {b1}"));
                            }
                            _ => {}
                        }
                    }
                }
            }
            11 => {
                // A long run of one hostile character: the quadratic-scan finder.
                let c = *rng.pick(&[b'&', b'<', b'>', b'-', b'[', b']', b'\'', b'"', b'(', b'{', b'\\', b'=', b' ', b'\n']);
                let n = *rng.pick(&[5_000usize, 200_000, 1_000_000]);
                let at = rng.below(len + 1);
                splice(&mut d, at, &vec![c; n]);
                log.push(format!("run {:?} x{n}@{at}", c as char));
            }
            12 => {
                // Many unterminated openers in a row.
                let unit: &[u8] = if kind == Kind::Xml { *rng.pick(&[&b"<Item>"[..], b"<!--", b"<![CDATA[", b"<a x=\"", b"&a "]) } else { *rng.pick(&[&b"data_file 'X' "[..], b"--[[", b"[==[", b"files { ", b"AddTextEntry(k, ("]) };
                let n = *rng.pick(&[1_000usize, 50_000, 200_000]);
                let at = rng.below(len + 1);
                splice(&mut d, at, &unit.repeat(n));
                log.push(format!("repeat {:?} x{n}@{at}", String::from_utf8_lossy(unit)));
            }
            13 => {
                // Billion-laughs style entity pyramid in front.
                if kind == Kind::Xml {
                    let mut s = String::from("<!DOCTYPE x [<!ENTITY a0 \"aaaaaaaaaaaaaaaa\">");
                    for i in 1..14 {
                        s.push_str(&format!("<!ENTITY a{i} \"{}\">", format!("&a{};", i - 1).repeat(10)));
                    }
                    s.push_str("]>\n");
                    splice(&mut d, 0, s.as_bytes());
                    splice(&mut d, 0, b"<?xml version=\"1.0\"?>");
                    log.push("entity-pyramid".into());
                }
            }
            14 if len > 0 => {
                let up = rng.chance(50);
                for b in d.iter_mut() {
                    *b = if up { b.to_ascii_uppercase() } else { b.to_ascii_lowercase() };
                }
                log.push(format!("case up={up}"));
            }
            15 => {
                // Path tricks inside whatever quotes exist.
                let p = *rng.pick(&["../../x.meta", "..\\..\\x.meta", "C:\\Windows\\x.meta", "/abs/x.meta", "\\\\unc\\x", "./././x", "/./x", "data//x.meta", "a/../b.meta", "x.meta ", " x.meta", "d\u{e9}\u{4e2d}/x.meta", "a\u{0}b", "*", "**", "**/**/**/*.meta", "[abc]*", "data/{a,b}.meta", "x?*?*?*?*?*?*?*?*?*?*b"]);
                let qs = find_all(&d, b'\'');
                let at = if qs.is_empty() { rng.below(len + 1) } else { *rng.pick(&qs) + 1 };
                splice(&mut d, at, p.as_bytes());
                log.push(format!("path {p:?}@{at}"));
            }
            16 => {
                let a = rng.below(len + 1);
                let lines: usize = 1 + rng.below(5);
                let mut o = Vec::new();
                for _ in 0..lines {
                    o.extend(b"\n");
                }
                splice(&mut d, a, &o);
                log.push("newlines".into());
            }
            _ => {}
        }
        if d.len() > 12_000_000 {
            d.truncate(12_000_000);
        }
    }
    d
}

struct Failures {
    by_kind: BTreeMap<String, (usize, String)>,
    dir: PathBuf,
}

impl Failures {
    fn new(tag: &str) -> Failures {
        Failures { by_kind: BTreeMap::new(), dir: scratch(&format!("fuzz-fail-{tag}")) }
    }
    fn record(&mut self, kind: &str, case: usize, src: &str, ops: &[String], input: &[u8], detail: String) {
        let e = self.by_kind.entry(kind.to_string()).or_insert((0, String::new()));
        e.0 += 1;
        if e.1.is_empty() {
            let file = self.dir.join(format!("{}-case{case}.bin", kind.replace([' ', '/', ':'], "_")));
            let _ = std::fs::write(&file, input);
            e.1 = format!("case {case} from {src}, ops {ops:?}, {detail}\n    saved to {}", file.display());
        }
    }
    fn finish(self, cases: usize) {
        for (k, (n, ex)) in &self.by_kind {
            eprintln!("FAIL [{k}] x{n}: {ex}");
        }
        assert!(self.by_kind.is_empty(), "{} failure kind(s) in {cases} cases (details above)", self.by_kind.len());
    }
}

fn trace(case: usize, what: &str) {
    if let Ok(p) = std::env::var("GK_FUZZ_TRACE") {
        let _ = std::fs::write(p, format!("{what} case {case}"));
    }
}

/// Runs `f`, reporting a panic or a blown time budget against `kind`. Returns f's value if it finished.
fn guarded<T>(fails: &mut Failures, name: &str, case: usize, src: &str, ops: &[String], input: &[u8], f: impl FnOnce() -> T) -> Option<T> {
    let t = Instant::now();
    let r = catch_unwind(AssertUnwindSafe(f));
    let el = t.elapsed();
    match r {
        Err(p) => {
            let msg = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
            fails.record(&format!("{name} panic"), case, src, ops, input, msg);
            None
        }
        Ok(v) => {
            if el > limit() {
                fails.record(&format!("{name} slow"), case, src, ops, input, format!("{el:?} for {} bytes", input.len()));
            }
            Some(v)
        }
    }
}

fn check_meta(mf: &MetaFile, fails: &mut Failures, case: usize, src: &str, ops: &[String], input: &[u8]) {
    let mut bad = |k: &str, d: String| fails.record(k, case, src, ops, input, d);
    if let Some(e) = &mf.error {
        // "line N, column M: ..." with N >= 1.
        let ok = e.strip_prefix("line ").and_then(|r| r.split(',').next()).and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| n >= 1);
        if !ok {
            bad("meta error without line", e.clone());
        }
        return;
    }
    let text = &mf.text;
    let lines = text.bytes().filter(|&b| b == b'\n').count() as u32 + 1;
    let mut spans: Vec<(&str, std::ops::Range<usize>, u32)> = Vec::new();
    let d = &mf.data;
    spans.extend(d.vehicles.iter().map(|x| ("vehicle", x.span.clone(), x.line)));
    spans.extend(d.txd_relationships.iter().map(|x| ("txd", x.span.clone(), x.line)));
    spans.extend(d.kits.iter().map(|x| ("kit", x.span.clone(), x.line)));
    spans.extend(d.sirens.iter().map(|x| ("siren", x.span.clone(), x.line)));
    spans.extend(d.lights.iter().map(|x| ("light", x.span.clone(), x.line)));
    spans.extend(d.variations.iter().map(|x| ("variation", x.span.clone(), x.line)));
    spans.extend(d.handling.iter().map(|x| ("handling", x.span.clone(), x.line)));
    for (what, s, line) in spans {
        if s.start > s.end || s.end > text.len() || !text.is_char_boundary(s.start) || !text.is_char_boundary(s.end) {
            bad("meta bad span", format!("{what} span {s:?} in {} bytes", text.len()));
            return;
        }
        if line < 1 || line > lines {
            bad("meta bad line", format!("{what} line {line} of {lines}"));
            return;
        }
        if !text[s.clone()].starts_with('<') {
            bad("meta span not at a tag", format!("{what} {:?}", &text[s.start..text.len().min(s.start + 20)]));
            return;
        }
    }
    if xml::parse(text).is_none() {
        bad("meta text does not reparse", String::new());
    }
}

fn run_meta(n: usize) {
    let wd = Watchdog::start("meta", 20);
    let c = corpus(120, 400_000);
    let mut fails = Failures::new("meta");
    let mut rng = Rng::new(seed());
    for case in 0..n {
        trace(case, "meta");
        let (src, orig) = rng.pick(&c.metas).clone();
        let mut ops = Vec::new();
        let input = if rng.chance(8) { orig } else { mutate(&mut rng, orig, Kind::Xml, &mut ops) };
        wd.arm(format!("case {case} {src} {ops:?}"), &input);
        let mf = guarded(&mut fails, "metas::read", case, &src, &ops, &input, || metas::read("data/x.meta", &input));
        if let Some(mf) = mf {
            check_meta(&mf, &mut fails, case, &src, &ops, &input);
            // Whatever came out must also survive being joined into a workspace and health-checked.
            guarded(&mut fails, "workspace join + issues", case, &src, &ops, &input, || {
                let files = ["data/x.meta", "stream/a.yft", "stream/a.ytd"]
                    .iter()
                    .map(|r| ResFile { rel: r.to_string(), name_lower: r.rsplit('/').next().unwrap().to_string(), size: 1, kind: FileKind::from_name(r), escrowed: false, in_stream: r.starts_with("stream/"), mtime: 0, created: 0 })
                    .collect();
                let manifest = manifest::parse("fxmanifest.lua", "files { 'data/*.meta' }\ndata_file 'VEHICLE_METADATA_FILE' 'data/x.meta'");
                let res = Resource { name: "r".into(), root: PathBuf::from("r"), category: String::new(), manifest: Some(manifest), files, inventory_error: None, metas: vec![mf.clone(), mf], total_bytes: 3 };
                let ws = Workspace::from_resources(std::path::Path::new("r"), vec![res]);
                for v in &ws.vehicles {
                    vehicle_issues(&ws, v);
                    ws.nice_name(v);
                }
                resource_issues(&ws.resources[0])
            });
        }
        let l = guarded(&mut fails, "xml::load", case, &src, &ops, &input, || xml::load(&input));
        if let Some(Err(e)) = l
            && e.line < 1
        {
            fails.record("xml error without line", case, &src, &ops, &input, format!("{e:?}"));
        }
    }
    wd.disarm();
    fails.finish(n);
}

fn run_manifest(n: usize) {
    let wd = Watchdog::start("manifest", 20);
    let c = corpus(120, 400_000);
    let mut fails = Failures::new("manifest");
    let mut rng = Rng::new(seed() ^ 0x1111);
    let files: Vec<ResFile> = ["data/vehicles.meta", "data/carcols.meta", "stream/car.yft", "x.meta", "a/b/c/d.meta"]
        .iter()
        .map(|r| ResFile { rel: r.to_string(), name_lower: r.rsplit('/').next().unwrap().to_string(), size: 1, kind: FileKind::from_name(r), escrowed: false, in_stream: r.starts_with("stream/"), mtime: 0, created: 0 })
        .collect();
    for case in 0..n {
        trace(case, "manifest");
        let (src, orig) = rng.pick(&c.manifests).clone();
        let mut ops = Vec::new();
        let mut input = if rng.chance(8) { orig } else { mutate(&mut rng, orig, Kind::Lua, &mut ops) };
        // A sentinel directive on its own line after the damage: when the lexer is still in sync it
        // must report the right line.
        let sentinel_line = input.iter().filter(|&&b| b == b'\n').count() + 2;
        input.extend(b"\ndata_file 'ZZ_SENTINEL' 'zz.meta'\n");
        let text = String::from_utf8_lossy(&input).into_owned();
        wd.arm(format!("case {case} {src} {ops:?}"), &input);
        let m = guarded(&mut fails, "manifest::parse", case, &src, &ops, &input, || manifest::parse("fxmanifest.lua", &text));
        let Some(m) = m else { continue };
        let lines = text.bytes().filter(|&b| b == b'\n').count() + 1;
        for d in &m.directives {
            if d.line < 1 || d.line > lines {
                fails.record("manifest bad directive line", case, &src, &ops, &input, format!("{} at {} of {lines}", d.name, d.line));
            }
        }
        for df in &m.data_files {
            if df.line < 1 || df.line > lines {
                fails.record("manifest bad data_file line", case, &src, &ops, &input, format!("{df:?} of {lines}"));
            }
            if df.kind == "ZZ_SENTINEL" && df.line != sentinel_line {
                fails.record("manifest line drift", case, &src, &ops, &input, format!("sentinel reported at line {}, really line {sentinel_line}", df.line));
            }
            let (p, again) = (&df.path, manifest::normalize_rel(&df.path));
            if p.contains('\\') || p.starts_with('/') || p.starts_with("./") || &again != p {
                fails.record("manifest path not normalized", case, &src, &ops, &input, format!("{p:?} -> {again:?}"));
            }
        }
        // Whatever the manifest says must be safe to match and to report on.
        let res = Resource { name: "r".into(), root: PathBuf::from("r"), category: String::new(), manifest: Some(m.clone()), files: files.clone(), inventory_error: None, metas: Vec::new(), total_bytes: 5 };
        guarded(&mut fails, "resource_issues", case, &src, &ops, &input, || resource_issues(&res));
        for pat in m.files.iter().chain(m.data_files.iter().map(|d| &d.path)).take(2000) {
            guarded(&mut fails, "fivem_match", case, &src, &ops, &input, || {
                for f in &files {
                    fivem_match(pat, &f.rel);
                }
                fivem_match(pat, "a/very/deep/path/that/goes/on/and/on/and/on/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/b.meta");
            });
        }
    }
    wd.disarm();
    fails.finish(n);
}

fn run_labels(n: usize) {
    let wd = Watchdog::start("labels", 20);
    let c = corpus(100, 400_000);
    let mut fails = Failures::new("labels");
    let mut rng = Rng::new(seed() ^ 0x2222);
    for case in 0..n {
        trace(case, "labels");
        let (src, orig) = rng.pick(&c.lua).clone();
        let mut ops = Vec::new();
        let input = if rng.chance(8) { orig } else { mutate(&mut rng, orig, Kind::Lua, &mut ops) };
        let text = String::from_utf8_lossy(&input).into_owned();
        wd.arm(format!("case {case} {src} {ops:?}"), &input);
        let r = guarded(&mut fails, "labels::scan_lua", case, &src, &ops, &input, || {
            let mut idx = LabelIndex::default();
            idx.add_lua(&text);
            let pairs = labels::scan_lua(&text);
            let _ = idx.get("adder");
            pairs
        });
        if let Some(pairs) = r
            && pairs.iter().any(|(k, _)| k.is_empty())
        {
            fails.record("label with empty key", case, &src, &ops, &input, String::new());
        }
    }
    wd.disarm();
    fails.finish(n);
}

#[test]
fn fuzz_meta() {
    run_meta(env_usize("GK_FUZZ_N", 300));
}
#[test]
fn fuzz_manifest() {
    run_manifest(env_usize("GK_FUZZ_N", 300));
}
#[test]
fn fuzz_labels() {
    run_labels(env_usize("GK_FUZZ_N", 300));
}

#[test]
#[ignore = "long run: cargo test --release -p garagekit-meta --test fuzz -- --ignored --nocapture"]
fn fuzz_meta_long() {
    run_meta(env_usize("GK_FUZZ_N", 30_000));
}
#[test]
#[ignore = "long run"]
fn fuzz_manifest_long() {
    run_manifest(env_usize("GK_FUZZ_N", 30_000));
}
#[test]
#[ignore = "long run"]
fn fuzz_labels_long() {
    run_labels(env_usize("GK_FUZZ_N", 30_000));
}
