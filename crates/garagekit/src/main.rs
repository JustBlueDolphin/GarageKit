#![windows_subsystem = "windows"]
//! GarageKit: everything about the cars in a FiveM server folder, in one window.

mod conflicts_page;
mod fix_review;
mod icons;
mod livery_page;
mod mcp_setup;
mod pack_page;
mod theme;
#[cfg(test)]
mod gui_tests;

use eframe::egui::{self, Color32, RichText, Ui};
use garagekit_core::formats::stats::{AssetStats, Detail, StatsStatus, TextureStats, YftStats};
use garagekit_meta::checks::{Issue, Level, resource_issues, vehicle_issues};
use garagekit_meta::cache::ScanCache;
use garagekit_meta::conflicts::{self, Conflict, ConflictKind};
use garagekit_meta::sounds::{SoundIndex, SoundInfo, SoundSource};
use garagekit_meta::workspace::{FileRef, MetaRef, Vehicle, Workspace};
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, OnceLock};

/// FiveM warns about ("oversized asset") and can fail to stream a segment above this.
const OVERSIZE: u32 = 16 * 1024 * 1024;

/// A tester can keep recent folders, preferences and caches away from their
/// regular installation. eframe uses a Windows known folder by default.
fn profile_dir() -> Option<PathBuf> {
    std::env::var_os("GARAGEKIT_DATA_DIR").map(PathBuf::from).filter(|p| p.is_absolute())
}

