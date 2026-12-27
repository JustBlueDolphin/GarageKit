//! Resolve the actual kit, stream files, and client script addressed by a livery job.
use super::{Error, Job, Resolved, Result};
use garagekit_meta::{
    pack::client_label_candidate,
    resource::{FileKind, Resource},
    workspace::Workspace,
};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

pub(super) fn kit_bytes(job: &Job) -> Result<(PathBuf, Vec<u8>)> {
    let ws = job.workspace;
    let car = &job.car;
    let owner = ws
        .vehicles
        .get(car.car_index)
        .ok_or_else(|| Error("Scan the car again.".into()))?;
    let resource = ws
        .resources
        .get(car.kit.res)
        .ok_or_else(|| Error("The mod kit resource is missing.".into()))?;
    let meta = resource
        .metas
        .get(car.kit.meta)
        .ok_or_else(|| Error("The mod kit metadata is missing.".into()))?;
    let kit = meta
        .data
        .kits
        .get(car.kit.idx)
        .ok_or_else(|| Error("The selected mod kit is missing.".into()))?;
    if resource.is_escrowed() || ws.resources[owner.res].is_escrowed() {
        return Err(Error(
            "This resource is locked by FiveM Asset Escrow. Choose an unlocked car.".into(),
        ));
    }
    if !owner.kits.iter().any(|k| k.kit == Some(car.kit)) || owner.model != car.model_name {
        return Err(Error(
            "The mod kit no longer belongs to the selected car. Scan again.".into(),
        ));
    }
    if ws
        .kit_index
        .get(&kit.kit_name.to_ascii_lowercase())
        .is_none_or(|v| v.len() != 1)
    {
        return Err(Error(format!(
            "The mod kit {} has multiple definitions. Resolve the conflict before editing.",
            kit.kit_name
        )));
    }
    if let Some(other) = ws
        .resources
        .iter()
        .flat_map(|r| &r.metas)
        .flat_map(|m| &m.data.variations)
        .find(|v| {
            !v.model_name.eq_ignore_ascii_case(&owner.model)
                && v.kits.iter().any(|n| n.eq_ignore_ascii_case(&kit.kit_name))
        })
    {
        return Err(Error(format!(
            "{} and {} share the mod kit {}. Give each car its own kit before editing liveries.",
            owner.model, other.model_name, kit.kit_name
        )));
    }
    let mut models = HashSet::new();
    if kit
        .mods
        .iter()
        .any(|m| !models.insert(m.model_name.to_ascii_lowercase()))
    {
        return Err(Error(format!(
            "The mod kit {} has duplicate part names. Resolve them before editing.",
            kit.kit_name
        )));
    }
    let path = resource.root.join(&meta.rel);
    garagekit_meta::storage::check_path(&path)?;
    let bytes = fs::read(&path)?;
    if meta.error.is_some()
        || !meta.repairs.is_empty()
        || bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes) != meta.text.as_bytes()
    {
        return Err(Error(format!(
            "{} changed, required XML repairs or is not clean UTF-8. Review the file and scan again.",
            path.display()
        )));
    }
    Ok((path, bytes))
}

/// Only a registered client script may receive new label registrations.
pub(super) fn names_script(job: &Job) -> Option<PathBuf> {
    let resource = &job.workspace.resources[job.workspace.vehicles[job.car.car_index].res];
    let label = job
        .car
        .liveries
        .get(job.template_livery)?
        .label
        .as_deref()
        .unwrap_or_default();
    let mut fallback = None;
    for f in &resource.files {
        if f.escrowed
            || f.kind != FileKind::Lua
            || f.size >= 4 * 1024 * 1024
            || matches!(f.name_lower.as_str(), "fxmanifest.lua" | "__resource.lua")
            || !client_label_candidate(resource, &f.rel)
        {
            continue;
        }
        let path = resource.path_of(f);
        if garagekit_meta::storage::check_path(&path).is_err() {
            continue;
        }
        if let Ok(text) = fs::read_to_string(&path) {
            if garagekit_meta::labels::scan_lua(&text)
                .iter()
                .any(|(key, _)| key.eq_ignore_ascii_case(label))
            {
                return Some(path);
            }
            if f.name_lower == "vehicle_names.lua" {
                fallback = Some(path);
            }
        }
    }
    fallback
}

pub(super) fn used_labels(ws: &Workspace) -> HashSet<String> {
    let mut used = HashSet::new();
    for m in ws.resources.iter().flat_map(|r| &r.metas) {
        for part in m.data.kits.iter().flat_map(|k| &k.mods) {
            if let Some(name) = &part.label {
                used.insert(name.to_ascii_lowercase());
            }
        }
        for v in &m.data.vehicles {
            if let Some(name) = &v.game_name {
                used.insert(name.to_ascii_lowercase());
            }
        }
    }
    used
}

pub(super) fn target(ws: &Workspace, r: &Resolved) -> PathBuf {
    let source = ws.file_path(r.file);
    if r.old.is_some() {
        source
    } else {
        source.with_file_name(format!("{}.yft", r.name))
    }
}

pub(super) fn resources(job: &Job, items: &[Resolved]) -> Vec<usize> {
    let mut ids = vec![
        job.workspace.vehicles[job.car.car_index].res,
        job.car.kit.res,
    ];
    ids.extend(items.iter().map(|r| r.file.res));
    ids.sort_unstable();
    ids.dedup();
    ids
}

pub(super) fn validate_roots(job: &Job, ids: &[usize]) -> Result<()> {
    let mut names = HashSet::new();
    for &id in ids {
        let r = &job.workspace.resources[id];
        if let Some(error) = &r.inventory_error {
            return Err(Error(format!(
                "The scan of {} is incomplete ({error}). Reload before making liveries.",
                r.name
            )));
        }
        if r.is_escrowed() {
            return Err(Error(format!(
                "{} is locked by FiveM Asset Escrow.",
                r.name
            )));
        }
        if !names.insert(r.name.to_ascii_lowercase()) {
            return Err(Error(format!(
                "Two affected resources are called {}. Resolve the duplicate before exporting.",
                r.name
            )));
        }
    }
    Ok(())
}

pub(super) fn validate_output<'a>(
    path: &Path,
    resources: impl Iterator<Item = &'a Resource>,
) -> Result<()> {
    if path.as_os_str().is_empty() {
        return Ok(());
    }
    garagekit_meta::storage::check_output(path)
        .map_err(|e| Error(format!("Choose a new output folder or an empty one. {e}")))?;
    let path = std::path::absolute(path)?;
    let base = path
        .ancestors()
        .find(|p| p.exists())
        .ok_or_else(|| Error("Choose an accessible output drive.".into()))?
        .canonicalize()?;
    for resource in resources {
        if base.starts_with(resource.root.canonicalize()?) {
            return Err(Error(format!(
                "Choose an output folder outside the source resource {}.",
                resource.name
            )));
        }
    }
    Ok(())
}
