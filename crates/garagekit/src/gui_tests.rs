//! Headless GUI tests: the real `App` runs inside an egui_kittest harness (no window, no input
//! devices, no file dialogs). Folders are opened by calling `App::open`, images arrive as dropped
//! files and output paths are typed into their fields. Never click "Open folder…", "Show",
//! "Build pack…" or the 📂 buttons here: they open real dialogs or Explorer.

use super::*;
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, Node};
use garagekit_livery::{Check, SaveAs};
use std::fs;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A real car resource with readable YFT liveries (`GARAGEKIT_TEST_LIVERY_CAR`), only ever copied
/// from; the livery flows are skipped when it is not set.
fn livery_source() -> PathBuf {
    std::env::var_os("GARAGEKIT_TEST_LIVERY_CAR").map(PathBuf::from).unwrap_or_default()
}
/// A real FiveM resources folder (`GARAGEKIT_TEST_SERVER`) for the ignored smoke test.
fn real_addons() -> PathBuf {
    std::env::var_os("GARAGEKIT_TEST_SERVER").map(PathBuf::from).unwrap_or_default()
}

type H = Harness<'static, App>;

/// The palette is a process-wide switch (theme::pal), so GUI tests take turns.
fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------- fixtures ----------

const MANIFEST: &str = "fx_version 'cerulean'\ngame 'gta5'\n\nfiles {\n  'vehicles.meta',\n  'handling.meta',\n  'carcols.meta',\n  'carvariations.meta',\n}\n\ndata_file 'HANDLING_FILE' 'handling.meta'\ndata_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'\ndata_file 'CARCOLS_FILE' 'carcols.meta'\ndata_file 'VEHICLE_VARIATION_FILE' 'carvariations.meta'\nclient_script 'vehicle_names.lua'\n";

fn vehicles_meta(model: &str, handling: &str, game: &str, make: &str) -> String {
    format!(
        "<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>{model}</modelName><txdName>{model}</txdName><handlingId>{handling}</handlingId><gameName>{game}</gameName><vehicleMakeName>{make}</vehicleMakeName><audioNameHash>ADDER</audioNameHash><layout>LAYOUT_STANDARD</layout><vehicleClass>VC_SPORT</vehicleClass><type>VEHICLE_TYPE_CAR</type><flags>FLAG_SPORTS FLAG_RICH_CAR</flags></Item></InitDatas></CVehicleModelInfo__InitDataList>"
    )
}

fn handling_meta(name: &str) -> String {
    format!("<CHandlingDataMgr><HandlingData><Item type=\"CHandlingData\"><handlingName>{name}</handlingName><fMass value=\"1400.0\" /></Item></HandlingData></CHandlingDataMgr>")
}

fn variations_meta(model: &str, kit: &str) -> String {
    format!("<CVehicleModelInfoVariation><variationData><Item><modelName>{model}</modelName><kits><Item>{kit}</Item></kits></Item></variationData></CVehicleModelInfoVariation>")
}

fn carcols_meta(kit: &str, id: u32, mods: &[(&str, &str, &str)]) -> String {
    let items: String = mods
        .iter()
        .map(|(m, t, label)| format!("<Item><modelName>{m}</modelName><modShopLabel>{label}</modShopLabel><type>{t}</type><bone>chassis</bone></Item>"))
        .collect();
    format!("<CVehicleModelInfoVarGlobal><Kits><Item><kitName>{kit}</kitName><id value=\"{id}\" /><kitType>MKT_SPECIAL</kitType><visibleMods>{items}</visibleMods></Item></Kits></CVehicleModelInfoVarGlobal>")
}

fn write(path: &Path, bytes: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn copy_tree(src: &Path, dst: &Path, skip: &[&str]) {
    fs::create_dir_all(dst).unwrap();
    for e in fs::read_dir(src).unwrap() {
        let e = e.unwrap();
        let name = e.file_name().to_string_lossy().to_string();
        if skip.contains(&name.as_str()) {
            continue;
        }
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &dst.join(&name), skip);
        } else {
            fs::copy(e.path(), dst.join(&name)).unwrap();
        }
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    /// Scratch space outside the scanned folder (images, outputs).
    work: PathBuf,
    /// The real livery resource was copied in.
    liveries: bool,
}

/// A small server folder:
/// - `[cars]/alpha`  : a normal car (Alpha Sprint, alpha1) with handling, a mod kit and a real .ytd
/// - `[other]/alpha` : a second copy of the same resource in another category (duplicate rows)
/// - `[cars]/locked` : escrowed model files and a .fxap
/// - `[cars]/broken` : unknown handling id, missing kit, malformed carcols.meta, unreadable .yft
/// - `[cars]/missing`: a car with no stream files at all
/// - `[cars]/livcar` : the real livery resource from D: (if D: is there)
fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("resources");
    let work = dir.path().join("work");
    fs::create_dir_all(&work).unwrap();
    let source = &livery_source();
    let liveries = source.is_dir();

    for cat in ["[cars]", "[other]"] {
        let r = root.join(cat).join("alpha");
        write(&r.join("fxmanifest.lua"), MANIFEST);
        write(&r.join("vehicles.meta"), vehicles_meta("alpha1", "ALPHA1", "alpha1g", "OBEY"));
        write(&r.join("handling.meta"), handling_meta("ALPHA1"));
        write(&r.join("carvariations.meta"), variations_meta("alpha1", "801_alpha1_modkit"));
        write(
            &r.join("carcols.meta"),
            carcols_meta("801_alpha1_modkit", 801, &[("alpha1_spoiler", "VMT_SPOILER", "ALPHA1_SPL"), ("alpha1_bumf", "VMT_BUMPER_F", "ALPHA1_BUMF")]),
        );
        write(&r.join("vehicle_names.lua"), "AddTextEntry('alpha1g', 'Alpha Sprint')\nAddTextEntry('ALPHA1_SPL', 'Carbon Wing')\n");
        write(&r.join("stream/alpha1.yft"), b"RSC7 this is not a real model");
        write(&r.join("stream/alpha1_spoiler.yft"), b"RSC7 nor is this");
        if liveries && cat == "[cars]" {
            fs::copy(source.join("stream/gstbulgts1.ytd"), r.join("stream/alpha1.ytd")).unwrap();
        } else {
            write(&r.join("stream/alpha1.ytd"), b"RSC7 broken textures");
        }
    }

    let r = root.join("[cars]/locked");
    write(&r.join("fxmanifest.lua"), MANIFEST);
    write(&r.join("vehicles.meta"), vehicles_meta("lockd", "LOCKD", "lockdg", "PEGASSI"));
    write(&r.join("handling.meta"), handling_meta("LOCKD"));
    write(&r.join("carvariations.meta"), variations_meta("lockd", "802_lockd_modkit"));
    write(&r.join("carcols.meta"), carcols_meta("802_lockd_modkit", 802, &[("lockd_wing", "VMT_SPOILER", "Locked wing")]));
    write(&r.join("vehicle_names.lua"), "AddTextEntry('lockdg', 'Locked Racer')\n");
    write(&r.join(".fxap"), b"FXAP\x01\x02\x03\x04");
    for f in ["lockd.yft", "lockd.ytd", "lockd_wing.yft"] {
        write(&r.join("stream").join(f), b"FXAP\x00\x00\x00\x01 encrypted bytes");
    }

    let r = root.join("[cars]/broken");
    write(&r.join("fxmanifest.lua"), MANIFEST);
    write(&r.join("vehicles.meta"), vehicles_meta("brokn", "NOPE_NOT_HERE", "brokng", "BRAVADO"));
    write(&r.join("handling.meta"), "<CHandlingDataMgr><HandlingData><Item type=\"CHandlingData\"><handlingName>OTHER</handlingName>");
    write(&r.join("carvariations.meta"), variations_meta("brokn", "missing_kit"));
    write(&r.join("carcols.meta"), "<CVehicleModelInfoVarGlobal><Kits><Item><kitName>oops</kitName><visibleMods><Item>");
    write(&r.join("vehicle_names.lua"), "AddTextEntry('brokng', 'Broken Box')\n");
    write(&r.join("stream/brokn.yft"), b"RSC7\x07\x00\x00\x00garbage");
    write(&r.join("stream/brokn.ytd"), b"not even RSC7");

    let r = root.join("[cars]/missing");
    write(&r.join("fxmanifest.lua"), format!("{MANIFEST}data_file 'VEHICLE_LAYOUTS_FILE' 'vehiclelayouts.meta'\n"));
    write(&r.join("vehicles.meta"), vehicles_meta("ghost", "GHOST", "ghostg", "DECLASSE"));
    write(&r.join("vehicle_names.lua"), "AddTextEntry('ghostg', 'Ghost Rider')\n");

    if liveries {
        copy_tree(source, &root.join("[cars]/livcar"), &["sfx", "templates", "gstbulgts1_hi.yft"]);
    } else {
        eprintln!("note: GARAGEKIT_TEST_LIVERY_CAR is not set, livery flows are skipped");
    }
    Fixture { _dir: dir, root, work, liveries }
}

/// A plain PNG to use as livery art.
fn png(dir: &Path, name: &str, rgba: [u8; 4]) -> PathBuf {
    let p = dir.join(name);
    image::RgbaImage::from_pixel(64, 48, image::Rgba(rgba)).save(&p).unwrap();
    p
}

// ---------- harness helpers ----------

fn harness(size: [f32; 2]) -> H {
    Harness::builder()
        .with_size(egui::vec2(size[0], size[1]))
        .with_max_steps(50)
        // eframe adds this provider in the real app (its `system_fonts` feature); emoji such as ☀ come from it.
        .with_context_setup(|ctx| ctx.add_font_provider(Arc::new(egui_system_font_provider::SystemFontProvider::new())))
        .build_eframe(|cc| App::new(cc))
}

fn open(h: &mut H, folder: &Path) {
    let ctx = h.ctx.clone();
    h.state_mut().open(folder.to_path_buf(), &ctx);
}

/// Steps frames until `done` holds (background work lands between frames).
#[track_caller]
fn wait(h: &mut H, what: &str, done: impl Fn(&App) -> bool) {
    let t = Instant::now();
    loop {
        h.step();
        if done(h.state()) {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(180), "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
    settle(h);
}

/// A few frames so grids finish their sizing pass and queued clicks are handled.
fn settle(h: &mut H) {
    h.run_steps(4);
}

fn loaded(h: &mut H, folder: &Path) {
    open(h, folder);
    wait(h, "the folder scan", |a| a.data.is_some());
}

fn ws(h: &H) -> &Workspace {
    &h.state().data.as_ref().unwrap().ws
}

/// Text of every widget on screen: buttons carry it as their label, plain labels as their value.
fn labels(h: &H) -> Vec<String> {
    h.root().children_recursive().filter_map(|n| text_of(&n)).collect()
}

fn text_of(n: &Node) -> Option<String> {
    let a = n.accesskit_node();
    a.label().or_else(|| (a.role() != egui::accesskit::Role::TextRun).then(|| a.value()).flatten())
}

/// A label without its icons: tests name widgets by their words ("Open folder…").
fn plain(s: &str) -> String {
    let s: String = s.chars().filter(|c| !icons::is_icon(*c)).collect();
    // Leading symbols too (a check mark or a plus), so a label reads as its words.
    s.trim_start_matches(|c: char| !c.is_alphanumeric() && !"(\"'[".contains(c)).trim().to_string()
}

/// The widget showing exactly `text`, icons aside (a button's label, or a label's / combo box's value).
#[track_caller]
fn find<'a>(h: &'a H, text: &'a str) -> Node<'a> {
    let same = move |s: &str| s == text || plain(s) == text;
    // A tab button and a heading can share a text: prefer the control.
    let labelled: Vec<Node<'a>> = h.query_all_by(move |n| n.label().is_some_and(|l| same(&l))).collect();
    if let Some(n) = labelled.iter().find(|n| n.accesskit_node().role() != egui::accesskit::Role::Label).or(labelled.first()) {
        return *n;
    }
    h.query_all_by(move |n| n.label().is_none() && n.role() != egui::accesskit::Role::TextRun && n.value().as_deref().is_some_and(same))
        .next()
        .unwrap_or_else(|| panic!("nothing shows {text:?}"))
}

/// Scrolls `text` into view, then clicks it like a user would.
#[track_caller]
fn click(h: &mut H, text: &str) {
    find(h, text).scroll_to_me();
    h.run_steps(10);
    find(h, text).click();
    settle(h);
    if h.state().review.is_some() {
        // A fast worker can finish on the last frame of settle(), while the
        // modal is still sizing. Wait for its first fully drawn frame too.
        wait(h, "the file review", |a| a.review.as_ref().is_none_or(|r| !r.preparing()));
    }
}

/// Focuses a field, selects what's in it and types over it.
fn retype(h: &mut H, field: for<'a> fn(&'a H) -> Node<'a>, text: &str) {
    field(h).scroll_to_me();
    h.run_steps(10);
    field(h).focus();
    h.step();
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.step();
    field(h).type_text(text);
    settle(h);
}

fn has(h: &H, text: &str) -> bool {
    labels(h).iter().any(|l| l.contains(text) || plain(l).contains(text))
}

#[track_caller]
fn assert_has(h: &H, text: &str) {
    assert!(has(h, text), "{text:?} isn't on screen. On screen:\n{:#?}", labels(h));
}

fn by_label_contains<'a>(h: &'a H, text: &'a str) -> Vec<Node<'a>> {
    h.query_all_by_label_contains(text).collect()
}

fn find_car(h: &H, model: &str) -> usize {
    ws(h).vehicles.iter().position(|v| v.model == model).unwrap_or_else(|| panic!("no car {model}"))
}

fn car_count_line(h: &H) -> String {
    labels(h).into_iter().find(|l| l.ends_with(" cars") && l.contains(" of ")).expect("the \"n of m cars\" line")
}

/// The button's accessible node is disabled.
fn disabled(h: &H, label: &str) -> bool {
    find(h, label).accesskit_node().is_disabled()
}

#[derive(Debug)]
struct Dropped(PathBuf);
impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        fs::read(&self.0).map_err(|e| e.to_string())
    }
}

