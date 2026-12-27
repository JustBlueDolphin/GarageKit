//! Liveries page: the YFT Livery Maker, built into GarageKit. Three steps: pick the car, add
//! your images, make. Advanced mode adds the texture (DDS) step and the technical names.

use crate::{Loaded, icons, mb, show_in_explorer, theme};
use eframe::egui::{self, Color32, RichText, Ui};
use garagekit_core::formats::{GraphicsMode, Resource, TextureInfo, decode_rgba, pick_mip, yft_textures};
use garagekit_livery::{Car, Check, Item, Job, Output, Report, SaveAs, check, imaging, list_cars_cached, LiveryCache, make, naming::Naming};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

const IMAGE_TYPES: [&str; 9] = ["png", "jpg", "jpeg", "bmp", "tga", "tif", "tiff", "dds", "psd"];

enum Msg {
    Cars(Result<Arc<Vec<Car>>, String>),
    Thumb(PathBuf, Result<(u32, u32, egui::ColorImage), String>),
    LiveryThumb(usize, usize, String, Option<egui::ColorImage>),
    Checked(u64, Check),
    Progress(f32, String),
    Done(Result<Report, String>),
}

pub(crate) struct Row {
    pub(crate) path: PathBuf,
    pub(crate) save_as: SaveAs,
    /// Typed name for a new livery; empty = next free number.
    pub(crate) new_name: String,
    pub(crate) shop_name: String,
    pub(crate) label: String,
}

pub struct LiveryPage {
    pub(crate) cars: Option<Arc<Vec<Car>>>,
    /// The car scan crashed (the page then says so instead of "no cars").
    cars_error: Option<String>,
    cars_started: bool,
    pub(crate) car: usize,
    pub(crate) template: usize,
    pub(crate) texture: String,
    pub(crate) rows: Vec<Row>,
    pub(crate) selected_row: Option<usize>,
    pub(crate) new_folder: bool,
    pub(crate) out_dir: String,
    pub(crate) save_dds: bool,
    pub(crate) check: Option<Check>,
    pub(crate) generation: u64,
    pub(crate) checked_generation: u64,
    pub(crate) thumbs: HashMap<PathBuf, Result<(u32, u32, egui::TextureHandle), String>>,
    // Missing means not requested, None is pending, Err is a finished failure.
    livery_thumbs: HashMap<(usize, usize), Option<Result<egui::TextureHandle, ()>>>,
    thumb_source: (usize, String),
    pending_images: std::collections::HashSet<PathBuf>,
    checking: bool,
    pub(crate) running: bool,
    pub(crate) progress: (f32, String),
    pub(crate) report: Option<Result<Report, String>>,
    /// The last make wrote into the car's resource (so a reload shows it right away).
    made_in_place: bool,
    /// "Reload now" was clicked; the app picks it up with [`LiveryPage::take_reload`].
    reload: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl Default for LiveryPage {
    fn default() -> Self {
        let (tx, rx) = channel();
        LiveryPage {
            cars: None,
            cars_error: None,
            cars_started: false,
            car: 0,
            template: 0,
            texture: String::new(),
            rows: vec![],
            selected_row: None,
            new_folder: true,
            out_dir: String::new(),
            save_dds: false,
            check: None,
            generation: 1,
            checked_generation: 0,
            thumbs: HashMap::new(),
            livery_thumbs: HashMap::new(),
            thumb_source: (0, String::new()),
            pending_images: Default::default(),
            checking: false,
            running: false,
            progress: (0.0, String::new()),
            report: None,
            made_in_place: false,
            reload: false,
            tx,
            rx,
        }
    }
}

/// Runs background work, turning a panic into an error message so the page never waits forever.
fn guarded<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|p| {
        let why = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default();
        format!("Internal error, please report it on GitHub: {why}")
    })
}

pub(crate) fn tex_line(t: &TextureInfo) -> String {
    format!("{}×{} {}, {} mips", t.width, t.height, t.format.friendly_name(), t.mips)
}

