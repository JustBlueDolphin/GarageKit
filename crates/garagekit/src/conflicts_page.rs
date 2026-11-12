//! Server-wide findings over the loader's scan, with virtualized lists and source links.

use crate::theme;
use eframe::egui::{self, RichText, Ui};
use garagekit_meta::checks::Level;
use garagekit_meta::conflicts::{Conflict, ConflictKind, Place};
use garagekit_meta::workspace::{Vehicle, Workspace};

use ConflictKind::*;

const GROUPS: &[(ConflictKind, &str, &str)] = &[
    (
        AudioLimit,
        "Add-on audio limit",
        "FiveM loads only about 175 add-on audio files of each kind; past that, engine and siren sounds go silent or play the wrong sound. Packs can merge sound resources.",
    ),
    (
        ModKitId,
        "Mod kit IDs",
        "Different kits sharing an ID can give cars the wrong tuning parts or hide their tuning options.",
    ),
    (
        SirenId,
        "Siren IDs",
        "Different sirens sharing an ID can make emergency lights flash another car's pattern.",
    ),
    (
        LightId,
        "Light IDs",
        "Different lights sharing an ID can give headlights and tail lights the wrong settings.",
    ),
    (ModKitName, "Kit names", "Different kits sharing a name can give cars the wrong tuning parts."),
    (
        HandlingName,
        "Handling names",
        "Different handling definitions sharing a name can change how a car drives.",
    ),
    (SpawnName, "Spawn names", "Cars sharing a spawn name can replace one another when loaded."),
    (
        StreamFile,
        "Stream files",
        "Files sharing a stream name can replace another resource's model or textures.",
    ),
    (
        SharedModPart,
        "Shared mod parts",
        "A tuning part used by several kits may fit the wrong car; intentional sharing can be fine.",
    ),
    (
        ModPartFile,
        "Mod part files",
        "A tuning part without a matching model in this folder may be invisible in game.",
    ),
    (
        MissingModKit,
        "Missing mod kits",
        "A kit absent from this folder may leave tuning unavailable unless the game or another resource supplies it.",
    ),
    (
        ModKitRange,
        "Mod kit ID limits",
        "An unsupported kit ID can stop a car's tuning options from working.",
    ),
    (
        MissingSiren,
        "Missing sirens",
        "A siren setting absent from this folder may leave emergency lights missing or incorrect.",
    ),
    (
        SirenRange,
        "Siren ID limits",
        "A siren ID outside the supported range can cause missing or incorrect emergency lights.",
    ),
    (
        MissingLight,
        "Missing lights",
        "A light setting absent from this folder may leave lights missing or incorrect.",
    ),
    (
        LightRange,
        "Light ID limits",
        "A light ID outside the supported range can cause missing or incorrect lights.",
    ),
    (
        TxdParent,
        "Texture parents",
        "Conflicting texture parents can make a car use the wrong shared textures.",
    ),
    (
        VariationName,
        "Car variations",
        "Different variations for one car can change its colours, lights or available tuning kits.",
    ),
];

#[derive(Default)]
pub struct ConflictsPage {
    search: String,
    show_info: bool,
    kind: Option<ConflictKind>,
    selected: Option<usize>,
    /// Clashes the user asked to fix (indices into the conflicts), for the app to open a review.
    pub fix: Option<Vec<usize>>,
    /// Clashes with at least one change GarageKit can make, worked out once per scan (it reads
    /// files), keyed by the scan's conflict list.
    fixable: Option<((usize, usize), Vec<usize>)>,
    /// Resource folders GarageKit doesn't count (set by the app), and one to count again.
    pub skipped: Vec<std::path::PathBuf>,
    pub unskip: Option<std::path::PathBuf>,
    /// The user asked to merge sounds on the Packs page.
    pub open_packs: bool,
}