/// Drops files on the window at `pos` for the next frame.
fn drop_files(h: &mut H, pos: Option<egui::Pos2>, files: &[PathBuf]) {
    if let Some(pos) = pos {
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
        h.step();
        h.input_mut().events.push(egui::Event::PointerMoved(pos));
    }
    for f in files {
        h.input_mut().dropped_files.push(Arc::new(Dropped(f.clone())));
    }
}

fn go_liveries(h: &mut H) {
    click(h, "Liveries");
    wait(h, "the livery car scan", |a| a.livery.cars.is_some());
}

/// Livery page with the fixture car picked and its first check done for `images`.
fn livery_ready(h: &mut H, f: &Fixture, images: &[PathBuf]) {
    loaded(h, &f.root);
    go_liveries(h);
    assert_eq!(h.state().livery.cars.as_ref().unwrap().len(), 1, "the fixture has one car with YFT liveries");
    drop_files(h, None, images);
    wait(h, "image thumbnails and the check", |a| {
        let l = &a.livery;
        l.rows.len() == images.len() && l.thumbs.len() >= images.len() && l.check.is_some() && l.checked_generation == l.generation && !l.check.as_ref().unwrap().items.is_empty()
    });
}

fn snapshot(h: &mut H, name: &str) {
    match h.render() {
        Ok(img) => {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/gui-snapshots");
            fs::create_dir_all(&dir).unwrap();
            img.save(dir.join(format!("{name}.png"))).unwrap();
        }
        Err(e) => eprintln!("note: no snapshot {name}: {e}"),
    }
}

// ---------- startup, loading, reload ----------

#[test]
fn startup_without_folder_asks_for_one() {
    let _s = serial();
    let mut h = harness([1280.0, 800.0]);
    h.run_steps(3);
    assert!(h.state().folder.is_none() && h.state().data.is_none() && h.state().loading.is_none());
    assert_has(&h, "Open your server's resources folder");
    assert_has(&h, "Open folder…");
    assert!(h.state().dark, "dark is the default, nothing was read from app.ron");
    assert!(!h.state().advanced);
}

#[test]
fn loading_shows_spinner_then_the_cars() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    open(&mut h, &f.root);
    h.step();
    if h.state().data.is_none() {
        assert_has(&h, "Finding your cars in");
    }
    wait(&mut h, "the folder scan", |a| a.data.is_some());
    let n = ws(&h).vehicles.len();
    assert_eq!(n, 5 + f.liveries as usize, "alpha ×2, lockd, brokn, ghost (+ gstbulgts1)");
    assert_eq!(car_count_line(&h), format!("{n} of {n} cars"));
    assert_has(&h, "Alpha Sprint");
    assert_has(&h, &f.root.file_name().unwrap().to_string_lossy());
}

#[test]
fn reload_resets_pack_and_livery_state() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    let first = h.state().data.clone().unwrap();
    {
        let a = h.state_mut();
        a.pack.selected.insert(0);
        a.pack.name = "half_made".into();
        a.selected = Some(1);
        a.livery.out_dir = "C:/somewhere".into();
        a.livery.new_folder = false;
    }
    settle(&mut h);
    click(&mut h, "Reload");
    assert!(h.state().data.is_none() && h.state().loading.is_some(), "reload starts a fresh scan");
    assert!(h.state().pack.selected.is_empty() && h.state().pack.name == "my_car_pack");
    assert!(h.state().livery.out_dir.is_empty() && h.state().livery.new_folder && h.state().livery.cars.is_none());
    assert_eq!(h.state().selected, None);
    wait(&mut h, "the rescan", |a| a.data.is_some());
    assert!(!Arc::ptr_eq(&first, h.state().data.as_ref().unwrap()));
    assert_eq!(ws(&h).vehicles.len(), first.ws.vehicles.len());
}

// ---------- car list ----------

#[test]
fn search_matches_name_spawn_make_and_resource() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    let n = ws(&h).vehicles.len();
    for (q, want) in [("alpha sprint", 2), ("LOCKD", 1), ("pegassi", 1), ("Bravado", 1), ("broken", 1), ("missing", 1), ("alpha", 2), ("zzz-nothing", 0), ("", n)] {
        h.state_mut().search = q.into();
        settle(&mut h);
        assert_eq!(car_count_line(&h), format!("{want} of {n} cars"), "search {q:?}");
    }
    // And through the real text field.
    h.state_mut().search.clear();
    settle(&mut h);
    let field = h.get_by(|n| n.placeholder().is_some_and(|p| p.starts_with(&icons::label(icons::SEARCH, "Search"))));
    field.focus();
    field.type_text("ghost");
    settle(&mut h);
    assert_eq!(h.state().search, "ghost");
    assert_eq!(car_count_line(&h), format!("1 of {n} cars"));
    assert_has(&h, "Ghost Rider");
    assert!(!has(&h, "Alpha Sprint"));
}

#[test]
fn filters_count_problems_and_locked_cars() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    let data = h.state().data.clone().unwrap();
    let n = data.ws.vehicles.len();
    let errors = (0..n).filter(|&i| data.severity(i) == Some(Level::Error)).count();
    let warnings = (0..n).filter(|&i| data.severity(i) == Some(Level::Warning)).count();
    let locked = data.ws.vehicles.iter().filter(|v| car_locked(&data.ws, v)).count();
    assert_eq!(locked, 1, "only lockd has an escrowed model");
    assert!(errors + warnings >= 3, "broken, missing and the duplicates have problems ({errors} + {warnings})");
    assert!(errors > 0 && warnings > 0, "the fixture has both ({errors} errors, {warnings} warnings)");

    let chip = |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
    click(&mut h, &chip(errors, "error", "errors"));
    assert!(h.state().filter == Filter::Errors);
    assert_eq!(car_count_line(&h), format!("{errors} of {n} cars"));
    assert!(has(&h, "Ghost Rider"), "a car with a missing model is an error");

    click(&mut h, &chip(warnings, "warning", "warnings"));
    assert!(h.state().filter == Filter::Warnings);
    assert_eq!(car_count_line(&h), format!("{warnings} of {n} cars"));
    assert!(!has(&h, "Ghost Rider"));

    click(&mut h, "1 locked");
    assert_eq!(car_count_line(&h), format!("1 of {n} cars"));
    assert_has(&h, "Locked Racer");
    assert!(!has(&h, "Ghost Rider"));

    // Filter and search combine.
    h.state_mut().search = "alpha".into();
    settle(&mut h);
    assert_eq!(car_count_line(&h), format!("0 of {n} cars"));
    click(&mut h, "All");
    assert_eq!(car_count_line(&h), format!("2 of {n} cars"));
}

/// Long folder paths make two-line rows wrap to three; the list still scrolls to its last car.
#[test]
fn car_list_scrolls_to_the_last_car_with_long_folders() {
    let _s = serial();
    let dir = tempfile::tempdir().unwrap();
    let deep = dir.path().join("[cars]/Gabz Vehicle shop data/ref/very long pack folder name");
    for i in 0..40 {
        let r = deep.join(format!("car_resource_{i:02}"));
        write(&r.join("fxmanifest.lua"), MANIFEST);
        write(&r.join("vehicles.meta"), vehicles_meta(&format!("car{i:02}"), "H", &format!("car{i:02}"), "OBEY"));
    }
    for size in [[800.0, 600.0], [1280.0, 800.0]] {
    let mut h = harness(size);
    loaded(&mut h, dir.path());
    let n = ws(&h).vehicles.len();
    assert_eq!(n, 40);
    let last = ws(&h).vehicles.last().unwrap().model.clone();
    let rows_rect = |h: &H| h.query_all_by(|n| n.role() == egui::accesskit::Role::Button && n.label().is_some_and(|l| l.contains(" · [cars]/"))).map(|n| n.rect()).collect::<Vec<_>>();
    let first = rows_rect(&h)[0];
    for _ in 0..40 {
        h.input_mut().events.push(egui::Event::PointerMoved(first.center()));
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
    }
    settle(&mut h);
    let row = h.query_all_by(|n| n.role() == egui::accesskit::Role::Button && n.label().is_some_and(|l| l.contains(&format!("\n{last} · ")))).next();
    let row = row.unwrap_or_else(|| panic!("the last car {last} isn't laid out after scrolling to the end; rows: {:?}", labels(&h).iter().filter(|l| l.contains(" · [cars]/")).collect::<Vec<_>>()));
    let r = row.rect();
    assert!(r.bottom() <= size[1] - 12.0, "{size:?}: the last car's row {r:?} is cut off at the bottom of the list");
    }
}

#[test]
fn clicking_a_car_selects_it_and_duplicates_are_told_apart() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    let rows: Vec<String> = by_label_contains(&h, "Alpha Sprint").iter().filter(|n| n.accesskit_node().role() == egui::accesskit::Role::Button).map(|n| n.accesskit_node().label().unwrap()).collect();
    assert_eq!(rows.len(), 2, "both copies are listed: {rows:?}");
    assert_ne!(rows[0], rows[1], "two copies of one resource must be distinguishable");
    assert!(rows.iter().any(|r| r.contains("[cars]/alpha")) && rows.iter().any(|r| r.contains("[other]/alpha")), "{rows:?}");

    let other = rows.iter().find(|r| r.contains("[other]/alpha")).unwrap().clone();
    click(&mut h, &other);
    let i = h.state().selected.expect("a car is selected");
    let w = ws(&h);
    assert_eq!(w.resources[w.vehicles[i].res].category, "[other]");
    assert_has(&h, "Spawn name");
    assert_has(&h, "alpha1");
    // Both copies are flagged as duplicates on the car page.
    assert!(h.state().data.as_ref().unwrap().issues[i].iter().any(|i| i.level != Level::Info), "duplicate copy has a problem");

    click(&mut h, "Overview");
    assert_eq!(h.state().selected, None);
    assert_has(&h, "Resources");
}

// ---------- car page ----------

const TABS: [Tab; 6] = [Tab::Summary, Tab::Model, Tab::Textures, Tab::Mods, Tab::Files, Tab::Meta];

/// Every tab of every car, in both modes, waiting for the background file reads.
#[test]
fn every_tab_renders_for_every_kind_of_car() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    h.state_mut().advanced = true;
    let n = ws(&h).vehicles.len();
    for i in 0..n {
        h.state_mut().selected = Some(i);
        for tab in TABS {
            h.state_mut().tab = tab;
            settle(&mut h);
            wait(&mut h, "file stats", |a| a.stats.values().all(Option::is_some) && a.thumbs.values().all(Option::is_some));
            assert!(h.state().tab == tab, "car {i} tab stayed");
            assert!(!has(&h, "Reading…"), "car {i}: stats spinner gone");
        }
    }

    let expect = |h: &mut H, model: &str, tab: Tab, text: &str| {
        let i = find_car(h, model);
        h.state_mut().selected = Some(i);
        h.state_mut().tab = tab;
        settle(h);
        wait(h, "file stats", |a| a.stats.values().all(Option::is_some) && a.thumbs.values().all(Option::is_some));
        assert!(has(h, text), "{model} {:?}: {text:?} missing. On screen:\n{:#?}", tab as u8, labels(h));
    };
    expect(&mut h, "lockd", Tab::Model, "encrypted with FiveM Asset Escrow");
    expect(&mut h, "lockd", Tab::Summary, "Yes, model files can't be opened");
    expect(&mut h, "lockd", Tab::Files, "locked");
    expect(&mut h, "lockd", Tab::Mods, "locked");
    expect(&mut h, "ghost", Tab::Model, "Not found.");
    expect(&mut h, "ghost", Tab::Textures, "Not found.");
    expect(&mut h, "ghost", Tab::Mods, "This car has no mod shop parts.");
    expect(&mut h, "ghost", Tab::Files, "0 files");
    expect(&mut h, "brokn", Tab::Model, "Can't read this file");
    expect(&mut h, "brokn", Tab::Meta, "vehicles.meta, line");
    expect(&mut h, "alpha1", Tab::Mods, "Carbon Wing");
    expect(&mut h, "alpha1", Tab::Mods, "no file here");
    expect(&mut h, "alpha1", Tab::Summary, "Obey");
    expect(&mut h, "alpha1", Tab::Meta, "handling.meta, line");
    expect(&mut h, "alpha1", Tab::Meta, "carcols.meta kit 801_alpha1_modkit");
    if f.liveries {
        expect(&mut h, "alpha1", Tab::Textures, "textures ·");
        // Thumbnails were decoded and drawn for the real .ytd.
        assert!(h.state().thumbs.values().any(|t| t.as_ref().is_some_and(|t| !t.is_empty())));
        assert!(h.query_all_by_role(egui::accesskit::Role::Image).count() > 0, "thumbnail images in the texture table");
        expect(&mut h, "gstbulgts1", Tab::Model, "Detail level");
        expect(&mut h, "gstbulgts1", Tab::Mods, "White Stripes");
    }
}

#[test]
fn advanced_toggle_shows_and_hides_meta_xml() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    h.state_mut().selected = Some(find_car(&h, "alpha1"));
    settle(&mut h);
    assert!(!has(&h, "Meta XML"));
    assert!(!has(&h, "txdName"));
    click(&mut h, "Advanced");
    assert!(h.state().advanced);
    assert_has(&h, "Meta XML");
    assert_has(&h, "txdName");
    click(&mut h, "Meta XML");
    assert!(h.state().tab == Tab::Meta);
    assert_has(&h, "vehicles.meta, line");
    click(&mut h, "Advanced");
    assert!(!h.state().advanced);
    assert!(h.state().tab == Tab::Summary, "hiding Meta XML falls back to Summary");
    assert!(!has(&h, "Meta XML"));
}