impl LiveryPage {
    /// Called every frame: starts finding the cars with liveries in the background (it opens
    /// every livery .yft, which takes seconds on a big server) and collects finished work.
    pub fn poll(&mut self, data: &Arc<Loaded>, ctx: &egui::Context) {
        if !self.cars_started {
            self.cars_started = true;
            let (tx, ctx, data) = (self.tx.clone(), ctx.clone(), data.clone());
            std::thread::spawn(move || {
                let r = guarded(|| {
                    let dir = crate::cache_dir();
                    let old = dir.as_deref().map(|d| LiveryCache::load(d, &data.ws.root));
                    let (cars, next) = list_cars_cached(&data.ws, old.as_ref());
                    if let Some(d) = &dir {
                        let _ = next.save(d);
                    }
                    Arc::new(cars)
                });
                let _ = tx.send(Msg::Cars(r));
                ctx.request_repaint();
            });
        }
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Cars(Ok(c)) => self.cars = Some(c),
                Msg::Cars(Err(e)) => {
                    self.cars = Some(Arc::default());
                    self.cars_error = Some(e);
                }
                Msg::Thumb(p, r) => {
                    self.pending_images.remove(&p);
                    if !self.rows.iter().any(|row| row.path == p) { continue; }
                    let r = r.map(|(w, h, img)| (w, h, ctx.load_texture(p.display().to_string(), img, egui::TextureOptions::LINEAR)));
                    self.thumbs.insert(p, r);
                }
                Msg::LiveryThumb(c, l, texture, img) => {
                    if c != self.car || texture != self.texture { continue; }
                    let result = img.map(|img| ctx.load_texture(format!("livery {c}/{l}"), img, egui::TextureOptions::LINEAR)).ok_or(());
                    self.livery_thumbs.insert((c, l), Some(result));
                }
                Msg::Checked(g, c) => {
                    self.checking = false;
                    if g == self.generation {
                        self.check = Some(c);
                        self.checked_generation = g;
                    }
                }
                Msg::Progress(f, s) => self.progress = (f, s),
                Msg::Done(r) => {
                    self.running = false;
                    self.report = Some(r);
                }
            }
        }
    }

    /// Whether this car has YFT liveries to copy from (false until the background scan is done).
    pub fn has_liveries(&self, car_index: usize) -> bool {
        self.cars.as_ref().is_some_and(|cars| cars.iter().any(|c| c.car_index == car_index))
    }

    /// Switch to the car picked in the side list; false if it has no YFT liveries (or the scan isn't done).
    pub fn focus_car(&mut self, car_index: usize) -> bool {
        let Some(cars) = &self.cars else { return false };
        let Some(i) = cars.iter().position(|c| c.car_index == car_index) else { return false };
        if i != self.car {
            self.car = i;
            self.reset_car();
        }
        true
    }

    pub(crate) fn reset_car(&mut self) {
        self.template = 0;
        self.texture.clear();
        self.rows.clear();
        self.selected_row = None;
        self.report = None;
        self.dirty();
    }

    pub(crate) fn dirty(&mut self) {
        self.generation += 1;
        self.thumbs.retain(|path, _| self.rows.iter().any(|r| r.path == *path));
    }

    fn add_images(&mut self, paths: Vec<PathBuf>, ctx: &egui::Context, replace: Option<usize>) {
        for path in paths {
            let ok = path.extension().and_then(|e| e.to_str()).is_some_and(|e| IMAGE_TYPES.contains(&e.to_ascii_lowercase().as_str()));
            if !ok {
                continue;
            }
            let shop_name = path.file_stem().map(|s| s.to_string_lossy().replace(['_', '-'], " ")).unwrap_or_default();
            let save_as = match replace {
                Some(i) => SaveAs::Replace { existing_livery: i },
                None => SaveAs::New { model_name: String::new() },
            };
            self.rows.push(Row { path: path.clone(), save_as, new_name: String::new(), shop_name, label: String::new() });
            if !self.thumbs.contains_key(&path) && self.pending_images.insert(path.clone()) {
                let (tx, ctx) = (self.tx.clone(), ctx.clone());
                crate::preview_task(move || {
                    let r = guarded(|| imaging::load(&path).map_err(|e| e.0).map(|img| {
                        let (w, h) = (img.width(), img.height());
                        let scale = 160.0 / w.max(h) as f32;
                        let small = imaging::resize(&img, ((w as f32 * scale) as u32).max(1), ((h as f32 * scale) as u32).max(1));
                        (w, h, egui::ColorImage::from_rgba_unmultiplied([small.width() as usize, small.height() as usize], small.as_raw()))
                    })).and_then(|r| r);
                    let _ = tx.send(Msg::Thumb(path, r));
                    ctx.request_repaint();
                });
            }
        }
        self.selected_row = self.rows.len().checked_sub(1);
        self.report = None;
        self.dirty();
    }

    pub(crate) fn items(&self) -> Vec<Item> {
        self.rows
            .iter()
            .map(|r| Item {
                image_path: r.path.clone(),
                save_as: match r.save_as {
                    SaveAs::New { .. } => SaveAs::New { model_name: r.new_name.trim().to_string() },
                    ref s => s.clone(),
                },
                shop_name: r.shop_name.trim().to_string(),
                label: Some(r.label.trim().to_string()).filter(|l| !l.is_empty()),
            })
            .collect()
    }

    fn output(&self) -> Output {
        if self.new_folder { Output::NewFolder(PathBuf::from(self.out_dir.trim())) } else { Output::IntoResource }
    }

    /// True once after "Reload now" was clicked: the app then reloads the folder (the page can't).
    pub(crate) fn take_reload(&mut self) -> bool {
        std::mem::take(&mut self.reload)
    }

    pub fn show(&mut self, ui: &mut Ui, data: &Arc<Loaded>, advanced: bool) {
        let ctx = ui.ctx().clone();
        let p = theme::pal();
        let title = "Make liveries";
        ui.label(RichText::new(title).font(theme::semibold(24.0)));
        ui.label(theme::muted("Turn your images into paint designs for your car."));
        ui.add_space(10.0);
        let Some(cars) = self.cars.clone() else {
            theme::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Finding the cars that have liveries…");
                });
            });
            return;
        };
        if cars.is_empty() {
            theme::card(ui, |ui| {
                match &self.cars_error {
                    Some(e) => {
                        status_line(ui, p.bad, "Couldn't look for liveries.", e);
                    }
                    None => {
                        ui.label(RichText::new("None of your cars have liveries to copy from yet").font(theme::semibold(15.0)));
                        ui.label(theme::muted(
                            "A livery car is one that already comes with at least one paint design you can pick in the mod shop. GarageKit copies one of those to make yours, so add such a car to this folder first.",
                        ));
                        if advanced {
                            ui.add_space(6.0);
                            theme::adv_card(ui, "What counts", |ui| {
                                ui.label(theme::tech("VMT_LIVERY_MOD parts in the car's mod kit (carcols.meta), each with a readable .yft"));
                            });
                        }
                    }
                }
            });
            return;
        }
        self.car = self.car.min(cars.len() - 1);
        let car = &cars[self.car];
        self.template = self.template.min(car.liveries.len().saturating_sub(1));
        if car.liveries[self.template].escrowed
            && let Some(i) = car.liveries.iter().position(|l| !l.escrowed)
        {
            self.template = i;
        }
        let template = &car.liveries[self.template];
        // Simple mode has no texture picker, so it always uses the template's own livery texture.
        let known = template.textures.iter().any(|t| t.name_or_empty() == self.texture);
        if let Some(first) = template.textures.first().map(|t| t.name_or_empty())
            && (!known || (!advanced && self.texture != first))
        {
            self.texture = first.to_string();
            self.dirty();
        }
        let tex = template.textures.iter().find(|t| t.name_or_empty() == self.texture).cloned();
        let naming = Naming::for_car(&data.ws, car, self.template);

        // Re-check in the background whenever the job changed.
        if self.checked_generation != self.generation && !self.checking && !self.running && !self.rows.is_empty() {
            self.checking = true;
            self.checked_generation = self.generation;
            // The old result describes the old rows; showing it (or enabling Make on it) would be wrong.
            self.check = None;
            let (tx, ctx2, data2) = (self.tx.clone(), ctx.clone(), data.clone());
            let (car2, template2, texture2, items, output, save_dds, g) =
                (car.clone(), self.template, self.texture.clone(), self.items(), self.output(), self.save_dds, self.generation);
            crate::preview_task(move || {
                let job = Job { workspace: &data2.ws, car: car2, template_livery: template2, template_texture: texture2, items, output, save_dds };
                let c = guarded(|| check(&job)).unwrap_or_else(|e| Check { issues: vec![e], ..Default::default() });
                let _ = tx.send(Msg::Checked(g, c));
                ctx2.request_repaint();
            });
        }

        // A different template texture invalidates all previously decoded previews.
        if self.thumb_source.0 != self.car || self.thumb_source.1 != self.texture {
            self.thumb_source = (self.car, self.texture.clone());
            self.livery_thumbs.clear();
        }
        for (li, l) in car.liveries.iter().enumerate() {
            let key = (self.car, li);
            if self.livery_thumbs.contains_key(&key) || l.escrowed {
                continue;
            }
            let Some(f) = l.file else { continue };
            self.livery_thumbs.insert(key, None);
            let (tx, ctx2, path, want) = (self.tx.clone(), ctx.clone(), data.ws.file_path(f), self.texture.clone());
            crate::preview_task(move || {
                let img = guarded(|| {
                    let bytes = std::fs::read(&path).ok()?;
                    let res = Resource::from_bytes(&bytes, GraphicsMode::Load).ok()?;
                    let all = yft_textures(&res).ok()?;
                    let t = all.iter().find(|t| t.name_or_empty() == want).or_else(|| all.iter().max_by_key(|t| t.data_bytes))?;
                    let (w, h, px) = decode_rgba(&res, t, pick_mip(t, 160)).ok()?;
                    let (w, h, px) = crate::shrink_rgba(w as usize, h as usize, &px, 160);
                    Some(egui::ColorImage::from_rgba_unmultiplied([w, h], &px))
                }).ok().flatten();
                let _ = tx.send(Msg::LiveryThumb(key.0, key.1, want, img));
                ctx2.request_repaint();
            });
        }

        // Too narrow for two columns (small window): the side cards go under the steps instead.
        let one_column = ui.available_width() < 900.0;
        if !one_column {
            egui::Panel::right("livery_side")
                .frame(egui::Frame::new().inner_margin(egui::Margin { left: 10, right: 0, top: 0, bottom: 0 }))
                .resizable(false)
                .exact_size((ui.available_width() * 0.4).clamp(260.0, 360.0))
                .show_separator_line(false)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt("livery_side_scroll").show(ui, |ui| self.side(ui, car, tex.as_ref(), advanced));
                });
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("livery_main_scroll").show(ui, |ui| {
                // 1 Pick the car
                theme::card(ui, |ui| {
                    theme::section(ui, Some(1), "Pick the car");
                    let shop = |l: &garagekit_livery::Livery| if l.shop_name.trim().is_empty() { l.model_name.clone() } else { l.shop_name.clone() };
                    egui::Grid::new("livery_pick").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
                        ui.label(theme::caption("Car"));
                        let label = |c: &Car| format!("{}  ·  {} liveries", data.ws.nice_name(&data.ws.vehicles[c.car_index]), crate::thousands(c.liveries.len() as u64));
                        let mut pick = self.car;
                        egui::ComboBox::from_id_salt("livery_car").width(ui.available_width()).selected_text(label(car)).show_ui(ui, |ui| {
                            for (i, c) in cars.iter().enumerate() {
                                ui.selectable_value(&mut pick, i, if i == self.car { RichText::new(label(c)).strong() } else { RichText::new(label(c)) });
                            }
                        });
                        if pick != self.car {
                            self.car = pick;
                            self.reset_car();
                        }
                        ui.end_row();

                        ui.label(theme::caption("Copy from")).on_hover_text("The livery your new ones are copied from. Pick one that sits right on the car.");
                        let mut t = self.template;
                        let selected = if advanced { theme::tech(&template.model_name) } else { RichText::new(shop(template)) };
                        egui::ComboBox::from_id_salt("livery_template").width(ui.available_width()).selected_text(selected).show_ui(ui, |ui| {
                            for (i, l) in car.liveries.iter().enumerate() {
                                let lock = if l.escrowed { format!("{} ", icons::LOCKED) } else { String::new() };
                                let text = if advanced { theme::tech(format!("{lock}{}  ·  {}", l.model_name, l.shop_name)) } else { RichText::new(format!("{lock}{}", shop(l))) };
                                ui.add_enabled_ui(!l.escrowed, |ui| ui.selectable_value(&mut t, i, if i == self.template { text.strong() } else { text })).inner.on_disabled_hover_text("Locked by its seller, so it can't be copied");
                            }
                        });
                        if t != self.template {
                            self.template = t;
                            self.texture.clear();
                            self.dirty();
                        }
                        ui.end_row();
                    });
                    if let Some(issue) = &template.issue {
                        status_line(ui, p.warn, "Check this template.", issue);
                    }
                    ui.add_space(4.0);
                    if advanced {
                        let kit = data.ws.kit(car.kit);
                        ui.label(theme::tech(format!("Mod kit {}: new liveries are added to it.", kit.kit_name)).color(p.muted));
                        ui.label(theme::tech(format!("Next free livery: {}.yft", naming.model_name())).color(p.muted));
                        if let Some(t) = &tex {
                            ui.label(theme::tech(format!("New liveries are built from {}.yft  ·  {}", template.model_name, tex_line(t))).color(p.muted));
                        }
                    } else {
                        ui.label(theme::muted(format!("Your images become new liveries for this car, or replace one of the {} it has now.", crate::thousands(car.liveries.len() as u64))));
                    }
                });
                ui.add_space(10.0);

                // 2 Add your images
                theme::card(ui, |ui| {
                    theme::section(ui, Some(2), "Add your images");
                    ui.horizontal_wrapped(|ui| {
                        let label = icons::label(icons::ADD_IMAGE, "Add images…");
                        let add = if self.rows.is_empty() && !matches!(self.report, Some(Ok(_))) {
                            theme::accent_button(ui, &label)
                        } else {
                            ui.button(&label)
                        };
                        if add.clicked() {
                            self.pick_images(&ctx);
                        }
                        if ui.add_enabled(!self.rows.is_empty(), egui::Button::new(icons::label(icons::CLEAR, "Clear")))
                            .on_disabled_hover_text("There are no images to clear yet.").clicked()
                        {
                            self.rows.clear();
                            self.selected_row = None;
                            self.report = None;
                            self.dirty();
                        }
                    });
                    ui.label(theme::muted("Each image becomes one livery. Under SAVE AS, choose whether it's added as a new livery or replaces one the car has. You can also drop images on this window."));
                    ui.add_space(6.0);
                    if self.rows.is_empty() {
                        ui.vertical_centered(|ui| {
                            ui.add_space(12.0);
                            ui.label(RichText::new(icons::ADD_IMAGE).size(28.0).color(p.faint));
                            ui.label(RichText::new("No images yet").font(theme::semibold(15.0)).color(p.faint));
                            ui.label(theme::muted("Add images painted on the car's livery template, or drop them here."));
                            if ui.button("Add images…").clicked() {
                                self.pick_images(&ctx);
                            }
                            ui.add_space(12.0);
                        });
                    } else {
                        self.rows_table(ui, car, &naming);
                    }
                });
                ui.add_space(10.0);

                // Texture: Advanced only. Simple mode uses the template's own texture as it is.
                if advanced {
                    theme::adv_card(ui, "Texture (DDS)", |ui| {
                        let line = |t: &TextureInfo| format!("{}  ({})", t.name_or_empty(), tex_line(t));
                        egui::Grid::new("livery_tex").num_columns(2).spacing([16.0, 6.0]).show(ui, |ui| {
                            ui.label(theme::caption("Texture"));
                            let mut chosen = self.texture.clone();
                            egui::ComboBox::from_id_salt("livery_texture")
                                .width(ui.available_width())
                                .selected_text(tex.as_ref().map(|t| theme::tech(line(t))).unwrap_or_else(|| RichText::new("None")))
                                .show_ui(ui, |ui| {
                                    for t in &template.textures {
                                        ui.selectable_value(&mut chosen, t.name_or_empty().to_string(), theme::tech(line(t)));
                                    }
                                });
                            if chosen != self.texture {
                                self.texture = chosen;
                                self.dirty();
                            }
                            ui.end_row();
                            if let Some(t) = &tex {
                                ui.label(theme::caption("Format"));
                                ui.label(theme::tech(format!("{}  ·  same as the car's livery", t.format.friendly_name())));
                                ui.end_row();
                                ui.label(theme::caption("Size"));
                                let last = t.mips.max(1) - 1;
                                let mips = if last == 0 { "no mipmaps".to_string() } else { format!("{} mipmaps down to {}×{}", t.mips, (t.width >> last).max(1), (t.height >> last).max(1)) };
                                ui.label(theme::tech(format!("{}×{}, {mips}", t.width, t.height)));
                                ui.end_row();
                                ui.label(theme::caption("Memory"));
                                ui.label(theme::tech(format!("{} of game memory per livery", mb(t.memory_bytes()))));
                                ui.end_row();
                            }
                        });
                        if tex.is_some() {
                            ui.label(theme::muted("Your images are resized to this. Transparent edges are cleaned up, so there are no dark or white outlines in game."));
                        } else {
                            ui.label(theme::muted("Pick a livery with a readable texture to copy from."));
                        }
                    });
                    ui.add_space(10.0);
                }

                // 3 Make
                self.make_card(ui, car, data, advanced);
                self.result_card(ui);
                if one_column {
                    ui.add_space(10.0);
                    self.side(ui, car, tex.as_ref(), advanced);
                }
            });
        });

        // Files dropped anywhere else become new liveries. Handled after the panels so a drop
        // onto one of the car's liveries (which replaces it) isn't also added as a new one.
        let dropped: Vec<PathBuf> = ctx.input_mut(|i| std::mem::take(&mut i.raw.dropped_files)).iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect();
        if !dropped.is_empty() {
            self.add_images(dropped, &ctx, None);
            ctx.request_repaint();
        }
    }

    fn pick_images(&mut self, ctx: &egui::Context) {
        if let Some(files) = rfd::FileDialog::new().add_filter("Images", &IMAGE_TYPES).set_title("Pick your livery images").pick_files() {
            self.add_images(files, ctx, None);
        }
    }

    fn rows_table(&mut self, ui: &mut Ui, car: &Car, naming: &Naming) {
        let p = theme::pal();
        let statuses = self.check.as_ref().map(|c| c.items.clone()).unwrap_or_default();
        let checked = self.checked_generation == self.generation && self.check.is_some();
        let mut remove = None;
        let mut changed = false;
        let selected_row = self.selected_row;
        // Wider than the card in a normal window: scroll sideways rather than slide under the side panel.
        egui::ScrollArea::horizontal().id_salt("livery_rows_scroll").show(ui, |ui| {
        egui::Grid::new("livery_rows").num_columns(6).with_row_color(move |row, style| {
            if row > 0 && selected_row == Some(row - 1) { Some(p.selection) }
            else if row % 2 == 1 { Some(style.visuals.faint_bg_color) }
            else { None }
        }).spacing([12.0, 8.0]).show(ui, |ui| {
            for h in ["Your image", "Save as", "Mod shop name", "Label", "Status", ""] {
                ui.label(theme::caption(h));
            }
            ui.end_row();
            for (i, row) in self.rows.iter_mut().enumerate() {
                let file_name = row.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                ui.horizontal(|ui| {
                    match self.thumbs.get(&row.path) {
                        Some(Ok((w, h, t))) => {
                            let r = ui.add(egui::Image::new(t).max_size(egui::vec2(48.0, 48.0)).bg_fill(p.input).sense(egui::Sense::click()));
                            if r.clicked() {
                                self.selected_row = Some(i);
                            }
                            ui.vertical(|ui| {
                                // The grid column starts as wide as its header; wrapping here
                                // would stack the file name one letter per line.
                                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                                ui.label(if self.selected_row == Some(i) { theme::tech(file_name).strong() } else { theme::tech(file_name) });
                                ui.label(theme::muted(format!("{w} × {h}")));
                            });
                        }
                        Some(Err(e)) => {
                            ui.colored_label(p.bad, icons::label(icons::ERROR, &file_name)).on_hover_text(e);
                        }
                        None => {
                            ui.spinner();
                        }
                    }
                });
                ui.vertical(|ui| {
                    let is_new = matches!(row.save_as, SaveAs::New { .. });
                    ui.horizontal(|ui| {
                        theme::badge(ui, if is_new { "New" } else { "Replace" }, if is_new { p.accent } else { p.warn });
                        let current = match &row.save_as {
                            SaveAs::New { .. } => "a new livery".to_string(),
                            SaveAs::Replace { existing_livery } => car.liveries.get(*existing_livery).map(|l| l.model_name.clone()).unwrap_or_default(),
                        };
                        let mut pick: Option<usize> = match row.save_as {
                            SaveAs::New { .. } => None,
                            SaveAs::Replace { existing_livery } => Some(existing_livery),
                        };
                        egui::ComboBox::from_id_salt(("save_as", i)).selected_text(current).show_ui(ui, |ui| {
                            ui.selectable_value(&mut pick, None, "Add as a new livery");
                            for (li, l) in car.liveries.iter().enumerate() {
                                let lock = if l.escrowed { format!("{} ", icons::LOCKED) } else { String::new() };
                                ui.selectable_value(&mut pick, Some(li), format!("{lock}Replace {}  ·  {}", l.model_name, l.shop_name));
                            }
                        });
                        let now = match pick {
                            None => SaveAs::New { model_name: String::new() },
                            Some(li) => SaveAs::Replace { existing_livery: li },
                        };
                        if matches!((&now, &row.save_as), (SaveAs::New { .. }, SaveAs::Replace { .. }) | (SaveAs::Replace { .. }, SaveAs::New { .. }))
                            || matches!((&now, &row.save_as), (SaveAs::Replace { existing_livery: a }, SaveAs::Replace { existing_livery: b }) if a != b)
                        {
                            row.save_as = now;
                            changed = true;
                        }
                    });
                    if is_new
                        && ui.add(egui::TextEdit::singleline(&mut row.new_name).hint_text(format!("{} (next free)", naming.model_name())).desired_width(200.0)).changed()
                    {
                        changed = true;
                    }
                });
                if ui.add(egui::TextEdit::singleline(&mut row.shop_name).desired_width(140.0).min_size(egui::vec2(140.0, 0.0))).changed() {
                    changed = true;
                }
                if ui.add(egui::TextEdit::singleline(&mut row.label).hint_text("auto").desired_width(110.0).min_size(egui::vec2(110.0, 0.0))).changed() {
                    changed = true;
                }
                match statuses.get(i) {
                    _ if !checked => {
                        ui.spinner();
                    }
                    Some(s) if s.issues.is_empty() => {
                        ui.vertical(|ui| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                            ui.label(RichText::new("Ready").strong().color(p.good));
                            ui.label(theme::tech(s.model_name.as_deref().unwrap_or("ready")));
                        });
                    }
                    Some(s) => {
                        status_line(ui, p.bad, &icons::label(icons::ERROR, "Check this image."), &s.issues.join(" "));
                    }
                    None => {
                        ui.label("");
                    }
                }
                if ui.small_button(icons::REMOVE).on_hover_text("Remove this image").clicked() {
                    remove = Some(i);
                }
                ui.end_row();
            }
        });
        });
        if let Some(i) = remove {
            self.rows.remove(i);
            self.selected_row = None;
            changed = true;
        }
        if changed {
            self.report = None;
            self.dirty();
        }
    }

    /// Step 3: where the files go, then the Make button with the reason it's greyed out.
    fn make_card(&mut self, ui: &mut Ui, car: &Car, data: &Arc<Loaded>, advanced: bool) {
        let p = theme::pal();
        let ctx = ui.ctx().clone();
        theme::card(ui, |ui| {
            theme::section(ui, Some(3), "Make");
            if theme::segmented(ui, &mut self.new_folder, &[(true, "New folder"), (false, "Into resource")]) {
                self.dirty();
            }
            if self.new_folder {
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 48.0).max(60.0);
                    if ui.add(egui::TextEdit::singleline(&mut self.out_dir).hint_text("Pick an empty or new folder").desired_width(width)).changed() {
                        self.dirty();
                    }
                    if ui.button(icons::OPEN_FOLDER).on_hover_text("Choose the folder…").clicked()
                        && let Some(d) = rfd::FileDialog::new().set_title("Where should the new files go?").pick_folder()
                    {
                        let name = data.ws.vehicles[car.car_index].model.clone();
                        self.out_dir = d.join(format!("{name}_liveries")).display().to_string();
                        self.dirty();
                    }
                });
                ui.label(theme::muted("Exports a copy of each affected resource. Use WHAT_CHANGED.txt to install just the changed files."));
            } else {
                ui.label(theme::muted("Writes straight into the car's resource. Every file it changes is backed up first."));
            }
            if advanced && theme::toggle_labeled(ui, &mut self.save_dds, "Also save the .dds textures").changed() {
                self.dirty();
            }
            ui.add_space(8.0);

            let checked = self.checked_generation == self.generation && self.check.is_some();
            let ok = checked && self.check.as_ref().is_some_and(Check::is_ok);
            let no_folder = self.new_folder && self.out_dir.trim().is_empty();
            let made = matches!(self.report, Some(Ok(_)));
            let ready = !self.rows.is_empty() && !self.running && !made && ok && !no_folder;
            if let Some(c) = &self.check
                && checked
            {
                for issue in &c.issues {
                    status_line(ui, p.bad, "Fix this before making liveries.", issue);
                }
                if !c.affected.is_empty() {
                    let action = if self.new_folder { "Exporting copies of" } else { "Editing" };
                    let color = if c.resources.len() > 1 { p.warn } else { p.text };
                    ui.label(RichText::new(format!("{action} {}", c.resources.join(", "))).color(color));
                    ui.collapsing(format!("Review {} affected files", c.affected.len()), |ui| {
                        for path in &c.affected {
                            ui.label(theme::tech(path.display().to_string()));
                        }
                    });
                }
            }
            let why = if self.running {
                Some("Making your liveries…")
            } else if made {
                Some("Reload to see your new liveries.")
            } else if ready {
                None
            } else if self.rows.is_empty() {
                Some("Add an image in step 2 first.")
            } else if no_folder {
                Some("Choose where the new files go.")
            } else if !checked {
                Some("Checking your images…")
            } else {
                Some("Fix what's marked in red first.")
            };
            let label = icons::label(icons::RUN, "Make liveries");
            let go = if self.rows.is_empty() || made {
                ui.add_enabled(ready, egui::Button::new(label))
            } else {
                theme::big_accent_button(ui, &label, ready)
            };
            let go = go.on_disabled_hover_text(why.unwrap_or("Wait for the current job to finish."));
            if let Some(why) = why {
                ui.label(theme::muted(why));
            }
            if go.clicked() {
                self.running = true;
                self.report = None;
                self.made_in_place = !self.new_folder;
                self.progress = (0.0, "Starting…".into());
                let (tx, ctx2, data2) = (self.tx.clone(), ctx.clone(), data.clone());
                let (car2, template2, texture2, items, output, save_dds) = (car.clone(), self.template, self.texture.clone(), self.items(), self.output(), self.save_dds);
                std::thread::spawn(move || {
                    let job = Job { workspace: &data2.ws, car: car2, template_livery: template2, template_texture: texture2, items, output, save_dds };
                    let mut progress = |f: f32, s: &str| {
                        let _ = tx.send(Msg::Progress(f, s.to_string()));
                        ctx2.request_repaint();
                    };
                    let r = guarded(|| make(&job, &mut progress).map_err(|e| e.0)).and_then(|r| r);
                    let _ = tx.send(Msg::Done(r));
                    ctx2.request_repaint();
                });
            }
        });
    }

    /// Progress while making, then what was written and the way on: instructions, folder, reload.
    fn result_card(&mut self, ui: &mut Ui) {
        if !self.running && self.report.is_none() {
            return;
        }
        let p = theme::pal();
        ui.add_space(10.0);
        theme::card(ui, |ui| {
            if self.running {
                ui.add(egui::ProgressBar::new(self.progress.0).text(&self.progress.1).fill(p.accent));
            }
            match &self.report {
                Some(Ok(r)) => {
                    status_line(ui, p.good, "Done:", &format!("{} files written, {} backed up.", crate::thousands(r.written.len() as u64), crate::thousands(r.backups.len() as u64)));
                    for n in &r.notes {
                        ui.label(theme::muted(n));
                    }
                    ui.label(theme::muted(if !self.made_in_place {
                        "Use WHAT_CHANGED.txt to install only the changed files, then reload the resource."
                    } else {
                        "Reload to see your liveries. RESTORE.txt lists the backups and any new files to remove."
                    }));
                    ui.horizontal_wrapped(|ui| {
                        if theme::accent_button(ui, &icons::label(icons::RELOAD, "Reload now")).on_hover_text("Reads the folder again").clicked() {
                            self.reload = true;
                        }
                        if ui.button(icons::label(icons::FILE, "What to do next")).clicked() {
                            let _ = std::process::Command::new("notepad").arg(&r.instructions_path).spawn();
                        }
                        if self.made_in_place && ui.button("Undo instructions").clicked() {
                            let _ = std::process::Command::new("notepad").arg(r.instructions_path.with_file_name("RESTORE.txt")).spawn();
                        }
                        if ui.button(icons::label(icons::OPEN_FOLDER, "Open folder")).clicked() {
                            show_in_explorer(&r.instructions_path);
                        }
                    });
                }
                Some(Err(e)) => {
                    status_line(ui, p.bad, "Couldn't make the liveries.", e);
                }
                None => {}
            }
        });
    }

    /// Beside the steps: the preview and the car's own liveries (click to copy from, drop to replace).
    fn side(&mut self, ui: &mut Ui, car: &Car, tex: Option<&TextureInfo>, advanced: bool) {
        let p = theme::pal();
        let ctx = ui.ctx().clone();
        // Preview
        theme::card(ui, |ui| {
            theme::section(ui, None, "Preview");
            let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 180.0), egui::Sense::hover());
            checker(ui, rect);
            let shown = self.selected_row.and_then(|i| self.rows.get(i)).and_then(|r| match self.thumbs.get(&r.path) {
                Some(Ok((_, _, t))) => Some((t.clone(), r.shop_name.clone())),
                _ => None,
            });
            let fallback = self.livery_thumbs.get(&(self.car, self.template)).and_then(Option::as_ref).and_then(|r| r.as_ref().ok()).map(|t| (t.clone(), car.liveries[self.template].shop_name.clone()));
            if let Some((t, name)) = shown.or(fallback) {
                let size = t.size_vec2();
                let scale = (rect.width() / size.x).min(rect.height() / size.y);
                let r = egui::Rect::from_center_size(rect.center(), size * scale);
                ui.painter().image(t.id(), r, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                ui.label(theme::muted(name));
            }
            if advanced && let Some(t) = tex {
                ui.label(theme::tech(tex_line(t)).color(p.muted));
            }
        });
        ui.add_space(10.0);

        // Liveries on this car
        theme::card(ui, |ui| {
            theme::section(ui, None, &format!("Liveries on this car ({})", crate::thousands(car.liveries.len() as u64)));
            let replacing: Vec<usize> = self
                .rows
                .iter()
                .filter_map(|r| match r.save_as {
                    SaveAs::Replace { existing_livery } => Some(existing_livery),
                    _ => None,
                })
                .collect();
            let mut replace_with: Option<usize> = None;
            for (li, l) in car.liveries.iter().enumerate() {
                let selected = li == self.template;
                let fill = if selected || replacing.contains(&li) { p.selection } else { Color32::TRANSPARENT };
                let resp = egui::Frame::new().fill(fill).corner_radius(theme::widget_radius()).inner_margin(6).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(egui::vec2(44.0, 44.0), egui::Sense::hover());
                        checker(ui, rect);
                        if let Some(Some(Ok(t))) = self.livery_thumbs.get(&(self.car, li)) {
                            ui.painter().image(t.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
                        }
                        ui.vertical(|ui| {
                            ui.label(RichText::new(&l.shop_name).font(theme::semibold(14.0)));
                            if matches!(self.livery_thumbs.get(&(self.car, li)), Some(Some(Err(())))) {
                                ui.label(theme::muted("Preview unavailable"));
                            }
                            ui.horizontal_wrapped(|ui| {
                                if selected {
                                    theme::badge(ui, "Copy from", p.muted);
                                }
                                if replacing.contains(&li) {
                                    theme::badge(ui, "Replacing", p.warn);
                                }
                                if l.escrowed {
                                    theme::badge(ui, &icons::label(icons::LOCKED, "Locked"), p.faint).on_hover_text("Locked by its seller (escrow), so it can't be copied from");
                                }
                                ui.label(theme::tech(if advanced { format!("{}.yft", l.model_name) } else { l.model_name.clone() }).color(p.muted));
                            });
                        });
                    });
                });
                let resp = resp.response.interact(egui::Sense::click());
                if resp.double_clicked() {
                    replace_with = Some(li);
                } else if resp.clicked() && !l.escrowed {
                    self.template = li;
                    self.texture.clear();
                    self.dirty();
                }
                // Drop an image straight onto a livery to replace it.
                if resp.hovered() {
                    let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
                    if !dropped.is_empty() {
                        ctx.input_mut(|i| i.raw.dropped_files.clear());
                        self.add_images(dropped, &ctx, Some(li));
                    }
                }
            }
            ui.label(theme::muted("Click a livery to copy from it. Double-click one, or drop an image on it, to replace it."));
            if ui.add_sized([ui.available_width(), 30.0], egui::Button::new(icons::label(icons::REPLACE, "Replace with an image…"))).clicked() {
                replace_with = Some(self.template);
            }
            if let Some(li) = replace_with
                && let Some(f) = rfd::FileDialog::new().add_filter("Images", &IMAGE_TYPES).set_title(format!("Image to replace {}", car.liveries[li].model_name)).pick_file()
            {
                self.add_images(vec![f], &ctx, Some(li));
            }
        });
    }
}

/// The grey checkerboard the livery maker shows behind transparent art.
fn checker(ui: &Ui, rect: egui::Rect) {
    let (a, b) = if theme::pal().window == theme::DARK.window {
        (Color32::from_rgb(0x5C, 0x60, 0x68), Color32::from_rgb(0x71, 0x75, 0x7D))
    } else {
        (Color32::from_rgb(0x9A, 0x9D, 0xA3), Color32::from_rgb(0xB3, 0xB6, 0xBB))
    };
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6.0, a);
    let s = 10.0;
    let (cols, rows) = ((rect.width() / s).ceil() as i32, (rect.height() / s).ceil() as i32);
    for y in 0..rows {
        for x in (y % 2..cols).step_by(2) {
            let min = rect.min + egui::vec2(x as f32 * s, y as f32 * s);
            painter.rect_filled(egui::Rect::from_min_size(min, egui::vec2(s, s)).intersect(rect), 0.0, b);
        }
    }
}

/// Plain-language lead stays distinct from the detail and wraps in narrow cards.
fn status_line(ui: &mut Ui, color: Color32, lead: &str, detail: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(lead).strong().color(color));
        ui.label(detail);
    });
}
