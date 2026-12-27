//! Folder-level chaos: hostile resource trees must not hang, panic or leave the tree.

mod common;

use garagekit_meta::checks::{resource_issues, vehicle_issues};
use garagekit_meta::workspace::Workspace;
use std::fs;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;

fn write(root: &Path, rel: &str, content: impl AsRef<[u8]>) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, content).unwrap();
}

const MANIFEST: &str = "fx_version 'cerulean'\ngame 'gta5'\nfiles { 'data/*.meta' }\ndata_file 'VEHICLE_METADATA_FILE' 'data/vehicles.meta'\n";

#[cfg(windows)]
#[test]
fn inaccessible_headers_block_writes_and_do_not_cache_an_unlocked_result() {
    use garagekit_meta::{cache::ScanCache, pack};
    use std::os::windows::fs::OpenOptionsExt;
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    write(root, "car/fxmanifest.lua", MANIFEST);
    write(root, "car/data/vehicles.meta", vehicles_meta(&["test_car"]));
    write(root, "car/stream/test_car.yft", b"RSC7 test");
    let ws = Workspace::load(root);
    let checked = pack::plan(&ws, &[0], "packed", 1);
    assert!(!checked.has_errors());
    let file = root.join("car/stream/test_car.yft");
    let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
    let out = tempfile::tempdir().unwrap();
    assert!(pack::apply(&checked, out.path()).unwrap_err().to_string().contains("test_car.yft"));
    assert!(ws.resources[0].verify_current().is_err());
    assert_eq!(fs::read_dir(out.path()).unwrap().count(), 0);
    drop(lock);
    fs::write(&file, b"FXAP test").unwrap();
    let lock = fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
    let (limited, cache) = Workspace::load_cached(root, &ScanCache::new(root));
    let r = &limited.resources[0];
    assert!(resource_issues(r).iter().any(|i| i.text.contains("test_car.yft") && i.text.contains("incomplete")));
    assert!(pack::plan(&limited, &[0], "packed", 1).has_errors());
    drop(lock);
    let (reloaded, _) = Workspace::load_cached(root, &cache);
    assert!(reloaded.resources[0].inventory_error.is_none());
    assert!(reloaded.resources[0].is_escrowed());
    assert!(pack::plan(&reloaded, &[0], "packed", 1).has_errors());
}

fn vehicles_meta(models: &[&str]) -> String {
    let items: String = models.iter().map(|m| format!("<Item><modelName>{m}</modelName><handlingId>H</handlingId></Item>")).collect();
    format!("<CVehicleModelInfo__InitDataList><InitDatas>{items}</InitDatas></CVehicleModelInfo__InitDataList>")
}

/// Loads in a thread so a hang fails the test instead of wedging the run.
fn load_within(root: &Path, secs: u64) -> Workspace {
    let (tx, rx) = mpsc::channel();
    let root = root.to_path_buf();
    // A 2 MB stack, like the rayon workers the GUI scans on.
    std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(move || {
            let ws = Workspace::load(&root);
            for v in &ws.vehicles {
                let _ = vehicle_issues(&ws, v);
            }
            for r in &ws.resources {
                let _ = resource_issues(r);
            }
            let _ = tx.send(ws);
        })
        .unwrap();
    rx.recv_timeout(Duration::from_secs(secs)).expect("Workspace::load hung or panicked")
}