#[test]
fn health_card_matches_the_checks() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    let data = h.state().data.clone().unwrap();
    for (i, issues) in data.issues.iter().enumerate() {
        h.state_mut().selected = Some(i);
        settle(&mut h);
        let errors = issues.iter().filter(|i| i.level == Level::Error).count();
        let real = issues.iter().filter(|i| i.level != Level::Info).count();
        let notes = issues.len() - real;
        // The fixture has no add-on sounds, so the summary counts the checks only.
        let summary = health_summary(errors, real - errors, notes);
        assert_has(&h, "Health check");
        assert!(labels(&h).contains(&summary), "car {i}: {summary:?}");
        let pill = match (errors, real - errors) {
            (0, 0) => "Ready".to_string(),
            (0, w) => format!("{w} warning{}", if w == 1 { "" } else { "s" }),
            (e, _) => format!("{e} error{}", if e == 1 { "" } else { "s" }),
        };
        assert!(labels(&h).iter().any(|l| plain(l) == pill), "car {i}: the {pill:?} pill");
        // Errors and warnings are listed; notes fold into "N notes" (open when there's nothing else).
        for is in issues.iter().filter(|is| is.level != Level::Info || real == 0) {
            assert!(labels(&h).contains(&is.text), "car {i}: issue {:?} shown", is.text);
        }
        if notes > 0 {
            assert_has(&h, &format!("{notes} note"));
        }
        if issues.is_empty() {
            assert_has(&h, "No problems found");
        }
    }
    let ghost = find_car(&h, "ghost");
    assert!(data.issues[ghost].iter().any(|i| i.level == Level::Error && i.text.contains("ghost.yft")));
}

// ---------- overview ----------

#[test]
fn overview_tiles_and_resource_table_match_the_workspace() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1600.0, 900.0]);
    loaded(&mut h, &f.root);
    wait(&mut h, "the overview's livery action", |a| a.livery.cars.is_some());
    let data = h.state().data.clone().unwrap();
    let ws = &data.ws;
    let count = |l: Level| (0..data.issues.len()).filter(|&i| data.severity(i) == Some(l)).count();
    let (errors, warnings) = (count(Level::Error), count(Level::Warning));
    assert_has(&h, &format!("{} cars in {} resources", ws.vehicles.len(), ws.resources.len()));
    assert_has(&h, &format!("{errors} car{} errors", if errors == 1 { " has" } else { "s have" }));
    assert_has(&h, &format!("{warnings} car{} warnings", if warnings == 1 { " has" } else { "s have" }));
    assert_has(&h, "1 locked");

    // One filled button: the first step. It opens exactly the cars with errors.
    let first = if errors == 1 { "Show the car".to_string() } else { format!("Show the {errors} cars") };
    click(&mut h, &first);
    assert!(h.state().filter == Filter::Errors);
    assert_eq!(car_count_line(&h), format!("{errors} of {} cars", ws.vehicles.len()));
    click(&mut h, "Show them");
    assert!(h.state().filter == Filter::Warnings);

    // The optional livery action pushes the bottom of the nested table off screen.
    // Its rows are virtualized, so inspect the initial rows and the ones after a scroll.
    let mut pages = vec![labels(&h)];
    let table = find(&h, "broken").rect().center();
    for _ in 0..5 {
        h.input_mut().events.push(egui::Event::PointerMoved(table));
        h.input_mut().events.push(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -120.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        pages.push(labels(&h));
    }
    settle(&mut h);
    pages.push(labels(&h));
    // Table: for each resource, its name is followed by its car count and size.
    for (i, r) in ws.resources.iter().enumerate() {
        let cars = ws.vehicles.iter().filter(|v| v.res == i).count().to_string();
        let found = pages.iter().any(|page| page.windows(3).any(|w| w[0] == r.name && w[1] == cars && w[2] == mb(r.total_bytes)));
        assert!(found, "row for {} ({cars} cars, {})", r.name, mb(r.total_bytes));
    }
    let locked = ws.resources.iter().find(|r| r.name == "locked").unwrap();
    let count = icons::label(icons::LOCKED, &locked.escrowed_files().count().to_string());
    assert!(pages.iter().any(|page| page.contains(&count)));
}

// ---------- pack page ----------

fn checkbox<'a>(h: &'a H, starts: &'a str) -> Vec<Node<'a>> {
    h.query_all_by(move |n| n.role() == egui::accesskit::Role::CheckBox && n.label().is_some_and(|l| plain(&l).starts_with(starts))).collect()
}

#[test]
fn pack_select_check_and_build() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    click(&mut h, "Packs");
    assert_eq!(h.state().page, Page::Packs);
    assert_has(&h, "Pick the resources");
    assert!(disabled(&h, "Check pack"), "nothing ticked yet");
    assert!(disabled(&h, "Build pack…"));

    // The two alpha copies have distinguishable rows here too.
    let alphas: Vec<String> = checkbox(&h, "alpha").iter().map(|n| n.accesskit_node().label().unwrap()).collect();
    assert_eq!(alphas.len(), 2);
    assert_ne!(alphas[0], alphas[1], "duplicate resources in the pack list: {alphas:?}");

    for name in ["broken", "missing"] {
        checkbox(&h, name)[0].click();
        settle(&mut h);
    }
    assert_eq!(h.state().pack.selected.len(), 2);
    assert_has(&h, "2 selected");

    // Bad names block the check.
    for bad in ["", "my pack", "pack!", "ünï", "NuL", "com1", &"p".repeat(121)] {
        h.state_mut().pack.name = bad.into();
        settle(&mut h);
        assert_has(&h, "Use 1–120 letters, numbers");
        assert!(disabled(&h, "Check pack"), "name {bad:?}");
    }
    // Typed into the real field.
    h.state_mut().pack.name = "first_name".into();
    settle(&mut h);
    check_pack(&mut h);
    assert!(h.state().pack.plan.is_some());
    fn name_field(h: &H) -> Node<'_> {
        let name = h.state().pack.name.clone();
        h.get_by(move |n| n.role() == egui::accesskit::Role::TextInput && n.value().as_deref() == Some(name.as_str()))
    }
    retype(&mut h, name_field, "gk_test_pack");
    assert_eq!(h.state().pack.name, "gk_test_pack");
    assert!(h.state().pack.plan.is_none(), "renaming drops the old check");
    assert!(!has(&h, "Use only letters"));

    check_pack(&mut h);
    assert!(h.state().pack.plan.is_some());
    assert_has(&h, "Will write");
    assert_has(&h, "gk_test_pack");
    assert!(!disabled(&h, "Build pack…"));

    // The button opens a folder dialog; drive the same build with a temp folder instead.
    let ctx = h.ctx.clone();
    let out = f.work.clone();
    h.state_mut().pack.build_into(out.clone(), &ctx);
    exercise_write_guard(&mut h, &f.root, &out);
    wait(&mut h, "the pack build", |a| a.pack.building.is_none());
    match &h.state().pack.result {
        Some(Ok(p)) => assert_eq!(p, &[out.join("gk_test_pack")]),
        other => panic!("build failed: {other:?}"),
    }
    assert_has(&h, "Pack written to");
    assert_has(&h, "ensure gk_test_pack");
    assert!(out.join("gk_test_pack/fxmanifest.lua").is_file());

    // Changing the selection drops the plan and result.
    checkbox(&h, "missing")[0].click();
    settle(&mut h);
    assert!(h.state().pack.plan.is_none() && h.state().pack.result.is_none());
    assert!(!disabled(&h, "Check pack"), "one resource can be packed or split on its own");
}

#[test]
fn pack_checks_by_itself_after_the_ticks() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    click(&mut h, "Packs");
    assert_has(&h, "Tick resources on the left first");
    assert!(!has(&h, "Ready to build"));
    for name in ["broken", "missing"] {
        checkbox(&h, name)[0].click();
        settle(&mut h);
    }
    assert!(h.state().pack.plan.is_none(), "not checked yet, the ticks only just changed");
    // No click on Check pack: the plan shows up on its own.
    wait(&mut h, "the automatic pack check", |a| a.pack.plan.is_some());
    assert_has(&h, "Will write");
    assert!(has(&h, "Ready to build") || has(&h, "problem"), "the Build state is spelled out");
    // A change while the plan is showing starts over, and an invalid name doesn't check.
    h.state_mut().pack.name = "bad name".into();
    checkbox(&h, "missing")[0].click();
    settle(&mut h);
    assert!(h.state().pack.plan.is_none() && h.state().pack.checking.is_none());
    std::thread::sleep(std::time::Duration::from_millis(500));
    settle(&mut h);
    assert!(h.state().pack.plan.is_none() && h.state().pack.checking.is_none(), "no automatic check for a bad name");
    assert_has(&h, "Fix the pack name first");
}

#[test]
fn pack_copy_button_after_a_build() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    click(&mut h, "Packs");
    let (a, b) = (ws(&h).resources.iter().position(|r| r.name == "broken").unwrap(), ws(&h).resources.iter().position(|r| r.name == "missing").unwrap());
    h.state_mut().pack.selected.extend([a, b]);
    h.state_mut().pack.name = "gk_copy_pack".into();
    settle(&mut h);
    assert!(!has(&h, "Copy"), "nothing built yet");
    check_pack(&mut h);
    let ctx = h.ctx.clone();
    h.state_mut().pack.build_into(f.work.clone(), &ctx);
    wait(&mut h, "the pack build", |a| a.pack.building.is_none());
    assert!(matches!(&h.state().pack.result, Some(Ok(_))));
    assert_has(&h, "Copy");
    click(&mut h, "Copy");
}

#[test]
fn mcp_setup_uses_the_open_folder_and_resets_its_optional_permissions() {
    let _s = serial();
    let f = fixture();
    for (width, height, dark) in [(800.0, 600.0, true), (1440.0, 900.0, false)] {
        let mut h = harness([width, height]);
        loaded(&mut h, &f.root);
        h.state_mut().dark = dark;
        theme::use_dark(&h.ctx.clone(), dark);
        settle(&mut h);
        click(&mut h, "MCP…");
        // The test executable lives in deps/ without its packaged companion.
        // Use a file in the disposable fixture. This dialog only formats JSON.
        let server = f.work.join("garagekit-mcp.exe");
        write(&server, b"file marker");
        h.state_mut().mcp_setup.as_mut().unwrap().server = server;
        settle(&mut h);
        assert_has(&h, "Connect an AI client");
        assert_has(&h, "READ ONLY");
        assert_has(&h, &f.root.display().to_string());
        let build = "Build packs in a separate folder";
        let edit = "Allow conflict repairs with my confirmation";
        check_layout(&mut h, "MCP", &[build, edit, "Copy MCP config", "Close"]);
        snapshot(&mut h, if dark { "mcp_read_only_small" } else { "mcp_read_only_light" });
        assert!(!disabled(&h, "Copy MCP config"));
        click(&mut h, "Copy MCP config");
        assert_has(&h, "Copied");
        click(&mut h, build);
        click(&mut h, edit);
        assert!(!has(&h, "READ ONLY") && !has(&h, "Copied"));
        assert!(disabled(&h, "Copy MCP config"));
        assert_has(&h, "A Windows dialog asks before each edit");
        snapshot(&mut h, if dark { "mcp_permissions_small" } else { "mcp_permissions_light" });
        click(&mut h, "Close");
        assert!(h.state().mcp_setup.is_none());
        click(&mut h, "MCP…");
        assert_has(&h, "READ ONLY");
        h.key_press(egui::Key::Escape);
        settle(&mut h);
        assert!(h.state().mcp_setup.is_none());
    }
}

