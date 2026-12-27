//! The fix review: every change GarageKit would make for a car, each with its own tick, so
//! nothing is written until the user says yes to it. Applying runs on a worker thread; the
//! folder is read again when the review closes.

use crate::{Loaded, icons, theme};
use eframe::egui::{self, RichText};
use garagekit_meta::checks::{Fix, oversized_liveries};
use garagekit_meta::fixes::{self, LiveryFile};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

/// Which Health line a fix belongs to, so its own button opens just those changes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Liveries,
    Sound,
    Manifest,
    /// New IDs for clashing kits, sirens and lights (the Conflicts page).
    Ids,
    /// Resources GarageKit stops counting because they are copies (no file changes).
    Copies,
}

impl Kind {
    pub fn of(fix: Fix) -> Kind {
        match fix {
            Fix::OptimizeLiveries => Kind::Liveries,
            Fix::RegisterMetas | Fix::CreateManifest => Kind::Manifest,
            Fix::SkipCopy => Kind::Copies,
        }
    }
}

#[derive(Clone, Debug)]
enum Change {
    Livery(LiveryFile),
    Sound { car: usize, sound: String },
    /// The exact source bytes and additions approved in the review.
    Manifest { res: usize, edit: fixes::ManifestEdit, count: usize },
    Ids(fixes::IdChange),
    /// Shown with its reason, never applied.
    Blocked,
    /// Leave this resource folder out of GarageKit's scans; `String` says which, in words.
    Skip(std::path::PathBuf, String),
}

pub struct Row {
    pub on: bool,
    pub kind: Kind,
    pub title: String,
    pub detail: String,
    /// The exact lines that will be added, for manifest fixes.
    pub preview: Option<String>,
    change: Change,
}

enum Step {
    Preparing(Receiver<(String, Vec<Row>)>),
    Choose,
    Running(Receiver<Vec<(bool, String)>>),
    Done(Vec<(bool, String)>),
}

pub struct Review {
    /// The folder as it was read when the review opened; every index below points into it.
    data: Arc<Loaded>,
    pub title: String,
    pub rows: Vec<Row>,
    step: Step,
}

/// What the app should do after a frame of the review.
#[derive(PartialEq, Debug)]
pub enum Outcome {
    Open,
    /// Closed without changing anything.
    Cancelled,
    /// Closed after applying: read the folder again.
    Applied,
}