#[cfg(windows)]
fn junction(link: &Path, target: &Path) {
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    // mklink wants backslashes (a "/" reads as a switch).
    let win = |p: &Path| p.to_string_lossy().replace('/', "\\");
    let out = std::process::Command::new("cmd").args(["/C", "mklink", "/J", &win(link), &win(target)]).output().expect("cmd");
    assert!(out.status.success(), "mklink /J failed: {} {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}

#[cfg(windows)]
#[test]
fn junction_loops_and_escapes_are_not_followed() {
    let t = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    write(outside.path(), "evil/fxmanifest.lua", MANIFEST);
    write(outside.path(), "evil/stream/evil.yft", b"RSC7");
    write(outside.path(), "secret.meta", vehicles_meta(&["secret"]));

    let root = t.path().join("addons");
    write(&root, "[cars]/car1/fxmanifest.lua", MANIFEST);
    write(&root, "[cars]/car1/data/vehicles.meta", vehicles_meta(&["car1"]));
    write(&root, "[cars]/car1/stream/car1.yft", b"RSC7");
    // Up-links (loops) and out-links (escapes), at every level a scanner looks at.
    junction(&root.join("[cars]/car1/stream/loop"), &root);
    junction(&root.join("[cars]/car1/escape"), outside.path());
    junction(&root.join("[cars]/escape2"), outside.path());
    junction(&root.join("loose/stream"), outside.path());
    junction(&root.join("self"), &root.join("[cars]"));
    // A manifest that is a link to a manifest elsewhere (creating file symlinks needs a privilege;
    // without it this part is skipped and the junction cases above still run).
    fs::create_dir_all(root.join("linked")).unwrap();
    let _ = std::os::windows::fs::symlink_file(outside.path().join("evil/fxmanifest.lua"), root.join("linked/fxmanifest.lua"));

    let ws = load_within(&root, 30);
    let names: Vec<&str> = ws.resources.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, vec!["car1"], "only the real resource: {names:?}");
    let files: Vec<&str> = ws.resources[0].files.iter().map(|f| f.rel.as_str()).collect();
    assert_eq!(files, vec!["data/vehicles.meta", "fxmanifest.lua", "stream/car1.yft"], "nothing from behind a link: {files:?}");
    assert_eq!(ws.vehicles.len(), 1);
    assert!(ws.vehicles.iter().all(|v| v.key != "secret"));
}

#[test]
fn weird_names_nesting_and_volume() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    // Unicode, spaces, brackets, emoji.
    for (i, d) in ["[ünï cödé]/ça va (1)", "[a b]/c d", "🚗 cars/[x] [y]/z.z", "  lead space/trail space", "UPPER/Mixed Case"].iter().enumerate() {
        let m = format!("car{i}");
        write(root, &format!("{d}/fxmanifest.lua"), MANIFEST);
        write(root, &format!("{d}/data/vehicles.meta"), vehicles_meta(&[&m]));
        write(root, &format!("{d}/stream/{m}.yft"), b"RSC7");
        write(root, &format!("{d}/stream/sub dir/ünï {m}+hi.ytd"), b"RSC7");
    }
    // Nested resource, a resource inside stream/, zero-byte files, a "file" that is a folder.
    write(root, "outer/fxmanifest.lua", "");
    write(root, "outer/inner/fxmanifest.lua", MANIFEST);
    write(root, "outer/stream/nested/fxmanifest.lua", MANIFEST);
    write(root, "outer/data/vehicles.meta", "");
    write(root, "outer/data/zero.meta", "");
    write(root, "outer/stream/empty.yft", "");
    fs::create_dir_all(root.join("outer/stream/folder.yft/deeper.ytd")).unwrap();
    write(root, "outer/stream/folder.yft/inside.yft", b"RSC7");
    fs::create_dir_all(root.join("dirmanifest/fxmanifest.lua")).unwrap(); // a folder where the manifest should be
    write(root, "dirmanifest/stream/a.yft", b"RSC7");
    // Volume: 150 resources, one with 4000 stream files.
    for i in 0..150 {
        write(root, &format!("[bulk]/res{i:03}/fxmanifest.lua"), MANIFEST);
        write(root, &format!("[bulk]/res{i:03}/data/vehicles.meta"), vehicles_meta(&[&format!("bulk{i}")]));
        write(root, &format!("[bulk]/res{i:03}/stream/bulk{i}.yft"), b"RSC7");
    }
    for i in 0..4000 {
        write(root, &format!("[bulk]/res000/stream/part/p{}/f{i}.ydr", i % 40), b"RSC7");
    }
    // A very deep folder chain (Windows paths past 260 chars).
    let mut deep = String::from("deep/fxmanifest.lua");
    write(root, &deep, MANIFEST);
    deep = "deep/stream".into();
    for _ in 0..120 {
        deep.push_str("/dd");
    }
    let deep_ok = fs::create_dir_all(root.join(&deep)).is_ok() && fs::write(root.join(&deep).join("deep.yft"), b"RSC7").is_ok();

    let ws = load_within(root, 60);
    let names: Vec<String> = ws.resources.iter().map(|r| r.name.clone()).collect();
    for n in ["ça va (1)", "c d", "z.z", "trail space", "Mixed Case", "outer", "dirmanifest", "res000", "res149", "deep"] {
        assert!(names.iter().any(|x| x == n), "{n} missing from {} resources", names.len());
    }
    assert!(!names.iter().any(|n| n == "inner" || n == "nested"), "resources inside resources are not separate resources");
    // Everything listed really exists, and in_stream agrees with the path.
    for (ri, r) in ws.resources.iter().enumerate() {
        for (fi, f) in r.files.iter().enumerate() {
            let p = ws.file_path(garagekit_meta::workspace::FileRef { res: ri, file: fi });
            assert!(p.is_file(), "listed but missing: {}", p.display());
            assert_eq!(f.in_stream, f.rel.to_ascii_lowercase().starts_with("stream/"), "{}", f.rel);
        }
    }
    let outer = ws.resources.iter().find(|r| r.name == "outer").unwrap();
    assert!(outer.files.iter().any(|f| f.rel == "stream/folder.yft/inside.yft" && f.in_stream));
    assert_eq!(ws.resources.iter().find(|r| r.name == "res000").unwrap().files.len(), 4000 + 3);
    assert!(ws.vehicles.iter().any(|v| v.key == "car0" && v.files.yft.is_some()));
    assert!(ws.vehicles.iter().any(|v| v.key == "car0" && v.files.ytd_hi.is_none()), "ytd_hi is only found by its exact name, sub dir or not");
    if deep_ok {
        let d = ws.resources.iter().find(|r| r.name == "deep").unwrap();
        assert!(d.files.iter().any(|f| f.name_lower == "deep.yft" && f.in_stream), "deep stream file lost");
    }
}