#[test]
fn pack_ignores_escrowed_cars_and_sounds_and_rechecks_when_toggled() {
    let _s = serial();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("resources");
    for (name, bytes) in [("tourer", "RSC7 free model"), ("coupe", "FXAP protected model")] {
        let r = root.join(name);
        write(&r.join("fxmanifest.lua"), MANIFEST);
        write(&r.join("vehicles.meta"), vehicles_meta(name, name, name, "OBEY"));
        write(&r.join(format!("stream/{name}.yft")), bytes);
    }
    let audio = root.join("audio");
    write(&audio.join("fxmanifest.lua"), "files { 'sfx/dlc_engine/*.awc' }\ndata_file 'AUDIO_WAVEPACK' 'sfx/dlc_engine'\n");
    write(&audio.join("sfx/dlc_engine/engine.awc"), b"waves");
    write(&audio.join(".fxap"), b"");
    let mut h = harness([800.0, 600.0]);
    loaded(&mut h, &root);
    click(&mut h, "Packs");
    let toggle = "Ignore escrowed resources";
    assert!(h.state().pack.ignore_escrowed);
    assert_has(&h, "2 locked resources skipped");
    assert_eq!(checkbox(&h, "tourer").len(), 1);
    assert!(checkbox(&h, "coupe").is_empty() && checkbox(&h, "audio").is_empty());
    click(&mut h, toggle);
    click(&mut h, "Select all");
    assert_eq!(h.state().pack.selected.len(), 3);
    check_pack(&mut h);
    assert!(disabled(&h, "Build pack…"));
    assert_has(&h, "coupe is escrowed");
    assert_has(&h, "audio is escrowed");
    snapshot(&mut h, "pack_escrow_blocked");

    // Also drop selected locked rows outside the current search.
    h.state_mut().pack.search = "tourer".into();
    settle(&mut h);
    click(&mut h, toggle);
    assert_eq!(h.state().pack.selected.len(), 1);
    assert!(h.state().pack.plan.as_ref().is_none_or(|p| !p.has_errors()), "the blocked plan is stale");
    wait(&mut h, "the automatic recheck", |a| a.pack.plan.is_some());
    assert!(!disabled(&h, "Build pack…"));
    assert_eq!(h.state().pack.plan.as_ref().unwrap().packs.len(), 1);
    snapshot(&mut h, "pack_escrow_ignored");
    let ctx = h.ctx.clone();
    let out = dir.path().join("out");
    h.state_mut().pack.build_into(out.clone(), &ctx);
    wait(&mut h, "the mixed pack build", |a| a.pack.building.is_none());
    let packed = Workspace::load(&out);
    assert_eq!(packed.resources.len(), 1);
    assert_eq!(packed.vehicles.len(), 1);
    assert_eq!(packed.vehicles[0].model, "tourer");
    assert!(!packed.resources[0].is_escrowed());
    assert!(packed.resources[0].files.iter().all(|f| !f.rel.contains("coupe") && !f.rel.ends_with(".awc")));
    assert_eq!(fs::read(root.join("coupe/stream/coupe.yft")).unwrap(), b"FXAP protected model");
    assert_eq!(fs::read(audio.join("sfx/dlc_engine/engine.awc")).unwrap(), b"waves");
    assert!(audio.join(".fxap").exists());

    click(&mut h, "Clear");
    click(&mut h, toggle);
    h.state_mut().pack.search = "coupe".into();
    settle(&mut h);
    click(&mut h, "Select all shown");
    check_pack(&mut h);
    assert!(disabled(&h, "Build pack…"));
    click(&mut h, toggle);
    assert!(h.state().pack.selected.is_empty() && h.state().pack.plan.is_none());
    assert!(disabled(&h, "Check pack") && disabled(&h, "Build pack…"));
    click(&mut h, toggle);
    loaded(&mut h, &root);
    assert!(!h.state().pack.ignore_escrowed, "a rescan keeps the preference");
}

#[test]
fn pack_select_all_skips_locked_and_follows_the_filter() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    click(&mut h, "Packs");
    click(&mut h, "Select all");
    let locked = ws(&h).resources.iter().position(|r| r.name == "locked").unwrap();
    let rows = checkbox(&h, "").len() - 1; // Exclude the escrow preference itself.
    assert_eq!(h.state().pack.selected.len(), rows - 1, "all visible resources except the second alpha");
    assert_has(&h, "1 locked resource skipped");
    assert!(checkbox(&h, "locked").is_empty());
    assert!(!h.state().pack.selected.contains(&locked));
    assert_eq!(h.state().pack.selected.iter().filter(|&&i| ws(&h).resources[i].name == "alpha").count(), 1, "one copy of a duplicated resource");
    click(&mut h, "Clear");
    h.state_mut().pack.search = "BROK".into();
    settle(&mut h);
    click(&mut h, "Select all shown");
    let broken = ws(&h).resources.iter().position(|r| r.name == "broken").unwrap();
    assert_eq!(h.state().pack.selected.iter().copied().collect::<Vec<_>>(), [broken]);
}

#[test]
fn pack_advanced_details_and_filter() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    click(&mut h, "Packs");
    h.state_mut().pack.search = "BROK".into();
    settle(&mut h);
    assert_eq!(checkbox(&h, "broken").len(), 1);
    assert_eq!(checkbox(&h, "").len(), 2, "filter result and escrow preference");
    h.state_mut().pack.search.clear();
    let (a, b) = (ws(&h).resources.iter().position(|r| r.name == "broken").unwrap(), ws(&h).resources.iter().position(|r| r.name == "missing").unwrap());
    h.state_mut().pack.selected.extend([a, b]);
    h.state_mut().advanced = true;
    settle(&mut h);
    check_pack(&mut h);
    assert_has(&h, "my_car_pack: generated fxmanifest.lua");
    click(&mut h, "my_car_pack: generated fxmanifest.lua");
    click(&mut h, "my_car_pack: files to copy");
    assert!(has(&h, "fx_version"), "manifest text shown");
}

// ---------- liveries page ----------

#[test]
fn liveries_page_before_the_car_scan_finishes() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    // Pretend the scan is still running: it already started, no result yet.
    wait(&mut h, "the livery scan", |a| a.livery.cars.is_some());
    h.state_mut().livery.cars = None;
    if f.liveries {
        let i = find_car(&h, "gstbulgts1");
        h.state_mut().selected = Some(i);
        settle(&mut h);
        assert!(disabled(&h, "Make liveries"), "the livery button is greyed out until the scan is done");
    }
    click(&mut h, "Liveries");
    assert_eq!(h.state().page, Page::Liveries);
    assert_has(&h, "Finding the cars that have liveries…");
    // Dropping images here is ignored (nothing to attach them to) and doesn't panic.
    let img = png(&f.work, "early.png", [1, 2, 3, 255]);
    drop_files(&mut h, None, &[img]);
    settle(&mut h);
    assert!(h.state().livery.rows.is_empty());
    click(&mut h, "Packs");
    click(&mut h, "Liveries");
    assert_has(&h, "Finding the cars");
}

#[test]
fn liveries_page_with_no_livery_cars() {
    let _s = serial();
    let f = fixture();
    fs::remove_dir_all(f.root.join("[cars]/livcar")).ok();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    go_liveries(&mut h);
    assert_has(&h, "None of your cars have liveries to copy from yet");
    assert_has(&h, "A livery car is one that already comes with at least one paint design");
    assert!(!has(&h, "VMT_LIVERY_MOD") && !has(&h, "YFT"), "Simple mode keeps to plain words");
    h.state_mut().advanced = true;
    settle(&mut h);
    assert_has(&h, "VMT_LIVERY_MOD");
}

#[test]
fn liveries_car_template_and_texture_pickers() {
    let _s = serial();
    let f = fixture();
    if !f.liveries {
        return;
    }
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    let i = find_car(&h, "gstbulgts1");
    h.state_mut().selected = Some(i);
    wait(&mut h, "the livery scan", |a| a.livery.cars.is_some());
    // The car page offers the livery maker for this car.
    click(&mut h, "Make liveries");
    assert_eq!(h.state().page, Page::Liveries);
    let car = h.state().livery.cars.as_ref().unwrap()[0].clone();
    assert_eq!(car.liveries.len(), 3);
    assert_has(&h, "Pick the car");
    assert_has(&h, "Liveries on this car (3)");
    assert_has(&h, "White Stripes");
    assert!(!h.state().livery.texture.is_empty(), "a texture is picked by default");
    // Simple mode names the livery by its mod shop name; Advanced by its model.
    assert!(h.query_all_by(|n| n.role() == egui::accesskit::Role::ComboBox && n.value().as_deref() == Some("White Stripes")).next().is_some());
    h.state_mut().advanced = true;
    settle(&mut h);

    // "Copy from" combo box.
    let g = h.state().livery.generation;
    click(&mut h, "bulgts_liv1");
    click(&mut h, "bulgts_liv2  ·  Blue Stripes");
    assert_eq!(h.state().livery.template, 1);
    assert!(h.state().livery.generation > g);

    // Texture combo box lists the template's textures.
    let textures = &car.liveries[1].textures;
    assert!(!textures.is_empty());
    let shown = format!("{}  ({})", textures[0].name_or_empty(), livery_page::tex_line(&textures[0]));
    click(&mut h, &shown);
    let options = h.query_all_by(|n| n.role() == egui::accesskit::Role::Button || n.role() == egui::accesskit::Role::ListBoxOption).filter(|n| n.accesskit_node().label().is_some_and(|l| textures.iter().any(|t| l.starts_with(t.name_or_empty()) && l.contains("mips")))).count();
    assert!(options >= textures.len(), "every texture is offered ({options})");
    h.key_press(egui::Key::Escape);
    settle(&mut h);

    // Clicking a livery card picks it as the template.
    click(&mut h, "Black Stripes");
    assert_eq!(h.state().livery.template, 2);
    assert_has(&h, "New liveries are built from bulgts_liv3.yft");
    assert_has(&h, "Next free livery");
}

#[test]
fn liveries_rows_status_edits_remove_and_clear() {
    let _s = serial();
    let f = fixture();
    if !f.liveries {
        return;
    }
    let mut h = harness([1600.0, 900.0]);
    let a = png(&f.work, "red_flames.png", [220, 20, 20, 255]);
    let b = png(&f.work, "blue-wave.png", [20, 20, 220, 255]);
    livery_ready(&mut h, &f, &[a.clone(), b.clone()]);
    let l = &h.state().livery;
    assert_eq!(l.rows[0].shop_name, "red flames", "shop name from the file name");
    assert_eq!(l.rows[1].shop_name, "blue wave");
    assert!(matches!(l.rows[0].save_as, SaveAs::New { .. }));
    assert!(l.check.as_ref().unwrap().is_ok(), "{:?}", l.check);
    // Status column: next free numbers.
    let names: Vec<String> = l.check.as_ref().unwrap().items.iter().map(|i| i.model_name.clone().unwrap()).collect();
    assert_ne!(names[0], names[1]);
    for n in &names {
        assert_has(&h, n);
    }
    assert_has(&h, "64 × 48");
    assert_has(&h, "red_flames.png");
    for text in ["red_flames.png", "64 × 48"] {
        let r = find(&h, text).rect();
        assert!(r.height() < 30.0 && r.width() > 40.0, "{text:?} is laid out on one line, not wrapped letter by letter: {r:?}");
    }
    // The remove button is reachable, not hidden under the side panel.
    let x = h.get_all_by_label(icons::REMOVE).next().unwrap().rect();
    let side = find(&h, "Preview").rect();
    assert!(x.right() <= side.left(), "{x:?} runs under the side panel at {side:?}");

    // Edit name, shop name, label through the fields.
    let field = h.query_all_by(|n| n.placeholder().is_some_and(|p| p.ends_with("(next free)"))).next().unwrap();
    field.focus();
    field.type_text("my_liv_9");
    settle(&mut h);
    assert_eq!(h.state().livery.rows[0].new_name, "my_liv_9");
    let label = h.query_all_by(|n| n.placeholder() == Some("auto")).next().unwrap();
    label.focus();
    label.type_text("MY_LABEL");
    settle(&mut h);
    wait(&mut h, "the re-check", |a| a.livery.check.is_some() && a.livery.checked_generation == a.livery.generation);
    let items = h.state().livery.items();
    assert!(matches!(&items[0].save_as, SaveAs::New { model_name } if model_name == "my_liv_9"));
    assert!(items.iter().any(|i| i.label.as_deref() == Some("MY_LABEL")));
    wait(&mut h, "status for the typed name", |a| a.livery.check.as_ref().is_some_and(|c| c.items.first().and_then(|i| i.model_name.as_deref()) == Some("my_liv_9")));
    assert_has(&h, "my_liv_9");

    // Save as → Replace through the row's combo box.
    h.query_all_by(|n| n.role() == egui::accesskit::Role::ComboBox && n.value().as_deref() == Some("a new livery")).next().unwrap().click();
    settle(&mut h);
    h.get_by_label_contains("Replace bulgts_liv2").click();
    settle(&mut h);
    assert!(matches!(h.state().livery.rows[0].save_as, SaveAs::Replace { existing_livery: 1 }));
    assert_has(&h, "REPLACE");
    assert_has(&h, "REPLACING");

    // The re-check landing moves the rows; click only once it is in.
    wait(&mut h, "the re-check", |a| a.livery.check.is_some() && a.livery.checked_generation == a.livery.generation);
    // Remove one row, then clear.
    h.get_all_by_label(icons::REMOVE).next().unwrap().click();
    settle(&mut h);
    assert_eq!(h.state().livery.rows.len(), 1);
    assert_eq!(h.state().livery.rows[0].path, b);
    click(&mut h, "Clear");
    assert!(h.state().livery.rows.is_empty());
    assert_has(&h, "No images yet");
    assert!(disabled(&h, "Make liveries"));
}

#[test]
fn liveries_unreadable_image_blocks_make() {
    let _s = serial();
    let f = fixture();
    if !f.liveries {
        return;
    }
    let mut h = harness([1600.0, 900.0]);
    let good = png(&f.work, "good.png", [200, 200, 0, 255]);
    livery_ready(&mut h, &f, &[good]);
    h.state_mut().livery.out_dir = f.work.join("out").display().to_string();
    h.state_mut().livery.dirty();
    wait(&mut h, "check", |a| a.livery.check.as_ref().is_some_and(Check::is_ok) && a.livery.checked_generation == a.livery.generation);
    assert!(!disabled(&h, "Make liveries"));

    let bad = f.work.join("bad.png");
    fs::write(&bad, b"not a png").unwrap();
    drop_files(&mut h, None, &[bad]);
    // Until the new check lands, Make must not act on the old result (frames that start with both rows).
    h.step();
    for _ in 0..6 {
        let rows = h.state().livery.rows.len();
        h.step();
        let l = &h.state().livery;
        if rows == 2 && !disabled(&h, "Make liveries") {
            assert_eq!(l.check.as_ref().map(|c| c.items.len()), Some(2), "Make is enabled from a check of the old row list");
        }
    }
    wait(&mut h, "the re-check", |a| a.livery.check.as_ref().is_some_and(|c| c.items.len() == 2));
    assert!(disabled(&h, "Make liveries"));
    assert_has(&h, icons::ERROR);
}

