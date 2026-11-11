//! Pack manager page: pick car resources, check the merge, write one combined resource.

use crate::theme;
use crate::{level_style, mb};
use eframe::egui::{self, RichText, Ui};
use garagekit_meta::checks::Level;
use garagekit_meta::pack::{self, PackPlan};
use garagekit_meta::workspace::Workspace;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

pub struct PackPage {
    pub(crate) selected: BTreeSet<usize>,
    pub(crate) name: String,
    pub(crate) search: String,
    pub(crate) plan: Option<PackPlan>,
    pub(crate) building: Option<Receiver<Result<PathBuf, String>>>,
    pub(crate) result: Option<Result<PathBuf, String>>,
}

impl Default for PackPage {
    fn default() -> Self {
        PackPage { selected: BTreeSet::new(), name: "my_car_pack".into(), search: String::new(), plan: None, building: None, result: None }
    }
}

impl PackPage {
    /// Writes the checked plan into `parent/<pack name>` on a worker thread.
    pub(crate) fn build_into(&mut self, parent: PathBuf, ctx: &egui::Context) {
        let Some(plan) = self.plan.clone() else { return };
        let out = parent.join(&plan.name);
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(pack::apply(&plan, &out).map(|()| out).map_err(|e| e.to_string()));
            ctx.request_repaint();
        });
        self.building = Some(rx);
        self.result = None;
    }

    pub fn show(&mut self, ui: &mut Ui, ws: &Workspace, advanced: bool) {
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
        let mut per_res = vec![0usize; ws.resources.len()];
        for v in &ws.vehicles {
            per_res[v.res] += 1;
        }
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
                    ui.label(theme::muted("Tick the car resources to merge into one. 🔒 locked ones can't be merged."));
                    ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("🔍 Filter resources").desired_width(f32::INFINITY));
                    ui.horizontal(|ui| {
                        ui.label(theme::muted(format!("{} selected", self.selected.len())));
                        if ui.small_button("Clear").clicked() {
                            self.selected.clear();
                            changed = true;
                        }
                    });
                    let q = self.search.to_lowercase();
                    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                        for (i, r) in ws.resources.iter().enumerate() {
                            if per_res[i] == 0 || !(q.is_empty() || r.name.to_lowercase().contains(&q) || r.category.to_lowercase().contains(&q)) {
                                continue;
                            }
                            let locked = r.is_escrowed();
                            let mut on = self.selected.contains(&i);
                            let mut label = format!("{}{}  ({} car{})", if locked { "🔒 " } else { "" }, r.name, per_res[i], if per_res[i] == 1 { "" } else { "s" });
                            // Two copies of one resource in different folders would otherwise look the same.
                            if ws.resources.iter().enumerate().any(|(j, o)| j != i && per_res[j] > 0 && o.name == r.name) {
                                label += &format!("  ·  {}", if r.category.is_empty() { "(top folder)" } else { &r.category });
                            }
                            let resp = ui.add_enabled(!locked, egui::Checkbox::new(&mut on, label));
                            let resp = if locked {
                                resp.on_disabled_hover_text("Escrow-locked: the encryption is tied to this resource's name, so it can't be merged.")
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
                    ui.label(theme::muted("Merge several car resources into one so your server starts fewer resources. Your original folders are never changed."));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(theme::caption("Pack name"));
                        if ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(ui.available_width().min(260.0))).changed() {
                            self.plan = None;
                        }
                    });
                    let name_ok = !self.name.is_empty() && self.name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
                    if !name_ok {
                        ui.colored_label(p.bad, "Use only letters, numbers, - and _ (it becomes the folder and the ensure name).");
                    }
                    let ready = name_ok && self.selected.len() >= 2;
                    // shortcut: plans on the UI thread; it only reads files whose names clash, move to a thread if packs get huge.
                    if ui.add_enabled(ready, egui::Button::new("🔍 Check pack")).on_disabled_hover_text("Pick at least two resources and a valid name").clicked() {
                        let sel: Vec<usize> = self.selected.iter().copied().collect();
                        self.plan = Some(pack::plan(ws, &sel, &self.name));
                        self.result = None;
                    }
                    if let Some(plan) = &self.plan {
                        ui.add_space(6.0);
                        let bytes: u64 = plan.copies.iter().filter_map(|c| std::fs::metadata(&c.source).ok()).map(|m| m.len()).sum();
                        ui.label(format!("{} files ({}) and {} merged meta files.", plan.copies.len(), mb(bytes), plan.metas.len()));
                        if plan.issues.is_empty() {
                            ui.colored_label(p.good, "✔ No conflicts found");
                        }
                        for is in &plan.issues {
                            let (g, c) = level_style(is.level);
                            ui.horizontal_wrapped(|ui| {
                                ui.colored_label(c, g);
                                ui.label(&is.text);
                            });
                        }
                    }
                });
                ui.add_space(10.0);

                theme::card(ui, |ui| {
                    theme::section(ui, Some(3), "Build");
                    let has_errors = self.plan.as_ref().is_some_and(|p| p.has_errors());
                    let can_build = self.plan.is_some() && !has_errors && self.building.is_none();
                    let why = if has_errors { "Fix the errors above first" } else { "Check the pack first" };
                    if theme::big_accent_button(ui, "▶  Build pack…", can_build).on_disabled_hover_text(why).clicked()
                        && let Some(parent) = rfd::FileDialog::new().set_title("Where should the new pack folder go?").pick_folder()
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
                        Some(Ok(path)) => {
                            ui.colored_label(p.good, format!("✔ Pack written to {}", path.display()));
                            ui.label(format!("Add `ensure {}` to server.cfg and remove the ensure lines of the resources you merged.", self.name));
                            if ui.button("📂 Open folder").clicked() {
                                crate::show_in_explorer(path);
                            }
                        }
                        Some(Err(e)) => {
                            ui.colored_label(level_style(Level::Error).1, format!("Couldn't write the pack: {e}"));
                        }
                        None => {}
                    }
                });

                if advanced && let Some(plan) = &self.plan {
                    ui.add_space(10.0);
                    theme::card(ui, |ui| {
                        theme::section(ui, None, "Details");
                        ui.collapsing("Generated fxmanifest.lua", |ui| {
                            let mut t = plan.manifest.as_str();
                            ui.add(egui::TextEdit::multiline(&mut t).code_editor().desired_width(f32::INFINITY));
                        });
                        ui.collapsing("Files to copy", |ui| {
                            for c in &plan.copies {
                                ui.label(RichText::new(format!("{}  ←  {}", c.destination, c.source.display())).monospace().small());
                            }
                        });
                    });
                }
            });
        });
    }
}
