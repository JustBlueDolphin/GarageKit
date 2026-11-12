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
}

impl ConflictsPage {
    /// Returns the index into `ws.vehicles` of a car clicked in a finding's sources.
    pub fn show(&mut self, ui: &mut Ui, ws: &Workspace, conflicts: &[Conflict], _advanced: bool) -> Option<usize> {
        let mut open_car = None;
        theme::card(ui, |ui| {
            theme::section(ui, None, "Conflicts across resources");
            ui.label(theme::muted(
                "Select a finding to see every source. All discovered resources are included, even metas not registered in a manifest.",
            ));
            ui.label(theme::caption("Filter by name, ID or resource"));
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("Filter conflicts")
                    .desired_width(f32::INFINITY),
            );
            ui.horizontal_wrapped(|ui| {
                theme::toggle_labeled(ui, &mut self.show_info, "Show info");
                ui.label(theme::muted(
                    "Info includes identical copies and references that may be supplied outside this folder.",
                ));
            });
            ui.horizontal_wrapped(|ui| {
                let mut all = self.kind.is_none();
                if theme::segmented(ui, &mut all, &[(true, "All kinds"), (false, "One kind")]) {
                    self.kind = if all { None } else { Some(ModKitId) };
                }
                if let Some(kind) = &mut self.kind {
                    egui::ComboBox::from_id_salt("conflict_kind").selected_text(group(*kind).0).show_ui(ui, |ui| {
                        for &(k, title, _) in GROUPS {
                            ui.selectable_value(kind, k, title);
                        }
                    });
                }
            });
        });
        ui.add_space(10.0);

        // Only indices are collected by this cheap filter. No cloned findings, source
        // strings or scan work; widget creation is bounded by the visible rows.
        let query = self.search.trim();
        let mut groups: [Vec<usize>; GROUPS.len()] = std::array::from_fn(|_| Vec::new());
        let mut hidden_info = 0;
        for (i, c) in conflicts.iter().enumerate() {
            if !self.show_info && c.level == Level::Info {
                hidden_info += 1;
                continue;
            }
            if self.kind.is_some_and(|k| k != c.kind) || !matches_query(c, ws, query) {
                continue;
            }
            if let Some(g) = GROUPS.iter().position(|g| g.0 == c.kind) {
                groups[g].push(i);
            }
        }
        let count: usize = groups.iter().map(Vec::len).sum();
        ui.label(theme::muted(format!("{count} findings shown; {hidden_info} info findings hidden")));
        if count == 0 {
            ui.label("No conflicts match these filters.");
        }
        egui::ScrollArea::vertical().id_salt("conflict_groups").auto_shrink(false).show(ui, |ui| {
            for ((kind, title, explanation), indices) in GROUPS.iter().zip(&groups) {
                if indices.is_empty() {
                    continue;
                }
                theme::card(ui, |ui| {
                    egui::CollapsingHeader::new(format!("{title} ({})", indices.len()))
                        .id_salt(kind)
                        .default_open(indices.len() <= 20)
                        .show(ui, |ui| {
                            ui.label(theme::muted(*explanation));
                            egui::ScrollArea::vertical()
                                .id_salt((kind, "findings"))
                                .max_height(240.0)
                                .show_rows(ui, 28.0, indices.len(), |ui, rows| {
                                    for row in rows {
                                        let i = indices[row];
                                        let c = &conflicts[i];
                                        ui.horizontal(|ui| {
                                            theme::badge(ui, level_name(c.level), crate::level_style(c.level).1);
                                            if ui.selectable_label(self.selected == Some(i), &c.key).clicked() {
                                                self.selected = Some(i);
                                            }
                                            ui.add(egui::Label::new(theme::muted(&c.text)).truncate()).on_hover_text(&c.text);
                                        });
                                    }
                                });
                            if let Some(i) = self.selected.filter(|i| indices.contains(i)) {
                                let c = &conflicts[i];
                                ui.separator();
                                ui.label(RichText::new(&c.key).strong().color(theme::pal().text));
                                ui.label(&c.text);
                                ui.label(theme::caption("Every source (click a car to open it)"));
                                egui::ScrollArea::vertical()
                                    .id_salt((kind, "places"))
                                    .max_height(240.0)
                                    .show_rows(ui, 28.0, c.places.len(), |ui, rows| {
                                        for row in rows {
                                            let place = &c.places[row];
                                            ui.horizontal(|ui| {
                                                let resource = &ws.resources[place.res];
                                                let line = place.line.map(|l| format!(":{l}")).unwrap_or_default();
                                                let label = format!("{} / {}{} — {}", resource.name, place.file, line, place.detail);
                                                for (vi, car) in ws.vehicles.iter().enumerate() {
                                                    if place_is_car(ws, place, car) && ui.link(&car.model).clicked() {
                                                        open_car = Some(vi);
                                                    }
                                                }
                                                ui.add(egui::Label::new(&label).truncate())
                                                    .on_hover_text(format!("{}\n{label}", resource.root.display()));
                                            });
                                        }
                                    });
                            }
                        });
                });
                ui.add_space(8.0);
            }
        });
        open_car
    }
}