#[test]
fn liveries_make_into_a_new_folder() {
    let _s = serial();
    let f = fixture();
    if !f.liveries {
        return;
    }
    let mut h = harness([1600.0, 900.0]);
    let a = png(&f.work, "art_one.png", [220, 40, 80, 255]);
    let b = png(&f.work, "art_two.png", [30, 200, 90, 255]);
    livery_ready(&mut h, &f, &[a, b]);
    assert!(disabled(&h, "Make liveries"), "no output folder typed yet");

    let out = f.work.join("export");
    let field = h.get_by(|n| n.placeholder() == Some("Pick an empty or new folder"));
    field.focus();
    field.type_text(&out.display().to_string());
    settle(&mut h);
    wait(&mut h, "the check", |a| a.livery.check.as_ref().is_some_and(Check::is_ok) && a.livery.checked_generation == a.livery.generation);
    assert!(!disabled(&h, "Make liveries"));
    // Keeping the .dds files is an Advanced extra. The toggle's label flips it and counts as a change.
    assert!(!has(&h, "Also save the .dds textures"));
    h.state_mut().advanced = true;
    settle(&mut h);
    let g = h.state().livery.generation;
    assert!(!h.state().livery.save_dds);
    click(&mut h, "Also save the .dds textures");
    assert!(h.state().livery.save_dds);
    assert!(h.state().livery.generation > g, "toggling .dds by its label re-checks the job");
    click(&mut h, "Also save the .dds textures");
    assert!(!h.state().livery.save_dds);
    wait(&mut h, "the check", |a| a.livery.check.as_ref().is_some_and(Check::is_ok) && a.livery.checked_generation == a.livery.generation);

    click(&mut h, "Make liveries");
    assert!(h.state().livery.running || h.state().livery.report.is_some());
    wait(&mut h, "make", |a| !a.livery.running);
    match &h.state().livery.report {
        Some(Ok(r)) => {
            assert!(!r.written.is_empty());
            assert!(r.backups.is_empty(), "nothing in the resource is touched");
            assert!(r.written.iter().all(|p| p.starts_with(&out)), "{:?}", r.written);
        }
        other => panic!("make failed: {other:?}"),
    }
    assert_has(&h, "Done:");
    assert_has(&h, "Reload now");
    assert!(out.is_dir());
    // A second run into the same folder is refused by the check.
    h.state_mut().livery.dirty();
    wait(&mut h, "the check", |a| a.livery.check.is_some() && a.livery.checked_generation == a.livery.generation && !a.livery.check.as_ref().unwrap().is_ok());
    assert_has(&h, "Choose a new output folder");
    assert!(disabled(&h, "Make liveries"));
}

#[test]
fn liveries_make_into_the_resource() {
    let _s = serial();
    let f = fixture();
    if !f.liveries {
        return;
    }
    let mut h = harness([1600.0, 900.0]);
    let a = png(&f.work, "into.png", [10, 120, 250, 255]);
    livery_ready(&mut h, &f, &[a]);
    click(&mut h, "Into resource");
    assert!(!h.state().livery.new_folder);
    assert_has(&h, "Writes straight into the car's resource");
    wait(&mut h, "the check", |a| a.livery.check.as_ref().is_some_and(Check::is_ok) && a.livery.checked_generation == a.livery.generation);
    let before = fs::read(f.root.join("[cars]/livcar/carcols.meta")).unwrap();
    click(&mut h, "Make liveries");
    exercise_write_guard(&mut h, &f.root, &f.work);
    wait(&mut h, "make", |a| !a.livery.running);
    let Some(Ok(r)) = &h.state().livery.report else { panic!("make failed: {:?}", h.state().livery.report) };
    assert!(!r.backups.is_empty(), "changed files are backed up");
    assert!(r.instructions_path.with_file_name("RESTORE.txt").is_file());
    assert_has(&h, "Undo instructions");
    assert_ne!(fs::read(f.root.join("[cars]/livcar/carcols.meta")).unwrap(), before, "the kit got the new livery");
    assert_has(&h, "Done:");
    // Reload sees the new livery.
    click(&mut h, "Reload");
    wait(&mut h, "the rescan", |a| a.data.is_some());
    go_liveries(&mut h);
    assert_eq!(h.state().livery.cars.as_ref().unwrap()[0].liveries.len(), 4);
}

#[test]
fn liveries_reload_now_after_a_make() {
    let _s = serial();
    let f = fixture();
    if !f.liveries {
        return;
    }
    let mut h = harness([1600.0, 900.0]);
    let a = png(&f.work, "fresh.png", [250, 120, 10, 255]);
    livery_ready(&mut h, &f, &[a]);
    assert!(!has(&h, "Reload now"), "nothing to reload for before a make");
    click(&mut h, "Into resource");
    wait(&mut h, "the check", |a| a.livery.check.as_ref().is_some_and(Check::is_ok) && a.livery.checked_generation == a.livery.generation);
    click(&mut h, "Make liveries");
    wait(&mut h, "make", |a| !a.livery.running);
    assert!(matches!(h.state().livery.report, Some(Ok(_))), "make failed: {:?}", h.state().livery.report);
    assert_has(&h, "Reload now");
    assert!(!has(&h, "Reload the folder"));

    let first = h.state().data.clone().unwrap();
    click(&mut h, "Reload now");
    assert!(h.state().loading.is_some() || h.state().data.as_ref().is_some_and(|d| !Arc::ptr_eq(d, &first)), "Reload now starts a fresh scan");
    wait(&mut h, "the rescan", |a| a.data.as_ref().is_some_and(|d| !Arc::ptr_eq(d, &first)));
    assert_eq!(h.state().page, Page::Liveries, "still on the Liveries page");
    wait(&mut h, "the livery car scan", |a| a.livery.cars.is_some());
    assert_eq!(h.state().livery.cars.as_ref().unwrap()[0].liveries.len(), 4, "the new livery is listed");
    assert_has(&h, "Liveries on this car (4)");
    assert!(h.state().livery.rows.is_empty() && !has(&h, "Reload now"));
}

/// Exercise this page independently of the other pages' layout checks.
#[test]
fn liveries_layout_and_snapshots_in_both_modes() {
    let _s = serial();
    let f = fixture();
    if !f.liveries { return; }
    for (size, prefix) in [([800.0, 600.0], "small_liveries"), ([1280.0, 800.0], "liveries")] {
        for advanced in [false, true] {
            for dark in [true, false] {
                let mut h = harness(size);
                loaded(&mut h, &f.root);
                go_liveries(&mut h);
                h.state_mut().advanced = advanced;
                h.state_mut().dark = dark;
                theme::use_dark(&h.ctx.clone(), dark);
                settle(&mut h);
                let mode = if advanced { "advanced" } else { "simple" };
                let palette = if dark { "dark" } else { "light" };
                snapshot(&mut h, &format!("{prefix}_{mode}_{palette}_empty"));
                let img = png(&f.work, "layout.png", [200, 20, 30, 255]);
                drop_files(&mut h, None, &[img]);
                wait(&mut h, "image check", |a| a.livery.check.is_some() && !a.livery.thumbs.is_empty());
                snapshot(&mut h, &format!("{prefix}_{mode}_{palette}"));
                check_layout(&mut h, "liveries", &["Make liveries", "Add images…", "New folder", "Into resource"]);
                if advanced {
                    check_layout(&mut h, "DDS", &["Texture (DDS)", "FORMAT", "SIZE", "MEMORY"]);
                }
            }
        }
    }
}

#[test]
fn liveries_texture_step_is_advanced_only() {
    let _s = serial();
    let f = fixture();
    if !f.liveries {
        return;
    }
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    go_liveries(&mut h);
    let advanced_only = ["Texture (DDS)", "Mod kit", "Next free livery", "Also save the .dds textures", "mipmaps"];
    for step in ["Pick the car", "Add your images", "Make"] {
        assert!(labels(&h).iter().any(|l| l == step), "step {step:?} is shown");
    }
    for extra in advanced_only {
        assert!(!has(&h, extra), "{extra:?} is hidden in Simple mode");
    }
    let default = h.state().livery.texture.clone();
    assert!(!default.is_empty());

    h.state_mut().advanced = true;
    settle(&mut h);
    for extra in advanced_only {
        assert_has(&h, extra);
    }
    assert!(h.query_all_by(|n| n.role() == egui::accesskit::Role::ComboBox && n.value().is_some_and(|v| v.starts_with(&default) && v.contains("mips"))).next().is_some(), "the texture picker shows {default}");

    // A texture picked in Advanced doesn't linger, unseen, in Simple mode.
    let textures: Vec<String> = h.state().livery.cars.as_ref().unwrap()[0].liveries[0].textures.iter().map(|t| t.name_or_empty().to_string()).collect();
    if let Some(other) = textures.iter().find(|t| **t != default) {
        h.state_mut().livery.texture = other.clone();
        settle(&mut h);
        assert_eq!(&h.state().livery.texture, other, "Advanced keeps the picked texture");
    }
    h.state_mut().advanced = false;
    settle(&mut h);
    assert!(!has(&h, "Texture (DDS)"));
    assert_eq!(h.state().livery.texture, default, "Simple mode uses the livery's own texture");
}

#[test]
fn liveries_drop_onto_a_livery_replaces_it() {
    let _s = serial();
    let f = fixture();
    if !f.liveries {
        return;
    }
    let mut h = harness([1600.0, 900.0]);
    loaded(&mut h, &f.root);
    go_liveries(&mut h);
    let card = h.get_by_label("Blue Stripes").rect().center();
    let img = png(&f.work, "replacement.png", [90, 90, 90, 255]);
    drop_files(&mut h, Some(card), &[img]);
    settle(&mut h);
    let rows: Vec<_> = h.state().livery.rows.iter().map(|r| r.save_as.clone()).collect();
    assert_eq!(rows.len(), 1, "one dropped image is one row: {rows:?}");
    assert!(matches!(rows[0], SaveAs::Replace { existing_livery: 1 }), "{rows:?}");

    // Dropping elsewhere adds a new livery.
    let other = png(&f.work, "elsewhere.png", [9, 9, 9, 255]);
    drop_files(&mut h, Some(egui::pos2(700.0, 450.0)), &[other]);
    settle(&mut h);
    let rows: Vec<_> = h.state().livery.rows.iter().map(|r| r.save_as.clone()).collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert!(matches!(rows[1], SaveAs::New { .. }));
    // Non-images are ignored.
    drop_files(&mut h, None, &[f.root.join("[cars]/alpha/vehicles.meta")]);
    settle(&mut h);
    assert_eq!(h.state().livery.rows.len(), 2);
}

// ---------- themes and small windows ----------

#[test]
fn dark_light_switching() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    assert!(theme::pal().window == theme::DARK.window);
    click(&mut h, icons::LIGHT);
    assert!(!h.state().dark);
    assert!(theme::pal().window == theme::LIGHT.window);
    assert_eq!(h.ctx.theme(), egui::Theme::Light);
    click(&mut h, icons::DARK);
    assert!(h.state().dark);
    assert_eq!(h.ctx.theme(), egui::Theme::Dark);
    assert!(theme::pal().window == theme::DARK.window);
}

/// Each control in `needed` can be scrolled into view, has a usable size and lies inside the
/// window; once all are scrolled to, the visible ones don't overlap; no text field is a sliver.
#[track_caller]
fn check_layout(h: &mut H, page: &str, needed: &[&str]) {
    let screen = h.ctx.content_rect().expand(1.0);
    for want in needed {
        find(h, want).scroll_to_me();
        h.run_steps(10);
        let r = find(h, want).rect();
        assert!(r.width() >= 16.0 && r.height() >= 12.0, "{page}: {want:?} is squashed to {r:?}");
        assert!(screen.contains_rect(r), "{page}: {want:?} at {r:?} is outside the window {screen:?}");
    }
    let rects: Vec<(&str, egui::Rect)> = needed.iter().map(|w| (*w, find(h, w).rect())).filter(|(_, r)| screen.contains_rect(*r)).collect();
    for (i, (a, ra)) in rects.iter().enumerate() {
        for (b, rb) in &rects[i + 1..] {
            assert!(ra.intersect(*rb).area() < 4.0 || !ra.intersects(*rb), "{page}: {a:?} {ra:?} overlaps {b:?} {rb:?}");
        }
    }
    for n in h.query_all_by(|n| matches!(n.role(), egui::accesskit::Role::TextInput | egui::accesskit::Role::ComboBox)) {
        let r = n.rect();
        if screen.contains_rect(r) {
            assert!(r.width() >= 40.0, "{page}: a field is only {:.0}px wide ({:?} {:?})", r.width(), n.accesskit_node().placeholder(), n.accesskit_node().value());
        }
    }
}

/// Pages at the minimum window size in both themes: no panic, and the controls a user needs are
/// laid out with a real size inside the window.
#[test]
fn conflicts_layout_and_snapshots() {
    let _s = serial();
    let f = fixture();
    for (size, prefix) in [([800.0, 600.0], "small_conflicts"), ([1280.0, 800.0], "conflicts")] {
        for advanced in [false, true] {
            for dark in [true, false] {
                let mut h = harness(size);
                loaded(&mut h, &f.root);
                click(&mut h, "Conflicts");
                click(&mut h, "Show info");
                h.state_mut().advanced = advanced;
                h.state_mut().dark = dark;
                theme::use_dark(&h.ctx.clone(), dark);
                settle(&mut h);
                assert_has(&h, "Conflicts between your resources");
                snapshot(&mut h, &format!("{prefix}_{}_{}", if advanced { "advanced" } else { "simple" }, if dark { "dark" } else { "light" }));
            }
        }
    }
}