fn main() -> eframe::Result {
    let opts = eframe::NativeOptions {
        persistence_path: profile_dir().map(|p| p.join("app.ron")),
        viewport: egui::ViewportBuilder::default().with_title(concat!("GarageKit ", env!("CARGO_PKG_VERSION"))).with_inner_size([1280.0, 800.0]).with_min_inner_size([800.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native("GarageKit", opts, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

struct SoundScan {
    cars: Vec<SoundInfo>,
    unreadable: Vec<String>,
    failed: bool,
}

struct Loaded {
    ws: Workspace,
    /// Per car: its own issues plus its resource's.
    issues: Vec<Vec<Issue>>,
    res_issues: Vec<Vec<Issue>>,
    /// Per resource: number of cars and of escrowed files.
    res_counts: Vec<(usize, usize)>,
    conflicts: Vec<Conflict>,
    /// Per car; filled in the background after the folder opens (it reads every audio file, ~2 s).
    sounds: OnceLock<SoundScan>,
    fixable: Vec<usize>,
}

impl Loaded {
    fn new(ws: Workspace) -> Loaded {
        let res_issues: Vec<Vec<Issue>> = ws.resources.par_iter().map(resource_issues).collect();
        let issues = (0..ws.vehicles.len())
            .into_par_iter()
            .map(|i| {
                let v = &ws.vehicles[i];
                let mut is = vehicle_issues(&ws, v);
                is.extend(res_issues[v.res].iter().cloned());
                is.sort_by_key(|i| i.level);
                is
            })
            .collect();
        let mut res_counts: Vec<(usize, usize)> = ws.resources.iter().map(|r| (0, r.escrowed_files().count())).collect();
        for v in &ws.vehicles {
            res_counts[v.res].0 += 1;
        }
        let conflicts = conflicts::scan(&ws);
        // Plan availability on the scan worker. Rendering a clash list must never
        // open XML or compare two folders' stream bytes.
        let fixable = conflicts_page::fixable_indices(&ws, &conflicts);
        Loaded { ws, issues, res_issues, res_counts, conflicts, sounds: OnceLock::new(), fixable }
    }

    fn fill_sounds(&self) {
        let scan = std::panic::catch_unwind(|| {
            let index = SoundIndex::build(&self.ws);
            let cars = (0..self.ws.vehicles.len()).map(|i| index.effective_sound(&self.ws, i)).collect();
            SoundScan { cars, unreadable: index.unreadable, failed: false }
        }).unwrap_or_else(|_| SoundScan { cars: vec![], unreadable: vec![], failed: true });
        let _ = self.sounds.set(scan);
    }

    fn sound(&self, car: usize) -> Option<&SoundInfo> {
        self.sounds.get()?.cars.get(car)
    }

    fn severity(&self, car: usize) -> Option<Level> {
        self.issues[car].iter().map(|i| i.level)
            .chain(self.sound(car).into_iter().flat_map(|s| s.issues.iter().map(|f| f.level)))
            .min().filter(|l| *l != Level::Info)
    }

    fn sound_notice(&self) -> Option<String> {
        match self.sounds.get() {
            None => Some("Checking engine sounds…".into()),
            Some(s) if s.failed => Some("The engine sound scan stopped. Reload to try again.".into()),
            Some(s) if !s.unreadable.is_empty() => Some(format!("{} audio file(s) could not be read. Results may be incomplete. First affected file is {}", s.unreadable.len(), s.unreadable[0])),
            Some(_) => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Summary,
    Model,
    Textures,
    Mods,
    Files,
    Meta,
}

/// The page under the header. `Home` is the overview, or the car page while a car is selected.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Page {
    Home,
    Conflicts,
    Packs,
    Liveries,
}

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    All,
    Errors,
    Warnings,
    Locked,
}

struct App {
    folder: Option<PathBuf>,
    data: Option<Arc<Loaded>>,
    loading: Option<Receiver<Arc<Loaded>>>,
    /// The last folder load stopped without a result.
    load_failed: bool,
    search: String,
    filter: Filter,
    selected: Option<usize>,
    page: Page,
    /// Where the open car was picked from, for its back link (the overview when `None`).
    back: Option<Page>,
    pack: pack_page::PackPage,
    livery: livery_page::LiveryPage,
    conflicts: conflicts_page::ConflictsPage,
    /// Folders opened before, newest first.
    recent: Vec<PathBuf>,
    tab: Tab,
    advanced: bool,
    dark: bool,
    /// Per-file stats; `None` while a worker is reading it.
    stats: HashMap<PathBuf, Option<AssetStats>>,
    stats_tx: Sender<(PathBuf, AssetStats)>,
    stats_rx: Receiver<(PathBuf, AssetStats)>,
    /// Texture thumbnails per .ytd, for the car on screen only (they hold GPU memory).
    thumbs: HashMap<PathBuf, Option<Thumbs>>,
    thumbs_car: Option<usize>,
    thumbs_tx: Sender<(PathBuf, Vec<(String, egui::ColorImage)>)>,
    thumbs_rx: Receiver<(PathBuf, Vec<(String, egui::ColorImage)>)>,
    /// The open fix review, if any.
    review: Option<fix_review::Review>,
    mcp_setup: Option<mcp_setup::Setup>,
    /// Resource folders the user said are copies: left out of every scan (files untouched).
    skipped: Vec<PathBuf>,
}

impl App {
    fn new(cc: &eframe::CreationContext) -> App {
        let (stats_tx, stats_rx) = channel();
        let (thumbs_tx, thumbs_rx) = channel();
        let mut app = App {
            folder: None,
            data: None,
            loading: None,
            load_failed: false,
            search: String::new(),
            filter: Filter::All,
            selected: None,
            page: Page::Home,
            back: None,
            pack: Default::default(),
            livery: Default::default(),
            conflicts: Default::default(),
            recent: vec![],
            tab: Tab::Summary,
            advanced: false,
            dark: true,
            stats: HashMap::new(),
            stats_tx,
            stats_rx,
            thumbs: HashMap::new(),
            thumbs_car: None,
            thumbs_tx,
            thumbs_rx,
            review: None,
            mcp_setup: None,
            skipped: vec![],
        };
        theme::install(&cc.egui_ctx);
        if let Some(s) = cc.storage {
            app.dark = eframe::get_value(s, "dark").unwrap_or(true);
            app.advanced = eframe::get_value(s, "advanced").unwrap_or(false);
            app.pack.ignore_escrowed = eframe::get_value(s, "ignore_escrowed").unwrap_or(true);
            app.skipped = eframe::get_value::<Vec<String>>(s, "skipped").unwrap_or_default().into_iter().map(PathBuf::from).collect();
            app.recent = eframe::get_value::<Vec<String>>(s, "recent").unwrap_or_default().into_iter().map(PathBuf::from).filter(|p| p.is_dir()).collect();
            if let Some(f) = eframe::get_value::<String>(s, "folder").map(PathBuf::from).filter(|p| p.is_dir()) {
                app.open(f, &cc.egui_ctx);
            }
        }
        theme::use_dark(&cc.egui_ctx, app.dark);
        theme::use_advanced(&cc.egui_ctx, app.advanced);
        app
    }

    fn write_status(&self) -> Option<&'static str> {
        if self.pack.building.is_some() {
            Some("Writing the pack")
        } else if self.livery.running {
            Some("Making liveries")
        } else if self.review.as_ref().is_some_and(|r| r.running()) {
            Some("Applying fixes")
        } else {
            None
        }
    }

    fn open(&mut self, folder: PathBuf, ctx: &egui::Context) {
        // Open, recent folders, drops and every reload path meet here.
        if self.write_status().is_some() { return; }
        self.mcp_setup = None;
        // A review not yet applied points into the old scan; one that is applying finishes on it.
        if self.review.as_ref().is_some_and(|r| !r.running()) {
            self.review = None;
        }
        let (tx, rx) = channel();
        let (f, ctx) = (folder.clone(), ctx.clone());
        let skip = self.skipped.clone();
        std::thread::spawn(move || {
            let dir = cache_dir();
            let (ws, next) = match &dir {
                Some(d) => {
                    let (ws, next) = Workspace::load_cached_skipping(&f, &ScanCache::load(d, &f), &skip);
                    (ws, Some(next))
                }
                None => (Workspace::load_cached_skipping(&f, &ScanCache::new(&f), &skip).0, None),
            };
            let data = Arc::new(Loaded::new(ws));
            let _ = tx.send(data.clone());
            ctx.request_repaint();
            // After the window has the cars: saving and the sound scan don't hold anything up.
            if let (Some(d), Some(next)) = (&dir, next) {
                let _ = next.save(d);
            }
            data.fill_sounds();
            ctx.request_repaint();
        });
        self.recent.retain(|r| *r != folder);
        self.recent.insert(0, folder.clone());
        self.recent.truncate(5);
        self.folder = Some(folder);
        self.loading = Some(rx);
        self.load_failed = false;
        self.data = None;
        self.selected = None;
        self.back = None;
        // Resource indices change on reload, so a half-made pack selection would point at the wrong ones.
        self.pack.reset_for_folder();
        self.livery = Default::default();
        self.conflicts = Default::default();
        self.stats.clear();
        self.thumbs.clear();
        // A previous scan's workers must not supply data for a reloaded path.
        (self.stats_tx, self.stats_rx) = channel();
        (self.thumbs_tx, self.thumbs_rx) = channel();
    }

    /// Reads file statistics once per folder and always resolves the request.
    fn stats_for(&mut self, path: PathBuf, ctx: &egui::Context) -> Option<&AssetStats> {
        if !self.stats.contains_key(&path) {
            self.stats.insert(path.clone(), None);
            let (tx, ctx, p) = (self.stats_tx.clone(), ctx.clone(), path.clone());
            preview_task(move || {
                let stats = std::panic::catch_unwind(|| garagekit_core::read_stats(&p)).ok().flatten()
                    .unwrap_or_else(|| AssetStats {
                        path: p.display().to_string(),
                        kind: garagekit_core::AssetKind::from_path(&p).unwrap_or(garagekit_core::AssetKind::Yft),
                        status: StatsStatus::Error, error: Some("Reading stopped. Check the file and reload the folder.".into()),
                        header: None, detail: None,
                    });
                let _ = tx.send((p, stats));
                ctx.request_repaint();
            });
        }
        self.stats.get(&path).and_then(Option::as_ref)
    }

    /// Thumbnails for every texture in a .ytd, decoded in the background on first request.
    fn thumbs_for(&mut self, path: PathBuf, ctx: &egui::Context) -> Option<Thumbs> {
        if !self.thumbs.contains_key(&path) {
            self.thumbs.insert(path.clone(), None);
            let (tx, ctx, p) = (self.thumbs_tx.clone(), ctx.clone(), path.clone());
            preview_task(move || {
                let images = std::panic::catch_unwind(|| decode_thumbs(&p)).unwrap_or_default();
                let _ = tx.send((p, images));
                ctx.request_repaint();
            });
        }
        self.thumbs.get(&path).cloned().flatten()
    }
}

/// Decode at most two heavy previews at a time, independent of the number
/// of files dropped or liveries in a kit. Leave the UI and writers independent.
fn preview_task(task: impl FnOnce() + Send + 'static) {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    let pool = POOL.get_or_init(|| rayon::ThreadPoolBuilder::new().num_threads(2)
        .thread_name(|i| format!("garagekit-preview-{i}")).build().ok());
    if let Some(pool) = pool { pool.spawn_fifo(task); } else { rayon::spawn_fifo(task); }
}

type Thumbs = HashMap<String, egui::TextureHandle>;

/// Escrowed or unreadable files just give no thumbnails; the stats view explains why.
fn decode_thumbs(path: &Path) -> Vec<(String, egui::ColorImage)> {
    use garagekit_core::formats::{GraphicsMode, Resource, decode_rgba, parse_ytd, pick_mip};
    let Ok(bytes) = std::fs::read(path) else { return vec![] };
    let Ok(res) = Resource::from_bytes(&bytes, GraphicsMode::Load) else { return vec![] };
    let Ok(ytd) = parse_ytd(&res) else { return vec![] };
    ytd.dictionary
        .textures
        .iter()
        .filter_map(|t| {
            let (w, h, px) = decode_rgba(&res, t, pick_mip(t, 256)).ok()?;
            // A texture without mipmaps has only its full size (up to 8192): shrink it for the thumbnail.
            let (tw, th, px) = shrink_rgba(w as usize, h as usize, &px, 256);
            Some((t.name_or_empty().to_string(), egui::ColorImage::from_rgba_unmultiplied([tw, th], &px)))
        })
        .collect()
}

/// Nearest-pixel shrink of RGBA pixels so the longest side is at most `max` (a thumbnail).
fn shrink_rgba(w: usize, h: usize, px: &[u8], max: usize) -> (usize, usize, Vec<u8>) {
    if w.max(h) <= max {
        return (w, h, px.to_vec());
    }
    let (tw, th) = ((w * max / w.max(h)).max(1), (h * max / w.max(h)).max(1));
    let mut out = Vec::with_capacity(tw * th * 4);
    for y in 0..th {
        for x in 0..tw {
            let i = ((y * h / th) * w + x * w / tw) * 4;
            out.extend_from_slice(&px[i..i + 4]);
        }
    }
    (tw, th, out)
}

impl eframe::App for App {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, "advanced", &self.advanced);
        eframe::set_value(storage, "ignore_escrowed", &self.pack.ignore_escrowed);
        eframe::set_value(storage, "skipped", &self.skipped.iter().map(|r| r.to_string_lossy().to_string()).collect::<Vec<_>>());
        eframe::set_value(storage, "dark", &self.dark);
        eframe::set_value(storage, "recent", &self.recent.iter().map(|r| r.to_string_lossy().to_string()).collect::<Vec<_>>());
        if let Some(f) = &self.folder {
            eframe::set_value(storage, "folder", &f.to_string_lossy().to_string());
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Capture this before polling. A close or drop on the completion frame
        // must not discard the receipt before the user can see it.
        let writing = self.write_status();
        if let Some(status) = writing {
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
            ctx.input_mut(|i| i.raw.dropped_files.clear());
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            if self.pack.building.is_some() { self.page = Page::Packs; }
            if self.livery.running { self.page = Page::Liveries; }
            egui::Panel::top("active_write").show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spinner();
                    ui.strong(status);
                    ui.label("Keep GarageKit open. You can switch folders or close it when the result appears.");
                });
            });
            ui.disable();
        }
        self.pack.poll();
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Ok(l) => {
                    self.data = Some(l);
                    self.loading = None;
                }
                // The loader panicked: say so instead of spinning forever.
                Err(TryRecvError::Disconnected) => {
                    self.loading = None;
                    self.load_failed = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        while let Ok((p, imgs)) = self.thumbs_rx.try_recv() {
            let t = imgs.into_iter().map(|(n, img)| { let h = ctx.load_texture(format!("{}/{n}", p.display()), img, egui::TextureOptions::LINEAR); (n, h) }).collect();
            self.thumbs.insert(p, Some(t));
        }
        while let Ok((p, s)) = self.stats_rx.try_recv() {
            self.stats.insert(p, Some(s));
        }

        // Tests (and the switch) set `advanced`; the theme follows it.
        if theme::advanced() != self.advanced {
            theme::use_advanced(&ctx, self.advanced);
            let title = if self.advanced { concat!("GarageKit ", env!("CARGO_PKG_VERSION"), " (Advanced)") } else { concat!("GarageKit ", env!("CARGO_PKG_VERSION")) };
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.into()));
        }
        // A folder dropped onto the window opens it (the livery page takes dropped images itself).
        if writing.is_none() && (self.page != Page::Liveries || self.data.is_none()) {
            let dropped = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).find(|p| p.is_dir()));
            if let Some(d) = dropped {
                self.open(d, &ctx);
            }
        }

        let p = theme::pal();
        let header = egui::Frame::new().fill(p.header).inner_margin(egui::Margin::symmetric(16, 8)).stroke(egui::Stroke::new(1.0, p.border));
        let top = egui::Panel::top("top").frame(header).show(ui, |ui| {
            ui.horizontal(|ui| {
                theme::logo(ui, 30.0);
                // The page tabs need the room on narrow windows: the wordmark and the tab icons go first.
                let roomy = self.data.is_none() || ui.available_width() > 950.0;
                if roomy {
                    ui.label(RichText::new("GarageKit").font(theme::semibold(17.0)).color(p.text)).on_hover_text(concat!("Version ", env!("CARGO_PKG_VERSION")));
                }
                if self.advanced {
                    theme::badge(ui, "Advanced", p.accent).on_hover_text("Advanced mode: raw files, IDs and paths are shown");
                }
                if let Some(data) = self.data.clone() {
                    ui.add_space(12.0);
                    self.page_switch(ui, &data, roomy);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (icon, tip) = if self.dark { (icons::LIGHT, "Use the light theme") } else { (icons::DARK, "Use the dark theme") };
                    if theme::icon_button(ui, icon, tip).clicked() {
                        self.dark = !self.dark;
                        theme::use_dark(&ctx, self.dark);
                    }
                    ui.add_space(8.0);
                    theme::toggle_labeled(ui, &mut self.advanced, "Advanced")
                        .on_hover_text("Also show raw meta XML, file names, IDs, handling values, file versions and memory segments");
                });
            });
        });
        // Advanced mode: accent lines on the window's top and bottom edges, so the mode shows on every page.
        if self.advanced {
            let r = top.response.rect;
            ui.painter().rect_filled(egui::Rect::from_min_max(r.left_top(), egui::pos2(r.right(), r.top() + 2.0)), 0.0, p.accent);
        }

        let body = egui::Frame::new().fill(p.window).inner_margin(12);
        let Some(data) = self.data.clone() else {
            egui::CentralPanel::default().frame(body).show(ui, |ui| {
                egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        ui.add_space((ui.available_height() / 6.0).max(8.0));
                        ui.set_max_width(560.0);
                        theme::card(ui, |ui| self.start_card(ui, &ctx));
                    });
                });
            });
            return;
        };

        self.livery.poll(&data, &ctx);
        self.status_bar(ui, &data);
        if let Some(setup) = &mut self.mcp_setup
            && setup.show(&ctx, &data.ws.root)
        {
            self.mcp_setup = None;
        }
        if let Some(review) = &mut self.review {
            match review.show(&ctx) {
                fix_review::Outcome::Open => {}
                fix_review::Outcome::Cancelled => self.review = None,
                fix_review::Outcome::Applied => {
                    for p in self.review.take().map(|r| r.skips()).unwrap_or_default() {
                        if !self.skipped.contains(&p) {
                            self.skipped.push(p);
                        }
                    }
                    if let Some(f) = self.folder.clone() {
                        self.open(f, &ctx);
                    }
                }
            }
        }
        let home = self.page == Page::Home;
        if home {
            let side = egui::Frame::new().fill(p.header).inner_margin(egui::Margin { left: 12, right: 12, top: 14, bottom: 8 });
            egui::Panel::left("cars").frame(side).resizable(true).default_size(if ui.available_width() < 1000.0 { 250.0 } else { 290.0 }).show(ui, |ui| self.car_list(ui, &data));
        }
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.window).inner_margin(egui::Margin { left: 18, right: 18, top: 16, bottom: 12 })).show(ui, |ui| match self.page {
            Page::Liveries => {
                self.livery.show(ui, &data, self.advanced);
                if self.livery.take_reload() && let Some(f) = self.folder.clone() {
                    self.open(f, &ctx);
                }
            }
            Page::Packs => self.pack.show(ui, &data, self.advanced),
            Page::Conflicts => {
                self.conflicts.skipped = self.skipped.iter().filter(|p| p.starts_with(&data.ws.root)).cloned().collect();
                let car = self.conflicts.show(ui, &data.ws, &data.conflicts, &data.fixable, self.advanced);
                if std::mem::take(&mut self.conflicts.open_packs) {
                    self.page = Page::Packs;
                }
                if let Some(p) = self.conflicts.unskip.take() {
                    self.skipped.retain(|s| *s != p);
                    if let Some(f) = self.folder.clone() {
                        self.open(f, &ctx);
                    }
                }
                if let Some(which) = self.conflicts.fix.take() {
                    self.review = Some(fix_review::Review::prepare(&data, &ctx, move |data| fix_review::Review::for_conflicts(data, &which)));
                }
                if let Some(car) = car {
                    self.page = Page::Home;
                    self.selected = Some(car);
                    self.back = Some(Page::Conflicts);
                }
            }
            Page::Home => match self.selected {
                Some(i) => self.car_page(ui, &data, i, &ctx),
                None => self.overview(ui, &data),
            },
        });
    }
}

