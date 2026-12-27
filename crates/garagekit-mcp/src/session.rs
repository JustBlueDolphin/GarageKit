//! Per-connection GarageKit data. Clients choose resource IDs from the inventory.
//! No tool accepts a filesystem path, an arbitrary XML edit or a command.
use crate::{
    config::Config,
    tools::{Car, Conflict, Pack, Search},
};
use garagekit_meta::{
    checks::{self, Level},
    conflicts::{self, ConflictKind},
    fixes::{self, IdChange},
    pack::{self, PackSet},
    resource::Resource,
    sounds::{SoundIndex, SoundSource},
    workspace::{FileRef, Workspace},
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, path::Path, sync::OnceLock};
use uuid::Uuid;

pub(crate) type Reply = Result<Value, String>;

#[cfg(test)]
mod tests;

struct Snapshot {
    ws: Workspace,
    ids: Vec<String>,
    cars: Vec<usize>,
    audio: Vec<bool>,
    conflicts: Vec<conflicts::Conflict>,
    sounds: OnceLock<SoundIndex>,
    revision: Uuid,
}

fn has_audio(r: &Resource) -> bool {
    r.manifest.as_ref().is_some_and(|m| {
        m.data_files
            .iter()
            .any(|d| d.kind.to_ascii_uppercase().starts_with("AUDIO_"))
    })
}

fn relative(root: &Path, path: &Path) -> String {
    let name = garagekit_meta::resource::rel_path(root, path);
    if name.is_empty() { ".".into() } else { name }
}

impl Snapshot {
    fn load(root: &Path) -> Self {
        let ws = Workspace::load(root);
        let ids = ws
            .resources
            .iter()
            .map(|r| relative(root, &r.root))
            .collect();
        let mut cars = vec![0; ws.resources.len()];
        for car in &ws.vehicles {
            cars[car.res] += 1;
        }
        let audio = ws.resources.iter().map(has_audio).collect();
        let conflicts = conflicts::scan(&ws);
        Self {
            ws,
            ids,
            cars,
            audio,
            conflicts,
            sounds: OnceLock::new(),
            revision: Uuid::new_v4(),
        }
    }

    fn conflict_id(&self, i: usize) -> String {
        format!("{}-{}", self.revision.simple(), i + 1)
    }

    fn asset(&self, f: Option<FileRef>) -> Value {
        let Some(f) = f else { return Value::Null };
        let file = self.ws.file(f);
        json!({"resource": self.ids[f.res], "file": file.rel, "bytes": file.size, "escrowed": file.escrowed})
    }

    // Review IDs only authorize the input state that produced the preview. Compare
    // file inventories and metadata again before using any index for a write.
    fn same_inputs(&self, fresh: &Self) -> bool {
        self.ids == fresh.ids
            && self
                .ws
                .resources
                .iter()
                .zip(&fresh.ws.resources)
                .all(|(a, b)| {
                    a.inventory_error == b.inventory_error
                        && a.files.len() == b.files.len()
                        && a.files.iter().zip(&b.files).all(|(x, y)| {
                            x.rel == y.rel && x.stamp() == y.stamp() && x.escrowed == y.escrowed
                        })
                        && a.metas.len() == b.metas.len()
                        && a.metas
                            .iter()
                            .zip(&b.metas)
                            .all(|(x, y)| x.rel == y.rel && x.text == y.text)
                })
    }
}

enum Preview {
    Pack(Pack),
    Fix {
        index: usize,
        choices: Vec<IdChange>,
    },
}

pub(crate) struct Session {
    pub config: Config,
    data: Option<Snapshot>,
    pending: Option<(String, Preview)>,
}

fn page<T>(
    args: Search,
    rows: impl Iterator<Item = T>,
    matches: impl Fn(&T, &str) -> bool,
    render: impl Fn(T) -> Value,
) -> Reply {
    let offset = args.offset.unwrap_or(0);
    let limit = args.limit.unwrap_or(25);
    if !(1..=100).contains(&limit) {
        return Err("Use a limit between 1 and 100.".into());
    }
    let query = args.query.unwrap_or_default().trim().to_lowercase();
    let mut count = 0;
    let mut items = vec![];
    for row in rows {
        if !query.is_empty() && !matches(&row, &query) {
            continue;
        }
        if count >= offset && items.len() < limit {
            items.push(render(row));
        }
        count += 1;
    }
    let end = offset.saturating_add(items.len());
    Ok(
        json!({"total": count, "offset": offset, "next_offset": (end < count).then_some(end), "items": items}),
    )
}