impl Review {
    /// Reading and comparing files can be expensive. Keep the modal responsive
    /// and allow cancellation while the worker assembles its immutable preview.
    pub fn prepare(data: &Arc<Loaded>, ctx: &egui::Context, build: impl FnOnce(&Arc<Loaded>) -> Review + Send + 'static) -> Review {
        let (tx, rx) = channel();
        let (source, ctx) = (data.clone(), ctx.clone());
        std::thread::spawn(move || {
            let ready = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build(&source)));
            if let Ok(r) = ready { let _ = tx.send((r.title, r.rows)); }
            drop(tx);
            ctx.request_repaint();
        });
        Review { data: data.clone(), title: "Review changes".into(), rows: vec![], step: Step::Preparing(rx) }
    }

    /// Every fix GarageKit can make for car `i`; `only` keeps the ones of one Health line.
    pub fn for_car(data: &Arc<Loaded>, i: usize, only: Option<Kind>) -> Review {
        let ws = &data.ws;
        let v = &ws.vehicles[i];
        let issues = &data.issues[i];
        let mut rows = vec![];

        if issues.iter().any(|x| x.fix == Some(Fix::SkipCopy)) {
            let pairs = ws.vehicles.iter().filter(|o| o.key == v.key && o.res != v.res).map(|o| (v.res, o.res));
            rows.extend(copy_rows(data, fixes::copy_skips(ws, pairs)));
        }
        if issues.iter().any(|x| x.fix == Some(Fix::OptimizeLiveries)) {
            for l in oversized_liveries(ws, v) {
                let name = file_name(&l.path);
                let target = match fixes::livery_target(ws, i, l.file) {
                    Ok(file) => file,
                    Err(e) => {
                        rows.push(Row { on: false, kind: Kind::Liveries, title: format!("Can't shrink {name}"), detail: e.to_string(), preview: None, change: Change::Blocked });
                        continue;
                    }
                };
                rows.push(Row {
                    on: true,
                    kind: Kind::Liveries,
                    title: format!("Shrink the livery {name}"),
                    detail: format!(
                        "It needs {} MiB of memory, over FiveM's 16 MiB. Its textures are made smaller (usually 4096 → 2048 px) until it fits. The original is backed up to {}/.garagekit-livery first.",
                        l.memory >> 20,
                        ws.resources[l.file.res].name
                    ),
                    preview: None,
                    change: Change::Livery(target),
                });
            }
        }

        if let Some(s) = data.sound(i) {
            let mut seen = vec![];
            for sound in s.issues.iter().filter_map(|f| f.suggested_sound.clone()) {
                if seen.contains(&sound) {
                    continue;
                }
                seen.push(sound.clone());
                let meta = &ws.resources[v.entry.res].metas[v.entry.meta];
                let from = ws.vehicle_entry(v).audio_name.clone().filter(|a| !a.trim().is_empty()).unwrap_or_else(|| "(none)".into());
                rows.push(Row {
                    on: seen.len() == 1,
                    kind: Kind::Sound,
                    title: format!("Use the engine sound {sound}"),
                    detail: format!("Changes audioNameHash from {from} to {sound} in {}/{}. A backup is made next to it. Pick one sound.", ws.resources[v.entry.res].name, meta.rel),
                    preview: None,
                    change: Change::Sound { car: i, sound },
                });
            }
        }

        // A new manifest for the car's resource if it has none, and the metas it uses that the game skips.
        if issues.iter().any(|x| x.fix == Some(Fix::CreateManifest)) {
            let r = &ws.resources[v.res];
            if let Ok(edit) = fixes::manifest_edit(r, &fixes::unregistered_metas(r)) {
                rows.push(Row {
                    on: true,
                    kind: Kind::Manifest,
                    title: format!("Create fxmanifest.lua for {}", r.name),
                    detail: format!("{} has no manifest, so FiveM won't start it. This new file lists its meta files so the game reads them.", r.name),
                    preview: Some(edit.added.trim_end().to_string()),
                    change: Change::Manifest { res: v.res, edit, count: fixes::unregistered_metas(r).len() },
                });
            }
        }
        if issues.iter().any(|x| x.fix == Some(Fix::RegisterMetas)) {
            let mut used = vec![(v.entry.res, v.entry.meta)];
            used.extend(v.handling.map(|h| (h.res, h.meta)));
            used.extend(v.variation.map(|h| (h.res, h.meta)));
            used.extend(v.kits.iter().filter_map(|k| k.kit).map(|k| (k.res, k.meta)));
            used.sort_unstable();
            used.dedup();
            let mut skipped: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
            for (ri, mi) in used {
                let r = &ws.resources[ri];
                if r.manifest.is_none() || !skipped.entry(ri).or_insert_with(|| fixes::unregistered_metas(r)).contains(&mi) {
                    continue;
                }
                let man = r.manifest.as_ref().map(|m| m.file_name.as_str()).unwrap_or("fxmanifest.lua");
                match fixes::manifest_edit(r, &[mi]) {
                    Ok(edit) => rows.push(Row {
                        on: true,
                        kind: Kind::Manifest,
                        title: format!("Make the game read {}", r.metas[mi].rel),
                        detail: format!("Adds these lines to the end of {}/{man}. The old file is backed up next to it.", r.name),
                        preview: Some(edit.added.trim().to_string()),
                        change: Change::Manifest { res: ri, edit, count: 1 },
                    }),
                    Err(e) => rows.push(Row {
                        on: false,
                        kind: Kind::Manifest,
                        title: format!("Can't fix {}/{}", r.name, r.metas[mi].rel),
                        detail: e.to_string(),
                        preview: None,
                        change: Change::Blocked,
                    }),
                }
            }
        }
        rows.retain(|r| only.is_none_or(|k| r.kind == k));
        Review { data: Arc::clone(data), title: format!("Fix problems in {}", ws.nice_name(v)), rows, step: Step::Choose }
    }

    /// New IDs for the clashes `which` (indices into `data.conflicts`) that GarageKit can settle.
    pub fn for_conflicts(data: &Arc<Loaded>, which: &[usize]) -> Review {
        let ws = &data.ws;
        let chosen: Vec<_> = which.iter().filter_map(|&i| data.conflicts.get(i)).collect();
        let rows: Vec<Row> = fixes::plan_id_changes(ws, &chosen)
            .into_iter()
            .map(|c| match c {
                Ok(c) => Row {
                    on: true,
                    kind: Kind::Ids,
                    title: if c.kind.is_name() {
                        format!("Rename the {} {} in {} to {}", c.kind.noun(), c.name, ws.resources[c.res].name, c.new)
                    } else {
                        format!("Give the {} {} in {} the ID {}", c.kind.noun(), c.name, ws.resources[c.res].name, c.new)
                    },
                    detail: format!(
                        "Because {}. {}Every file is backed up next to it first.",
                        c.reason,
                        if c.kind == fixes::IdKind::Kit {
                            "Cars find kits by name, so they need no change. "
                        } else if c.kind == fixes::IdKind::Siren && c.old == "0" {
                            "Cars set to no siren keep that setting. "
                        } else {
                            "This resource's cars that use it are changed to match. "
                        }
                    ),
                    preview: Some(c.preview.clone()),
                    change: Change::Ids(c),
                },
                Err((what, why)) => Row { on: false, kind: Kind::Ids, title: format!("Can't change the {what}"), detail: format!("Because {why}."), preview: None, change: Change::Blocked },
            })
            .collect();
        let mut rows: Vec<Row> = rows;
        let pairs = chosen.iter().filter(|c| c.level != garagekit_meta::checks::Level::Info).flat_map(|c| fixes::clash_pairs(c));
        rows.extend(copy_rows(data, fixes::copy_skips(ws, pairs)));
        let title = if which.len() == 1 { "Fix this clash".to_string() } else { "Fix clashes between your resources".to_string() };
        Review { data: Arc::clone(data), title, rows, step: Step::Choose }
    }

    /// The folders the user chose to stop counting.
    pub fn skips(&self) -> Vec<std::path::PathBuf> {
        if matches!(&self.step, Step::Done(results) if results.iter().any(|(ok, _)| !ok)) {
            return vec![];
        }
        self.rows.iter().filter(|r| r.on).filter_map(|r| if let Change::Skip(p, _) = &r.change { Some(p.clone()) } else { None }).collect()
    }

    /// How many fixes can be made for a car, without reading any file (for its button).
    pub fn count(data: &Loaded, i: usize) -> usize {
        let fixes = data.issues[i].iter().filter(|x| x.fix.is_some()).count();
        let sounds = data.sound(i).map(|s| s.issues.iter().filter(|f| f.suggested_sound.is_some()).count().min(1)).unwrap_or(0);
        fixes + sounds
    }

    /// What happened to each change, once applied.
    #[cfg(test)]
    pub fn results(&self) -> Option<&[(bool, String)]> {
        match &self.step {
            Step::Done(r) => Some(r),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn preparing(&self) -> bool {
        matches!(self.step, Step::Preparing(_))
    }

    pub fn running(&self) -> bool {
        matches!(self.step, Step::Running(_))
    }

    fn start(&mut self, ctx: &egui::Context) {
        let chosen: Vec<Change> = self.rows.iter().filter(|r| r.on && !matches!(r.change, Change::Blocked)).map(|r| r.change.clone()).collect();
        let (tx, rx) = channel();
        let (data, ctx) = (Arc::clone(&self.data), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(apply(&data, chosen));
            ctx.request_repaint();
        });
        self.step = Step::Running(rx);
    }

    /// Draws the review as a modal window.
    pub fn show(&mut self, ctx: &egui::Context) -> Outcome {
        if let Step::Preparing(rx) = &self.step {
            match rx.try_recv() {
                Ok((title, rows)) => {
                    self.title = title;
                    self.rows = rows;
                    self.step = Step::Choose;
                }
                Err(TryRecvError::Disconnected) => self.step = Step::Done(vec![(false, "Could not prepare this review. No files were changed.".into())]),
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Step::Running(rx) = &self.step {
            match rx.try_recv() {
                Ok(results) => self.step = Step::Done(results),
                Err(TryRecvError::Disconnected) => self.step = Step::Done(vec![(false, "Fixing stopped unexpectedly. Check the latest RESTORE.txt in .garagekit-recovery before retrying.".into())]),
                Err(TryRecvError::Empty) => {}
            }
        }
        let p = theme::pal();
        let mut outcome = Outcome::Open;
        let mut start = false;
        // A compact progress dialog must not constrain the review or receipt.
        let id = egui::Id::unique(("fix_review", std::mem::discriminant(&self.step)));
        let modal = egui::Modal::new(id).show(ctx, |ui| {
            let width = (ctx.content_rect().width() - 80.0).clamp(320.0, 640.0);
            ui.set_width(width);
            ui.label(RichText::new(icons::label(icons::FIX, &self.title)).font(theme::semibold(18.0)).color(p.text));
            ui.add_space(4.0);
            let max_h = (ctx.content_rect().height() - 260.0).max(120.0);
            match &self.step {
                Step::Preparing(_) => {
                    ui.horizontal(|ui| { ui.spinner(); ui.label("Checking files and preparing the review…"); });
                    if ui.button("Cancel").clicked() { outcome = Outcome::Cancelled; }
                }
                Step::Choose => {
                    ui.label(theme::muted("Tick the changes to apply together. GarageKit backs up originals first. If a write fails, it tries to undo the group and flags anything that needs recovery."));
                    if self.rows.is_empty() {
                        ui.add_space(6.0);
                        ui.label("There is nothing left that GarageKit can fix here. Reload the folder if you changed files.");
                    }
                    ui.add_space(8.0);
                    let mut picked_sound = None;
                    egui::ScrollArea::vertical().min_scrolled_height(max_h.min(320.0)).max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                        for (k, row) in self.rows.iter_mut().enumerate() {
                            let blocked = matches!(row.change, Change::Blocked);
                            let fill = if row.on { p.selection } else { egui::Color32::TRANSPARENT };
                            egui::Frame::new().fill(fill).stroke(egui::Stroke::new(1.0, p.border)).corner_radius(theme::widget_radius()).inner_margin(10).show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if ui.add_enabled(!blocked, egui::Checkbox::new(&mut row.on, RichText::new(&row.title).font(theme::semibold(13.5)).color(p.text))).changed() && row.on && row.kind == Kind::Sound {
                                    picked_sound = Some(k);
                                }
                                ui.indent(("fix_row", k), |ui| {
                                    ui.label(RichText::new(&row.detail).color(if blocked { p.bad } else { p.muted }));
                                    if let Some(lines) = &row.preview {
                                        egui::CollapsingHeader::new("Show the lines").id_salt(("fix_preview", k)).default_open(true).show(ui, |ui| {
                                            let mut text = lines.as_str();
                                            ui.add(egui::TextEdit::multiline(&mut text).code_editor().desired_rows(1).desired_width(f32::INFINITY));
                                        });
                                    }
                                });
                            });
                            ui.add_space(6.0);
                        }
                    });
                    if let Some(k) = picked_sound {
                        self.rows.iter_mut().enumerate().filter(|(j, r)| *j != k && r.kind == Kind::Sound).for_each(|(_, r)| r.on = false);
                    }
                    let n = self.rows.iter().filter(|r| r.on).count();
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        if self.rows.len() > 1 {
                            if ui.button("Tick all").clicked() {
                                let mut sound = false;
                                for r in self.rows.iter_mut().filter(|r| !matches!(r.change, Change::Blocked)) {
                                    // One engine sound per car: the first.
                                    r.on = r.kind != Kind::Sound || !std::mem::replace(&mut sound, true);
                                }
                            }
                            if ui.button("Untick all").clicked() {
                                self.rows.iter_mut().for_each(|r| r.on = false);
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let label = icons::label(icons::FIX, &format!("Apply {n} fix{}", if n == 1 { "" } else { "es" }));
                            let apply = if n > 0 {
                                theme::accent_button(ui, &label)
                            } else {
                                ui.add_enabled(false, egui::Button::new(label)).on_disabled_hover_text("Tick at least one fix")
                            };
                            if apply.clicked() {
                                start = true;
                            }
                            if ui.button("Cancel").clicked() {
                                outcome = Outcome::Cancelled;
                            }
                        });
                    });
                }
                Step::Running(_) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Fixing… Large liveries take a few seconds each.");
                    });
                }
                Step::Done(results) => {
                    egui::ScrollArea::vertical().max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
                        for (ok, line) in results {
                            let (g, c) = if *ok { (icons::OK, p.good) } else { (icons::ERROR, p.bad) };
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(g).color(c));
                                ui.add(egui::Label::new(line.as_str()).wrap());
                            });
                        }
                    });
                    ui.add_space(6.0);
                    if results.iter().all(|(ok, _)| *ok) {
                        ui.label(theme::muted("Restart the resource to load the changes. GarageKit scans again when you close this."));
                    } else {
                        ui.label(theme::muted("Check the message above before trying again. Close to reload the folder."));
                    }
                    ui.add_space(6.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::accent_button(ui, "Close").clicked() {
                            outcome = Outcome::Applied;
                        }
                    });
                }
            }
        });
        // Escape or a click outside: cancel while choosing; wait while fixing; close when done.
        if modal.should_close() {
            match self.step {
                Step::Preparing(_) | Step::Choose => outcome = Outcome::Cancelled,
                Step::Done(_) => outcome = Outcome::Applied,
                Step::Running(_) => {}
            }
        }
        if start {
            self.start(ctx);
        }
        outcome
    }
}

