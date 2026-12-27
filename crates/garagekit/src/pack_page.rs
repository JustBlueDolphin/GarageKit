//! Pack manager page: pick car and sound resources, check the set, write it laid out like the big
//! vehicle packs (one folder per car, optional split by name, one shared audio resource).

use crate::icons;
use crate::theme;
use crate::{level_style, mb};
use eframe::egui::{self, RichText, Ui};
use garagekit_meta::checks::Level;
use garagekit_meta::pack::{self, PackFix, PackIssue, PackPlan, PackSet};
use garagekit_meta::workspace::Workspace;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use std::sync::mpsc::{Receiver, TryRecvError, channel};

pub struct PackPage {
    pub(crate) selected: BTreeSet<usize>,
    /// Hide locked resources and remove them from the selection. Never copy protected files.
    pub(crate) ignore_escrowed: bool,
    pub(crate) name: String,
    pub(crate) search: String,
    /// How many vehicle packs to split the cars into.
    pub(crate) split: usize,
    pub(crate) plan: Option<PackSet>,
    /// Fixes chosen for the check's errors, made in the packed copy only (leaving a resource out unticks it instead).
    pub(crate) fixes: Vec<PackFix>,
    /// A check running on a worker thread (big selections read many files).
    pub(crate) checking: Option<Receiver<(u64, PackSet, Vec<u64>)>>,
    /// Bumped on every change to the ticks, name or split; a check result from an older one is dropped.
    generation: u64,
    /// When the automatic check starts (a moment after the last change, so typing doesn't restart it).
    due: Option<Instant>,
    /// Size of each pack in `plan`, read once with the check (it stats every file).
    plan_bytes: Vec<u64>,
    pub(crate) building: Option<Receiver<Result<Vec<PathBuf>, String>>>,
    pub(crate) result: Option<Result<Vec<PathBuf>, String>>,
    /// Per resource, worked out once per folder: has audio data files; shares its name with another listed resource.
    sounds: Vec<bool>,
    dup_name: Vec<bool>,
    /// Listed car and sound resources with a key file or at least one protected asset.
    escrowed: BTreeSet<usize>,
}

impl Default for PackPage {
    fn default() -> Self {
        PackPage {
            selected: BTreeSet::new(),
            ignore_escrowed: true,
            name: "my_car_pack".into(),
            search: String::new(),
            split: 1,
            plan: None,
            fixes: vec![],
            checking: None,
            generation: 0,
            due: None,
            plan_bytes: vec![],
            building: None,
            result: None,
            sounds: vec![],
            dup_name: vec![],
            escrowed: BTreeSet::new(),
        }
    }
}

const AUTO_CHECK_DELAY: Duration = Duration::from_millis(400);

fn pack_bytes(p: &PackPlan) -> u64 {
    let copies: u64 = p.copies.iter().filter_map(|c| std::fs::metadata(&c.source).ok()).map(|m| m.len()).sum();
    copies + p.metas.values().map(|t| t.len() as u64).sum::<u64>() + p.binaries.values().map(|b| b.len() as u64).sum::<u64>()
}

/// Startup instructions are a receipt for the paths actually published.
fn ensure_lines(paths: &[PathBuf]) -> Vec<String> {
    let mut names: Vec<_> = paths.iter().filter_map(|d| d.file_name()).map(|n| n.to_string_lossy()).collect();
    names.sort_by_key(|n| !n.ends_with("_audio"));
    names.into_iter().map(|n| format!("ensure {n}")).collect()
}

#[test]
fn ensure_lines_follow_the_completed_set_and_start_audio_first() {
    let paths = ["out/real_a", "out/real_b", "out/real_audio"].map(PathBuf::from);
    assert_eq!(ensure_lines(&paths), ["ensure real_audio", "ensure real_a", "ensure real_b"]);
}

impl PackPage {
    /// A rescan invalidates resource indices but keeps the user's pack preference.
    pub(crate) fn reset_for_folder(&mut self) {
        if self.building.is_some() { return; }
        *self = Self { ignore_escrowed: self.ignore_escrowed, ..Self::default() };
    }

    /// Ticks one resource (from a car page's "Add to a pack"); the old check no longer applies.
    pub(crate) fn add_resource(&mut self, res: usize) {
        if self.selected.insert(res) {
            self.invalidate();
        }
    }

    fn name_ok(&self) -> bool {
        pack::valid_name(&self.name)
    }

    fn ready(&self) -> bool {
        self.name_ok() && !self.selected.is_empty()
    }