impl ConflictsPage {
    /// Returns the index into `ws.vehicles` of a car clicked in a finding's sources.
    pub fn show(&mut self, ui: &mut Ui, ws: &Workspace, conflicts: &[Conflict], advanced: bool) -> Option<usize> {
        let mut open_car = None;
        let p = theme::pal();
        let key = (conflicts.as_ptr() as usize, conflicts.len());
        if self.fixable.as_ref().is_none_or(|(k, _)| *k != key) {
            use garagekit_meta::fixes::{clash_pairs, copy_skips, id_fix_kind, plan_id_changes};
            let can = |c: &Conflict| {
                (id_fix_kind(c).is_some() && plan_id_changes(ws, &[c]).iter().any(Result::is_ok)) || (c.level != Level::Info && !copy_skips(ws, clash_pairs(c)).is_empty())
            };
            self.fixable = Some((key, (0..conflicts.len()).filter(|&i| can(&conflicts[i])).collect()));
        }
        let fixable = self.fixable.as_ref().map(|(_, f)| f.clone()).unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Conflicts between your resources").font(theme::semibold(if ui.available_width() > 700.0 { 26.0 } else { 22.0 })).color(p.text));
            if !fixable.is_empty() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = crate::icons::label(crate::icons::FIX, &format!("Fix {} clash{}…", crate::thousands(fixable.len() as u64), if fixable.len() == 1 { "" } else { "es" }));
                    if theme::accent_button(ui, &label).on_hover_text("New IDs or names for clashing kits, sirens, lights and handlings, and copies GarageKit can stop counting. You see every change and pick which to make.").clicked() {
                        self.fix = Some(fixable.clone());
                    }
                });
            }
        });
        ui.label(theme::muted("Review clashes and see which resources and cars are affected."));
        if !self.skipped.is_empty() {
            egui::CollapsingHeader::new(format!("Not counted: {} cop{}", self.skipped.len(), if self.skipped.len() == 1 { "y" } else { "ies" })).id_salt("skipped").show(ui, |ui| {
                ui.label(theme::muted("GarageKit leaves these folders out of every check. Their files are untouched."));
                for path in &self.skipped {
                    ui.horizontal(|ui| {
                        if ui.button(crate::icons::label(crate::icons::RELOAD, "Count again")).clicked() {
                            self.unskip = Some(path.clone());
                        }
                        ui.add(egui::Label::new(theme::tech(path.strip_prefix(&ws.root).unwrap_or(path).to_string_lossy().replace('\\', "/"))).truncate());
                    });
                }
            });
        }
        ui.add_space(10.0);
        ui.add(egui::TextEdit::singleline(&mut self.search).hint_text(crate::icons::label(crate::icons::SEARCH, "Filter by name, ID or resource")).desired_width(ui.available_width()));
        theme::toggle_labeled(ui, &mut self.show_info, "Show info");

        let query = self.search.trim();
        let mut groups: [Vec<usize>; GROUPS.len()] = std::array::from_fn(|_| Vec::new());
        for (i, c) in conflicts.iter().enumerate() {
            if (!self.show_info && c.level == Level::Info) || !matches_query(c, ws, query) { continue; }
            if let Some(g) = GROUPS.iter().position(|g| g.0 == c.kind) { groups[g].push(i); }
        }
        let count: usize = groups.iter().map(Vec::len).sum();
        ui.horizontal_wrapped(|ui| {
            if theme::chip(ui, self.kind.is_none(), &format!("All {}", crate::thousands(count as u64))).clicked() { self.kind = None; }
            for ((kind, title, _), indices) in GROUPS.iter().zip(&groups) {
                if !indices.is_empty() && theme::chip(ui, self.kind == Some(*kind), &format!("{} {}", title, crate::thousands(indices.len() as u64))).clicked() { self.kind = Some(*kind); }
            }
        });
        if count == 0 {
            if query.is_empty() && self.kind.is_none() && !conflicts.iter().any(|c| c.level != Level::Info) {
                ui.label(RichText::new("No clashes between your resources").strong());
                ui.label(theme::muted("Your resources have no clashes to review."));
            } else {
                ui.label("No conflicts match these filters.");
            }
        }
        egui::ScrollArea::vertical().id_salt("conflict_groups").auto_shrink(false).show(ui, |ui| {
            for ((kind, title, explanation), indices) in GROUPS.iter().zip(&groups) {
                if indices.is_empty() || self.kind.is_some_and(|k| k != *kind) { continue; }
                theme::card(ui, |ui| {
                    egui::CollapsingHeader::new(format!("{title} ({})", crate::thousands(indices.len() as u64)))
                        .id_salt(kind).default_open(indices.len() <= 20).show(ui, |ui| {
                            if *kind == AudioLimit {
                                for &i in indices {
                                    let c = &conflicts[i];
                                    if let Some(n) = c.key.split_whitespace().next().and_then(|s| s.parse::<usize>().ok()) {
                                        let limit = garagekit_meta::conflicts::AUDIO_FILE_LIMIT as usize;
                                        ui.label(format!("{} of about {} add-on sound files", crate::thousands(n as u64), crate::thousands(limit as u64)));
                                        let color = crate::level_style(c.level).1;
                                        theme::stacked_bar(ui, ui.available_width(), &[(n.min(limit) as f32, color), (limit.saturating_sub(n) as f32, theme::pal().input_hover)]);
                                    }
                                }
                            }
                            ui.label(theme::muted(*explanation));
                            if *kind == AudioLimit && ui.button(crate::icons::label(crate::icons::NAV_PACKS, "Merge sounds in Packs")).on_hover_text("Packs combines your sound resources' audio files into one of each kind").clicked() {
                                self.open_packs = true;
                            }
                            egui::ScrollArea::vertical().id_salt((kind, "findings")).max_height(240.0)
                                .show_rows(ui, 28.0, indices.len(), |ui, rows| {
                                    for row in rows {
                                        let i = indices[row];
                                        let c = &conflicts[i];
                                        // The finding text is the plain-language explanation; the key is technical.
                                        let sentence = c.text.split_once(". ").map_or(c.text.as_str(), |(first, _)| first);
                                        let resource = c.places.first().map(|p| ws.resources[p.res].name.as_str()).unwrap_or("Resource");
                                        let label = RichText::new(format!("{sentence} - {resource}")).strong();
                                        if ui.add(egui::Button::new(label).fill(if self.selected == Some(i) { theme::pal().selection } else { egui::Color32::TRANSPARENT }).stroke(egui::Stroke::NONE).truncate().min_size(egui::vec2(ui.available_width(), 24.0))).on_hover_text(&c.text).clicked() { self.selected = Some(i); }
                                    }
                                });
                            if let Some(i) = self.selected.filter(|i| indices.contains(i)) {
                                let c = &conflicts[i];
                                ui.separator();
                                ui.horizontal(|ui| {
                                    let fix = fixable.contains(&i);
                                    let w = (ui.available_width() - if fix { 110.0 } else { 0.0 }).max(160.0);
                                    ui.add_sized([w, 0.0], egui::Label::new(RichText::new(&c.text).strong()).wrap());
                                    if fix && ui.button(crate::icons::label(crate::icons::FIX, "Fix…")).on_hover_text("Shows what would change; nothing is written until you say yes").clicked() {
                                        self.fix = Some(vec![i]);
                                    }
                                });
                                ui.label(theme::caption("Resources and cars affected"));
                                egui::ScrollArea::vertical().id_salt((kind, "places")).max_height(160.0)
                                    .show_rows(ui, 28.0, c.places.len(), |ui, rows| {
                                        for row in rows {
                                            let place = &c.places[row];
                                            ui.horizontal(|ui| {
                                                ui.label(&ws.resources[place.res].name);
                                                for (vi, car) in ws.vehicles.iter().enumerate() {
                                                    if place_is_car(ws, place, car) && ui.link(&car.model).clicked() { open_car = Some(vi); }
                                                }
                                            });
                                        }
                                    });
                                if advanced {
                                    theme::adv_card(ui, "Source details", |ui| {
                                        ui.label(theme::tech(&c.key));
                                        egui::ScrollArea::vertical().id_salt((kind, "raw_places")).max_height(140.0)
                                            .show_rows(ui, 24.0, c.places.len(), |ui, rows| {
                                                for row in rows {
                                                    let p = &c.places[row];
                                                    let line = p.line.map(|l| format!(":{l}")).unwrap_or_default();
                                                    ui.add(egui::Label::new(theme::tech(format!("{} / {}{} - {}", ws.resources[p.res].name, p.file, line, p.detail))).truncate());
                                                }
                                            });
                                    });
                                }
                            }
                        });
                });
            }
        });
        open_car
    }

}

