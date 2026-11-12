#![windows_subsystem = "windows"]
//! GarageKit: everything about the cars in a FiveM server folder, in one window.

mod conflicts_page;
mod livery_page;
mod pack_page;
mod theme;
#[cfg(test)]
mod gui_tests;

use eframe::egui::{self, Color32, RichText, Ui};
use garagekit_core::formats::stats::{AssetStats, Detail, StatsStatus, TextureStats, YftStats};
use garagekit_meta::checks::{Issue, Level, resource_issues, vehicle_issues};
use garagekit_meta::cache::ScanCache;
use garagekit_meta::conflicts::{self, Conflict};
use garagekit_meta::sounds::{SoundIndex, SoundInfo, SoundSource};
use garagekit_meta::workspace::{FileRef, MetaRef, Vehicle, Workspace};
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, OnceLock};

/// FiveM warns about ("oversized asset") and can fail to stream a segment above this.
const OVERSIZE: u32 = 16 * 1024 * 1024;

fn main() -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title(concat!("GarageKit ", env!("CARGO_PKG_VERSION"))).with_inner_size([1280.0, 800.0]).with_min_inner_size([800.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native("GarageKit", opts, Box::new(|cc| Ok(Box::new(App::new(cc)))))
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
    sounds: OnceLock<Vec<SoundInfo>>,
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
        Loaded { ws, issues, res_issues, res_counts, conflicts, sounds: OnceLock::new() }
    }

    fn fill_sounds(&self) {
        let index = SoundIndex::build(&self.ws);
        let _ = self.sounds.set((0..self.ws.vehicles.len()).map(|i| index.effective_sound(&self.ws, i)).collect());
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

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    All,
    Problems,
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
    /// Showing the pack manager instead of a car or the overview.
    packing: bool,
    pack: pack_page::PackPage,
    /// Showing the livery maker.
    livering: bool,
    livery: livery_page::LiveryPage,
    /// Showing the server-wide conflicts.
    conflicting: bool,
    conflicts: conflicts_page::ConflictsPage,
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
    /// Liveries being optimized on a worker thread.
    optimizing: Option<Receiver<garagekit_meta::fixes::OptimizeReport>>,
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
            packing: false,
            pack: Default::default(),
            livering: false,
            livery: Default::default(),
            conflicting: false,
            conflicts: Default::default(),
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
            optimizing: None,
        };
        theme::install(&cc.egui_ctx);
        if let Some(s) = cc.storage {
            app.dark = eframe::get_value(s, "dark").unwrap_or(true);
            app.advanced = eframe::get_value(s, "advanced").unwrap_or(false);
            if let Some(f) = eframe::get_value::<String>(s, "folder").map(PathBuf::from).filter(|p| p.is_dir()) {
                app.open(f, &cc.egui_ctx);
            }
        }
        theme::use_dark(&cc.egui_ctx, app.dark);
        app
    }

    fn open(&mut self, folder: PathBuf, ctx: &egui::Context) {
        let (tx, rx) = channel();
        let (f, ctx) = (folder.clone(), ctx.clone());
        std::thread::spawn(move || {
            let dir = cache_dir();
            let (ws, next) = match &dir {
                Some(d) => {
                    let (ws, next) = Workspace::load_cached(&f, &ScanCache::load(d, &f));
                    (ws, Some(next))
                }
                None => (Workspace::load(&f), None),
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
        self.folder = Some(folder);
        self.loading = Some(rx);
        self.load_failed = false;
        self.data = None;
        self.selected = None;
        // Resource indices change on reload, so a half-made pack selection would point at the wrong ones.
        self.pack = Default::default();
        self.livery = Default::default();
        self.conflicts = Default::default();
        self.stats.clear();
        self.thumbs.clear();
    }

    /// Stats for a file, read in the background the first time it's asked for.
    fn stats_for(&mut self, path: PathBuf, ctx: &egui::Context) -> Option<&AssetStats> {
        if !self.stats.contains_key(&path) {
            self.stats.insert(path.clone(), None);
            let (tx, ctx, p) = (self.stats_tx.clone(), ctx.clone(), path.clone());
            std::thread::spawn(move || {
                if let Some(s) = garagekit_core::read_stats(&p) {
                    let _ = tx.send((p, s));
                    ctx.request_repaint();
                }
            });
        }
        self.stats.get(&path).and_then(Option::as_ref)
    }

    /// Thumbnails for every texture in a .ytd, decoded in the background on first request.
    fn thumbs_for(&mut self, path: PathBuf, ctx: &egui::Context) -> Option<Thumbs> {
        if !self.thumbs.contains_key(&path) {
            self.thumbs.insert(path.clone(), None);
            let (tx, ctx, p) = (self.thumbs_tx.clone(), ctx.clone(), path.clone());
            std::thread::spawn(move || {
                let _ = tx.send((p.clone(), decode_thumbs(&p)));
                ctx.request_repaint();
            });
        }
        self.thumbs.get(&path).cloned().flatten()
    }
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
            Some((t.name_or_empty().to_string(), egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px)))
        })
        .collect()
}

