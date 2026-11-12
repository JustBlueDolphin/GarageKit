//! Pack manager page: pick car and sound resources, check the set, write it laid out like the big
//! vehicle packs (one folder per car, optional split by name, one shared audio resource).

use crate::theme;
use crate::{level_style, mb};
use eframe::egui::{self, RichText, Ui};
use garagekit_meta::checks::Level;
use garagekit_meta::pack::{self, PackIssue, PackPlan, PackSet};
use garagekit_meta::workspace::Workspace;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

pub struct PackPage {
    pub(crate) selected: BTreeSet<usize>,
    pub(crate) name: String,
    pub(crate) search: String,
    /// How many vehicle packs to split the cars into.
    pub(crate) split: usize,
    pub(crate) plan: Option<PackSet>,
    /// A check running on a worker thread (big selections read many files).
    pub(crate) checking: Option<Receiver<(PackSet, Vec<u64>)>>,
    /// Size of each pack in `plan`, read once with the check (it stats every file).
    plan_bytes: Vec<u64>,
    pub(crate) building: Option<Receiver<Result<Vec<PathBuf>, String>>>,
    pub(crate) result: Option<Result<Vec<PathBuf>, String>>,
    /// Per resource, worked out once per folder: has audio data files; shares its name with another listed resource.
    sounds: Vec<bool>,
    dup_name: Vec<bool>,
}

impl Default for PackPage {
    fn default() -> Self {
        PackPage { selected: BTreeSet::new(), name: "my_car_pack".into(), search: String::new(), split: 1, plan: None, checking: None, plan_bytes: vec![], building: None, result: None, sounds: vec![], dup_name: vec![] }
    }
}

fn pack_bytes(p: &PackPlan) -> u64 {
    let copies: u64 = p.copies.iter().filter_map(|c| std::fs::metadata(&c.source).ok()).map(|m| m.len()).sum();
    copies + p.metas.values().map(|t| t.len() as u64).sum::<u64>() + p.binaries.values().map(|b| b.len() as u64).sum::<u64>()
}

/// The order to start them in: sounds first, then the cars.
fn ensure_order(set: &PackSet) -> Vec<&str> {
    let mut names: Vec<&str> = set.packs.iter().map(|p| p.name.as_str()).collect();
    names.sort_by_key(|n| !n.ends_with("_audio"));
    names
}

impl PackPage {
    /// Ticks one resource (from a car page's "Add to a pack"); the old check no longer applies.
    pub(crate) fn add_resource(&mut self, res: usize) {
        if self.selected.insert(res) {
            self.plan = None;
            self.checking = None;
            self.result = None;
        }
    }