    /// The ticks, name or split changed: the old check no longer applies, and a new one starts shortly.
    fn invalidate(&mut self) {
        self.plan = None;
        self.result = None;
        self.checking = None;
        self.generation += 1;
        self.due = self.ready().then(|| Instant::now() + AUTO_CHECK_DELAY);
    }

    /// Settles errors the chosen way and checks again at once. Leaving a resource out unticks it.
    pub(crate) fn choose(&mut self, fixes: impl IntoIterator<Item = PackFix>) {
        for f in fixes {
            match f {
                PackFix::LeaveOut { res, .. } => {
                    self.selected.remove(&res);
                }
                f if !self.fixes.contains(&f) => self.fixes.push(f),
                _ => {}
            }
        }
        self.invalidate();
        if self.ready() {
            self.due = Some(Instant::now());
        }
    }

    /// Hundreds of resources mean thousands of files to compare: check on a worker thread.
    fn start_check(&mut self, data: &Arc<crate::Loaded>, ctx: &egui::Context) {
        let sel: Vec<usize> = self.selected.iter().copied().collect();
        let (data, name, split, generation, fixes) = (Arc::clone(data), self.name.clone(), self.split, self.generation, self.fixes.clone());
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let set = pack::plan_fixed(&data.ws, &sel, &name, split, &fixes);
            let bytes = set.packs.iter().map(pack_bytes).collect();
            let _ = tx.send((generation, set, bytes));
            ctx.request_repaint();
        });
        self.checking = Some(rx);
        self.plan = None;
        self.result = None;
        self.due = None;
    }

    /// Writes the checked set into `parent/<pack name>...` on a worker thread.
    pub(crate) fn build_into(&mut self, parent: PathBuf, ctx: &egui::Context) {
        if self.building.is_some() { return; }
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

    pub(crate) fn poll(&mut self) {
        if let Some(rx) = &self.checking {
            match rx.try_recv() {
                Ok((generation, set, bytes)) => {
                    if generation == self.generation {
                        // Fixes that no longer change anything (their resource was unticked, say) are dropped.
                        self.fixes.retain(|f| set.fixed.contains(f));
                        self.plan = Some(set);
                        self.plan_bytes = bytes;
                    }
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
                Err(TryRecvError::Disconnected) => Some(Err("The build stopped unexpectedly. Check the output folder for incomplete sets before using it. The source resources were left unchanged.".into())),
                Err(TryRecvError::Empty) => None,
            };
            if done.is_some() {
                self.result = done;
                self.building = None;
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui, data: &Arc<crate::Loaded>, advanced: bool) {
        let ws: &Workspace = &data.ws;
        let p = theme::pal();
        let per_res: Vec<usize> = data.res_counts.iter().map(|c| c.0).collect();
        if self.sounds.len() != ws.resources.len() {
            self.sounds = ws
                .resources
                .iter()
                .map(|r| r.manifest.as_ref().is_some_and(|m| m.data_files.iter().any(|d| d.kind.to_ascii_uppercase().starts_with("AUDIO_"))))
                .collect();
            let mut count = std::collections::HashMap::new();
            self.escrowed.clear();
            for (i, r) in ws.resources.iter().enumerate().filter(|(i, _)| per_res[*i] > 0 || self.sounds[*i]) {
                if r.is_escrowed() {
                    self.escrowed.insert(i);
                }
                *count.entry(&r.name).or_insert(0) += 1;
            }
            self.dup_name = ws.resources.iter().map(|r| count.get(&r.name).is_some_and(|&n| n > 1)).collect();
        }
        let (sounds, dup_name, escrowed) = (&self.sounds, &self.dup_name, &self.escrowed);
        let mut changed = false;
        ui.label(RichText::new("Make tidy packs").font(theme::semibold(if ui.available_width() > 700.0 { 26.0 } else { 22.0 })).color(p.text));
        ui.label(theme::muted("Merge car resources into a few neat folders, with every engine sound in one shared resource."));
        ui.add_space(12.0);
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
                    if ui.add_enabled(self.building.is_none(), egui::Checkbox::new(&mut self.ignore_escrowed, "Ignore escrowed resources"))
                        .on_hover_text("Skip the whole resource if it contains a .fxap key or a protected file. Keep it running separately.")
                        .changed()
                    {
                        changed = true;
                    }
                    if self.ignore_escrowed {
                        // A filtered-out selection must not survive a change of mode.
                        let before = self.selected.len();
                        self.selected.retain(|i| !escrowed.contains(i));
                        changed |= self.selected.len() != before;
                    }
                    if !escrowed.is_empty() {
                        let n = escrowed.len();
                        let note = if self.ignore_escrowed {
                            format!("{} locked resource{} skipped. Keep {} running separately.", crate::thousands(n as u64), if n == 1 { "" } else { "s" }, if n == 1 { "it" } else { "them" })
                        } else {
                            "Selecting a locked resource blocks the build.".to_string()
                        };
                        ui.label(theme::muted(icons::label(icons::LOCKED, &note)));
                    }
                    ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(icons::label(icons::SEARCH, "Filter resources")).desired_width(f32::INFINITY));
                    let q = self.search.to_lowercase();
                    // What the list shows, and of that what can be ticked.
                    let shown = |i: usize, r: &garagekit_meta::resource::Resource| {
                        (per_res[i] > 0 || sounds[i])
                            && !(self.ignore_escrowed && escrowed.contains(&i))
                            && (q.is_empty() || r.name.to_lowercase().contains(&q) || r.category.to_lowercase().contains(&q))
                    };
                    // One copy per resource name: a folder holding the same pack twice would otherwise merge it twice.
                    let mut names = std::collections::HashSet::new();
                    let tickable: Vec<usize> = ws.resources.iter().enumerate().filter(|(i, r)| shown(*i, r) && names.insert(r.name.to_ascii_lowercase())).map(|(i, _)| i).collect();
                    ui.horizontal_wrapped(|ui| {
                        ui.label(theme::muted(format!("{} selected", crate::thousands(self.selected.len() as u64))));
                        let label = if q.is_empty() { "Select all" } else { "Select all shown" };
                        if ui
                            .add_enabled(!tickable.is_empty(), egui::Button::new(icons::label(icons::SELECT_ALL, label)).small())
                            .on_hover_text("Select one copy of each resource shown")
                            .clicked()
                        {
                            self.selected.extend(tickable.iter().copied());
                            changed = true;
                        }
                        if ui.add(egui::Button::new(icons::label(icons::CLEAR, "Clear")).small()).clicked() {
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
                            let locked = escrowed.contains(&i);
                            let mut on = self.selected.contains(&i);
                            let what = match (per_res[i], sounds[i]) {
                                (0, _) => "sounds".to_string(),
                                (n, false) => format!("{n} car{}", if n == 1 { "" } else { "s" }),
                                (n, true) => format!("{n} car{} + sounds", if n == 1 { "" } else { "s" }),
                            };
                            let mut label = format!("{}{}  ({what})", if locked { format!("{} ", icons::LOCKED) } else { String::new() }, r.name);
                            // Two copies of one resource in different folders would otherwise look the same.
                            if dup_name[i] {
                                label += &format!("  ·  {}", if r.category.is_empty() { "(top folder)" } else { &r.category });
                            }
                            // Ticked rows get the quiet grey selection fill.
                            let fill = if on { p.selection } else { egui::Color32::TRANSPARENT };
                            let resp = egui::Frame::new()
                                .fill(fill)
                                .corner_radius(theme::widget_radius())
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.add(egui::Checkbox::new(&mut on, theme::tech(label)))
                                })
                                .inner;
                            let resp = if locked {
                                resp.on_hover_text("This resource must run separately. Turn on Ignore escrowed resources to leave it out of the pack.")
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
            self.invalidate();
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
                            self.invalidate();
                        }
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(theme::caption("Split cars into"));
                        let before = self.split;
                        if ui.add_enabled(self.split > 1, egui::Button::new(icons::MINUS)).on_hover_text("One pack fewer").clicked() {
                            self.split -= 1;
                        }
                        ui.label(format!("{} pack{}", self.split, if self.split == 1 { "" } else { "s" }));
                        if ui.add_enabled(self.split < 12, egui::Button::new(icons::ADD)).on_hover_text("One pack more").clicked() {
                            self.split += 1;
                        }
                        if self.split != before {
                            self.invalidate();
                        }
                        ui.label(theme::muted("by name, like a_to_m and n_to_z"));
                    });
                    if !self.name_ok() {
                        ui.colored_label(p.bad, "Use 1–120 letters, numbers, - or _. Avoid names like CON or LPT1.");
                    }
                    let ready = self.ready();
                    // The check starts by itself a moment after any change; the button is for the impatient.
                    let mut check_now = false;
                    ui.horizontal(|ui| {
                        let idle = self.checking.is_none();
                        check_now = ui.add_enabled(ready && idle, egui::Button::new(icons::label(icons::CHECK, "Check pack"))).on_disabled_hover_text("Pick at least one resource and a valid name").clicked();
                        if !idle {
                            ui.spinner();
                            ui.label(format!("Checking {} resources…", self.selected.len()));
                        }
                    });
                    if check_now {
                        self.start_check(data, ui.ctx());
                    }
                    if self.selected.is_empty() {
                        ui.add_space(6.0);
                        ui.label(theme::muted(icons::label(icons::SELECT_ALL, "Tick resources on the left to see what the pack will contain.")));
                    }
                    let mut pick: Vec<PackFix> = vec![];
                    let mut undo: Option<usize> = None;
                    if let Some(set) = &self.plan {
                        ui.add_space(6.0);
                        ui.label(RichText::new("Will write").strong());
                        for (i, pk) in set.packs.iter().enumerate() {
                            let what = if pk.cars.is_empty() { "engine sounds".to_string() } else { format!("{} car{}", pk.cars.len(), if pk.cars.len() == 1 { "" } else { "s" }) };
                            ui.label(theme::tech(format!("{}  ·  {what}  ·  {}", icons::label(icons::FOLDER, &pk.name), self.plan_bytes.get(i).map(|&b| mb(b)).unwrap_or_default())));
                        }
                        if !set.issues.iter().any(|i| i.level != Level::Info) {
                            ui.colored_label(p.good, icons::label(icons::OK, if self.fixes.is_empty() { "No conflicts found" } else { "No conflicts left" }));
                        }
                        // Errors first; notes (nothing changes in game) folded away, there can be hundreds.
                        let line = |ui: &mut Ui, is: &PackIssue| {
                            let (g, c) = level_style(is.level);
                            ui.horizontal(|ui| {
                                ui.colored_label(c, g);
                                ui.add(egui::Label::new(crate::lead_text(&is.text)).wrap());
                            });
                        };
                        let recommended = set.recommended();
                        if !recommended.is_empty() {
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                let n = recommended.len();
                                if theme::accent_button(ui, &icons::label(icons::FIX, &format!("Fix {n} problem{} in the pack", if n == 1 { "" } else { "s" })))
                                    .on_hover_text("Uses the first suggestion under each error. Only the packed copy changes; your original files are never touched.")
                                    .clicked()
                                {
                                    pick.extend(recommended.iter().cloned());
                                }
                                ui.label(theme::muted("or pick a fix under each error"));
                            });
                        }
                        let mut shown: Vec<&PackIssue> = set.issues.iter().filter(|i| i.level != Level::Info).collect();
                        shown.sort_by_key(|i| i.level);
                        for is in shown {
                            line(ui, is);
                            if is.level == Level::Error && !is.fixes.is_empty() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.add_space(22.0);
                                    for (k, f) in is.fixes.iter().enumerate() {
                                        let text = if k == 0 { icons::label(icons::FIX, &f.label()) } else { f.label() };
                                        let hover = if k == 0 { "Suggested. Changes only the packed copy." } else { "Changes only the packed copy." };
                                        if ui.add(egui::Button::new(text).small()).on_hover_text(hover).clicked() {
                                            pick.push(f.clone());
                                        }
                                    }
                                });
                            }
                        }
                        if !self.fixes.is_empty() {
                            ui.add_space(4.0);
                            ui.label(RichText::new("Changed in the pack").strong());
                            ui.label(theme::muted("Only the packed copy. Your original files stay as they are."));
                            for (k, f) in self.fixes.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    if theme::icon_button(ui, icons::UNDO, "Undo this change").clicked() {
                                        undo = Some(k);
                                    }
                                    ui.add(egui::Label::new(theme::tech(f.done())).wrap());
                                });
                            }
                        }
                        let notes: Vec<&PackIssue> = set.issues.iter().filter(|i| i.level == Level::Info).collect();
                        if !notes.is_empty() {
                            ui.collapsing(icons::label(icons::INFO, &format!("{} note{}", notes.len(), if notes.len() == 1 { "" } else { "s" })), |ui| {
                                for is in notes {
                                    line(ui, is);
                                }
                            });
                        }
                    }
                    if let Some(k) = undo {
                        self.fixes.remove(k);
                        self.choose(std::iter::empty());
                    }
                    if !pick.is_empty() {
                        self.choose(pick);
                    }
                });
                ui.add_space(10.0);

                theme::card(ui, |ui| {
                    theme::section(ui, Some(3), "Build");
                    let has_errors = self.plan.as_ref().is_some_and(|s| s.has_errors() || s.packs.is_empty());
                    let can_build = self.plan.is_some() && !has_errors && self.building.is_none();
                    let why = if has_errors { "Fix the errors above first (\"Fix in the pack\" changes only the packed copy)" } else { "Check the pack first" };
                    if theme::big_accent_button(ui, &icons::label(icons::RUN, "Build pack…"), can_build).on_disabled_hover_text(why).clicked()
                        && let Some(parent) = rfd::FileDialog::new().set_title("Where should the new pack folders go?").pick_folder()
                    {
                        self.build_into(parent, ui.ctx());
                    }
                    if self.building.is_some() {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Writing…");
                        });
                    } else if self.result.is_none() {
                        // In words: why Build is (not) available yet.
                        let problems = self.plan.as_ref().map(|s| s.issues.iter().filter(|i| i.level == Level::Error).count().max(has_errors as usize)).unwrap_or(0);
                        let (text, color) = if self.selected.is_empty() {
                            ("Tick resources on the left first".to_string(), p.muted)
                        } else if !self.name_ok() {
                            ("Fix the pack name first".to_string(), p.bad)
                        } else if has_errors {
                            (format!("Fix {problems} problem{} first", if problems == 1 { "" } else { "s" }), p.bad)
                        } else if self.plan.is_some() {
                            ("Ready to build".to_string(), p.good)
                        } else {
                            ("Checking…".to_string(), p.muted)
                        };
                        ui.add_space(2.0);
                        ui.horizontal(|ui| {
                            if self.plan.is_none() && self.ready() {
                                ui.spinner();
                            }
                            ui.label(RichText::new(text).color(color));
                        });
                        let fix_all = self.plan.as_ref().map(PackSet::recommended).unwrap_or_default();
                        if has_errors
                            && !fix_all.is_empty()
                            && ui.button(icons::label(icons::FIX, "Fix them in the pack")).on_hover_text("Uses the first suggestion under each error. Only the packed copy changes; your original files are never touched.").clicked()
                        {
                            self.choose(fix_all);
                        }
                    }
                    match &self.result {
                        Some(Ok(paths)) => {
                            let parent = paths.first().and_then(|d| d.parent()).map(|d| d.display().to_string()).unwrap_or_default();
                            ui.colored_label(p.good, icons::label(icons::OK, &format!("Pack written to {parent}")));
                            ui.label("Add these lines to server.cfg. Remove only the ensure lines for resources in the pack. Keep escrowed resources running separately.");
                            let names = ensure_lines(paths);
                            let mut text = names.join("\n");
                            ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_rows(names.len().min(8)).desired_width(f32::INFINITY));
                            ui.horizontal_wrapped(|ui| {
                                if ui.button(icons::label(icons::COPY, "Copy")).on_hover_text("Copy these lines to paste into server.cfg").clicked() {
                                    ui.ctx().copy_text(text.clone());
                                }
                                if let Some(dir) = paths.first().and_then(|d| d.parent())
                                    && ui.button(icons::label(icons::OPEN_FOLDER, "Open folder")).clicked()
                                {
                                    crate::show_in_explorer(dir);
                                }
                            });
                        }
                        Some(Err(e)) => {
                            ui.colored_label(level_style(Level::Error).1, format!("Couldn't write the pack: {e}"));
                        }
                        None => {}
                    }
                });

                if advanced && let Some(set) = &self.plan {
                    ui.add_space(10.0);
                    theme::adv_card(ui, "Details", |ui| {
                        for pk in &set.packs {
                            ui.collapsing(theme::tech(format!("{}: generated fxmanifest.lua", pk.name)), |ui| {
                                let mut t = pk.manifest.as_str();
                                ui.add(egui::TextEdit::multiline(&mut t).code_editor().desired_width(f32::INFINITY));
                            });
                            ui.collapsing(theme::tech(format!("{}: files to copy", pk.name)), |ui| {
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
        if let Some(due) = self.due {
            if !self.ready() {
                self.due = None;
            } else if self.checking.is_none() {
                let now = Instant::now();
                if now >= due {
                    self.start_check(data, ui.ctx());
                    ui.ctx().request_repaint();
                } else {
                    ui.ctx().request_repaint_after(due - now);
                }
            }
        }
    }
}