impl eframe::App for App {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, "advanced", &self.advanced);
        eframe::set_value(storage, "dark", &self.dark);
        if let Some(f) = &self.folder {
            eframe::set_value(storage, "folder", &f.to_string_lossy().to_string());
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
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
        if let Some(rx) = &self.optimizing {
            let done = match rx.try_recv() {
                Ok(r) => Some(Ok(r)),
                Err(TryRecvError::Disconnected) => Some(Err(())),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(result) = done {
                self.optimizing = None;
                let msg = match result {
                    Ok(r) => optimize_message(&r),
                    Err(()) => "Optimizing stopped unexpectedly. Files that were already done have backups; the rest were not changed.".into(),
                };
                rfd::MessageDialog::new().set_title("Optimize liveries").set_description(msg).show();
                if let Some(f) = self.folder.clone() {
                    self.open(f, &ctx);
                }
            }
        }
        while let Ok((p, imgs)) = self.thumbs_rx.try_recv() {
            let t = imgs.into_iter().map(|(n, img)| { let h = ctx.load_texture(format!("{}/{n}", p.display()), img, egui::TextureOptions::LINEAR); (n, h) }).collect();
            self.thumbs.insert(p, Some(t));
        }
        while let Ok((p, s)) = self.stats_rx.try_recv() {
            self.stats.insert(p, Some(s));
        }

        let p = theme::pal();
        let header = egui::Frame::new().fill(p.header).inner_margin(egui::Margin::symmetric(20, 12)).stroke(egui::Stroke::new(1.0, p.border));
        egui::Panel::top("top").frame(header).show(ui, |ui| {
            ui.horizontal(|ui| {
                theme::logo(ui, 40.0);
                // The page switcher needs the room on narrow windows.
                let (wide, roomy) = (self.data.is_none() || ui.available_width() > 1150.0, ui.available_width() > 950.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new("GarageKit").font(theme::semibold(20.0)).color(p.text)).on_hover_text(concat!("Version ", env!("CARGO_PKG_VERSION")));
                    if wide {
                        ui.label(theme::muted("Every car on your server: health, models, textures, mods, packs and liveries."));
                    }
                });
                if self.data.is_some() {
                    ui.add_space(16.0);
                    self.page_switch(ui);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let themes: &[(bool, &str)] = if roomy { &[(false, "☀ Light"), (true, "🌙 Dark")] } else { &[(false, "☀"), (true, "🌙")] };
                    if theme::segmented(ui, &mut self.dark, themes) {
                        theme::use_dark(&ctx, self.dark);
                    }
                    ui.add_space(12.0);
                    theme::toggle_labeled(ui, &mut self.advanced, "Advanced")
                        .on_hover_text("Also show raw meta XML, handling values, file versions and memory segments");
                });
            });
        });

        let body = egui::Frame::new().fill(p.window).inner_margin(12);
        let Some(data) = self.data.clone() else {
            egui::CentralPanel::default().frame(body).show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() / 4.0);
                    ui.set_max_width(520.0);
                    theme::card(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            if self.loading.is_some() {
                                ui.spinner();
                                ui.label(RichText::new("Reading every resource, meta and stream file…").font(theme::semibold(15.0)));
                            } else if self.load_failed {
                                ui.label(RichText::new("Couldn't read this folder (internal error)").font(theme::semibold(18.0)).color(p.bad));
                                ui.label(theme::muted("Something in it tripped GarageKit up. Please open an issue on GitHub with the folder's name."));
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    if let Some(f) = self.folder.clone()
                                        && theme::accent_button(ui, "⟳  Retry").clicked()
                                    {
                                        self.open(f, &ctx);
                                    }
                                    if ui.button("📂  Open another folder…").clicked() {
                                        self.pick_folder(&ctx);
                                    }
                                });
                            } else {
                                ui.label(RichText::new("Open a folder to start").font(theme::semibold(18.0)));
                                ui.label(theme::muted("Pick your server's resources folder, a car pack, or a single car. GarageKit finds every car in it."));
                                ui.add_space(10.0);
                                if theme::accent_button(ui, "📂  Open folder…").clicked() {
                                    self.pick_folder(&ctx);
                                }
                            }
                        });
                    });
                });
            });
            return;
        };

        self.livery.poll(&data, &ctx);
        egui::Panel::left("cars").frame(body).resizable(true).default_size(330.0).show_separator_line(false).show(ui, |ui| self.car_list(ui, &data, &ctx));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(p.window).inner_margin(egui::Margin { left: 0, right: 12, top: 12, bottom: 12 })).show(ui, |ui| match self.selected {
            _ if self.livering => self.livery.show(ui, &data),
            _ if self.packing => self.pack.show(ui, &data.ws, self.advanced),
            _ if self.conflicting => {
                if let Some(car) = self.conflicts.show(ui, &data.ws, &data.conflicts) {
                    self.conflicting = false;
                    self.selected = Some(car);
                }
            }
            Some(i) => self.car_page(ui, &data, i, &ctx),
            None => overview(ui, &data),
        });
    }
}