#[test]
fn every_page_at_the_minimum_window_size() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([800.0, 600.0]);
    loaded(&mut h, &f.root);
    wait(&mut h, "the livery scan", |a| a.livery.cars.is_some());
    let check = check_layout;
    for dark in [true, false] {
        h.state_mut().dark = dark;
        theme::use_dark(&h.ctx.clone(), dark);
        let mode = if dark { "dark" } else { "light" };

        h.state_mut().selected = None;
        settle(&mut h);
        snapshot(&mut h, &format!("small_overview_{mode}"));
        let first = labels(&h).into_iter().map(|l| plain(&l)).find(|l| l.starts_with("Show the")).expect("the first Next step's button");
        check(&mut h, "overview", &["Reload", "MCP…", "Overview", "Packs", "Liveries", "Advanced", "Scan again", "All", "1 locked", &first]);

        for tab in TABS {
            h.state_mut().advanced = true;
            h.state_mut().selected = Some(find_car(&h, if f.liveries { "gstbulgts1" } else { "alpha1" }));
            h.state_mut().tab = tab;
            settle(&mut h);
            wait(&mut h, "file stats", |a| a.stats.values().all(Option::is_some) && a.thumbs.values().all(Option::is_some));
            check(&mut h, "car page", &["Summary", "Model", "Textures", "Files", "Meta XML", "Open folder…", "Reload", "Advanced"]);
        }
        snapshot(&mut h, &format!("small_car_{mode}"));

        click(&mut h, "Packs");
        snapshot(&mut h, &format!("small_pack_{mode}"));
        check(&mut h, "packs", &["Ignore escrowed resources", "Check pack", "Build pack…", "Select all", "Clear"]);

        click(&mut h, "Liveries");
        if f.liveries {
            if h.state().livery.rows.is_empty() {
                let img = png(&f.work, "small.png", [200, 10, 10, 255]);
                drop_files(&mut h, None, &[img]);
                wait(&mut h, "thumbnail", |a| !a.livery.thumbs.is_empty() && a.livery.check.is_some());
            }
            snapshot(&mut h, &format!("small_liveries_{mode}"));
            check(&mut h, "liveries", &["Make liveries", "Add images…", "New folder", "Into resource"]);
        }
        h.state_mut().page = Page::Home;
    }
}

#[test]
fn snapshots_at_normal_size() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    h.run_steps(2);
    snapshot(&mut h, "start");
    loaded(&mut h, &f.root);
    wait(&mut h, "the livery scan", |a| a.livery.cars.is_some());
    snapshot(&mut h, "overview");
    h.state_mut().selected = Some(find_car(&h, if f.liveries { "alpha1" } else { "brokn" }));
    h.state_mut().tab = Tab::Textures;
    settle(&mut h);
    wait(&mut h, "file stats", |a| a.stats.values().all(Option::is_some) && a.thumbs.values().all(Option::is_some));
    snapshot(&mut h, "car_textures");
    h.state_mut().selected = Some(find_car(&h, "lockd"));
    h.state_mut().tab = Tab::Summary;
    settle(&mut h);
    snapshot(&mut h, "car_locked");
    let (a, b) = (ws(&h).resources.iter().position(|r| r.name == "broken").unwrap(), ws(&h).resources.iter().position(|r| r.name == "missing").unwrap());
    h.state_mut().pack.selected.extend([a, b]);
    click(&mut h, "Packs");
    check_pack(&mut h);
    snapshot(&mut h, "pack");
    if f.liveries {
        click(&mut h, "Liveries");
        let img = png(&f.work, "snap.png", [240, 80, 50, 255]);
        drop_files(&mut h, None, &[img]);
        wait(&mut h, "thumbnail", |a| !a.livery.thumbs.is_empty() && a.livery.check.is_some() && a.livery.checked_generation == a.livery.generation);
        settle(&mut h);
        snapshot(&mut h, "liveries");
        click(&mut h, icons::LIGHT);
        snapshot(&mut h, "liveries_light");
        click(&mut h, icons::DARK);
    }
}

// ---------- the real folder ----------

/// Over a real server folder (`GARAGEKIT_TEST_SERVER`): every page, the filters,
/// every car's Summary and Health, a sample of cars on every tab, and the livery scan.
/// Ignored by default: it needs that folder and takes a while.
/// Run: cargo test -p garagekit --release -- --ignored real_folder_smoke --nocapture
#[test]
#[ignore = "needs GARAGEKIT_TEST_SERVER (read-only) and takes minutes"]
fn real_folder_smoke() {
    let _s = serial();
    let root = &real_addons();
    assert!(root.is_dir(), "set GARAGEKIT_TEST_SERVER to a FiveM resources folder");
    let mut h = harness([1280.0, 800.0]);
    let t = Instant::now();
    loaded(&mut h, root);
    let n = ws(&h).vehicles.len();
    eprintln!("scan: {} resources, {n} cars in {:.1?}", ws(&h).resources.len(), t.elapsed());
    assert!(n > 500);
    assert_eq!(car_count_line(&h), format!("{n} of {n} cars"));
    for (filter, label) in [(Filter::Errors, "Errors"), (Filter::Warnings, "Warnings"), (Filter::Locked, "Locked"), (Filter::All, "All")] {
        h.state_mut().filter = filter;
        settle(&mut h);
        eprintln!("{label}: {}", car_count_line(&h));
    }
    snapshot(&mut h, "real_overview");
    // Every car's fix review builds (it only reads files), quickly.
    wait(&mut h, "the sound check", |a| a.data.as_ref().is_some_and(|d| d.sounds.get().is_some()));
    let data = h.state().data.clone().unwrap();
    let t = Instant::now();
    let (mut cars, mut rows) = (0, 0);
    for i in 0..n {
        let r = fix_review::Review::for_car(&data, i, None);
        assert!(r.rows.len() >= fix_review::Review::count(&data, i).min(1), "car {i} offers fixes but none are listed");
        cars += usize::from(!r.rows.is_empty());
        rows += r.rows.len();
    }
    eprintln!("fix reviews: {cars} cars with {rows} fixes, built in {:.1?}", t.elapsed());
    let most = (0..n).max_by_key(|&i| fix_review::Review::for_car(&data, i, None).rows.len()).unwrap();
    h.state_mut().selected = Some(most);
    h.state_mut().review = Some(fix_review::Review::for_car(&data, most, None));
    settle(&mut h);
    snapshot(&mut h, "real_fix_review");
    h.state_mut().review = None;
    // The Conflicts page's ID fixes, planned only (reads files, writes nothing).
    let fixable: Vec<_> = data.conflicts.iter().filter(|c| garagekit_meta::fixes::id_fix_kind(c).is_some()).collect();
    let plan = garagekit_meta::fixes::plan_id_changes(&data.ws, &fixable);
    let blocked: Vec<_> = plan.iter().filter_map(|p| p.as_ref().err()).collect();
    eprintln!("ID clashes: {} fixable, {} changes planned, {} can't be changed", fixable.len(), plan.len() - blocked.len(), blocked.len());
    let mut why: std::collections::BTreeMap<&str, usize> = Default::default();
    for (_, w) in &blocked {
        *why.entry(w.split(" in ").next().unwrap_or(w)).or_default() += 1;
    }
    eprintln!("  why not: {why:?}");
    let pairs = data.conflicts.iter().filter(|c| c.level != Level::Info).flat_map(garagekit_meta::fixes::clash_pairs);
    let copies = garagekit_meta::fixes::copy_skips(&data.ws, pairs);
    for c in &copies {
        eprintln!("  copy{}: {} ({} stream files) of {}", if c.same_name { " (same name)" } else { "" }, garagekit_meta::fixes::where_in(&data.ws, c.res), c.files, garagekit_meta::fixes::where_in(&data.ws, c.of));
    }
    h.state_mut().review = Some(fix_review::Review::for_conflicts(&data, &(0..data.conflicts.len()).filter(|&i| garagekit_meta::fixes::id_fix_kind(&data.conflicts[i]).is_some()).collect::<Vec<_>>()));
    settle(&mut h);
    snapshot(&mut h, "real_conflict_review");
    h.state_mut().review = None;
    for i in 0..n {
        h.state_mut().selected = Some(i);
        h.state_mut().tab = Tab::Summary;
        h.step();
    }
    h.state_mut().advanced = true;
    let sample: Vec<usize> = (0..n).step_by((n / 40).max(1)).collect();
    for &i in &sample {
        h.state_mut().selected = Some(i);
        for tab in TABS {
            h.state_mut().tab = tab;
            h.step();
            wait(&mut h, "file stats", |a| a.stats.values().all(Option::is_some) && a.thumbs.values().all(Option::is_some));
        }
    }
    snapshot(&mut h, "real_car");
    click(&mut h, "Packs");
    snapshot(&mut h, "real_pack");
    let t = Instant::now();
    click(&mut h, "Liveries");
    wait(&mut h, "the livery scan", |a| a.livery.cars.is_some());
    let cars = h.state().livery.cars.as_ref().unwrap().len();
    eprintln!("livery cars: {cars} (scan finished {:.1?} after opening the page)", t.elapsed());
    for c in 0..cars.min(30) {
        h.state_mut().livery.car = c;
        h.state_mut().livery.reset_car();
        settle(&mut h);
    }
    snapshot(&mut h, "real_liveries");
    eprintln!("total {:.1?}", t.elapsed());
}

/// Every fix GarageKit offers, applied car by car through the review with its default ticks,
/// the way a user would: Apply, Close (reload), next car. CHANGES FILES: point it at a copy.
#[test]
#[ignore = "needs GARAGEKIT_TEST_FIX_COPY, a throwaway COPY of a server folder (it writes files)"]
fn fix_everything_on_a_copy() {
    let _s = serial();
    let root = std::env::var_os("GARAGEKIT_TEST_FIX_COPY").map(PathBuf::from).expect("set GARAGEKIT_TEST_FIX_COPY");
    assert!(root.is_dir());
    let canon = |p: &Path| fs::canonicalize(p).ok();
    assert!(canon(&root) != canon(&real_addons()), "never the real folder");
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &root);
    let ready = |h: &mut H| wait(h, "the reload and sound check", |a| a.loading.is_none() && a.data.as_ref().is_some_and(|d| d.sounds.get().is_some()));
    // Close reads the folder again: wait for the new scan, not the one already on screen.
    let close = |h: &mut H| {
        let old = Arc::as_ptr(h.state().data.as_ref().unwrap());
        click(h, "Close");
        wait(h, "the review to close", |a| a.review.is_none());
        wait(h, "the reload", |a| a.loading.is_none() && a.data.as_ref().is_some_and(|d| !std::ptr::eq(Arc::as_ptr(d), old)));
        wait(h, "the sound check", |a| a.data.as_ref().is_some_and(|d| d.sounds.get().is_some()));
    };
    ready(&mut h);
    let tally = |d: &Loaded| {
        let n = d.ws.vehicles.len();
        let worst_is = |l| (0..n).filter(|&i| d.severity(i) == Some(l)).count();
        (worst_is(Level::Error), worst_is(Level::Warning), (0..n).filter(|&i| fix_review::Review::count(d, i) > 0).count())
    };
    let before = tally(&h.state().data.clone().unwrap());
    let t = Instant::now();
    let (mut tried, mut ok, mut failed) = (std::collections::HashSet::new(), 0, vec![]);
    loop {
        let data = h.state().data.clone().unwrap();
        let key = |i: usize| (data.ws.resources[data.ws.vehicles[i].res].root.clone(), data.ws.vehicles[i].model.clone());
        let Some(i) = (0..data.ws.vehicles.len()).find(|&i| fix_review::Review::count(&data, i) > 0 && !tried.contains(&key(i))) else { break };
        tried.insert(key(i));
        let review = fix_review::Review::for_car(&data, i, None);
        let ticked = review.rows.iter().filter(|r| r.on).count();
        eprintln!("{} ({}): {ticked} of {} fixes ticked", data.ws.nice_name(&data.ws.vehicles[i]), data.ws.resources[data.ws.vehicles[i].res].name, review.rows.len());
        if ticked == 0 {
            continue;
        }
        h.state_mut().selected = Some(i);
        h.state_mut().review = Some(review);
        settle(&mut h);
        let apply = labels(&h).into_iter().map(|l| plain(&l)).find(|l| l.starts_with("Apply ")).expect("the Apply button");
        click(&mut h, &apply);
        wait(&mut h, "the fixes", |a| a.review.as_ref().is_some_and(|r| r.results().is_some()));
        for (good, line) in h.state().review.as_ref().unwrap().results().unwrap() {
            eprintln!("    {} {line}", if *good { "ok  " } else { "FAIL" });
            if *good {
                ok += 1;
            } else {
                failed.push(line.clone());
            }
        }
        close(&mut h);
    }
    // Then every ID clash on the Conflicts page, all ticked.
    let id_clashes = |h: &H| h.state().data.as_ref().unwrap().conflicts.iter().filter(|c| garagekit_meta::fixes::id_fix_kind(c).is_some()).count();
    let clashes_before = id_clashes(&h);
    click(&mut h, "Conflicts");
    let b = labels(&h).into_iter().map(|l| plain(&l)).find(|l| l.starts_with("Fix ") && l.contains(" clash")).expect("the Fix clashes button");
    click(&mut h, &b);
    let apply = labels(&h).into_iter().map(|l| plain(&l)).find(|l| l.starts_with("Apply ")).expect("the Apply button");
    if apply == "Apply 0 fixes" {
        eprintln!("no ID clash left that GarageKit can change");
        click(&mut h, "Cancel");
    } else {
    click(&mut h, &apply);
    wait(&mut h, "the ID fixes", |a| a.review.as_ref().is_some_and(|r| r.results().is_some()));
    for (good, line) in h.state().review.as_ref().unwrap().results().unwrap() {
        if !*good || line.contains("files changed") {
            eprintln!("    {} {line}", if *good { "ok  " } else { "FAIL" });
        }
        if !*good {
            failed.push(line.clone());
        }
    }
    close(&mut h);
    }
    eprintln!("ID clashes {clashes_before} -> {}", id_clashes(&h));
    let after = tally(&h.state().data.clone().unwrap());
    eprintln!("
{} cars, {ok} changes made, {} failed, in {:.0?}", tried.len(), failed.len(), t.elapsed());
    eprintln!("cars with errors {} -> {}, with warnings {} -> {}, with fixes offered {} -> {}", before.0, after.0, before.1, after.1, before.2, after.2);
    assert!(failed.is_empty(), "repairs failed: {failed:?}");
    assert!(after.0 <= before.0, "no fix may add errors");
}