/// Where the scan caches live. Tests use their own folder so they never evict the real app's entries.
fn cache_dir() -> Option<PathBuf> {
    if cfg!(test) {
        Some(std::env::temp_dir().join("garagekit-test-cache"))
    } else {
        profile_dir().map(|p| p.join("cache")).or_else(garagekit_meta::cache::default_dir)
    }
}

fn level_style(l: Level) -> (&'static str, Color32) {
    let p = theme::pal();
    match l {
        Level::Error => (icons::ERROR, p.bad),
        Level::Warning => (icons::WARNING, p.warn),
        Level::Info => (icons::INFO, p.info),
    }
}

fn car_locked(ws: &Workspace, v: &Vehicle) -> bool {
    v.files.yft.is_some_and(|f| ws.file(f).escrowed)
}

impl App {
    fn pick_folder(&mut self, ctx: &egui::Context) {
        if let Some(f) = rfd::FileDialog::new().set_title("Pick your resources folder, a car pack or one car").pick_folder() {
            self.open(f, ctx);
        }
    }

    /// The start screen: what to open, recent folders, the loading spinner or a failed load.
    fn start_card(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let p = theme::pal();
        ui.vertical_centered(|ui| {
            let name = self.folder.as_ref().and_then(|f| f.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if self.loading.is_some() {
                ui.spinner();
                ui.label(RichText::new(format!("Finding your cars in {name}…")).font(theme::semibold(15.0)));
                ui.label(theme::muted("A big server takes up to a minute the first time. After that it opens in a second."));
            } else if self.load_failed {
                ui.label(RichText::new("Couldn't read this folder (internal error)").font(theme::semibold(18.0)).color(p.bad));
                ui.label(theme::muted("Something in it tripped GarageKit up. Please open an issue on GitHub with the folder's name."));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if let Some(f) = self.folder.clone()
                        && theme::accent_button(ui, &icons::label(icons::RELOAD, " Retry")).clicked()
                    {
                        self.open(f, ctx);
                    }
                    if ui.button(icons::label(icons::OPEN_FOLDER, " Open another folder…")).clicked() {
                        self.pick_folder(ctx);
                    }
                });
            } else {
                ui.label(RichText::new(icons::OPEN_FOLDER).size(40.0).color(p.accent));
                ui.label(RichText::new("Open your server's resources folder").font(theme::semibold(18.0)));
                ui.label(theme::muted("Usually server-data\\resources. A car pack or a single car works too: GarageKit finds every car in it."));
                ui.add_space(10.0);
                if theme::accent_button(ui, &icons::label(icons::OPEN_FOLDER, " Open folder…")).clicked() {
                    self.pick_folder(ctx);
                }
                ui.label(RichText::new("or drop a folder onto this window").small().color(p.faint));
                ui.add_space(12.0);
                for (icon, text) in [
                    (icons::HEALTH, "Checks every car and says in plain words what's wrong"),
                    (icons::NAV_CONFLICTS, "Finds clashes between resources: IDs, names, files, sounds"),
                    (icons::NAV_PACKS, "Builds tidy packs and makes liveries from your images"),
                ] {
                    ui.label(RichText::new(format!("{icon}  {text}")).color(p.muted));
                }
                if !self.recent.is_empty() {
                    ui.add_space(12.0);
                    ui.label(theme::caption("Recent folders"));
                    for f in self.recent.clone() {
                        if ui.link(icons::label(icons::FOLDER, &f.display().to_string())).clicked() {
                            self.open(f, ctx);
                        }
                    }
                }
            }
        });
    }

    /// The bottom bar on every page: the folder, background work and the mode.
    fn status_bar(&mut self, ui: &mut Ui, data: &Loaded) {
        let p = theme::pal();
        let frame = egui::Frame::new().fill(p.header).inner_margin(egui::Margin::symmetric(12, 4)).stroke(egui::Stroke::new(1.0, p.border));
        let ctx = ui.ctx().clone();
        let bar = egui::Panel::bottom("status").frame(frame).show(ui, |ui| {
            ui.horizontal(|ui| {
                // Narrow windows: the mode is an icon only, and the path gets what's left.
                let roomy = ui.available_width() > 1000.0;
                if let Some(f) = self.folder.clone() {
                    let full = f.display().to_string();
                    let shown = if self.advanced { full.clone() } else { f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| full.clone()) };
                    ui.label(RichText::new(icons::FOLDER).color(p.muted));
                    let room = (ui.available_width() - if roomy { 680.0 } else { 360.0 }).clamp(60.0, 640.0);
                    let h = ui.spacing().interact_size.y;
                    ui.allocate_ui_with_layout(egui::vec2(room, h), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.add(egui::Label::new(theme::tech(shown).color(p.muted)).truncate()).on_hover_text(full);
                    });
                }
                if ui.small_button(icons::label(icons::OPEN_FOLDER, "Open folder…")).on_hover_text("Your resources folder, a car pack or one car").clicked() {
                    self.pick_folder(&ctx);
                }
                if let Some(f) = self.folder.clone()
                    && ui.small_button(icons::label(icons::RELOAD, "Reload")).on_hover_text("Read the folder again after you changed files").clicked()
                {
                    self.open(f, &ctx);
                }
                if ui.small_button("MCP…").on_hover_text("Connect an AI client to this folder").clicked() {
                    self.mcp_setup = Some(mcp_setup::Setup::new());
                }
                let jobs = [
                    (data.sounds.get().is_none(), "Checking engine sounds…"),
                    (self.livery.cars.is_none(), "Finding liveries…"),
                    (self.review.as_ref().is_some_and(|r| r.running()), "Fixing…"),
                    (self.pack.building.is_some(), "Writing pack…"),
                    (self.livery.running, "Making liveries…"),
                ];
                for (_, what) in jobs.iter().filter(|(on, _)| *on) {
                    ui.add_space(6.0);
                    ui.spinner();
                    ui.label(RichText::new(*what).small().color(p.muted));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.advanced {
                        let text = if roomy { icons::label(icons::ADVANCED, "Advanced: raw files, IDs and paths") } else { icons::label(icons::ADVANCED, "Advanced") };
                        ui.label(RichText::new(text).small().color(p.accent));
                    } else {
                        let text = if roomy { icons::label(icons::SIMPLE, "Simple view") } else { icons::SIMPLE.to_string() };
                        ui.label(RichText::new(text).small().color(p.faint)).on_hover_text("Turn on Advanced in the top right for raw files, IDs and paths");
                    }
                });
            });
        });
        if self.advanced {
            let r = bar.response.rect;
            ui.painter().rect_filled(egui::Rect::from_min_max(egui::pos2(r.left(), r.bottom() - 2.0), r.right_bottom()), 0.0, p.accent);
        }
    }

    /// Overview / Conflicts / Packs / Liveries, in the header; `icons_too` when there's room.
    fn page_switch(&mut self, ui: &mut Ui, data: &Loaded, icons_too: bool) {
        let p = theme::pal();
        // `None` on a car page, so clicking Overview there goes back to the overview.
        let before = Some(self.page).filter(|p| *p != Page::Home || self.selected.is_none());
        let mut page = before;
        let (clash_count, clash_error) = clashes(&data.conflicts);
        ui.spacing_mut().item_spacing.x = 4.0;
        for (target, icon, text) in [
            (Page::Home, icons::NAV_CARS, "Overview"),
            (Page::Conflicts, icons::NAV_CONFLICTS, "Conflicts"),
            (Page::Packs, icons::NAV_PACKS, "Packs"),
            (Page::Liveries, icons::NAV_LIVERIES, "Liveries"),
        ] {
            let label = if icons_too { icons::label(icon, text) } else { text.to_string() };
            theme::tabs(ui, &mut page, &[(Some(target), label.as_str())]);
            if target == Page::Conflicts && clash_count > 0 {
                theme::count_box(ui, clash_count, if clash_error { p.bad } else { p.warn }).on_hover_text(format!("{clash_count} clashes between resources"));
                ui.add_space(6.0);
            }
        }
        if page != before
            && let Some(page) = page
        {
            if page == Page::Liveries
                && let Some(i) = self.selected
            {
                self.livery.focus_car(i);
            }
            if page == Page::Home {
                self.selected = None;
            }
            self.page = page;
            self.back = None;
        }
    }

    fn car_list(&mut self, ui: &mut Ui, data: &Loaded) {
        let ws = &data.ws;
        let p = theme::pal();
        let n = ws.vehicles.len();
        let count = |l: Level| (0..data.issues.len()).filter(|&i| data.severity(i) == Some(l)).count();
        let (errors, warnings) = (count(Level::Error), count(Level::Warning));
        let locked = ws.vehicles.iter().filter(|v| car_locked(ws, v)).count();
        let right = egui::Layout::right_to_left(egui::Align::Center);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Your cars").font(theme::semibold(15.0)).color(p.text));
            ui.with_layout(right, |ui| ui.label(theme::muted(thousands(n as u64))));
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Garage health").small().color(p.muted));
            let review = if errors + warnings == 0 { "all fine".to_string() } else { format!("{} to review", thousands((errors + warnings) as u64)) };
            ui.with_layout(right, |ui| ui.label(RichText::new(review).small().color(p.muted)));
        });
        let fine = n.saturating_sub(errors + warnings);
        theme::stacked_bar(ui, ui.available_width(), &[(fine as f32, p.good), (warnings as f32, p.warn), (errors as f32, p.bad)])
            .on_hover_text(format!("{} fine · {} with warnings · {} with errors", thousands(fine as u64), thousands(warnings as u64), thousands(errors as u64)));
        ui.add_space(8.0);
        let hint = if ui.available_width() > 230.0 { "Search cars or spawn names" } else { "Search cars" };
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(icons::label(icons::SEARCH, hint)).desired_width(f32::INFINITY))
            .on_hover_text("Matches the name, spawn name, make or resource");
        ui.add_space(2.0);
        // Chips size to their text, so big counts wrap to a new row instead of crowding the icon.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            let plural = |k: usize, one: &str, many: &str| format!("{} {}", thousands(k as u64), if k == 1 { one } else { many });
            let chips = [
                (Filter::All, "All".to_string(), n),
                (Filter::Errors, icons::label(icons::ERROR, &plural(errors, "error", "errors")), errors),
                (Filter::Warnings, icons::label(icons::WARNING, &plural(warnings, "warning", "warnings")), warnings),
                (Filter::Locked, icons::label(icons::LOCKED, &format!("{} locked", thousands(locked as u64))), locked),
            ];
            for (f, text, k) in chips {
                if k == 0 && f != Filter::All && self.filter != f {
                    continue;
                }
                let tip = match f {
                    Filter::All => "Every car",
                    Filter::Errors => "Cars that may not spawn or work right",
                    Filter::Warnings => "Cars that work but are worth a look",
                    Filter::Locked => "Cars whose model files are locked by their seller (escrow)",
                };
                if theme::chip(ui, self.filter == f, &text).on_hover_text(tip).clicked() {
                    self.filter = f;
                }
            }
        });
        let q = self.search.to_lowercase();
        let rows: Vec<usize> = (0..n)
            .filter(|&i| {
                let v = &ws.vehicles[i];
                let hit = q.is_empty()
                    || [Some(ws.nice_name(v)), Some(v.model.clone()), v.make.clone(), Some(ws.resources[v.res].name.clone())]
                        .into_iter()
                        .flatten()
                        .any(|s| s.to_lowercase().contains(&q));
                hit && match self.filter {
                    Filter::All => true,
                    Filter::Errors => data.severity(i) == Some(Level::Error),
                    Filter::Warnings => data.severity(i) == Some(Level::Warning),
                    Filter::Locked => car_locked(ws, v),
                }
            })
            .collect();
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} of {} cars", thousands(rows.len() as u64), thousands(n as u64))).small().color(p.muted));
            ui.with_layout(right, |ui| ui.label(RichText::new("A–Z").small().color(p.faint)));
        });
        if rows.is_empty() && n > 0 {
            ui.add_space(8.0);
            ui.label(theme::muted("No cars match."));
            if ui.button(icons::label(icons::CLEAR, "Clear search and filter")).clicked() {
                self.search.clear();
                self.filter = Filter::All;
            }
            return;
        }
        let adv = self.advanced;
        let h = ui.text_style_height(&egui::TextStyle::Body) * if adv { 2.2 } else { 2.5 };
        // In a short window less than the default 64px minimum is left; never run past the bottom.
        egui::ScrollArea::vertical().auto_shrink(false).min_scrolled_height(ui.available_height()).show_rows(ui, h, rows.len(), |ui, range| {
            for &i in &rows[range] {
                let v = &ws.vehicles[i];
                let mut text = egui::text::LayoutJob::default();
                let body = egui::TextFormat { color: p.text, font_id: theme::semibold(13.0), ..Default::default() };
                let weak_font = if adv { egui::FontId::monospace(10.5) } else { egui::FontId::proportional(11.5) };
                let weak = egui::TextFormat { color: p.muted, font_id: weak_font, ..Default::default() };
                let is_locked = car_locked(ws, v);
                let (g, c) = match data.severity(i) {
                    Some(l) => level_style(l),
                    None if is_locked => (icons::LOCKED, p.muted),
                    None => (icons::NAV_CARS, p.faint),
                };
                let icon = egui::TextFormat { color: c, font_id: egui::FontId::proportional(15.0), ..Default::default() };
                text.append(&format!("{g}  "), 0.0, icon.clone());
                let indent = ui.fonts_mut(|f| f.layout_no_wrap(format!("{g}  "), icon.font_id.clone(), c)).size().x;
                text.append(&ws.nice_name(v), 0.0, body.clone());
                if is_locked && data.severity(i).is_some() {
                    text.append(&format!(" {}", icons::LOCKED), 0.0, egui::TextFormat { color: p.muted, ..body.clone() });
                }
                // Category too, so two copies of one resource in different folders can be told apart.
                let r = &ws.resources[v.res];
                let place = if r.category.is_empty() { r.name.clone() } else { format!("{}/{}", r.category, r.name) };
                text.append("\n", 0.0, weak.clone());
                text.append(&format!("{} · {place}", v.model), indent, weak);
                // show_rows needs every row the same height: a long folder path ends in "…"
                // instead of wrapping to a third line (which hid the last cars off the bottom).
                text.wrap = egui::text::TextWrapping {
                    max_width: ui.available_width() - 2.0 * ui.spacing().button_padding.x - 4.0,
                    max_rows: 2,
                    break_anywhere: true,
                    overflow_character: Some('…'),
                };
                let galley = ui.fonts_mut(|f| f.layout_job(text));
                // The empty right_text pushes the label to the left edge.
                let button = egui::Button::selectable(self.selected == Some(i), galley).right_text("");
                let r = ui.add(button.min_size(egui::vec2(ui.available_width(), h - 4.0))).on_hover_text(format!("{} · {place}", v.model));
                if r.clicked() {
                    self.selected = Some(i);
                    self.back = None;
                }
            }
        });
    }

    fn car_page(&mut self, ui: &mut Ui, data: &Loaded, i: usize, ctx: &egui::Context) {
        if self.thumbs_car != Some(i) {
            self.thumbs.clear();
            (self.thumbs_tx, self.thumbs_rx) = channel();
            self.thumbs_car = Some(i);
        }
        let ws = &data.ws;
        let v = &ws.vehicles[i];
        let res = &ws.resources[v.res];
        let p = theme::pal();
        let mut go_back = false;
        let mut to_pack = false;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        let back = if self.back == Some(Page::Conflicts) { "Back to Conflicts" } else { "Back to the overview" };
        if ui.link(RichText::new(icons::label(icons::BACK, back)).color(p.muted)).clicked() {
            go_back = true;
        }
        ui.add_space(6.0);
        let issues = &data.issues[i];
        let sound = data.sound(i);
        let sound_issues: Vec<_> = sound.into_iter().flat_map(|s| &s.issues).filter(|f| f.level != Level::Info).collect();
        let (notes, real): (Vec<&Issue>, Vec<&Issue>) = issues.iter().partition(|i| i.level == Level::Info);
        let levels = || real.iter().map(|i| i.level).chain(sound_issues.iter().map(|f| f.level));
        let errors = levels().filter(|l| *l == Level::Error).count();
        let warnings = levels().filter(|l| *l == Level::Warning).count();

        // Name, its state on the right.
        ui.horizontal(|ui| {
            ui.label(RichText::new(ws.nice_name(v)).font(theme::semibold(26.0)).color(p.text));
            if car_locked(ws, v) {
                theme::badge(ui, &icons::label(icons::LOCKED, "escrow locked"), p.warn)
                    .on_hover_text("Its model files are encrypted with FiveM Asset Escrow, so GarageKit can't open them. The car still works on a server that owns it.");
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (text, color) = match (errors, warnings) {
                    (0, 0) if data.sounds.get().is_none() => ("Checking…".into(), p.muted),
                    (0, 0) if data.sound_notice().is_some() => ("Sound check incomplete".into(), p.warn),
                    (0, 0) => (icons::label(icons::OK, "Ready"), p.good),
                    (0, w) => (icons::label(icons::WARNING, &format!("{w} warning{}", if w == 1 { "" } else { "s" })), p.warn),
                    (e, _) => (icons::label(icons::ERROR, &format!("{e} error{}", if e == 1 { "" } else { "s" })), p.bad),
                };
                theme::pill(ui, &text, color);
            });
        });
        let e = ws.vehicle_entry(v);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            ui.label(theme::muted("Spawn name"));
            ui.label(theme::tech(&v.model).strong().color(p.text));
            for extra in [v.make.clone(), e.vehicle_class.as_deref().map(|c| pretty_enum(c, "VC_"))].into_iter().flatten() {
                ui.label(theme::muted(format!("· {extra}")));
            }
            ui.add_space(14.0);
            ui.label(theme::muted("Resource"));
            ui.label(theme::tech(&res.name).color(p.text));
        });
        ui.add_space(8.0);
        // What you can do with this car: all quiet, the one filled button is a fix below.
        ui.horizontal_wrapped(|ui| {
            if ui.button(icons::label(icons::COPY, "Copy spawn name")).on_hover_text("Copy it to paste into a spawn command").clicked() {
                ui.ctx().copy_text(v.model.clone());
            }
            if ui.button(icons::label(icons::REVEAL, "Show folder")).on_hover_text(res.root.display().to_string()).clicked() {
                show_in_explorer(&res.root);
            }
            let scanning = self.livery.cars.is_none();
            let can_livery = self.livery.has_liveries(i);
            let why = if scanning { "Still finding liveries…" } else { "This car has no livery slots to copy from" };
            let make = ui
                .add_enabled(can_livery, egui::Button::new(icons::label(icons::NAV_LIVERIES, "Make liveries")))
                .on_hover_text("Open this car in the livery maker")
                .on_disabled_hover_text(why);
            if make.clicked() && self.livery.focus_car(i) {
                self.page = Page::Liveries;
            }
            let locked = res.is_escrowed();
            let add = ui
                .add_enabled(!locked, egui::Button::new(icons::label(icons::NAV_PACKS, "Add to a pack")))
                .on_hover_text("Tick this car's resource on the Packs page")
                .on_disabled_hover_text("Locked (escrow) resources stay as they are and aren't packed");
            if add.clicked() {
                to_pack = true;
            }
        });
        ui.add_space(12.0);

        // `Some(None)`: review every fix; `Some(Some(kind))`: just one line's.
        let mut review = None;
        let fixable = fix_review::Review::count(data, i);
        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(icons::label(icons::HEALTH, "Health check")).font(theme::semibold(16.0)).color(p.text));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if fixable > 0 {
                        let label = icons::label(icons::FIX, &format!("Fix {fixable} problem{}…", if fixable == 1 { "" } else { "s" }));
                        if theme::accent_button(ui, &label).on_hover_text("See every change GarageKit would make, and pick which ones to do").clicked() {
                            review = Some(None);
                        }
                        ui.add_space(8.0);
                    }
                    ui.label(theme::muted(health_summary(errors, warnings, notes.len())));
                });
            });
            if let Some(notice) = data.sound_notice() {
                ui.colored_label(p.warn, notice);
            } else if real.is_empty() && sound_issues.is_empty() {
                ui.add_space(4.0);
                ui.colored_label(p.good, icons::label(icons::OK, "No problems found. This car should spawn and work."));
            }
            let fix_label = icons::label(icons::FIX, "Fix…");
            let offer = (fix_label.as_str(), "Shows what would change; nothing is written until you say yes");
            for is in &real {
                if health_line(ui, is.level, &is.text, is.fix.map(|_| offer), false) {
                    review = is.fix.map(|f| Some(fix_review::Kind::of(f)));
                }
            }
            // Sound notes (Info, e.g. "linked by name", is normal and stays hidden).
            for f in sound_issues {
                if health_line(ui, f.level, &f.text, f.suggested_sound.as_ref().map(|_| offer), false) {
                    review = Some(Some(fix_review::Kind::Sound));
                }
            }
            if !notes.is_empty() {
                ui.add_space(4.0);
                egui::CollapsingHeader::new(format!("{} note{}", notes.len(), if notes.len() == 1 { "" } else { "s" }))
                    .id_salt(("notes", i))
                    .default_open(self.advanced || real.is_empty())
                    .show(ui, |ui| {
                        for is in notes {
                            let (g, c) = level_style(is.level);
                            ui.horizontal_wrapped(|ui| {
                                ui.colored_label(c, g);
                                ui.label(theme::muted(&is.text));
                            });
                        }
                    });
            }
        });
        if let (Some(only), Some(data)) = (review, &self.data) {
            self.review = Some(fix_review::Review::prepare(data, ui.ctx(), move |data| fix_review::Review::for_car(data, i, only)));
        }
        ui.add_space(14.0);

        // Icons only where they fit: six tabs with icons are wider than a small window's page.
        let tab = |icon: &str, text: &str| if ui.available_width() > 680.0 { icons::label(icon, text) } else { text.to_string() };
        let names = [
            tab(icons::SUMMARY, "Summary"),
            tab(icons::MODEL, "Model"),
            tab(icons::TEXTURE, "Textures"),
            tab(icons::MODS, &format!("Mods ({})", v.mods.len())),
            tab(icons::FILE, "Files"),
            tab(icons::CODE, "Meta XML"),
        ];
        let mut tabs: Vec<(Tab, &str)> = [Tab::Summary, Tab::Model, Tab::Textures, Tab::Mods, Tab::Files].into_iter().zip(names.iter().map(String::as_str)).collect();
        if self.advanced {
            tabs.push((Tab::Meta, &names[5]));
        }
        if self.tab == Tab::Meta && !self.advanced {
            self.tab = Tab::Summary;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            theme::tabs(ui, &mut self.tab, &tabs);
        });
        ui.separator();
        ui.add_space(6.0);
        if self.tab == Tab::Summary {
            self.summary(ui, data, i);
        } else {
        theme::card(ui, |ui| {
        match self.tab {
            Tab::Model => {
                for (title, f) in [("Model", v.files.yft), ("High-detail model (_hi)", v.files.yft_hi)] {
                    self.asset_section(ui, ws, title, f, ctx);
                }
            }
            Tab::Textures => {
                for (title, f) in [("Textures", v.files.ytd), ("High-detail textures (+hi)", v.files.ytd_hi)] {
                    self.asset_section(ui, ws, title, f, ctx);
                }
            }
            Tab::Summary => {}
            Tab::Mods => mods(ui, ws, v),
            Tab::Files => files(ui, ws, v),
            Tab::Meta => meta_xml(ui, ws, v),
        }
        });
        }
        });
        if go_back {
            if self.back == Some(Page::Conflicts) {
                self.page = Page::Conflicts;
            }
            self.selected = None;
            self.back = None;
        }
        if to_pack {
            self.pack.add_resource(v.res);
            self.page = Page::Packs;
        }
    }

    fn summary(&self, ui: &mut Ui, data: &Loaded, i: usize) {
        let (ws, v) = (&data.ws, &data.ws.vehicles[i]);
        let p = theme::pal();
        let sound = data.sound(i);
        let e = ws.vehicle_entry(v);
        let size = |f: Option<FileRef>| f.map(|f| ws.file(f).size).unwrap_or(0);
        let opt = |s: &Option<String>| s.clone().unwrap_or_else(|| "—".into());
        let files = [v.files.yft, v.files.yft_hi, v.files.ytd, v.files.ytd_hi].iter().flatten().count();
        let bytes = size(v.files.yft) + size(v.files.yft_hi) + size(v.files.ytd) + size(v.files.ytd_hi);
        let garage = |ui: &mut Ui| {
            ui.label(RichText::new("In the garage").font(theme::semibold(15.0)).color(p.text));
            ui.add_space(4.0);
            egui::Grid::new("summary").num_columns(2).spacing([24.0, 7.0]).show(ui, |ui| {
                let mut row = |k: &str, val: RichText| {
                    ui.label(theme::muted(k));
                    ui.label(val);
                    ui.end_row();
                };
                row("Name", ws.nice_name(v).into());
                row("Make", opt(&v.make).into());
                row("Class", e.vehicle_class.as_deref().map(|c| pretty_enum(c, "VC_")).unwrap_or_else(|| "—".into()).into());
                row("Type", e.vehicle_type.as_deref().map(|c| pretty_enum(c, "VEHICLE_TYPE_")).unwrap_or_else(|| "—".into()).into());
                row("Models & textures", format!("{} · {files} file{}", mb(bytes), if files == 1 { "" } else { "s" }).into());
                row("Mod options", v.mods.len().to_string().into());
                row("Mod kits", theme::tech(if v.kits.is_empty() { "—".into() } else { v.kits.iter().map(|k| k.name.as_str()).collect::<Vec<_>>().join(", ") }));
                row("Locked (escrow)", if car_locked(ws, v) { "Yes, model files can't be opened" } else { "No" }.into());
            });
        };
        let server = |ui: &mut Ui| {
            ui.label(RichText::new("Ready for your server").font(theme::semibold(15.0)).color(p.text));
            ui.add_space(4.0);
            let model = match v.files.yft {
                None => RichText::new("Not found").color(p.bad),
                Some(f) if ws.file(f).escrowed => RichText::new("Found, locked").color(p.warn),
                Some(_) => RichText::new("Found").color(p.good),
            };
            let textures = if v.files.ytd.is_some() { RichText::new("Found").color(p.good) } else { RichText::new("Not found").color(p.warn) };
            let handling = match (&e.handling_id, v.handling) {
                (_, Some(_)) => RichText::new("Linked").color(p.good),
                (Some(_), None) => RichText::new("Not found").color(p.warn),
                (None, None) => RichText::new("—").color(p.muted),
            };
            egui::Grid::new("summary_server").num_columns(2).spacing([24.0, 7.0]).show(ui, |ui| {
                let mut row = |k: &str, val: RichText| {
                    ui.label(theme::muted(k));
                    ui.label(val);
                    ui.end_row();
                };
                row("Model", model);
                row("Textures", textures);
                row("Handling", handling);
                row("Handling ID", theme::tech(opt(&e.handling_id)));
                let name = if data.sounds.get().is_some_and(|s| s.failed) { "Scan failed".into() } else { engine_sound(ws, sound, e.audio_name.as_deref()) };
                row(&icons::label(icons::SOUND, "Engine sound"), name.into());
                row("Model file size", mb(size(v.files.yft) + size(v.files.yft_hi)).into());
                row("Texture file size", mb(size(v.files.ytd) + size(v.files.ytd_hi)).into());
            });
        };
        if ui.available_width() > 640.0 {
            ui.columns(2, |c| {
                theme::card(&mut c[0], garage);
                theme::card(&mut c[1], server);
            });
        } else {
            theme::card(ui, garage);
            ui.add_space(8.0);
            theme::card(ui, server);
        }
        if self.advanced {
            ui.add_space(8.0);
            theme::adv_card(ui, "vehicles.meta", |ui| {
                egui::Grid::new("summary_adv").num_columns(2).striped(true).spacing([24.0, 4.0]).show(ui, |ui| {
                    let mut row = |k: &str, val: String| {
                        ui.label(RichText::new(k).weak());
                        ui.label(RichText::new(val).monospace());
                        ui.end_row();
                    };
                    row("modelName", v.model.clone());
                    row("audioNameHash", opt(&e.audio_name));
                    row("layout", opt(&e.layout));
                    row("txdName", opt(&e.txd_name));
                    row("gameName", opt(&e.game_name));
                    row("flags", e.flags.join(" "));
                    row("line", format!("{} line {}", ws.resources[v.entry.res].metas[v.entry.meta].rel, e.line));
                });
            });
        }
    }

    fn asset_section(&mut self, ui: &mut Ui, ws: &Workspace, title: &str, f: Option<FileRef>, ctx: &egui::Context) {
        let Some(f) = f else {
            if !title.contains("_hi") && !title.contains("+hi") {
                ui.heading(title);
                ui.label("Not found.");
            }
            return;
        };
        ui.heading(title);
        ui.label(RichText::new(format!("{} · {}", ws.file(f).rel, ws.resources[f.res].name)).weak());
        let advanced = self.advanced;
        let thumbs = if ws.file(f).name_lower.ends_with(".ytd") { self.thumbs_for(ws.file_path(f), ctx) } else { None };
        match self.stats_for(ws.file_path(f), ctx) {
            None => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Reading…");
                });
            }
            Some(s) if s.status == StatsStatus::Escrow => {
                ui.label(icons::label(icons::LOCKED, "This file is encrypted with FiveM Asset Escrow, so its contents can't be inspected. It only loads on a server whose Keymaster account owns it."));
            }
            Some(s) if s.status == StatsStatus::Error => {
                ui.colored_label(level_style(Level::Error).1, format!("Can't read this file: {}", s.error.as_deref().unwrap_or("unknown error")));
            }
            Some(s) => {
                if let Some(h) = &s.header {
                    if h.graphics_size > OVERSIZE || h.system_size > OVERSIZE {
                        ui.colored_label(
                            level_style(Level::Warning).1,
                            format!("{} Oversized: needs {} of memory. FiveM warns above 16 MB and it can fail to load in game.", icons::WARNING, mb((h.graphics_size + h.system_size) as u64)),
                        );
                    }
                    if advanced {
                        ui.label(RichText::new(format!(
                            "RSC7 version {} ({}) · system {} · graphics {}",
                            h.rsc_version,
                            if h.gen9 { "GTA V Enhanced / gen9" } else { "legacy / FiveM" },
                            mb(h.system_size as u64),
                            mb(h.graphics_size as u64)
                        ))
                        .monospace()
                        .weak());
                    }
                }
                match &s.detail {
                    Some(Detail::Yft(y)) => yft_view(ui, y, advanced),
                    Some(Detail::Ytd { textures }) => {
                        if !textures.is_empty() && thumbs.as_ref().is_some_and(|t| t.len() < textures.len()) {
                            ui.colored_label(level_style(Level::Warning).1, "Some texture previews could not be decoded.");
                        }
                        texture_table(ui, textures, title, thumbs.as_ref());
                    }
                    None => {}
                }
            }
        }
        ui.add_space(12.0);
    }
}