/// Stage all requested edits and commit once. Scan exclusions also wait for success.
fn apply(data: &Loaded, chosen: Vec<Change>) -> Vec<(bool, String)> {
    match try_apply(data, chosen) {
        Ok(lines) => lines.into_iter().map(|s| (true, s)).collect(),
        Err(e) => vec![(false, format!("Could not apply the selected fixes. {e}"))],
    }
}

fn try_apply(data: &Loaded, chosen: Vec<Change>) -> std::io::Result<Vec<String>> {
    let ws = &data.ws;
    let mut batch = fixes::repair_batch(&ws.root);
    let mut out = vec![];
    let mut manifests: BTreeMap<usize, (fixes::ManifestEdit, usize)> = BTreeMap::new();
    let mut ids = vec![];
    let mut resources = std::collections::BTreeSet::new();
    for c in chosen {
        match c {
            Change::Manifest { res, edit, count } => {
                resources.insert(res);
                if let Some((earlier, total)) = manifests.get_mut(&res) {
                    if earlier.path != edit.path || earlier.original != edit.original || edit.original.is_none() {
                        return Err(std::io::Error::other("Manifest previews disagree. Reload and review the files again."));
                    }
                    earlier.added.push_str(&edit.added);
                    *total += count;
                } else {
                    manifests.insert(res, (edit, count));
                }
            }
            Change::Livery(f) => {
                let ri = ws.resources.iter().position(|r| r.root == f.resource_root).ok_or_else(|| std::io::Error::other("The livery resource is no longer available."))?;
                resources.insert(ri);
                let (old, new, _) = fixes::prepare_livery(&mut batch, &f)?;
                out.push(format!("Shrank {} from {} MiB to {} MiB.", f.path.display(), old >> 20, new >> 20));
            }
            Change::Sound { car, sound } => {
                let result = fixes::prepare_sound(&mut batch, ws, car, &sound)?;
                resources.insert(ws.vehicles[car].res);
                out.push(format!("{} now uses the engine sound {sound} in {}.", ws.nice_name(&ws.vehicles[car]), result.file.display()));
            }
            Change::Ids(c) => {
                resources.insert(c.res);
                let what = if c.kind.is_name() { "name" } else { "ID" };
                out.push(format!("The {} {} in {} now has the {what} {} (was {}).", c.kind.noun(), c.name, ws.resources[c.res].name, c.new, c.old));
                ids.push(c);
            }
            Change::Skip(_, what) => out.push(format!("GarageKit no longer counts {what}. Count it again from the Conflicts page.")),
            Change::Blocked => {}
        }
    }
    for (res, (edit, count)) in manifests {
        fixes::prepare_manifest(&mut batch, &edit)?;
        let r = &ws.resources[res];
        let plural = if count == 1 { "" } else { "s" };
        out.push(if edit.original.is_none() {
            format!("Created {}/fxmanifest.lua listing {count} meta file{plural}.", r.name)
        } else {
            format!("In {}, the game now reads {count} more meta file{plural}.", r.name)
        });
    }
    fixes::prepare_id_changes(&mut batch, ws, &ids)?;
    for ri in resources { ws.resources[ri].verify_current()?; }
    if !batch.is_empty() {
        batch.commit()?;
        out.push(format!("Backups and undo instructions are listed in {}", batch.receipt().display()));
    }
    Ok(out)
}