/// Non-ASCII characters inside string literals of the GUI sources (skips comments).
fn ui_symbols() -> std::collections::BTreeSet<char> {
    let mut out = std::collections::BTreeSet::new();
    for src in [include_str!("main.rs"), include_str!("pack_page.rs"), include_str!("livery_page.rs"), include_str!("theme.rs"), include_str!("fix_review.rs")] {
        let (mut in_str, mut chars) = (false, src.chars().peekable());
        while let Some(c) = chars.next() {
            match (in_str, c) {
                (false, '/') if chars.peek() == Some(&'/') => {
                    for c in chars.by_ref() {
                        if c == '\n' {
                            break;
                        }
                    }
                }
                (false, '\'') => {
                    // A char literal like '"' or '_'; lifetimes are skipped the same way.
                    if chars.peek() == Some(&'\\') {
                        chars.next();
                    }
                    chars.next();
                }
                (false, '"') => in_str = true,
                (true, '\\') => {
                    chars.next();
                }
                (true, '"') => in_str = false,
                (true, c) if !c.is_ascii() => {
                    out.insert(c);
                }
                _ => {}
            }
        }
    }
    out
}

/// Every symbol the GUI writes has a font on this machine (with the system fallback eframe adds),
/// in both the body and the semibold button font. A missing one shows as a box in the app.
#[test]
fn every_ui_symbol_has_a_glyph() {
    let _s = serial();
    let mut symbols = ui_symbols();
    assert!(symbols.contains(&'·'), "the scan finds the symbols: {symbols:?}");
    symbols.extend(icons::ALL.iter().flat_map(|s| s.chars()));
    let text: String = symbols.iter().collect();
    for c in &symbols {
        eprintln!("checking U+{:04X} {c}", *c as u32);
    }
    let mut h = Harness::builder()
        .with_context_setup(|ctx| {
            ctx.add_font_provider(Arc::new(egui_system_font_provider::SystemFontProvider::new()));
            theme::install(ctx);
        })
        .build_ui(move |ui| {
            for c in text.chars() {
                ui.label(c.to_string());
                ui.label(RichText::new(c.to_string()).font(theme::semibold(14.0)));
            }
        });
    h.run_steps(2);
}

// ---------- workers that die, engine sounds ----------

#[test]
fn a_crashed_folder_scan_shows_an_error_with_retry() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    let (tx, rx) = channel();
    drop(tx);
    h.state_mut().folder = Some(f.root.clone());
    h.state_mut().loading = Some(rx);
    settle(&mut h);
    assert!(h.state().loading.is_none());
    assert_has(&h, "Couldn't read this folder (internal error)");
    click(&mut h, "Retry");
    wait(&mut h, "the folder scan", |a| a.data.is_some());
}

fn exercise_write_guard(h: &mut H, root: &Path, other: &Path) {
    let ctx = h.ctx.clone();
    assert!(h.state().write_status().is_some());
    h.state_mut().open(root.to_owned(), &ctx);
    h.state_mut().open(other.to_owned(), &ctx);
    assert!(h.state().write_status().is_some() && h.state().loading.is_none());
    h.input_mut().dropped_files.push(Arc::new(Dropped(other.to_owned())));
    h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
    h.step();
    assert!(h.output().viewport_output.values().any(|v| v.commands.iter().any(|c| matches!(c, egui::ViewportCommand::CancelClose))));
    assert_eq!(h.state().folder.as_deref(), Some(root));
    assert!(h.state().loading.is_none());
}

#[test]
fn active_writes_keep_the_folder_receivers_and_cancel_close() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    let ctx = h.ctx.clone();
    let (tx, rx) = channel();
    h.state_mut().pack.building = Some(rx);
    for other in [&f.root, &f.work] {
        h.state_mut().open(other.clone(), &ctx);
        assert!(h.state().pack.building.is_some());
        assert!(h.state().loading.is_none());
    }
    h.input_mut().dropped_files.push(Arc::new(Dropped(f.work.clone())));
    h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().events.push(egui::ViewportEvent::Close);
    h.step();
    assert!(h.output().viewport_output.values().any(|v| v.commands.iter().any(|c| matches!(c, egui::ViewportCommand::CancelClose))));
    assert!(h.state().folder.as_ref() == Some(&f.root) && h.state().page == Page::Packs);
    assert!(disabled(&h, "Reload"));
    tx.send(Ok(vec![f.work.join("done")])).unwrap();
    settle(&mut h);
    assert!(matches!(&h.state().pack.result, Some(Ok(paths)) if paths[0].ends_with("done")));
    h.state_mut().livery.running = true;
    h.state_mut().open(f.work.clone(), &ctx);
    h.input_mut().dropped_files.push(Arc::new(Dropped(f.work.clone())));
    h.step();
    assert!(h.state().livery.running && h.state().page == Page::Liveries);
    assert!(h.state().folder.as_ref() == Some(&f.root) && h.state().loading.is_none());
    h.state_mut().livery.running = false;
    h.state_mut().open(f.root.clone(), &ctx);
    assert!(h.state().loading.is_some());
}

#[test]
fn a_crashed_pack_build_stops_the_spinner() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    click(&mut h, "Packs");
    let (tx, rx) = channel();
    drop(tx);
    h.state_mut().pack.building = Some(rx);
    settle(&mut h);
    assert!(h.state().pack.building.is_none());
    assert!(matches!(&h.state().pack.result, Some(Err(e)) if e.contains("stopped unexpectedly")));
    assert!(!has(&h, "Writing…"));
}

#[test]
fn sound_only_warnings_reach_the_overview_filters_and_car() {
    let _s = serial();
    let dir = tempfile::tempdir().unwrap();
    let car = dir.path().join("sound");
    write(&car.join("fxmanifest.lua"), MANIFEST);
    write(&car.join("vehicles.meta"), vehicles_meta("sample", "SAMPLE", "sample", "OBEY"));
    let mut data = Loaded::new(Workspace::load(dir.path()));
    data.issues[0].clear();
    let mut h = harness([1280.0, 800.0]);
    h.state_mut().folder = Some(dir.path().to_owned());
    let data = Arc::new(data);
    h.state_mut().data = Some(data.clone());
    settle(&mut h);
    assert!(!has(&h, "Everything looks good"));
    let finding = garagekit_meta::sounds::SoundFinding {
        car: 0, kind: garagekit_meta::sounds::SoundKind::MissingSound, level: Level::Warning,
        sound: "missing".into(), text: "Engine sound needs review".into(), places: vec![], suggested_sound: None,
    };
    assert!(data.sounds.set(SoundScan {
        cars: vec![SoundInfo { name: "missing".into(), source: SoundSource::BaseGameOrUnknown, issues: vec![finding] }],
        unreadable: vec!["sound/broken.awc".into()], failed: false,
    }).is_ok());
    settle(&mut h);
    assert_eq!(data.severity(0), Some(Level::Warning));
    assert_has(&h, "1 car has warnings");
    assert_has(&h, "Sound check incomplete");
    assert_has(&h, "sound/broken.awc");
    h.state_mut().filter = Filter::Warnings;
    settle(&mut h);
    assert_eq!(car_count_line(&h), "1 of 1 cars");
    h.state_mut().selected = Some(0);
    settle(&mut h);
    assert_has(&h, "Engine sound needs review");
    assert!(!has(&h, "No problems found"));
}

#[test]
fn missing_asset_worker_finishes_with_an_error_instead_of_spinning() {
    let _s = serial();
    let dir = tempfile::tempdir().unwrap();
    let mut h = harness([1280.0, 800.0]);
    let ctx = h.ctx.clone();
    let file = dir.path().join("unreadable.unknown");
    h.state_mut().stats_for(file.clone(), &ctx);
    wait(&mut h, "the asset read failure", |a| a.stats.get(&file).is_some_and(Option::is_some));
    assert_eq!(h.state().stats[&file].as_ref().unwrap().status, StatsStatus::Error);
}