impl Session {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            data: None,
            pending: None,
        }
    }

    fn data(&mut self) -> &Snapshot {
        self.data
            .get_or_insert_with(|| Snapshot::load(&self.config.root))
    }

    pub fn scan(&mut self) -> Reply {
        self.pending = None;
        self.data = None;
        let permissions = json!({"build_pack": self.config.output.is_some(), "apply_fix_with_confirmation": self.config.allow_fixes});
        let data = self.data();
        let count = |level| data.conflicts.iter().filter(|c| c.level == level).count();
        Ok(json!({
            "resources": data.ws.resources.len(), "cars": data.ws.vehicles.len(),
            "escrowed_resources": data.ws.resources.iter().filter(|r| r.is_escrowed()).count(),
            "incomplete_resources": data.ws.resources.iter().filter(|r| r.inventory_error.is_some()).count(),
            "audio_resources": data.audio.iter().filter(|&&on| on).count(),
            "conflicts": {"errors":count(Level::Error), "warnings":count(Level::Warning), "info":count(Level::Info)},
            "permissions": permissions,
        }))
    }

    pub fn resources(&mut self, args: Search) -> Reply {
        let data = self.data();
        page(
            args,
            data.ws
                .resources
                .iter()
                .enumerate()
                .filter(|(i, _)| data.cars[*i] > 0 || data.audio[*i]),
            |(i, r), q| {
                data.ids[*i].to_lowercase().contains(q) || r.name.to_lowercase().contains(q)
            },
            |(i, r)| {
                json!({"id":data.ids[i], "name":r.name, "cars":data.cars[i], "audio":data.audio[i],
                "escrowed":r.is_escrowed(), "inventory_error":r.inventory_error, "bytes":r.total_bytes})
            },
        )
    }

    pub fn cars(&mut self, args: Search) -> Reply {
        let data = self.data();
        page(
            args,
            data.ws.vehicles.iter(),
            |v, q| {
                [&v.model, &data.ids[v.res]]
                    .iter()
                    .any(|s| s.to_lowercase().contains(q))
                    || v.display_name
                        .iter()
                        .chain(&v.make)
                        .any(|s| s.to_lowercase().contains(q))
            },
            |v| {
                json!({"spawn":v.model, "display_name":data.ws.nice_name(v), "make":v.make,
                "resource":data.ids[v.res], "escrowed":data.ws.resources[v.res].is_escrowed()})
            },
        )
    }

    pub fn car(&mut self, args: Car) -> Reply {
        let data = self.data();
        let ws = &data.ws;
        let mut matches = ws.vehicles.iter().enumerate().filter(|(_, v)| {
            v.model.eq_ignore_ascii_case(&args.spawn)
                && args
                    .resource
                    .as_ref()
                    .is_none_or(|id| id == &data.ids[v.res])
        });
        let (index, v) = matches
            .next()
            .ok_or("No matching car. Use list_cars to find the exact spawn and resource.")?;
        if matches.next().is_some() {
            return Err("Multiple definitions match. Specify the resource from list_cars or resolve duplicate entries.".into());
        }
        let res = &ws.resources[v.res];
        let mut issues = checks::vehicle_issues(ws, v);
        issues.extend(checks::resource_issues(res));
        let sounds = data.sounds.get_or_init(|| SoundIndex::build(ws));
        let sound = sounds.effective_sound(ws, index);
        let provider = match sound.source {
            SoundSource::Custom {
                res,
                linked_by_name,
            } => json!({
                "resource": data.ids[res], "linked_by_name": linked_by_name,
            }),
            SoundSource::BaseGameOrUnknown => Value::Null,
        };
        let audio_issues: Vec<_> = sound
            .issues
            .iter()
            .take(30)
            .map(|i| {
                json!({
                    "level":i.level, "text":i.text, "suggested_sound":i.suggested_sound
                })
            })
            .collect();
        let kits: Vec<_> = v
            .kits
            .iter()
            .take(50)
            .map(|k| {
                json!({
                    "name": k.name,
                    "id": k.kit.and_then(|m| ws.kit(m).id),
                    "resource": k.kit.map(|m| &data.ids[m.res]),
                })
            })
            .collect();
        let entry = ws.vehicle_entry(v);
        Ok(json!({
            "spawn":v.model, "display_name":ws.nice_name(v), "make":v.make, "resource":data.ids[v.res],
            "escrowed":res.is_escrowed(), "class":entry.vehicle_class, "handling":entry.handling_id,
            "handling_resource":v.handling.map(|m|&data.ids[m.res]), "kits":kits, "mod_count":v.mods.len(),
            "files":{"model":data.asset(v.files.yft), "high_model":data.asset(v.files.yft_hi),
                "textures":data.asset(v.files.ytd), "high_textures":data.asset(v.files.ytd_hi)},
            "issues":issues.iter().take(50).collect::<Vec<_>>(), "issue_count":issues.len(),
            "engine_sound":sound.name, "custom_sound_provider":provider,
            "sound_issues":audio_issues, "sound_issue_count":sound.issues.len(),
            "unreadable_audio_files":sounds.unreadable.len()
        }))
    }

    pub fn conflicts(&mut self, args: Search) -> Reply {
        let data = self.data();
        page(
            args,
            data.conflicts.iter().enumerate(),
            |(_, c), q| {
                format!("{:?} {:?} {} {}", c.kind, c.level, c.key, c.text)
                    .to_lowercase()
                    .contains(q)
                    || c.places
                        .iter()
                        .any(|p| data.ids[p.res].to_lowercase().contains(q))
            },
            |(i, c)| {
                let places: Vec<_> = c.places.iter().take(10).map(|p| {
                    json!({"resource":data.ids[p.res], "file":p.file, "line":p.line, "detail":p.detail})
                }).collect();
                json!({"conflict_id":data.conflict_id(i), "kind":c.kind,"key":c.key,"level":c.level,"text":c.text,
                    "can_preview_fix":fixes::id_fix_kind(c).is_some(),"locations":places,"location_count":c.places.len()})
            },
        )
    }

    fn remember(&mut self, preview: Preview) -> String {
        let id = Uuid::new_v4().to_string();
        self.pending = Some((id.clone(), preview));
        id
    }

    fn take_preview(&mut self, id: &str) -> Result<Preview, String> {
        if self
            .pending
            .as_ref()
            .is_none_or(|(expected, _)| expected != id)
        {
            return Err("No matching preview. Request a fresh preview on this connection.".into());
        }
        Ok(self.pending.take().unwrap().1)
    }

    fn revalidate(&mut self) -> Result<Snapshot, String> {
        self.config.check_root()?;
        let fresh = Snapshot::load(&self.config.root);
        if !self.data().same_inputs(&fresh) {
            self.data = None;
            return Err(
                "The resources changed. Scan and preview again. Nothing was written.".into(),
            );
        }
        Ok(fresh)
    }

    pub fn preview_fix(&mut self, args: Conflict) -> Reply {
        self.pending = None;
        let enabled = self.config.allow_fixes;
        let data = self.data();
        let index = (0..data.conflicts.len())
            .find(|&i| data.conflict_id(i) == args.conflict_id)
            .ok_or("Unknown or outdated conflict. Use list_conflicts again.")?;
        let c = &data.conflicts[index];
        if fixes::id_fix_kind(c).is_none() {
            return Err("There is no automatic ID or name repair for this finding.".into());
        }
        let mut choices = vec![];
        let mut skipped = vec![];
        for result in fixes::plan_id_changes(&data.ws, &[c]) {
            match result {
                Ok(edit)
                    if !data.ws.resources[edit.res].is_escrowed()
                        && edit.preview.chars().count() <= 3000 =>
                {
                    choices.push(edit)
                }
                Ok(_) => skipped.push(
                    "Escrowed or too large for the local confirmation dialog. Review in GarageKit."
                        .into(),
                ),
                Err((what, why)) => skipped.push(format!("{what} — {why}")),
            }
        }
        if choices.len() > 30 {
            return Err(
                "This conflict has over 30 proposed changes. Review it in the desktop app.".into(),
            );
        }
        let rows: Vec<_> = choices
            .iter()
            .enumerate()
            .map(|(i, edit)| {
                json!({
                    "change":i+1, "resource":data.ids[edit.res], "kind":edit.kind.noun(),
                    "name":edit.name, "old":edit.old, "new":edit.new, "preview":edit.preview
                })
            })
            .collect();
        let id = (enabled && !choices.is_empty())
            .then(|| self.remember(Preview::Fix { index, choices }));
        Ok(
            json!({"changes":rows,"blocked":skipped,"preview_id":id,"requires_local_confirmation":true}),
        )
    }

    pub fn apply_fix(
        &mut self,
        id: &str,
        change: usize,
        confirm: impl FnOnce(&str) -> bool,
    ) -> Reply {
        if !self.config.allow_fixes {
            return Err("Editing is disabled for this connection.".into());
        }
        let Preview::Fix { index, choices } = self.take_preview(id)? else {
            return Err("Expected a repair preview.".into());
        };
        let edit = change
            .checked_sub(1)
            .and_then(|i| choices.get(i))
            .ok_or("Choose one change number from the preview.")?;
        let data = self.data();
        let message = format!(
            "An MCP client wants to change {}.\n\n{}\n\n{}\n\nGarageKit will create a .bak file for each changed file. Apply this one change?",
            data.ws.resources[edit.res].root.display(),
            edit.reason,
            edit.preview
        );
        if !confirm(&message) {
            return Err("The local user declined. No files were changed.".into());
        }
        let fresh = self.revalidate()?;
        let finding = fresh
            .conflicts
            .get(index)
            .ok_or("Conflict changed. Scan and preview again.")?;
        let same = fixes::plan_id_changes(&fresh.ws, &[finding])
            .iter()
            .any(|p| p.as_ref().is_ok_and(|c| c == edit));
        if !same || fresh.ws.resources[edit.res].is_escrowed() {
            return Err("The suggested edit changed. Scan and preview again.".into());
        }
        self.data = None;
        let mut batch = fixes::repair_batch(&fresh.ws.root);
        let backups = fixes::prepare_id_changes(&mut batch, &fresh.ws, std::slice::from_ref(edit))
            .map_err(|e| e.to_string())?;
        fresh.ws.resources[edit.res]
            .verify_current()
            .map_err(|e| e.to_string())?;
        batch.commit().map_err(|e| e.to_string())?;
        let recovery = relative(&fresh.ws.root, &batch.receipt());
        let backups: Vec<_> = backups
            .iter()
            .map(|p| relative(&fresh.ws.root, p))
            .collect();
        Ok(
            json!({"applied":true,"resource":fresh.ids[edit.res],"old":edit.old,"new":edit.new,
                "backups":backups,"restore_instructions":recovery}),
        )
    }

    pub fn preview_pack(&mut self, args: Pack) -> Reply {
        self.pending = None;
        let enabled = self.config.output.is_some();
        let checked = check_pack(self.data(), &args)?;
        let folders: Vec<_> = checked
            .set
            .packs
            .iter()
            .map(|p| {
                json!({
                    "name": p.name, "cars": p.cars.len(),
                    "files": p.copies.len() + p.metas.len() + p.binaries.len() + 1,
                })
            })
            .collect();
        let ready = checked.ready();
        let id = (enabled && ready).then(|| self.remember(Preview::Pack(args)));
        Ok(json!({
            "ready":ready, "preview_id":id, "folders":folders, "skipped_escrowed":checked.skipped,
            "review_required":checked.review, "issue_count":checked.set.issues.len(),
            "issues":checked.set.issues.iter().take(50).map(|i|json!({"level":i.level,"text":i.text})).collect::<Vec<_>>()
        }))
    }

    pub fn build_pack(&mut self, id: &str) -> Reply {
        self.config.checked_output()?;
        let Preview::Pack(args) = self.take_preview(id)? else {
            return Err("Expected a pack preview.".into());
        };
        let fresh = self.revalidate()?;
        let checked = check_pack(&fresh, &args)?;
        if !checked.ready() {
            return Err("The pack is no longer ready. Preview it again.".into());
        }
        let out = self.config.checked_output()?;
        for p in &checked.set.packs {
            if out.join(&p.name).try_exists().map_err(|e| e.to_string())? {
                return Err(format!(
                    "The output folder {} already exists. Choose a new pack name.",
                    p.name
                ));
            }
        }
        let written = pack::apply(&checked.set, out).map_err(|e| e.to_string())?;
        let mut folders: Vec<_> = written.iter().map(|p| relative(out, p)).collect();
        folders.sort_by_key(|name| !name.ends_with("_audio"));
        let startup: Vec<_> = folders
            .iter()
            .map(|name| format!("ensure {name}"))
            .collect();
        Ok(json!({"folders":folders,"server_cfg":startup,"skipped_escrowed":checked.skipped}))
    }
}