/// Every scan exclusion requires a separate explicit choice.
fn copy_rows(data: &Loaded, skips: Vec<fixes::CopySkip>) -> Vec<Row> {
    let ws = &data.ws;
    skips
        .into_iter()
        .map(|c| {
            let (r, o) = (&ws.resources[c.res], &ws.resources[c.of]);
            let (here, there) = (fixes::where_in(ws, c.res), fixes::where_in(ws, c.of));
            let (title, detail) = if c.same_name {
                (
                    format!("Stop counting the copy of {} in {here}", r.name),
                    format!(
                        "{} Tick this only if your server starts {there} instead of {here}. GarageKit leaves {here} out of its checks. No files change.",
                        if c.identical { "Both folders have matching file lists and contents." } else { c.difference.as_deref().unwrap_or("The contents could not be confirmed identical.") }
                    ),
                )
            } else {
                (
                    format!("Stop counting {} ({here})", r.name),
                    format!(
                        "All {} stream filenames also appear in {} ({there}). Their contents may differ. Tick this only if your server doesn't start {}. No files change.",
                        c.files, o.name, r.name
                    ),
                )
            };
            Row { on: false, kind: Kind::Copies, title, detail, preview: None, change: Change::Skip(r.root.clone(), here) }
        })
        .collect()
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use garagekit_meta::workspace::Workspace;
    use std::fs;

    #[test]
    fn mixed_review_is_bound_to_approved_bytes_and_commits_together() {
        for stale in ["vehicles.meta", "fxmanifest.lua", ""] {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            let manifest = root.join("fxmanifest.lua");
            let car = root.join("vehicles.meta");
            let xml = "<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>car</modelName><audioNameHash>OLD</audioNameHash></Item></InitDatas></CVehicleModelInfo__InitDataList>";
            fs::write(&manifest, "fx_version 'cerulean'\n").unwrap();
            fs::write(&car, xml).unwrap();
            let data = Loaded::new(Workspace::load(root));
            let edit = fixes::manifest_edit(&data.ws.resources[0], &[0]).unwrap();
            if !stale.is_empty() {
                fs::write(root.join(stale), "external save").unwrap();
            }
            let before = (fs::read(&manifest).unwrap(), fs::read(&car).unwrap());
            let results = apply(&data, vec![
                Change::Manifest { res: 0, edit, count: 1 },
                Change::Sound { car: 0, sound: "FUTO".into() },
            ]);
            if stale.is_empty() {
                assert!(results.iter().all(|(ok, _)| *ok), "{results:?}");
                assert!(fs::read_to_string(&manifest).unwrap().contains("VEHICLE_METADATA_FILE"));
                assert!(fs::read_to_string(&car).unwrap().contains(">FUTO<"));
                let receipt = fs::read_dir(root.join(".garagekit-recovery")).unwrap().next().unwrap().unwrap().path().join("RESTORE.txt");
                let guide = fs::read_to_string(receipt).unwrap();
                assert!(guide.contains("vehicles.meta") && guide.contains("fxmanifest.lua") && guide.contains("All 2 files were saved"));
            } else {
                assert!(results.iter().all(|(ok, _)| !*ok), "{results:?}");
                assert_eq!((fs::read(&manifest).unwrap(), fs::read(&car).unwrap()), before);
                assert_eq!(fs::read_dir(root).unwrap().count(), 2);
            }
        }
    }
}