/// "gb811s2 (custom, from gb_vehicles_audio, linked by name)". `None` while the sound scan runs.
fn engine_sound(ws: &Workspace, s: Option<&SoundInfo>, audio_name: Option<&str>) -> String {
    let Some(s) = s else {
        return format!("{} (checking…)", audio_name.filter(|a| !a.trim().is_empty()).unwrap_or("—"));
    };
    match &s.source {
        SoundSource::Custom { res, linked_by_name } => {
            format!("{} (custom, from {}{})", s.name, ws.resources[*res].name, if *linked_by_name { ", linked by name" } else { "" })
        }
        SoundSource::BaseGameOrUnknown if s.name.is_empty() => "—".into(),
        SoundSource::BaseGameOrUnknown => format!("{} (a game sound, or one from outside this folder)", s.name),
    }
}

fn yft_view(ui: &mut Ui, y: &YftStats, advanced: bool) {
    egui::Grid::new(("lods", &y.name)).num_columns(5).striped(true).spacing([20.0, 4.0]).show(ui, |ui| {
        for h in ["Detail level", "Models", "Parts", "Vertices", "Triangles"] {
            ui.label(RichText::new(h).strong());
        }
        ui.end_row();
        for l in &y.lods {
            ui.label(match l.lod {
                "high" => "High (close up)",
                "med" => "Medium",
                "low" => "Low",
                _ => "Very low (far away)",
            });
            ui.label(l.models.to_string());
            ui.label(l.geometries.to_string());
            ui.label(thousands(l.vertices));
            ui.label(thousands(l.triangles));
            ui.end_row();
        }
    });
    if y.lods.len() < 2 {
        ui.label(RichText::new("Only one detail level: the full model is drawn even far away, which costs FPS in busy areas.").weak());
    }
    ui.add_space(4.0);
    egui::Grid::new(("frag", &y.name)).num_columns(2).spacing([24.0, 4.0]).show(ui, |ui| {
        let mut row = |k: &str, v: String| {
            ui.label(RichText::new(k).weak());
            ui.label(v);
            ui.end_row();
        };
        row("Breakable parts (fragment children)", y.fragment_children.to_string());
        row("Part groups", y.fragment_groups.to_string());
        row("Bones", y.bones.to_string());
        row("Shaders", y.shaders.to_string());
        row("Glass windows", y.glass_windows.to_string());
        row("Lights", y.lights.to_string());
        row("Textures inside the model", y.embedded_textures.len().to_string());
        if advanced {
            row("Fragment name", y.name.clone());
            row("Physics LODs", y.physics_lods.to_string());
            row("Drawable array", y.drawable_array.to_string());
            row("Cloth", if y.has_cloth_drawable { "yes" } else { "no" }.into());
        }
    });
    if !y.embedded_textures.is_empty() {
        ui.collapsing("Textures inside the model", |ui| texture_table(ui, &y.embedded_textures, &y.name, None));
    }
}