/// Where the scan caches live. Tests use their own folder so they never evict the real app's entries.
fn cache_dir() -> Option<PathBuf> {
    if cfg!(test) { Some(std::env::temp_dir().join("garagekit-test-cache")) } else { garagekit_meta::cache::default_dir() }
}

fn level_style(l: Level) -> (&'static str, Color32) {
    let p = theme::pal();
    match l {
        Level::Error => ("✖", p.bad),
        Level::Warning => ("⚠", p.warn),
        Level::Info => ("ℹ", p.info),
    }
}

fn worst(issues: &[Issue]) -> Option<Level> {
    issues.iter().map(|i| i.level).min().filter(|l| *l != Level::Info)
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

    /// Overview / Packs / Liveries / Conflicts, in the header.
    fn page_switch(&mut self, ui: &mut Ui) {
        #[derive(Clone, Copy, PartialEq)]
        enum Page {
            Overview,
            Pack,
            Liveries,
            Conflicts,
            Car,
        }
        let mut page = if self.livering {
            Page::Liveries
        } else if self.conflicting {
            Page::Conflicts
        } else if self.packing {
            Page::Pack
        } else if self.selected.is_none() {
            Page::Overview
        } else {
            Page::Car
        };
        if theme::segmented(ui, &mut page, &[(Page::Overview, "🏠 Overview"), (Page::Pack, "📦 Packs"), (Page::Liveries, "🎨 Liveries"), (Page::Conflicts, "⚔ Conflicts")]) {
            self.packing = page == Page::Pack;
            self.livering = page == Page::Liveries;
            self.conflicting = page == Page::Conflicts;
            if page == Page::Overview {
                self.selected = None;
            }
            if page == Page::Liveries
                && let Some(i) = self.selected
            {
                self.livery.focus_car(i);
            }
        }
    }

    fn car_list(&mut self, ui: &mut Ui, data: &Loaded, ctx: &egui::Context) {
        let ws = &data.ws;
        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button("📂 Open folder…").on_hover_text("Your resources folder, a car pack or one car").clicked() {
                    self.pick_folder(ctx);
                }
                if let Some(f) = self.folder.clone()
                    && ui.button("⟳ Reload").on_hover_text("Read the folder again after you changed files").clicked()
                {
                    self.open(f, ctx);
                }
            });
            if let Some(f) = &self.folder {
                let path = f.display().to_string();
                ui.add(egui::Label::new(RichText::new(&path).small().color(theme::pal().muted)).truncate()).on_hover_text(path);
            }
        });
        ui.add_space(10.0);

        theme::card(ui, |ui| {
        theme::section(ui, None, "Pick a car");
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("🔍 Search name, spawn name, make or resource").desired_width(f32::INFINITY));
        theme::segmented(ui, &mut self.filter, &[(Filter::All, "All"), (Filter::Problems, "⚠ Problems"), (Filter::Locked, "🔒 Locked")]);
        let q = self.search.to_lowercase();
        let rows: Vec<usize> = (0..ws.vehicles.len())
            .filter(|&i| {
                let v = &ws.vehicles[i];
                let hit = q.is_empty()
                    || [Some(ws.nice_name(v)), Some(v.model.clone()), v.make.clone(), Some(ws.resources[v.res].name.clone())]
                        .into_iter()
                        .flatten()
                        .any(|s| s.to_lowercase().contains(&q));
                hit && match self.filter {
                    Filter::All => true,
                    Filter::Problems => worst(&data.issues[i]).is_some(),
                    Filter::Locked => car_locked(ws, v),
                }
            })
            .collect();
        ui.label(RichText::new(format!("{} of {} cars", rows.len(), ws.vehicles.len())).weak());
        let h = ui.text_style_height(&egui::TextStyle::Body) * 2.4;
        // In a short window less than the default 64px minimum is left; never run past the bottom.
        egui::ScrollArea::vertical().auto_shrink(false).min_scrolled_height(ui.available_height()).show_rows(ui, h, rows.len(), |ui, range| {
            for &i in &rows[range] {
                let v = &ws.vehicles[i];
                let mut text = egui::text::LayoutJob::default();
                let body = egui::TextFormat { color: ui.visuals().strong_text_color(), ..Default::default() };
                let weak = egui::TextFormat { color: ui.visuals().weak_text_color(), font_id: egui::FontId::proportional(11.0), ..Default::default() };
                if let Some(l) = worst(&data.issues[i]) {
                    let (g, c) = level_style(l);
                    text.append(&format!("{g} "), 0.0, egui::TextFormat { color: c, ..body.clone() });
                }
                if car_locked(ws, v) {
                    text.append("🔒 ", 0.0, body.clone());
                }
                text.append(&ws.nice_name(v), 0.0, body);
                // Category too, so two copies of one resource in different folders can be told apart.
                let r = &ws.resources[v.res];
                let place = if r.category.is_empty() { r.name.clone() } else { format!("{}/{}", r.category, r.name) };
                text.append(&format!("\n{} · {place}", v.model), 0.0, weak);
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
                let button = egui::Button::selectable(!self.packing && !self.conflicting && self.selected == Some(i), galley).right_text("");
                let r = ui.add(button.min_size(egui::vec2(ui.available_width(), h - 4.0))).on_hover_text(format!("{} · {place}", v.model));
                if r.clicked() {
                    self.packing = false;
                    self.conflicting = false;
                    self.selected = Some(i);
                    // On the livery page, picking a car with liveries switches the livery maker to it.
                    self.livering = self.livering && self.livery.focus_car(i);
                }
            }
        });
        });
    }

    fn car_page(&mut self, ui: &mut Ui, data: &Loaded, i: usize, ctx: &egui::Context) {
        if self.thumbs_car != Some(i) {
            self.thumbs.clear();
            self.thumbs_car = Some(i);
        }
        let ws = &data.ws;
        let v = &ws.vehicles[i];
        let res = &ws.resources[v.res];
        let p = theme::pal();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        theme::card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(ws.nice_name(v)).font(theme::semibold(22.0)).color(p.text));
                if let Some(m) = &v.make {
                    ui.label(RichText::new(m).size(15.0).color(p.muted));
                }
                if car_locked(ws, v) {
                    theme::badge(ui, "🔒 escrow locked", p.warn);
                }
                if self.livery.has_liveries(i) {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::accent_button(ui, "🎨  Make liveries").on_hover_text("Open this car in the livery maker").clicked() {
                            self.livering = self.livery.focus_car(i);
                        }
                    });
                }
            });
            ui.horizontal(|ui| {
                ui.label(theme::caption("Spawn name"));
                ui.code(&v.model);
                if ui.small_button("📋 Copy").on_hover_text("Copy the spawn name").clicked() {
                    ui.ctx().copy_text(v.model.clone());
                }
                ui.add_space(16.0);
                ui.label(theme::caption("Resource"));
                ui.label(&res.name);
                if ui.small_button("Show folder").clicked() {
                    show_in_explorer(&res.root);
                }
            });
        });
        ui.add_space(10.0);

        let issues = &data.issues[i];
        let mut optimize = false;
        theme::card(ui, |ui| {
            let errors = issues.iter().filter(|i| i.level == Level::Error).count();
            theme::section(ui, None, &match (errors, issues.len()) {
                (_, 0) => "Health".to_string(),
                (0, n) => format!("Health · {n} note{}", if n == 1 { "" } else { "s" }),
                (e, _) => format!("Health · {e} problem{} to fix", if e == 1 { "" } else { "s" }),
            });
            if issues.is_empty() {
                ui.colored_label(p.good, "✔ No problems found. This car should spawn and work.");
            }
            for is in issues {
                let (g, c) = level_style(is.level);
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(c, g);
                    ui.label(&is.text);
                });
            }
            if issues.iter().any(|is| is.text.contains("Optimize liveries")) {
                ui.add_space(4.0);
                if self.optimizing.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Optimizing liveries…");
                    });
                } else if ui.button("🪶 Optimize liveries").on_hover_text("Shrinks the oversized livery .yft files so FiveM no longer warns about them (backups are made first)").clicked() {
                    optimize = true;
                }
            }
        });
        if optimize {
            self.start_optimize(data, i, ctx);
        }
        ui.add_space(10.0);

        theme::card(ui, |ui| {
        let mods_tab = format!("Mods ({})", v.mods.len());
        let mut tabs = vec![(Tab::Summary, "Summary"), (Tab::Model, "Model"), (Tab::Textures, "Textures"), (Tab::Mods, mods_tab.as_str()), (Tab::Files, "Files")];
        if self.advanced {
            tabs.push((Tab::Meta, "Meta XML"));
        }
        if self.tab == Tab::Meta && !self.advanced {
            self.tab = Tab::Summary;
        }
        theme::segmented(ui, &mut self.tab, &tabs);
        ui.add_space(10.0);
        match self.tab {
            Tab::Summary => {
                if let Some(s) = self.summary(ui, data, i) {
                    self.fix_sound(data, i, &s, ctx);
                }
            }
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
            Tab::Mods => mods(ui, ws, v),
            Tab::Files => files(ui, ws, v),
            Tab::Meta => meta_xml(ui, ws, v),
        }
        });
        });
    }

    /// Returns a suggested engine sound when its fix button was clicked.
    fn summary(&self, ui: &mut Ui, data: &Loaded, i: usize) -> Option<String> {
        let (ws, v) = (&data.ws, &data.ws.vehicles[i]);
        let sound = data.sounds.get().map(|s| &s[i]);
        let e = ws.vehicle_entry(v);
        let size = |f: Option<FileRef>| f.map(|f| ws.file(f).size).unwrap_or(0);
        egui::Grid::new("summary").num_columns(2).striped(true).spacing([24.0, 6.0]).show(ui, |ui| {
            let mut row = |k: &str, val: String| {
                ui.label(RichText::new(k).weak());
                ui.label(val);
                ui.end_row();
            };
            let opt = |s: &Option<String>| s.clone().unwrap_or_else(|| "—".into());
            row("Name", ws.nice_name(v));
            row("Make", opt(&v.make));
            row("Class", e.vehicle_class.as_deref().map(|c| pretty_enum(c, "VC_")).unwrap_or_else(|| "—".into()));
            row("Type", e.vehicle_type.as_deref().map(|c| pretty_enum(c, "VEHICLE_TYPE_")).unwrap_or_else(|| "—".into()));
            row("Handling", opt(&e.handling_id));
            row("Engine sound", engine_sound(ws, sound, e.audio_name.as_deref()));
            row("Mod kits", if v.kits.is_empty() { "—".into() } else { v.kits.iter().map(|k| k.name.as_str()).collect::<Vec<_>>().join(", ") });
            row("Mod options", v.mods.len().to_string());
            row("Model file size", mb(size(v.files.yft) + size(v.files.yft_hi)));
            row("Texture file size", mb(size(v.files.ytd) + size(v.files.ytd_hi)));
            row("Locked (escrow)", if car_locked(ws, v) { "Yes, model files can't be opened".into() } else { "No".into() });
            if self.advanced {
                row("Layout", opt(&e.layout));
                row("txdName", opt(&e.txd_name));
                row("gameName", opt(&e.game_name));
                row("Flags", e.flags.join(" "));
            }
        });
        // Sound notes (Info, e.g. "linked by name", is normal and stays hidden).
        let mut fix = None;
        for f in sound.into_iter().flat_map(|s| &s.issues).filter(|f| f.level != Level::Info) {
            let (g, c) = level_style(f.level);
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(c, g);
                ui.label(&f.text);
                if let Some(s) = &f.suggested_sound
                    && ui.button(format!("🔧 Use {s}")).on_hover_text("Changes audioNameHash in vehicles.meta (a backup is made first)").clicked()
                {
                    fix = Some(s.clone());
                }
            });
        }
        fix
    }

    /// Asks, then shrinks the car's oversized liveries on a worker thread; the result reloads the folder.
    fn start_optimize(&mut self, data: &Loaded, i: usize, ctx: &egui::Context) {
        let files = garagekit_meta::fixes::livery_files(&data.ws, i);
        if files.is_empty() {
            return;
        }
        let car = data.ws.nice_name(&data.ws.vehicles[i]);
        let ok = rfd::MessageDialog::new()
            .set_title("Optimize liveries")
            .set_description(format!(
                "Shrink {} oversized {} of {car} so FiveM no longer warns about them?\n\nThe livery textures are made smaller (usually 4096 → 2048 px) until each file needs 16 MiB or less. Every original is backed up to .garagekit-livery in its resource folder first.",
                files.len(),
                if files.len() == 1 { "livery" } else { "liveries" }
            ))
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if ok != rfd::MessageDialogResult::Yes {
            return;
        }
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(garagekit_meta::fixes::optimize_liveries(&files));
            ctx.request_repaint();
        });
        self.optimizing = Some(rx);
    }

    /// Writes a suggested engine sound into the car's vehicles.meta after asking, then reloads.
    fn fix_sound(&mut self, data: &Loaded, i: usize, sound: &str, ctx: &egui::Context) {
        let car = data.ws.nice_name(&data.ws.vehicles[i]);
        let ok = rfd::MessageDialog::new()
            .set_title("Fix engine sound")
            .set_description(format!("Set the engine sound of {car} to \"{sound}\"?\n\nGarageKit backs up vehicles.meta next to it first."))
            .set_buttons(rfd::MessageButtons::YesNo)
            .show();
        if ok != rfd::MessageDialogResult::Yes {
            return;
        }
        let msg = match garagekit_meta::fixes::set_audio_name(&data.ws, i, sound) {
            Ok(r) => format!("Done. Changed {}{}", r.file.display(), r.backup.map(|b| format!("\nBackup: {}", b.display())).unwrap_or_default()),
            Err(e) => format!("Couldn't change it: {e}"),
        };
        rfd::MessageDialog::new().set_title("Fix engine sound").set_description(msg).show();
        if let Some(f) = self.folder.clone() {
            self.open(f, ctx);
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
                ui.label("🔒 This file is encrypted with FiveM Asset Escrow, so its contents can't be inspected. It only loads on a server whose Keymaster account owns it.");
            }
            Some(s) if s.status == StatsStatus::Error => {
                ui.colored_label(level_style(Level::Error).1, format!("Can't read this file: {}", s.error.as_deref().unwrap_or("unknown error")));
            }
            Some(s) => {
                if let Some(h) = &s.header {
                    if h.graphics_size > OVERSIZE || h.system_size > OVERSIZE {
                        ui.colored_label(
                            level_style(Level::Warning).1,
                            format!("⚠ Oversized: needs {} of memory. FiveM warns above 16 MB and it can fail to load in game.", mb((h.graphics_size + h.system_size) as u64)),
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
                    Some(Detail::Ytd { textures }) => texture_table(ui, textures, title, thumbs.as_ref()),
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
    sorted.sort_by(|a, b| b.memory_bytes.cmp(&a.memory_bytes));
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
                    ui.code(&m.model_name);
                    match m.file {
                        Some(f) if ws.file(f).escrowed => ui.label("🔒 locked"),
                        Some(_) => ui.colored_label(theme::pal().good, "✔ file found"),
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
            ui.label(&file.rel);
            ui.label(mb(file.size));
            ui.label(if file.escrowed { "🔒 locked" } else { "" });
            if ui.small_button("Show").clicked() {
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

fn overview(ui: &mut Ui, data: &Loaded) {
    let ws = &data.ws;
    let count = |l: Level| data.issues.iter().filter(|i| worst(i) == Some(l)).count();
    let p = theme::pal();
    let tiles = [
        (ws.vehicles.len(), "cars", p.text),
        (ws.resources.len(), "resources", p.text),
        (ws.resources.iter().filter(|r| r.is_escrowed()).count(), "with locked files", p.text),
        (count(Level::Error), "cars with errors", p.bad),
        (count(Level::Warning), "cars with warnings", p.warn),
    ];
    // Frames don't wrap in horizontal_wrapped, so narrow windows lost the last tiles off the
    // right edge; lay them out in as many rows as the width needs (a tile is 160 wide).
    let per_row = ((ui.available_width() + 10.0) / 170.0).floor().max(1.0) as usize;
    for row in tiles.chunks(per_row) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            for &(n, what, color) in row {
                egui::Frame::new().fill(p.card).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(10).inner_margin(14).show(ui, |ui| {
                    ui.set_min_width(130.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(n.to_string()).font(theme::semibold(28.0)).color(color));
                        ui.label(theme::muted(what));
                    });
                });
            }
        });
    }
    ui.add_space(10.0);
    theme::card(ui, |ui| {
    theme::section(ui, None, "Resources");
    ui.label(theme::muted("Pick a car on the left for details. ⚠ Problems shows only the cars that need fixing. Hover a problem count to read it."));
    ui.add_space(6.0);
    // Only the rows on screen are drawn; fixed column widths keep them lined up while scrolling.
    let widths = [220.0, 40.0, 60.0, 80.0, 70.0];
    let row_h = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
    egui::ScrollArea::both().auto_shrink(false).show_rows(ui, row_h, ws.resources.len() + 1, |ui, range| {
        egui::Grid::new("res").num_columns(6).striped(true).spacing([20.0, 6.0]).min_row_height(row_h - 6.0).show(ui, |ui| {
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
                    ui.label(theme::caption("Folder"));
                    ui.end_row();
                    continue;
                };
                let i = i - 1;
                let (cars, locked) = data.res_counts[i];
                col(ui, 0, r.name.as_str().into());
                col(ui, 1, cars.to_string().into());
                col(ui, 2, mb(r.total_bytes).into());
                col(ui, 3, if locked > 0 { format!("🔒 {locked}") } else { String::new() }.into());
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
                ui.label(RichText::new(&r.category).weak());
                ui.end_row();
            }
        });
    });
    });
}