struct CheckedPack {
    set: PackSet,
    skipped: Vec<String>,
    review: Vec<String>,
}

impl CheckedPack {
    fn ready(&self) -> bool {
        !self.set.has_errors() && !self.set.packs.is_empty() && self.review.is_empty()
    }
}

fn check_pack(data: &Snapshot, args: &Pack) -> Result<CheckedPack, String> {
    let split = args.split.unwrap_or(1);
    if !(1..=12).contains(&split) || !pack::valid_name(&args.name) {
        return Err("Use a pack name of 1–120 letters, digits, hyphens or underscores and a split from 1 to 12. Avoid Windows device names like CON and LPT1.".into());
    }
    if args.resources.is_empty() || args.resources.len() > data.ids.len() {
        return Err("Choose at least one listed resource, without duplicates.".into());
    }
    let mut selected = BTreeSet::new();
    let mut skipped = vec![];
    for id in &args.resources {
        let i = data
            .ids
            .iter()
            .position(|s| s == id)
            .ok_or("Unknown resource. Use the exact ID from list_resources.")?;
        if data.cars[i] == 0 && !data.audio[i] {
            return Err("Choose a car or sound resource from list_resources.".into());
        }
        if !selected.insert(i) {
            return Err("List each resource only once.".into());
        }
    }
    if args.ignore_escrowed.unwrap_or(true) {
        selected.retain(|&i| {
            let locked = data.ws.resources[i].is_escrowed();
            if locked {
                skipped.push(data.ids[i].clone());
            }
            !locked
        });
    }
    let mut review = vec![];
    // A remote client cannot resolve these choices on a user's behalf.
    // Keep packs with ambiguous kit names or extra label scripts preview-only.
    for c in &data.conflicts {
        if c.kind == ConflictKind::ModKitName
            && c.level == Level::Error
            && c.places
                .iter()
                .filter(|p| selected.contains(&p.res))
                .count()
                > 1
        {
            review.push(format!(
                "Resolve the shared mod kit name {} before building.",
                c.key
            ));
        }
    }
    let indices: Vec<_> = selected.iter().copied().collect();
    let set = pack::plan(&data.ws, &indices, &args.name, split);
    for &i in &indices {
        let r = &data.ws.resources[i];
        if r.is_escrowed() {
            continue;
        }
        if let Some(manifest) = &r.manifest
            && (manifest.unreadable.is_some()
                || r.metas
                    .iter()
                    .enumerate()
                    .any(|(n, _)| checks::meta_problem(r, n).is_some()))
        {
            review.push(format!(
                "Review the manifest and unregistered metadata in {} before building.",
                data.ids[i]
            ));
        }
        let inactive = r.files.iter().any(|f| {
            f.kind == garagekit_meta::resource::FileKind::Lua
                && !matches!(f.name_lower.as_str(), "fxmanifest.lua" | "__resource.lua")
                && !pack::client_label_candidate(r, &f.rel)
                && std::fs::read_to_string(r.path_of(f))
                    .is_ok_and(|s| !garagekit_meta::labels::scan_lua(&s).is_empty())
        });
        if inactive {
            review.push(format!(
                "Check the client label scripts in {} before building.",
                data.ids[i]
            ));
        }
    }
    Ok(CheckedPack {
        set,
        skipped,
        review,
    })
}