fn texture_table(ui: &mut Ui, textures: &[TextureStats], id: &str, thumbs: Option<&Thumbs>) {
    let total: u64 = textures.iter().map(|t| t.memory_bytes).sum();
    ui.label(format!("{} textures · {} of texture memory", textures.len(), mb(total)));
    let mut sorted: Vec<&TextureStats> = textures.iter().collect();
    sorted.sort_by_key(|t| std::cmp::Reverse(t.memory_bytes));
    egui::Grid::new(("tex", id)).num_columns(6).striped(true).spacing([20.0, 4.0]).show(ui, |ui| {
        for h in ["", "Name", "Size", "Format", "Mipmaps", "Memory"] {
            ui.label(RichText::new(h).strong());
        }
        ui.end_row();
        // Grey backing so white or alpha-only textures (badges, masks) stay visible.
        let bg = Color32::from_gray(90);
        for t in sorted {
            match thumbs.and_then(|m| m.get(&t.name)) {
                Some(h) => {
                    ui.add(egui::Image::new(h).max_size(egui::vec2(40.0, 40.0)).bg_fill(bg))
                        .on_hover_ui(|ui| {
                            ui.add(egui::Image::new(h).max_size(egui::vec2(256.0, 256.0)).bg_fill(bg));
                        });
                }
                None => {
                    ui.label("");
                }
            }
            ui.label(&t.name);
            let big = t.width > 2048 || t.height > 2048;
            let size = format!("{}×{}", t.width, t.height);
            if big {
                ui.colored_label(level_style(Level::Warning).1, size).on_hover_text("Bigger than 2048: heavy on VRAM, rarely worth it on a car");
            } else {
                ui.label(size);
            }
            ui.label(t.format.trim_start_matches("D3DFMT_"));
            ui.label(t.mips.to_string());
            ui.label(mb(t.memory_bytes));
            ui.end_row();
        }
    });
}