fn show_in_explorer(p: &Path) {
    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", p.display())).spawn();
}

/// Plain-English result of optimizing liveries.
fn optimize_message(r: &garagekit_meta::fixes::OptimizeReport) -> String {
    let name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut msg = String::new();
    if !r.optimized.is_empty() {
        msg += &format!("Optimized {} {}:\n", r.optimized.len(), if r.optimized.len() == 1 { "livery" } else { "liveries" });
        for (p, old, new) in r.optimized.iter().take(12) {
            msg += &format!("  {}: {} MiB → {} MiB\n", name(p), old >> 20, new >> 20);
        }
        if r.optimized.len() > 12 {
            msg += &format!("  and {} more\n", r.optimized.len() - 12);
        }
        if let Some(b) = r.backups.first().and_then(|b| b.ancestors().find(|a| a.file_name().is_some_and(|n| n == "backups"))) {
            msg += &format!("\nOriginals are backed up in {}\n", b.display());
        }
        msg += "\nRestart the resource (or the server) to load them.";
    }
    if !r.skipped.is_empty() {
        msg += &format!("\n\nLeft as they were ({}):\n", r.skipped.len());
        for (p, why) in r.skipped.iter().take(8) {
            msg += &format!("  {}: {why}\n", name(p));
        }
    }
    msg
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
        if i > 0 && (s.len() - i) % 3 == 0 {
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
    }
}