#[test]
fn bad_roots_do_not_panic() {
    let t = tempfile::tempdir().unwrap();
    assert!(Workspace::load(&t.path().join("does-not-exist")).vehicles.is_empty());
    write(t.path(), "afile.txt", "x");
    assert!(Workspace::load(&t.path().join("afile.txt")).resources.is_empty());
    assert!(Workspace::load(t.path()).resources.is_empty());
    // The scan root itself is a resource.
    write(t.path(), "fxmanifest.lua", MANIFEST);
    write(t.path(), "stream/a.yft", b"RSC7");
    let ws = Workspace::load(t.path());
    assert_eq!(ws.resources.len(), 1);
    assert!(ws.resources[0].files.iter().any(|f| f.in_stream));
}

/// A skip-list folder name must not hide stream files or a real resource.
#[test]
fn tool_folder_names_do_not_hide_resources_or_stream_files() {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    write(root, "target/fxmanifest.lua", MANIFEST); // a resource that happens to be called "target"
    write(root, "target/data/vehicles.meta", vehicles_meta(&["tcar"]));
    write(root, "target/stream/tcar.yft", b"RSC7");
    write(root, "target/stream/node_modules/hidden.ytd", b"RSC7");
    write(root, "target/stream/.git/x/hidden2.ydr", b"RSC7");
    write(root, "target/node_modules/not_stream.lua", "x");
    write(root, "plain/fxmanifest.lua", MANIFEST);
    write(root, "plain/node_modules/dep/fxmanifest.lua", MANIFEST); // an npm package, not a resource
    let ws = Workspace::load(root);
    let names: Vec<&str> = ws.resources.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, vec!["plain", "target"]);
    let t = ws.resources.iter().find(|r| r.name == "target").unwrap();
    let rels: Vec<&str> = t.files.iter().map(|f| f.rel.as_str()).collect();
    assert!(rels.contains(&"stream/node_modules/hidden.ytd") && rels.contains(&"stream/.git/x/hidden2.ydr"), "{rels:?}");
    assert!(!rels.iter().any(|r| r.starts_with("node_modules/")), "{rels:?}");
    assert!(ws.stream_index.contains_key("hidden.ytd"));
}

#[cfg(windows)]
#[test]
fn unreadable_files_are_reported_not_dropped() {
    use std::os::windows::fs::OpenOptionsExt;
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    write(root, "locked/fxmanifest.lua", MANIFEST);
    write(root, "locked/data/vehicles.meta", vehicles_meta(&["lcar"]));
    write(root, "locked/data/other.meta", vehicles_meta(&["ocar"]));
    write(root, "locked/stream/lcar.yft", b"RSC7");
    write(root, "okman/fxmanifest.lua", MANIFEST);
    write(root, "okman/data/vehicles.meta", vehicles_meta(&["ocar2"]));
    // Hold exclusive handles (share mode 0): any other open fails with a sharing violation.
    let _m = fs::OpenOptions::new().read(true).share_mode(0).open(root.join("locked/fxmanifest.lua")).unwrap();
    let _v = fs::OpenOptions::new().read(true).share_mode(0).open(root.join("locked/data/other.meta")).unwrap();
    let ws = load_within(root, 30);
    let locked = ws.resources.iter().find(|r| r.name == "locked").unwrap();
    let man = locked.manifest.as_ref().expect("a manifest that exists but won't open is still a manifest");
    assert!(man.unreadable.is_some());
    let text: Vec<String> = resource_issues(locked).into_iter().map(|i| i.text).collect();
    assert!(text.iter().any(|t| t.contains("can't be opened")), "{text:?}");
    assert!(!text.iter().any(|t| t.contains("has no fxmanifest.lua")), "{text:?}");
    let m = locked.metas.iter().find(|m| m.rel == "data/other.meta").expect("unreadable meta still listed");
    assert!(m.error.as_deref().is_some_and(|e| e.contains("could not be opened")), "{:?}", m.error);
    assert!(garagekit_meta::checks::meta_problem(locked, locked.metas.iter().position(|m| m.rel == "data/vehicles.meta").unwrap()).is_none(), "no per-meta blame when the manifest can't be read");
}