fn mods(ui: &mut Ui, ws: &Workspace, v: &Vehicle) {
    if v.mods.is_empty() {
        ui.label("This car has no mod shop parts.");
        return;
    }
    let mut groups: Vec<(String, Vec<&garagekit_meta::workspace::ModPart>)> = Vec::new();
    for m in &v.mods {
        let t = m.mod_type.as_deref().map(mod_type_name).unwrap_or_else(|| "Other".into());
        match groups.iter_mut().find(|(g, _)| *g == t) {
            Some((_, list)) => list.push(m),
            None => groups.push((t, vec![m])),
        }
    }
    for (g, list) in groups {
        egui::CollapsingHeader::new(format!("{g} ({})", list.len())).default_open(true).show(ui, |ui| {
            egui::Grid::new(("mods", &g)).num_columns(3).striped(true).spacing([20.0, 4.0]).show(ui, |ui| {
                for m in list {
                    let label = m.label.as_deref().and_then(|l| ws.labels.get(l)).map(String::from).or(m.label.clone()).unwrap_or_default();
                    ui.label(if label.is_empty() { RichText::new("(no shop name)").weak() } else { RichText::new(label) });
                    ui.label(theme::tech(&m.model_name));
                    match m.file {
                        Some(f) if ws.file(f).escrowed => ui.label(icons::label(icons::LOCKED, "locked")),
                        Some(_) => ui.colored_label(theme::pal().good, icons::label(icons::OK, "file found")),
                        None => ui.label(RichText::new("no file here").weak()),
                    };
                    ui.end_row();
                }
            });
        });
    }
}