fn group(kind: ConflictKind) -> (&'static str, &'static str) {
    GROUPS.iter().find(|g| g.0 == kind).map(|g| (g.1, g.2)).unwrap_or(("Other", ""))
}

fn level_name(level: Level) -> &'static str {
    match level {
        Level::Error => "Error",
        Level::Warning => "Warning",
        Level::Info => "Info",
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
                    state.opened = state.page.show(ui, &state.ws, &state.conflicts);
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
    fn info_hidden_until_toggled() {
        let mut h = harness();
        h.run_steps(4);
        assert!(visible(&h, "901"));
        assert!(!visible(&h, "identical_kit"));
        h.get_by_label("Show info").click();
        h.run_steps(5);
        assert!(h.state().page.show_info);
        assert!(visible(&h, "901"));
        assert!(visible(&h, "identical_kit"));
    }

    #[test]
    fn filter_matches_ids_names_and_resources() {
        let mut h = harness();
        h.get_by_label("Show info").click();
        h.run_steps(5);
        let input = h.get_by(|n| n.placeholder() == Some("Filter conflicts"));
        input.focus();
        input.type_text("identical_kit");
        h.run_steps(4);
        assert!(visible(&h, "identical_kit"));
        assert!(!visible(&h, "901"));
        h.state_mut().page.search = "FIRST_PACK".into();
        h.run_steps(4);
        assert!(visible(&h, "901"));
        h.state_mut().page.search = "901".into();
        h.run_steps(4);
        assert!(visible(&h, "901"));
        assert!(!visible(&h, "identical_kit"));
        h.state_mut().page.search = "nothing_matches".into();
        h.run_steps(4);
        assert!(!visible(&h, "901"));
    }

    #[test]
    fn large_groups_start_collapsed_and_virtualize_when_opened() {
        let mut h = harness_with_count(7706);
        h.run_steps(4);
        assert!(!visible(&h, "finding_0"));
        h.get_by_label("Mod kit IDs (7706)").click();
        h.run_steps(8);
        assert!(visible(&h, "finding_0"));
        assert!(!visible(&h, "finding_7705"));
        let rows = h.query_all_by(|n| n.label().is_some_and(|s| s.starts_with("finding_"))).count();
        assert!(rows < 30, "only viewport rows should create widgets, got {rows}");
    }

    #[test]
    fn sources_link_to_the_exact_car() {
        let mut h = harness();
        h.get_by_label("901").click();
        h.run_steps(4);
        // Both distinct kit definitions resolve through the workspace's kit links.
        assert!(visible(&h, "alpha"));
        assert!(visible(&h, "beta"));
        h.get_by_label("alpha").click();
        h.step();
        let opened = h.state().opened.unwrap();
        assert_eq!(h.state().ws.vehicles[opened].model, "alpha");
    }
}