#[test]
fn engine_sound_linked_by_name_is_shown_as_fine() {
    let _s = serial();
    let dir = tempfile::tempdir().unwrap();
    let car = dir.path().join("zed");
    write(&car.join("fxmanifest.lua"), MANIFEST);
    write(&car.join("vehicles.meta"), vehicles_meta("zed1", "ZED1", "zed1", "OBEY").replace("<audioNameHash>ADDER</audioNameHash>", "<audioNameHash />"));
    write(&car.join("handling.meta"), handling_meta("ZED1"));
    write(&car.join("stream/zed1.yft"), b"RSC7 x");
    let snd = dir.path().join("zed_audio");
    write(&snd.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta5'\nfiles { 'audio/sfx/dlc_zed/*.awc' }\ndata_file 'AUDIO_WAVEPACK' 'audio/sfx/dlc_zed'\n");
    write(&snd.join("audio/sfx/dlc_zed/zed1.awc"), b"ADAT not a real wave bank");
    write(&snd.join("audio/sfx/dlc_zed/zed1_npc.awc"), b"ADAT not a real wave bank");
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, dir.path());
    wait(&mut h, "the sound scan", |a| a.data.as_ref().unwrap().sounds.get().is_some());
    h.state_mut().selected = Some(find_car(&h, "zed1"));
    settle(&mut h);
    assert_has(&h, "zed1 (custom, from zed_audio, linked by name)");
    assert!(!has(&h, &icons::label(icons::FIX, "Use")), "nothing to fix: the game links it by name");
}

#[test]
fn a_second_pack_build_keeps_its_spinner_until_it_finishes() {
    let _s = serial();
    let f = fixture();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &f.root);
    click(&mut h, "Packs");
    // The first build's result is still on screen when the second one starts.
    h.state_mut().pack.result = Some(Ok(vec![f.work.join("first")]));
    let (tx, rx) = channel();
    h.state_mut().pack.building = Some(rx);
    settle(&mut h);
    assert!(h.state().pack.building.is_some(), "still writing");
    assert_has(&h, "Writing…");
    tx.send(Ok(vec![f.work.join("second")])).unwrap();
    settle(&mut h);
    assert!(h.state().pack.building.is_none());
    assert!(matches!(&h.state().pack.result, Some(Ok(p)) if p[0].ends_with("second")));
}

/// Frame time of every page on a real server folder (Packs with everything ticked and checked).
/// Run: cargo test -p garagekit --release -- --ignored page_frame_times --nocapture
#[test]
#[ignore = "needs GARAGEKIT_TEST_SERVER (read-only)"]
fn page_frame_times() {
    let _s = serial();
    let root = &real_addons();
    assert!(root.is_dir(), "set GARAGEKIT_TEST_SERVER to a FiveM resources folder");
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, root);
    let time = |h: &mut H, what: &str| {
        let frames = 20;
        let t = Instant::now();
        for _ in 0..frames {
            h.step();
        }
        let per = t.elapsed() / frames;
        eprintln!("{what}: {per:.2?} per frame");
        per
    };
    time(&mut h, "overview");
    click(&mut h, "Packs");
    time(&mut h, "packs, nothing ticked");
    click(&mut h, "Select all");
    time(&mut h, "packs, all ticked");
    check_pack(&mut h);
    wait(&mut h, "the pack check", |a| a.pack.plan.is_some());
    let mut worst = time(&mut h, "packs, checked");
    eprintln!("{} selected, {} issues", h.state().pack.selected.len(), h.state().pack.plan.as_ref().unwrap().issues.len());
    click(&mut h, "Conflicts");
    worst = worst.max(time(&mut h, "conflicts"));
    click(&mut h, "Liveries");
    wait(&mut h, "the livery scan", |a| a.livery.cars.is_some());
    worst = worst.max(time(&mut h, "liveries"));
    h.state_mut().page = Page::Home;
    h.state_mut().selected = Some(0);
    for tab in TABS {
        h.state_mut().tab = tab;
        h.step();
        wait(&mut h, "file stats", |a| a.stats.values().all(Option::is_some) && a.thumbs.values().all(Option::is_some));
        worst = worst.max(time(&mut h, "car page"));
    }
    assert!(worst < Duration::from_millis(30), "every page should stay smooth");
}

#[test]
fn pack_errors_are_fixed_in_the_pack_copy() {
    let _s = serial();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("resources");
    // Two cars whose different mod kits share ID 7: an error that blocks Build.
    for (name, extra) in [("kita", ""), ("kitb", "<x/>")] {
        let r = root.join(name);
        write(&r.join("fxmanifest.lua"), "fx_version 'cerulean'
game 'gta5'
files { '*.meta' }
data_file 'CARCOLS_FILE' 'carcols.meta'
data_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'
");
        write(&r.join("vehicles.meta"), vehicles_meta(name, &name.to_uppercase(), &format!("{name}g"), "OBEY"));
        write(&r.join("carcols.meta"), format!("<CVehicleModelInfoVarGlobal><Kits><Item><kitName>{name}_modkit</kitName><id value=\"7\"/>{extra}</Item></Kits></CVehicleModelInfoVarGlobal>"));
        write(&r.join(format!("stream/{name}.yft")), "RSC7");
    }
    let original = fs::read_to_string(root.join("kitb/carcols.meta")).unwrap();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &root);
    click(&mut h, "Packs");
    for name in ["kita", "kitb"] {
        checkbox(&h, name)[0].click();
        settle(&mut h);
    }
    check_pack(&mut h);
    assert!(h.state().pack.plan.as_ref().unwrap().has_errors());
    assert!(disabled(&h, "Build pack…"));
    assert_has(&h, "Give kitb's mod kit ID 50000 instead of 7");
    assert_has(&h, "Leave kitb out");
    assert_has(&h, "Fix them in the pack");
    snapshot(&mut h, "pack_fix_before");

    // One click settles it, in the packed copy only.
    click(&mut h, "Fix 1 problem in the pack");
    wait(&mut h, "the check after the fix", |a| a.pack.plan.is_some());
    assert!(!h.state().pack.plan.as_ref().unwrap().has_errors(), "{:?}", h.state().pack.plan.as_ref().unwrap().issues);
    assert_has(&h, "Changed in the pack");
    assert_has(&h, "kitb: mod kit 7 is 50000 in the pack");
    assert_has(&h, "Ready to build");
    assert!(!disabled(&h, "Build pack…"));
    snapshot(&mut h, "pack_fix_after");
    let ctx = h.ctx.clone();
    let out = dir.path().join("out");
    h.state_mut().pack.build_into(out.clone(), &ctx);
    wait(&mut h, "the pack build", |a| a.pack.building.is_none());
    assert!(matches!(&h.state().pack.result, Some(Ok(_))), "{:?}", h.state().pack.result);
    let packed = fs::read_to_string(out.join("my_car_pack/data/[kitb]/carcols.meta")).unwrap();
    assert!(packed.contains("<id value=\"50000\"/>"), "{packed}");
    assert_eq!(fs::read_to_string(root.join("kitb/carcols.meta")).unwrap(), original, "the original is untouched");

    // Undo brings the error back. Two different definitions must never be accepted together.
    click(&mut h, icons::UNDO);
    wait(&mut h, "the check after undo", |a| a.pack.plan.is_some());
    assert!(h.state().pack.fixes.is_empty() && h.state().pack.plan.as_ref().unwrap().has_errors());
    assert!(!has(&h, "Pack it anyway"));
    click(&mut h, "Leave kitb out");
    let kb = ws(&h).resources.iter().position(|r| r.name == "kitb").unwrap();
    assert!(!h.state().pack.selected.contains(&kb));
    wait(&mut h, "the check without kitb", |a| a.pack.plan.is_some());
    assert!(!h.state().pack.plan.as_ref().unwrap().has_errors());
}

/// Clicks Check pack and waits for the check (it runs on a worker thread).
#[track_caller]
fn check_pack(h: &mut H) {
    click(h, "Check pack");
    wait(h, "the pack check", |a| a.pack.checking.is_none());
}

#[test]
fn fix_review_changes_only_what_was_ticked() {
    let _s = serial();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("resources");
    // vehicles.meta is loaded; handling.meta and carvariations.meta are skipped by the game.
    let r = root.join("fixme");
    let manifest = "fx_version 'cerulean'\r\ngame 'gta5'\r\nfiles { 'vehicles.meta' }\r\ndata_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'\r\n";
    write(&r.join("fxmanifest.lua"), manifest);
    write(&r.join("vehicles.meta"), vehicles_meta("fixme", "FIXME", "fixmeg", "OBEY"));
    write(&r.join("handling.meta"), handling_meta("FIXME"));
    write(&r.join("carvariations.meta"), variations_meta("fixme", "0_default_modkit"));
    // A loose download without a manifest.
    let loose = root.join("loose");
    write(&loose.join("vehicles.meta"), vehicles_meta("loose", "LOOSE", "looseg", "OBEY"));
    write(&loose.join("handling.meta"), handling_meta("LOOSE"));
    write(&loose.join("stream/loose.yft"), b"RSC7 not a real model");

    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &root);
    let fix_all = |h: &H| labels(h).into_iter().map(|l| plain(&l)).find(|l| l.starts_with("Fix ") && l.ends_with('…')).expect("the Fix problems button");
    h.state_mut().selected = Some(find_car(&h, "fixme"));
    settle(&mut h);
    snapshot(&mut h, "fix-button");
    let b = fix_all(&h);
    click(&mut h, &b);
    assert_has(&h, "Make the game read handling.meta");
    assert_has(&h, "Make the game read carvariations.meta");
    assert_has(&h, "data_file 'HANDLING_FILE' 'handling.meta'");
    assert_has(&h, "Apply 2 fixes");
    snapshot(&mut h, "fix-review");

    // Cancel writes nothing.
    click(&mut h, "Cancel");
    assert!(h.state().review.is_none());
    assert_eq!(fs::read_to_string(r.join("fxmanifest.lua")).unwrap(), manifest);

    // Say no to one of them.
    let b = fix_all(&h);
    click(&mut h, &b);
    click(&mut h, "Make the game read carvariations.meta");
    click(&mut h, "Apply 1 fix");
    wait(&mut h, "the fixes", |a| a.review.as_ref().is_some_and(|r| !r.running()));
    assert_has(&h, "the game now reads 1 more meta file");
    snapshot(&mut h, "fix-review-done");
    let now = fs::read_to_string(r.join("fxmanifest.lua")).unwrap();
    assert!(now.starts_with(manifest) && now.contains("data_file 'HANDLING_FILE' 'handling.meta'\r\n"), "{now}");
    assert!(!now.contains("carvariations"), "unticked, so left out: {now}");
    let backups: Vec<_> = fs::read_dir(&r).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(".bak")).collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read_to_string(backups[0].path()).unwrap(), manifest);

    // Close reads the folder again: only the unticked fix is left.
    click(&mut h, "Close");
    wait(&mut h, "the reload", |a| a.loading.is_none() && a.data.is_some() && a.review.is_none());
    h.state_mut().selected = Some(find_car(&h, "fixme"));
    settle(&mut h);
    let b = fix_all(&h);
    click(&mut h, &b);
    assert!(!has(&h, "Make the game read handling.meta"));
    assert_has(&h, "Make the game read carvariations.meta");
    click(&mut h, "Cancel");

    // Opening a folder again drops a review that wasn't applied: its indices point into the old scan.
    let b = fix_all(&h);
    click(&mut h, &b);
    open(&mut h, &root);
    assert!(h.state().review.is_none());
    wait(&mut h, "the reload", |a| a.loading.is_none());

    // The loose download gets a new manifest.
    h.state_mut().selected = Some(find_car(&h, "loose"));
    settle(&mut h);
    let b = fix_all(&h);
    click(&mut h, &b);
    assert_has(&h, "Create fxmanifest.lua for loose");
    click(&mut h, "Apply 1 fix");
    wait(&mut h, "the fixes", |a| a.review.as_ref().is_some_and(|r| !r.running()));
    assert_has(&h, "Created loose/fxmanifest.lua");
    let made = fs::read_to_string(loose.join("fxmanifest.lua")).unwrap();
    assert!(made.contains("data_file 'HANDLING_FILE' 'handling.meta'") && made.contains("data_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'"), "{made}");
}

#[test]
fn copies_are_left_out_and_shared_names_renamed() {
    let _s = serial();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("resources");
    for (path, model, mass) in [("cars", "dupe", "1400.0"), ("ref/old/cars", "dupe", "1400.0"), ("other", "othercar", "900.0")] {
        let r = root.join(path);
        write(&r.join("version.txt"), if path == "cars" { "copy A" } else { "copy B" });
        write(&r.join("fxmanifest.lua"), "files { 'vehicles.meta', 'handling.meta' }\ndata_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'\ndata_file 'HANDLING_FILE' 'handling.meta'\n");
        write(&r.join("vehicles.meta"), format!("<CVehicleModelInfo__InitDataList>\n  <InitDatas>\n    <Item>\n      <modelName>{model}</modelName>\n      <handlingId>SHARED</handlingId>\n    </Item>\n  </InitDatas>\n</CVehicleModelInfo__InitDataList>\n"));
        write(&r.join("handling.meta"), format!("<CHandlingDataMgr>\n  <HandlingData>\n    <Item type=\"CHandlingData\">\n      <handlingName>SHARED</handlingName>\n      <fMass value=\"{mass}\" />\n    </Item>\n  </HandlingData>\n</CHandlingDataMgr>\n"));
    }
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &root);
    let copy = root.join("ref/old/cars");

    // The car page offers to stop counting the deeper copy; nothing on disk changes.
    h.state_mut().selected = Some(find_car(&h, "dupe"));
    settle(&mut h);
    let b = labels(&h).into_iter().map(|l| plain(&l)).find(|l| l.starts_with("Fix ") && l.ends_with('…')).expect("the Fix problems button");
    click(&mut h, &b);
    assert_has(&h, "Stop counting the copy of cars in ref/old/cars");
    // Same-size, different contents. Let the user say which copy the server starts.
    assert_has(&h, "version.txt differs in content.");
    assert_has(&h, "Apply 0 fixes");
    click(&mut h, "Stop counting the copy of cars in ref/old/cars");
    snapshot(&mut h, "copy-skip-review");
    let files = |p: &Path| fs::read_dir(p).unwrap().count();
    let before = files(&copy);
    click(&mut h, "Apply 1 fix");
    wait(&mut h, "the fixes", |a| a.review.as_ref().is_some_and(|r| r.results().is_some()));
    assert_has(&h, "GarageKit no longer counts ref/old/cars. Count it again from the Conflicts page.");
    click(&mut h, "Close");
    wait(&mut h, "the reload", |a| a.loading.is_none() && a.review.is_none());
    assert_eq!(files(&copy), before, "skipping a copy changes no file");
    assert_eq!(h.state().skipped, std::slice::from_ref(&copy));
    assert!(ws(&h).resources.iter().all(|r| r.root != copy), "the copy isn't scanned");

    // The handling name the two real resources still share gets a new one, with the car that uses it.
    click(&mut h, "Conflicts");
    click(&mut h, "Fix 1 clash…");
    assert_has(&h, "Rename the handling SHARED in other to SHARED_2");
    click(&mut h, "Apply 1 fix");
    wait(&mut h, "the fixes", |a| a.review.as_ref().is_some_and(|r| r.results().is_some()));
    assert_has(&h, "The handling SHARED in other now has the name SHARED_2 (was SHARED).");
    click(&mut h, "Close");
    wait(&mut h, "the reload", |a| a.loading.is_none() && a.review.is_none());
    assert!(fs::read_to_string(root.join("other/vehicles.meta")).unwrap().contains("<handlingId>SHARED_2</handlingId>"));
    assert!(fs::read_to_string(root.join("other/handling.meta")).unwrap().contains("<handlingName>SHARED_2</handlingName>"));
    assert!(fs::read_to_string(root.join("cars/handling.meta")).unwrap().contains("<handlingName>SHARED</handlingName>"));

    // Count again puts the copy back in the scan.
    click(&mut h, "Not counted: 1 copy");
    snapshot(&mut h, "copy-skip-list");
    click(&mut h, "Count again");
    wait(&mut h, "the reload", |a| a.loading.is_none() && a.data.is_some());
    assert!(h.state().skipped.is_empty());
    assert!(ws(&h).resources.iter().any(|r| r.root == copy), "the copy is scanned again");
}

#[test]
fn conflicts_page_fixes_id_clashes_the_user_ticks() {
    let _s = serial();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("resources");
    for (res, kit, siren) in [("a_first", "a_kit", "a_lights"), ("b_second", "b_kit", "b_lights")] {
        let r = root.join(res);
        write(&r.join("fxmanifest.lua"), "files { 'carcols.meta', 'carvariations.meta' }\ndata_file 'CARCOLS_FILE' 'carcols.meta'\ndata_file 'VEHICLE_VARIATION_FILE' 'carvariations.meta'\n");
        write(&r.join("carcols.meta"), format!("<CVehicleModelInfoVarGlobal>\n  <Kits>\n    <Item>\n      <kitName>{kit}</kitName>\n      <id value=\"801\" />\n    </Item>\n  </Kits>\n  <Sirens>\n    <Item>\n      <id value=\"40\"/>\n      <name>{siren}</name>\n    </Item>\n  </Sirens>\n</CVehicleModelInfoVarGlobal>\n"));
        write(&r.join("carvariations.meta"), format!("<CVehicleModelInfoVariation><variationData><Item><modelName>{res}</modelName><sirenSettings value=\"40\" /></Item></variationData></CVehicleModelInfoVariation>"));
    }
    let carcols = root.join("b_second/carcols.meta");
    let before = fs::read_to_string(&carcols).unwrap();
    let mut h = harness([1280.0, 800.0]);
    loaded(&mut h, &root);
    click(&mut h, "Conflicts");
    snapshot(&mut h, "conflicts-fix-button");
    click(&mut h, "Fix 2 clashes…");
    assert_has(&h, "Give the mod kit b_kit in b_second the ID 50000");
    assert_has(&h, "Give the siren setting b_lights in b_second the ID 254");
    assert_has(&h, "<sirenSettings value=\"254\" />");
    snapshot(&mut h, "conflicts-fix-review");

    // No to the siren: only the kit changes.
    click(&mut h, "Give the siren setting b_lights in b_second the ID 254");
    click(&mut h, "Apply 1 fix");
    wait(&mut h, "the fixes", |a| a.review.as_ref().is_some_and(|r| r.results().is_some()));
    assert_has(&h, "The mod kit b_kit in b_second now has the ID 50000 (was 801).");
    let after = fs::read_to_string(&carcols).unwrap();
    assert_eq!(after, before.replace("<id value=\"801\" />", "<id value=\"50000\" />"));
    assert!(fs::read_dir(root.join("b_second")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("carcols.meta.") && e.file_name().to_string_lossy().ends_with(".bak")));
    assert!(fs::read_to_string(root.join("a_first/carcols.meta")).unwrap().contains("<id value=\"801\" />"), "the first one keeps its ID");

    click(&mut h, "Close");
    wait(&mut h, "the reload", |a| a.loading.is_none() && a.review.is_none());
    assert_has(&h, "Fix 1 clash…");
}