fn files(ui: &mut Ui, ws: &Workspace, v: &Vehicle) {
    let mut list: Vec<(String, FileRef)> = Vec::new();
    for (role, f) in [("Model", v.files.yft), ("Model, high detail", v.files.yft_hi), ("Textures", v.files.ytd), ("Textures, high detail", v.files.ytd_hi)] {
        list.extend(f.map(|f| (role.to_string(), f)));
    }
    for m in &v.mods {
        if let Some(f) = m.file
            && !list.iter().any(|(_, x)| *x == f)
        {
            list.push((format!("Mod part{}", m.mod_type.as_deref().map(|t| format!(" ({})", mod_type_name(t))).unwrap_or_default()), f));
        }
    }
    let total: u64 = list.iter().map(|(_, f)| ws.file(*f).size).sum();
    ui.label(format!("{} files · {}", list.len(), mb(total)));
    egui::Grid::new("files").num_columns(5).striped(true).spacing([16.0, 4.0]).show(ui, |ui| {
        for (role, f) in list {
            let file = ws.file(f);
            ui.label(RichText::new(role).weak());
            ui.label(theme::tech(&file.rel));
            ui.label(mb(file.size));
            ui.label(if file.escrowed { icons::label(icons::LOCKED, "locked") } else { String::new() });
            if ui.small_button(icons::label(icons::REVEAL, "Show")).clicked() {
                show_in_explorer(&ws.file_path(f));
            }
            ui.end_row();
        }
    });
}

fn meta_xml(ui: &mut Ui, ws: &Workspace, v: &Vehicle) {
    let block = |ui: &mut Ui, title: &str, r: MetaRef, span: std::ops::Range<usize>| {
        let res = &ws.resources[r.res];
        let m = &res.metas[r.meta];
        ui.label(RichText::new(format!("{title} · {}/{}", res.name, m.rel)).strong());
        let mut text = m.text.get(span).unwrap_or("");
        ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_width(f32::INFINITY));
        ui.add_space(8.0);
    };
    let e = ws.vehicle_entry(v);
    block(ui, &format!("vehicles.meta, line {}", e.line), v.entry, e.span.clone());
    if let Some(h) = v.handling {
        let he = ws.handling(h);
        block(ui, &format!("handling.meta, line {}", he.line), h, he.span.clone());
    }
    if let Some(r) = v.variation {
        let ve = ws.variation(r);
        block(ui, &format!("carvariations.meta, line {}", ve.line), r, ve.span.clone());
    }
    for k in &v.kits {
        if let Some(r) = k.kit {
            let ke = ws.kit(r);
            block(ui, &format!("carcols.meta kit {}, line {}", k.name, ke.line), r, ke.span.clone());
        }
    }
}

/// Clashes worth a look (not Info, not the audio count) and whether any is an error.
fn clashes(conflicts: &[Conflict]) -> (usize, bool) {
    let real = conflicts.iter().filter(|c| c.level != Level::Info && c.kind != ConflictKind::AudioLimit);
    real.fold((0, false), |(n, e), c| (n + 1, e || c.level == Level::Error))
}

impl App {
    fn overview(&mut self, ui: &mut Ui, data: &Loaded) {
        let ws = &data.ws;
        let count = |l: Level| (0..data.issues.len()).filter(|&i| data.severity(i) == Some(l)).count();
        let (errors, warnings) = (count(Level::Error), count(Level::Warning));
        let (clash_count, clash_error) = clashes(&data.conflicts);
        let p = theme::pal();
        let n = ws.vehicles.len();
        #[derive(Clone, Copy)]
        enum Go {
            Errors,
            Warnings,
            Conflicts,
            Packs,
            Liveries,
            OpenFolder,
            Reload,
        }
        let mut go = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    let size = if ui.available_width() > 600.0 { 26.0 } else { 22.0 };
                    ui.label(RichText::new("Your garage, at a glance.").font(theme::semibold(size)).color(p.text));
                    ui.label(theme::muted(format!("{} cars in {} resources", thousands(n as u64), thousands(ws.resources.len() as u64))));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if ui.button(icons::label(icons::RELOAD, "Scan again")).on_hover_text("Read the folder again after you changed files").clicked() {
                        go = Some(Go::Reload);
                    }
                });
            });
            ui.add_space(16.0);

            // Next steps, most urgent first. The first one with an action gets the page's one
            // filled button; the rest are quiet rows.
            struct Step {
                icon: &'static str,
                color: Color32,
                title: String,
                detail: String,
                button: String,
                go: Option<Go>,
                meter: Option<(usize, Color32)>,
            }
            let step = |icon, color, title: String, detail: &str, button: &str, go| Step { icon, color, title, detail: detail.into(), button: button.into(), go, meter: None };
            let mut rows = vec![];
            if n == 0 {
                rows.push(step(icons::WARNING, p.warn, "No cars found in this folder".into(), "Pick the folder that holds your car resources.", "Open folder…", Some(Go::OpenFolder)));
            }
            if errors > 0 {
                let button = if errors == 1 { "Show the car".to_string() } else { format!("Show the {} cars", thousands(errors as u64)) };
                rows.push(step(icons::ERROR, p.bad, format!("{} car{} errors", thousands(errors as u64), if errors == 1 { " has" } else { "s have" }), "They may not spawn or work right. Start with these.", &button, Some(Go::Errors)));
            }
            if warnings > 0 {
                rows.push(step(icons::WARNING, p.warn, format!("{} car{} warnings", thousands(warnings as u64), if warnings == 1 { " has" } else { "s have" }), "They work, but are worth a look.", "Show them", Some(Go::Warnings)));
            }
            if clash_count > 0 {
                rows.push(step(
                    icons::NAV_CONFLICTS,
                    if clash_error { p.bad } else { p.warn },
                    format!("{} clash{} between resources", thousands(clash_count as u64), if clash_count == 1 { "" } else { "es" }),
                    "Two resources use the same kit, siren, light or sound ID, name or file.",
                    "Review",
                    Some(Go::Conflicts),
                ));
            }
            let audio = audio_use(&data.conflicts).map(|(used, level)| {
                let limit = garagekit_meta::conflicts::AUDIO_FILE_LIMIT;
                let (color, detail) = match level {
                    Level::Error => (p.bad, "More than the game can load: some add-on engine and siren sounds go silent."),
                    Level::Warning => (p.warn, "Close to what the game can load. See the details."),
                    Level::Info => (p.good, "Comfortably below what the game can load."),
                };
                let mut s = step(icons::SOUND, color, format!("{used} of about {limit} add-on sound files"), detail, "Details", Some(Go::Conflicts));
                s.meter = Some((used * 100 / limit.max(1), color));
                (s, level)
            });
            let (audio_urgent, audio_calm): (Vec<_>, Vec<_>) = audio.into_iter().partition(|(_, l)| *l != Level::Info);
            rows.extend(audio_urgent.into_iter().map(|(s, _)| s));
            if let Some(notice) = data.sound_notice() {
                if data.sounds.get().is_some() {
                    rows.push(step(icons::WARNING, p.warn, "Sound check incomplete".into(), &notice, "Reload", Some(Go::Reload)));
                } else {
                    rows.push(step(icons::SOUND, p.muted, notice, "Results will update when the audio scan finishes.", "", None));
                }
            }
            if n > 0 && errors == 0 && warnings == 0 && clash_count == 0 && rows.is_empty() {
                rows.push(step(icons::OK, p.good, "Everything looks good".into(), &format!("All {} cars passed the checks.", thousands(n as u64)), "", None));
            }
            rows.extend(audio_calm.into_iter().map(|(s, _)| s));
            if n > 1 {
                rows.push(step(icons::NAV_PACKS, p.muted, format!("Tidy {} resources into packs", thousands(ws.resources.len() as u64)), "Merge car resources into a few tidy folders.", "Open Packs", Some(Go::Packs)));
            }
            if self.livery.cars.as_ref().is_some_and(|c| !c.is_empty()) {
                rows.push(step(icons::NAV_LIVERIES, p.muted, "Make liveries".into(), "Turn your own images into paint jobs for a car.", "Open Liveries", Some(Go::Liveries)));
            }
            let primary = rows.iter().position(|r| r.go.is_some());

            ui.horizontal(|ui| {
                ui.label(RichText::new("Next steps").font(theme::semibold(16.0)).color(p.text));
                if ui.available_width() > 420.0 {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(RichText::new("Start with what needs you most").small().color(p.muted)));
                }
            });
            ui.add_space(6.0);
            egui::Frame::new().fill(p.card).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(theme::card_radius()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 0.0;
                let narrow = ui.available_width() < 520.0;
                for (k, row) in rows.iter().enumerate() {
                    if k > 0 {
                        let y = ui.cursor().top();
                        ui.painter().hline(ui.max_rect().x_range(), y, egui::Stroke::new(1.0, p.border));
                    }
                    let first = primary == Some(k);
                    let fill = if first { p.selection } else { Color32::TRANSPARENT };
                    let framed = egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(14, 10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing = egui::vec2(10.0, 3.0);
                        ui.horizontal(|ui| {
                            if !narrow {
                                ui.label(RichText::new(format!("{:02}", k + 1)).small().color(p.faint));
                            }
                            ui.label(RichText::new(row.icon).size(18.0).color(row.color));
                            let right = if row.go.is_none() || (first && narrow) { 0.0 } else if first { 210.0 } else { 130.0 };
                            let w = (ui.available_width() - right).max(120.0);
                            ui.allocate_ui_with_layout(egui::vec2(w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                                ui.set_width(w);
                                ui.label(RichText::new(&row.title).font(theme::semibold(13.5)).color(p.text));
                                if let Some((pct, color)) = row.meter {
                                    ui.add_space(2.0);
                                    let width = w.min(300.0);
                                    theme::stacked_bar(ui, width, &[(pct.min(100) as f32, color), (100usize.saturating_sub(pct) as f32, Color32::TRANSPARENT)]);
                                    ui.add_space(2.0);
                                }
                                if !narrow || first {
                                    ui.label(theme::muted(&row.detail));
                                }
                                if first && narrow && theme::accent_button(ui, &icons::label(icons::NEXT, &row.button)).clicked() {
                                    go = row.go;
                                }
                            });
                            if let Some(target) = row.go {
                                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                    if first {
                                        if !narrow && theme::accent_button(ui, &icons::label(icons::NEXT, &row.button)).clicked() {
                                            go = Some(target);
                                        }
                                    } else if ui.add(egui::Button::new(RichText::new(format!("{} {}", row.button, icons::NEXT)).color(p.muted)).frame(false)).clicked() {
                                        go = Some(target);
                                    }
                                });
                            }
                        });
                    });
                    // Quiet rows are clickable as a whole.
                    if !first && let Some(target) = row.go {
                        let r = ui.interact(framed.response.rect, ui.scope_id().with(("step", k)), egui::Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                        if r.hovered() {
                            ui.painter().rect_stroke(framed.response.rect.shrink(1.0), 0.0, egui::Stroke::new(1.0, p.faint), egui::StrokeKind::Inside);
                        }
                        if r.clicked() {
                            go = Some(target);
                        }
                    }
                }
            });
            ui.add_space(16.0);

            let adv = self.advanced;
            ui.label(RichText::new("Resources").font(theme::semibold(16.0)).color(p.text));
            ui.add_space(6.0);
            theme::card(ui, |ui| {
                ui.label(theme::muted("Pick a car on the left for its details. Hover a problem count to read it."));
                ui.add_space(6.0);
                // Only the rows on screen are drawn; fixed column widths keep them lined up while scrolling.
                let widths = [220.0, 40.0, 60.0, 80.0, 70.0];
                let row_h = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
                let height = (row_h * (ws.resources.len() + 1) as f32 + 8.0).min(ui.available_height().max(360.0));
                egui::ScrollArea::both().auto_shrink(false).max_height(height).show_rows(ui, row_h, ws.resources.len() + 1, |ui, range| {
                    egui::Grid::new("res").num_columns(if adv { 6 } else { 5 }).striped(true).spacing([20.0, 6.0]).min_row_height(row_h - 6.0).show(ui, |ui| {
                        for i in range {
                            let col = |ui: &mut Ui, c: usize, w: egui::WidgetText| {
                                let size = egui::vec2(widths.get(c).copied().unwrap_or(0.0), row_h - 6.0);
                                ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
                                    ui.set_min_width(size.x);
                                    ui.add(egui::Label::new(w).truncate())
                                })
                                .inner
                            };
                            // Row 0 is the header. Folder last: long category paths would push the short columns off screen.
                            let Some(r) = i.checked_sub(1).map(|i| &ws.resources[i]) else {
                                for (c, h) in ["Resource", "Cars", "Size", "Locked files", "Problems"].into_iter().enumerate() {
                                    col(ui, c, theme::caption(h).into());
                                }
                                if adv {
                                    ui.label(theme::caption("Folder"));
                                }
                                ui.end_row();
                                continue;
                            };
                            let i = i - 1;
                            let (cars, locked) = data.res_counts[i];
                            col(ui, 0, theme::tech(&r.name).into());
                            col(ui, 1, cars.to_string().into());
                            col(ui, 2, mb(r.total_bytes).into());
                            col(ui, 3, if locked > 0 { icons::label(icons::LOCKED, &locked.to_string()) } else { String::new() }.into());
                            let issues = &data.res_issues[i];
                            match issues.iter().map(|i| i.level).min() {
                                Some(l) => {
                                    let (g, c) = level_style(l);
                                    let tip = issues.iter().map(|i| format!("{} {}", level_style(i.level).0, i.text)).collect::<Vec<_>>().join("\n");
                                    col(ui, 4, RichText::new(format!("{g} {}", issues.len())).color(c).into()).on_hover_text(tip);
                                }
                                None => {
                                    col(ui, 4, "".into());
                                }
                            }
                            if adv {
                                ui.label(RichText::new(&r.category).monospace().weak());
                            }
                            ui.end_row();
                        }
                    });
                });
            });
        });
        match go {
            Some(Go::Errors) => self.filter = Filter::Errors,
            Some(Go::Warnings) => self.filter = Filter::Warnings,
            Some(Go::Conflicts) => self.page = Page::Conflicts,
            Some(Go::Packs) => self.page = Page::Packs,
            Some(Go::Liveries) => self.page = Page::Liveries,
            Some(Go::OpenFolder) => self.pick_folder(&ui.ctx().clone()),
            Some(Go::Reload) => {
                if let Some(f) = self.folder.clone() {
                    self.open(f, &ui.ctx().clone());
                }
            }
            None => {}
        }
    }
}