fn contains(text: &str, query: &str) -> bool {
    query.is_empty() || text.as_bytes().windows(query.len()).any(|w| w.eq_ignore_ascii_case(query.as_bytes()))
}

fn matches_query(c: &Conflict, ws: &Workspace, query: &str) -> bool {
    contains(&c.key, query)
        || contains(&c.text, query)
        || c.places.iter().any(|p| {
            contains(&ws.resources[p.res].name, query)
                || contains(&ws.resources[p.res].category, query)
                || contains(&p.file, query)
                || contains(&p.detail, query)
        })
}

/// Resolve exact joined metadata/file references, rather than guessing from a resource
/// name (a pack can contain many cars). A shared kit or handling can link several cars.
fn place_is_car(ws: &Workspace, place: &Place, car: &Vehicle) -> bool {
    let meta_line = |r: garagekit_meta::workspace::MetaRef, line: u32| {
        r.res == place.res && ws.resources[r.res].metas[r.meta].rel == place.file && place.line == Some(line)
    };
    let entry = &ws.resources[car.entry.res].metas[car.entry.meta].data.vehicles[car.entry.idx];
    if meta_line(car.entry, entry.line) && place.detail.eq_ignore_ascii_case(&car.model) {
        return true;
    }
    if let Some(r) = car.variation {
        let v = &ws.resources[r.res].metas[r.meta].data.variations[r.idx];
        if meta_line(r, v.line) && place.detail.eq_ignore_ascii_case(&format!("car {}", v.model_name)) {
            return true;
        }
    }
    if let Some(r) = car.handling {
        let h = &ws.resources[r.res].metas[r.meta].data.handling[r.idx];
        if meta_line(r, h.line) && place.detail.eq_ignore_ascii_case(&h.handling_name) {
            return true;
        }
    }
    for link in &car.kits {
        if let Some(r) = link.kit {
            if r.res != place.res || ws.resources[r.res].metas[r.meta].rel != place.file {
                continue;
            }
            let kit = &ws.resources[r.res].metas[r.meta].data.kits[r.idx];
            let kit_detail = format!("kit {} (id {})", kit.kit_name, kit.id_raw.as_deref().unwrap_or("missing"));
            if (meta_line(r, kit.line) && place.detail.eq_ignore_ascii_case(&kit_detail))
                || (place.detail.eq_ignore_ascii_case(&kit.kit_name) && kit.mods.iter().any(|m| meta_line(r, m.line)))
            {
                return true;
            }
        }
    }
    [car.files.yft, car.files.yft_hi, car.files.ytd, car.files.ytd_hi]
        .into_iter()
        .chain(car.mods.iter().map(|m| m.file))
        .flatten()
        .any(|f| f.res == place.res && ws.resources[f.res].files[f.file].rel == place.file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::Queryable};
    use garagekit_meta::conflicts;

    struct State {
        page: ConflictsPage,
        ws: Workspace,
        conflicts: Vec<Conflict>,
        opened: Option<usize>,
        _dir: tempfile::TempDir,
    }

    fn harness() -> Harness<'static, State> {
        harness_with_count(0)
    }

    fn harness_with_count(count: usize) -> Harness<'static, State> {
        let dir = tempfile::tempdir().unwrap();
        for (resource, car, kit) in [("first_pack", "alpha", "alpha_kit"), ("second_pack", "beta", "beta_kit")] {
            let root = dir.path().join(resource);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta5'\nfiles {'vehicles.meta', 'carcols.meta', 'carvariations.meta'}\ndata_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'\ndata_file 'CARCOLS_FILE' 'carcols.meta'\ndata_file 'VEHICLE_VARIATION_FILE' 'carvariations.meta'").unwrap();
            std::fs::write(
                root.join("vehicles.meta"),
                format!("<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>{car}</modelName></Item></InitDatas></CVehicleModelInfo__InitDataList>"),
            )
            .unwrap();
            std::fs::write(root.join("carvariations.meta"), format!("<CVehicleModelInfoVariation><variationData><Item><modelName>{car}</modelName><kits><Item>{kit}</Item></kits></Item></variationData></CVehicleModelInfoVariation>")).unwrap();
            // Distinct kit names share 901 (Error); the identical kit is Info.
            std::fs::write(root.join("carcols.meta"), format!("<CVehicleModelInfoVarGlobal><Kits>\n<Item><kitName>{kit}</kitName><id value=\"901\"/></Item>\n<Item><kitName>identical_kit</kitName><id value=\"902\"/></Item>\n</Kits></CVehicleModelInfoVarGlobal>")).unwrap();
        }
        let ws = Workspace::load(dir.path());
        let mut conflicts = conflicts::scan(&ws);
        assert!(conflicts.iter().any(|c| c.kind == ModKitId && c.level == Level::Error));
        assert!(conflicts.iter().any(|c| c.key == "identical_kit" && c.level == Level::Info));
        if count > 0 {
            let template = conflicts.iter().find(|c| c.kind == ModKitId).unwrap().clone();
            conflicts = (0..count)
                .map(|i| Conflict {
                    key: format!("finding_{i}"),
                    ..template.clone()
                })
                .collect();
        }
        Harness::builder()
            .with_size(egui::vec2(1200.0, 1000.0))
            .with_context_setup(theme::install)
            .build_ui_state(
                |ui, state: &mut State| {
                    state.opened = state.page.show(ui, &state.ws, &state.conflicts, false);
                },
                State {
                    page: ConflictsPage::default(),
                    ws,
                    conflicts,
                    opened: None,
                    _dir: dir,
                },
            )
    }

    fn visible(h: &Harness<'_, State>, text: &str) -> bool {
        h.query_all_by_label(text).next().is_some()
    }

    #[test]
    fn filter_and_info_toggle() {
        let mut h = harness();
        h.run_steps(4);
        assert!(!h.state().page.show_info);
        h.get_by_label("Show info").click();
        h.run_steps(4);
        assert!(h.state().page.show_info);
        h.state_mut().page.search = "nothing_matches".into();
        h.run_steps(4);
        assert!(visible(&h, "No conflicts match these filters."));
        h.state_mut().page.search = "FIRST_PACK".into();
        h.run_steps(4);
        assert!(!visible(&h, "No conflicts match these filters."));
    }

    #[test]
    fn large_groups_start_collapsed_and_virtualize_when_opened() {
        let mut h = harness_with_count(7706);
        h.run_steps(4);
        h.get_by_label("Mod kit IDs (7,706)").click();
        h.run_steps(8);
        let rows = h.query_all_by(|n| n.label().is_some_and(|s| s.starts_with("Different kits use the same numeric ID"))).count();
        assert!(rows > 0 && rows < 30, "only viewport rows should create widgets, got {rows}");
    }

    #[test]
    fn sources_link_to_the_exact_car() {
        let mut h = harness();
        let i = h.state().conflicts.iter().position(|c| c.kind == ModKitId && c.level == Level::Error).unwrap();
        h.state_mut().page.selected = Some(i);
        h.run_steps(4);
        assert!(visible(&h, "alpha"));
        assert!(visible(&h, "beta"));
        h.get_by_label("alpha").click();
        h.step();
        let opened = h.state().opened.unwrap();
        assert_eq!(h.state().ws.vehicles[opened].model, "alpha");
    }
}