    /// Writes the checked set into `parent/<pack name>...` on a worker thread.
    pub(crate) fn build_into(&mut self, parent: PathBuf, ctx: &egui::Context) {
        let Some(set) = self.plan.clone() else { return };
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(pack::apply(&set, &parent).map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
        self.building = Some(rx);
        self.result = None;
    }

    pub fn show(&mut self, ui: &mut Ui, data: &Arc<crate::Loaded>, advanced: bool) {
        let ws: &Workspace = &data.ws;
        if let Some(rx) = &self.checking {
            match rx.try_recv() {
                Ok((set, bytes)) => {
                    self.plan = Some(set);
                    self.plan_bytes = bytes;
                    self.checking = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.checking = None;
                    self.result = Some(Err("The check stopped unexpectedly. Nothing was written.".into()));
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(rx) = &self.building {
            let done = match rx.try_recv() {
                Ok(r) => Some(r),
                // The writer panicked.
                Err(TryRecvError::Disconnected) => Some(Err("The build stopped unexpectedly. Nothing in your resources was changed.".into())),
                Err(TryRecvError::Empty) => None,
            };
            if done.is_some() {
                self.result = done;
                self.building = None;
            }
        }
        let p = theme::pal();
        let per_res: Vec<usize> = data.res_counts.iter().map(|c| c.0).collect();
        if self.sounds.len() != ws.resources.len() {
            self.sounds = ws
                .resources
                .iter()
                .map(|r| r.manifest.as_ref().is_some_and(|m| m.data_files.iter().any(|d| d.kind.to_ascii_uppercase().starts_with("AUDIO_"))))
                .collect();
            let mut count = std::collections::HashMap::new();
            for (_, r) in ws.resources.iter().enumerate().filter(|(i, _)| per_res[*i] > 0 || self.sounds[*i]) {
                *count.entry(&r.name).or_insert(0) += 1;
            }
            self.dup_name = ws.resources.iter().map(|r| count.get(&r.name).is_some_and(|&n| n > 1)).collect();
        }
        let (sounds, dup_name) = (&self.sounds, &self.dup_name);
        let mut changed = false;
        egui::Panel::left("pack_pick")
            .frame(egui::Frame::new().inner_margin(egui::Margin { left: 0, right: 10, top: 0, bottom: 0 }))
            .resizable(true)
            .default_size(360.0)
            // At the smallest window the name, check and build column still needs room.
            .max_size((ui.available_width() * 0.5).max(200.0))
            .show_separator_line(false)
            .show(ui, |ui| {
                theme::card(ui, |ui| {
                    theme::section(ui, Some(1), "Pick the resources");
                    ui.label(theme::muted("Tick the car and sound resources to pack. 🔒 locked ones can't be packed."));
                    ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("🔍 Filter resources").desired_width(f32::INFINITY));
                    let q = self.search.to_lowercase();
                    // What the list shows, and of that what can be ticked.
                    let shown = |i: usize, r: &garagekit_meta::resource::Resource| {
                        (per_res[i] > 0 || sounds[i]) && (q.is_empty() || r.name.to_lowercase().contains(&q) || r.category.to_lowercase().contains(&q))
                    };
                    // One copy per resource name: a folder holding the same pack twice would otherwise merge it twice.
                    let mut names = std::collections::HashSet::new();
                    let tickable: Vec<usize> = ws.resources.iter().enumerate().filter(|(i, r)| shown(*i, r) && !r.is_escrowed() && names.insert(r.name.to_ascii_lowercase())).map(|(i, _)| i).collect();
                    ui.horizontal(|ui| {
                        ui.label(theme::muted(format!("{} selected", self.selected.len())));
                        let label = if q.is_empty() { "Select all" } else { "Select all shown" };
                        if ui
                            .add_enabled(!tickable.is_empty(), egui::Button::new(label).small())
                            .on_hover_text("Ticks every resource in the list that can be packed (not the 🔒 locked ones), one copy of each name")
                            .clicked()
                        {
                            self.selected.extend(tickable.iter().copied());
                            changed = true;
                        }
                        if ui.small_button("Clear").clicked() {
                            self.selected.clear();
                            changed = true;
                        }
                    });
                    // Only the rows on screen are laid out: a big server lists hundreds.
                    let rows: Vec<usize> = (0..ws.resources.len()).filter(|&i| shown(i, &ws.resources[i])).collect();
                    let row_h = ui.spacing().interact_size.y.max(ui.text_style_height(&egui::TextStyle::Body)) + ui.spacing().item_spacing.y;
                    egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, row_h - ui.spacing().item_spacing.y, rows.len(), |ui, range| {
                        for &i in &rows[range] {
                            let r = &ws.resources[i];
                            // Bought (escrowed) resources stay as their author shipped them.
                            let locked = r.is_escrowed();
                            let mut on = self.selected.contains(&i);
                            let what = match (per_res[i], sounds[i]) {
                                (0, _) => "sounds".to_string(),
                                (n, false) => format!("{n} car{}", if n == 1 { "" } else { "s" }),
                                (n, true) => format!("{n} car{} + sounds", if n == 1 { "" } else { "s" }),
                            };
                            let mut label = format!("{}{}  ({what})", if locked { "🔒 " } else { "" }, r.name);
                            // Two copies of one resource in different folders would otherwise look the same.
                            if dup_name[i] {
                                label += &format!("  ·  {}", if r.category.is_empty() { "(top folder)" } else { &r.category });
                            }
                            let resp = ui.add_enabled(!locked, egui::Checkbox::new(&mut on, label));
                            let resp = if locked {
                                resp.on_disabled_hover_text("Escrow-protected: GarageKit leaves bought resources as their author shipped them. Keep it running on its own; its sounds still count towards the audio limit on the Conflicts page.")
                            } else {
                                resp.on_hover_text(&r.category)
                            };
                            if resp.changed() {
                                if on { self.selected.insert(i) } else { self.selected.remove(&i) };
                                changed = true;
                            }
                        }
                    });
                });
            });
        if changed {
            self.plan = None;
            self.result = None;
        }

        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                theme::card(ui, |ui| {
                    theme::section(ui, Some(2), "Name and check");
                    ui.label(theme::muted("Packs your cars like the big vehicle packs: one folder per car, and every engine sound in one shared sound resource. Your original folders are never changed."));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(theme::caption("Pack name"));
                        if ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(ui.available_width().min(260.0))).changed() {
                            self.plan = None;
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(theme::caption("Split cars into"));
                        let unit = if self.split == 1 { " pack" } else { " packs" };
                        if ui.add(egui::DragValue::new(&mut self.split).range(1..=12).suffix(unit)).changed() {
                            self.plan = None;
                        }
                        ui.label(theme::muted("by name, like a_to_m and n_to_z"));
                    });
                    let name_ok = !self.name.is_empty() && self.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
                    if !name_ok {
                        ui.colored_label(p.bad, "Use only letters, numbers, - and _ (it becomes the folder and the ensure name).");
                    }
                    let ready = name_ok && !self.selected.is_empty();
                    // Hundreds of resources mean thousands of files to compare: check on a worker thread.
                    if self.checking.is_some() {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(format!("Checking {} resources…", self.selected.len()));
                        });
                    } else if ui.add_enabled(ready, egui::Button::new("🔍 Check pack")).on_disabled_hover_text("Pick at least one resource and a valid name").clicked() {
                        let sel: Vec<usize> = self.selected.iter().copied().collect();
                        let (data, name, split) = (Arc::clone(data), self.name.clone(), self.split);
                        let (tx, rx) = channel();
                        let ctx = ui.ctx().clone();
                        std::thread::spawn(move || {
                            let set = pack::plan(&data.ws, &sel, &name, split);
                            let bytes = set.packs.iter().map(pack_bytes).collect();
                            let _ = tx.send((set, bytes));
                            ctx.request_repaint();
                        });
                        self.checking = Some(rx);
                        self.plan = None;
                        self.result = None;
                    }
                    if let Some(set) = &self.plan {
                        ui.add_space(6.0);
                        ui.label(RichText::new("Will write").strong());
                        for (i, pk) in set.packs.iter().enumerate() {
                            let what = if pk.cars.is_empty() { "engine sounds".to_string() } else { format!("{} car{}", pk.cars.len(), if pk.cars.len() == 1 { "" } else { "s" }) };
                            ui.label(format!("📁 {}  ·  {what}  ·  {}", pk.name, self.plan_bytes.get(i).map(|&b| mb(b)).unwrap_or_default()));
                        }
                        if !set.issues.iter().any(|i| i.level != Level::Info) {
                            ui.colored_label(p.good, "✔ No conflicts found");
                        }
                        // Errors first; notes (nothing changes in game) folded away, there can be hundreds.
                        let line = |ui: &mut Ui, is: &PackIssue| {
                            let (g, c) = level_style(is.level);
                            ui.horizontal_wrapped(|ui| {
                                ui.colored_label(c, g);
                                ui.label(&is.text);
                            });
                        };
                        let mut shown: Vec<&PackIssue> = set.issues.iter().filter(|i| i.level != Level::Info).collect();
                        shown.sort_by_key(|i| i.level);
                        for is in shown {
                            line(ui, is);
                        }
                        let notes: Vec<&PackIssue> = set.issues.iter().filter(|i| i.level == Level::Info).collect();
                        if !notes.is_empty() {
                            ui.collapsing(format!("ℹ {} note{}", notes.len(), if notes.len() == 1 { "" } else { "s" }), |ui| {
                                for is in notes {
                                    line(ui, is);
                                }
                            });
                        }
                    }
                });
                ui.add_space(10.0);

                theme::card(ui, |ui| {
                    theme::section(ui, Some(3), "Build");
                    let has_errors = self.plan.as_ref().is_some_and(|s| s.has_errors());
                    let can_build = self.plan.is_some() && !has_errors && self.building.is_none();
                    let why = if has_errors { "Fix the errors above first" } else { "Check the pack first" };
                    if theme::big_accent_button(ui, "▶  Build pack…", can_build).on_disabled_hover_text(why).clicked()
                        && let Some(parent) = rfd::FileDialog::new().set_title("Where should the new pack folders go?").pick_folder()
                    {
                        self.build_into(parent, ui.ctx());
                    }
                    if self.building.is_some() {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Writing…");
                        });
                    }
                    match &self.result {
                        Some(Ok(paths)) => {
                            let parent = paths.first().and_then(|d| d.parent()).map(|d| d.display().to_string()).unwrap_or_default();
                            ui.colored_label(p.good, format!("✔ Pack written to {parent}"));
                            ui.label("Add these to server.cfg, and remove the ensure lines of the resources you packed:");
                            let names: Vec<String> = match &self.plan {
                                Some(set) => ensure_order(set).iter().map(|n| format!("ensure {n}")).collect(),
                                None => paths.iter().filter_map(|d| d.file_name()).map(|n| format!("ensure {}", n.to_string_lossy())).collect(),
                            };
                            let mut text = names.join("\n");
                            ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_rows(names.len().min(8)).desired_width(f32::INFINITY));
                            if let Some(dir) = paths.first().and_then(|d| d.parent())
                                && ui.button("📂 Open folder").clicked()
                            {
                                crate::show_in_explorer(dir);
                            }
                        }
                        Some(Err(e)) => {
                            ui.colored_label(level_style(Level::Error).1, format!("Couldn't write the pack: {e}"));
                        }
                        None => {}
                    }
                });

                if advanced && let Some(set) = &self.plan {
                    ui.add_space(10.0);
                    theme::card(ui, |ui| {
                        theme::section(ui, None, "Details");
                        for pk in &set.packs {
                            ui.collapsing(format!("{}: generated fxmanifest.lua", pk.name), |ui| {
                                let mut t = pk.manifest.as_str();
                                ui.add(egui::TextEdit::multiline(&mut t).code_editor().desired_width(f32::INFINITY));
                            });
                            ui.collapsing(format!("{}: files to copy", pk.name), |ui| {
                                let h = ui.text_style_height(&egui::TextStyle::Small);
                                egui::ScrollArea::both().id_salt(&pk.name).max_height(400.0).show_rows(ui, h, pk.copies.len(), |ui, range| {
                                    for c in &pk.copies[range] {
                                        ui.label(RichText::new(format!("{}  ←  {}", c.destination, c.source.display())).monospace().small());
                                    }
                                });
                            });
                        }
                    });
                }
            });
        });
    }
}