/// The add-on audio count closest to FiveM's limit ("163 of about 175") and its level.
fn audio_use(conflicts: &[Conflict]) -> Option<(usize, Level)> {
    conflicts
        .iter()
        .filter(|c| c.kind == ConflictKind::AudioLimit)
        .filter_map(|c| Some((c.key.split(' ').next()?.parse().ok()?, c.level)))
        .max_by_key(|(n, _)| *n)
}

/// "2 warnings · 1 note / Your car can spawn", the line next to "Health check".
fn health_summary(errors: usize, warnings: usize, notes: usize) -> String {
    let plural = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
    let parts: Vec<String> = [(errors, "error"), (warnings, "warning"), (notes, "note")].into_iter().filter(|(n, _)| *n > 0).map(|(n, w)| plural(n, w)).collect();
    let verdict = if errors > 0 { "It may not spawn or work right" } else { "Your car can spawn" };
    if parts.is_empty() { verdict.to_string() } else { format!("{} / {verdict}", parts.join(" · ")) }
}

/// The first sentence bold and the rest muted: "Mod kit 1042 is also used. One of the two cars…".
fn lead_text(text: &str) -> egui::text::LayoutJob {
    let p = theme::pal();
    let cut = text.find(". ").map(|i| i + 1).unwrap_or(text.len());
    let (lead, rest) = text.split_at(cut);
    let mut job = egui::text::LayoutJob::default();
    job.append(lead, 0.0, egui::TextFormat { font_id: theme::semibold(13.5), color: p.text, ..Default::default() });
    job.append(rest, 0.0, egui::TextFormat { font_id: egui::FontId::proportional(13.5), color: p.muted, ..Default::default() });
    job
}

/// One Health line: its icon, the first sentence bold and the rest muted, and the fix button
/// when there is one (filled when it's the page's first fix). Returns whether the fix was clicked.
fn health_line(ui: &mut Ui, level: Level, text: &str, fix: Option<(&str, &str)>, primary: bool) -> bool {
    let (g, c) = level_style(level);
    let mut clicked = false;
    ui.add_space(6.0);
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(RichText::new(g).size(17.0).color(c));
        let right = if fix.is_some() { 200.0 } else { 0.0 };
        let w = (ui.available_width() - right).max(160.0);
        ui.allocate_ui_with_layout(egui::vec2(w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_width(w);
            ui.add(egui::Label::new(lead_text(text)).wrap());
        });
        if let Some((label, hover)) = fix {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let r = if primary { theme::accent_button(ui, label) } else { ui.button(label) };
                clicked = r.on_hover_text(hover).clicked();
            });
        }
    });
    clicked
}

fn show_in_explorer(p: &Path) {
    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", p.display())).spawn();
}

fn mb(bytes: u64) -> String {
    let m = bytes as f64 / (1024.0 * 1024.0);
    if m >= 10.0 {
        format!("{m:.0} MB")
    } else if m >= 0.1 {
        format!("{m:.1} MB")
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "VC_SPORT_CLASSIC" -> "Sport classic".
fn pretty_enum(raw: &str, prefix: &str) -> String {
    let s = raw.trim_start_matches(prefix).replace('_', " ").to_lowercase();
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

fn mod_type_name(t: &str) -> String {
    match t {
        "VMT_BUMPER_F" => "Front bumper".into(),
        "VMT_BUMPER_R" => "Rear bumper".into(),
        "VMT_SKIRT" => "Side skirts".into(),
        "VMT_BONNET" => "Hood".into(),
        "VMT_WING_L" => "Left fender".into(),
        "VMT_WING_R" => "Right fender".into(),
        "VMT_CHASSIS" => "Roll cage / chassis".into(),
        "VMT_GRILL" => "Grille".into(),
        "VMT_LIVERY_MOD" => "Livery".into(),
        "VMT_PLTHOLDER" => "Plate holder".into(),
        "VMT_ICE" => "Ignition / interior".into(),
        _ => pretty_enum(t, "VMT_"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting() {
        assert_eq!(thousands(1234567), "1,234,567");
        assert_eq!(thousands(12), "12");
        assert_eq!(mb(20 * 1024 * 1024), "20 MB");
        assert_eq!(mb(1536), "2 KB");
        assert_eq!(pretty_enum("VC_SPORT_CLASSIC", "VC_"), "Sport classic");
        assert_eq!(mod_type_name("VMT_SPOILER"), "Spoiler");
        // 4x2 → 2x1 keeps the top-left of each 2x2 block.
        let px: Vec<u8> = (0..8u8).flat_map(|i| [i, 0, 0, 255]).collect();
        assert_eq!(shrink_rgba(4, 2, &px, 2), (2, 1, vec![0, 0, 0, 255, 2, 0, 0, 255]));
        assert_eq!(shrink_rgba(2, 2, &px[..16], 256).0, 2);
    }
}
