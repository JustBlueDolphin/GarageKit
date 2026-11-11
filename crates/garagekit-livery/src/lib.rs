//! YFT livery creation for GarageKit. All writes are planned before backups or outputs are created.
pub mod imaging;
mod lua;
pub mod naming;
pub mod patching;
mod transaction;
use garagekit_core::formats::{self, Resource, TextureInfo};
use garagekit_meta::cache::{Cached, FileCache, Stamp};
use garagekit_meta::workspace::{FileRef, MetaRef, Workspace};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};
#[derive(Debug)]
pub struct Error(pub String);
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Error {}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self(format!("Couldn't read or write a file: {e}"))
    }
}
impl From<formats::FormatError> for Error {
    fn from(e: formats::FormatError) -> Self {
        Self(format!("Couldn't read or update the livery texture: {e}"))
    }
}
pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug, Clone)]
pub struct Livery {
    pub model_name: String,
    pub label: Option<String>,
    pub shop_name: String,
    pub file: Option<FileRef>,
    pub escrowed: bool,
    pub textures: Vec<TextureInfo>,
    pub issue: Option<String>,
}
#[derive(Debug, Clone)]
pub struct Car {
    pub car_index: usize,
    pub model_name: String,
    pub kit: MetaRef,
    pub liveries: Vec<Livery>,
}
/// One result per car/mod kit with VMT_LIVERY_MOD entries. Unreadable liveries remain visible with an issue.
pub fn list_cars(ws: &Workspace) -> Vec<Car> {
    list_cars_cached(ws, None).0
}

/// Texture lists of livery .yft files, kept between runs (`liveries.bin` next to the scan cache).
pub type LiveryCache = FileCache<LiveryTextures>;

#[derive(Serialize, Deserialize)]
pub struct LiveryTextures(Vec<CachedTexture>);

impl Cached for LiveryTextures {
    const KIND: &'static str = "liveries";
    /// Bump when `yft_textures` or `texture_score` change.
    const VERSION: u32 = 1;
}

/// [`TextureInfo`] as stored in the cache: every field (its own serde form skips `data_ptr`
/// and names formats for the stats JSON), with the format as its raw code.
#[derive(Serialize, Deserialize)]
pub struct CachedTexture {
    name: Option<String>,
    width: u16,
    height: u16,
    depth: u16,
    mips: u8,
    format: u32,
    stride: u16,
    gen9_format: Option<u8>,
    usage: u8,
    data_bytes: u64,
    data_ptr: u64,
}

impl From<&TextureInfo> for CachedTexture {
    fn from(t: &TextureInfo) -> Self {
        let TextureInfo { name, width, height, depth, mips, format, stride, gen9_format, usage, data_bytes, data_ptr } = t.clone();
        CachedTexture { name, width, height, depth, mips, format: format.raw(), stride, gen9_format, usage, data_bytes, data_ptr }
    }
}

impl From<&CachedTexture> for TextureInfo {
    fn from(t: &CachedTexture) -> Self {
        let f = formats::TextureFormat::from_raw(t.format);
        TextureInfo { name: t.name.clone(), width: t.width, height: t.height, depth: t.depth, mips: t.mips, format: f, stride: t.stride, gen9_format: t.gen9_format, usage: t.usage, data_bytes: t.data_bytes, data_ptr: t.data_ptr }
    }
}

/// [`list_cars`], reusing `cache` for livery files that haven't changed, plus the cache to save
/// (this scan's readable liveries only). Each livery file is read once even when several cars
/// share it, on every core, and only its system segment: texture headers, no pixels.
pub fn list_cars_cached(ws: &Workspace, cache: Option<&LiveryCache>) -> (Vec<Car>, LiveryCache) {
    let is_livery = |m: &&garagekit_meta::workspace::ModPart| m.mod_type.as_deref() == Some("VMT_LIVERY_MOD");
    let mut files: Vec<FileRef> = ws.vehicles.iter().flat_map(|v| v.mods.iter().filter(is_livery)).filter_map(|m| m.file).filter(|&f| !ws.file(f).escrowed).collect();
    files.sort_by_key(|f| (f.res, f.file));
    files.dedup();
    // Per file: its textures, and the stamp they belong to when the file held still while read.
    type Read = (std::result::Result<Vec<TextureInfo>, String>, Option<Stamp>);
    let read: HashMap<FileRef, Read> = files
        .into_par_iter()
        .map(|f| {
            let path = ws.file_path(f);
            // The file as it is now, not as the workspace saw it: it may have changed since.
            let now = || fs::metadata(&path).ok().map(|m| Stamp::of(&m));
            let before = now();
            if let Some(s) = before
                && let Some(c) = cache.and_then(|c| c.get(&path, s))
            {
                return (f, (Ok(c.0.iter().map(TextureInfo::from).collect()), Some(s)));
            }
            let t = textures(&path).map_err(|e| e.to_string());
            (f, (t, before.filter(|b| now() == Some(*b))))
        })
        .collect();
    let mut next = LiveryCache::new(&ws.root);
    for (f, (t, stamp)) in &read {
        // Failures aren't kept: a file that was locked or half-copied gets another try.
        if let (Ok(t), Some(s)) = (t, stamp) {
            next.insert(&ws.file_path(*f), *s, LiveryTextures(t.iter().map(CachedTexture::from).collect()));
        }
    }
    let mut cars = Vec::new();
    for (car_index, v) in ws.vehicles.iter().enumerate() {
        for link in &v.kits {
            let Some(kit) = link.kit else { continue };
            let liveries:Vec<_>=v.mods.iter().filter(|m| m.kit==link.name && m.mod_type.as_deref()==Some("VMT_LIVERY_MOD")).map(|m| {
   let escrowed=m.file.is_some_and(|f| ws.file(f).escrowed);
   let loaded=m.file.ok_or_else(|| "The livery YFT is missing.".to_string()).and_then(|f| if escrowed {Err("This livery is locked by FiveM Asset Escrow. Choose an unlocked template.".to_string())} else {read[&f].0.clone()});
   let (textures,issue)=match loaded {Ok(t)=>(t,None),Err(e)=>(Vec::new(),Some(e))};
   Livery {model_name:m.model_name.clone(),label:m.label.clone(),shop_name:m.label.as_deref().map(|l| ws.labels.get(l).unwrap_or(l).to_string()).unwrap_or_else(||m.model_name.clone()),file:m.file,escrowed,textures,issue}
  }).collect();
            if !liveries.is_empty() {
                cars.push(Car {
                    car_index,
                    model_name: v.model.clone(),
                    kit,
                    liveries,
                });
            }
        }
    }
    (cars, next)
}
/// Texture headers only; whatever needs pixels (previews, patching) reads the whole file itself.
fn textures(path: &Path) -> Result<Vec<TextureInfo>> {
    // Same message as before for files that can't be opened at all.
    fs::metadata(path)?;
    let r = Resource::system_only_from_file(path)?;
    let mut t = formats::yft_textures(&r)?;
    t.sort_by_key(|t| std::cmp::Reverse(texture_score(t)));
    Ok(t)
}
fn texture_score(t: &TextureInfo) -> i64 {
    let n = t.name_or_empty().to_ascii_lowercase();
    let mut s = (u64::from(t.width) * u64::from(t.height)).max(1).ilog2() as i64;
    if n.contains("liv") || n.contains("sign") {
        s += 200;
    }
    if ["_n", "_nrm", "_normal", "_s", "_spec"]
        .iter()
        .any(|s| n.ends_with(s))
        || n.contains("dirt")
    {
        s -= 500;
    }
    s
}
/// New with an empty model name selects the next free number. Replace is an index into Car::liveries.
#[derive(Debug, Clone)]
pub enum SaveAs {
    New { model_name: String },
    Replace { existing_livery: usize },
}
#[derive(Debug, Clone)]
pub struct Item {
    pub image_path: PathBuf,
    pub save_as: SaveAs,
    pub shop_name: String,
    pub label: Option<String>,
}
#[derive(Debug, Clone)]
pub enum Output {
    NewFolder(PathBuf),
    IntoResource,
}
pub struct Job<'a> {
    pub workspace: &'a Workspace,
    pub car: Car,
    pub template_livery: usize,
    pub template_texture: String,
    pub items: Vec<Item>,
    pub output: Output,
    pub save_dds: bool,
}
#[derive(Debug, Clone)]
pub struct ItemStatus {
    pub model_name: Option<String>,
    pub issues: Vec<String>,
}
#[derive(Debug, Default)]
pub struct Check {
    pub items: Vec<ItemStatus>,
    pub issues: Vec<String>,
}
impl Check {
    pub fn is_ok(&self) -> bool {
        self.issues.is_empty() && self.items.iter().all(|i| i.issues.is_empty())
    }
}
#[derive(Debug)]
pub struct Report {
    pub written: Vec<PathBuf>,
    pub backups: Vec<PathBuf>,
    pub instructions_path: PathBuf,
    pub changes_path: PathBuf,
    pub notes: Vec<String>,
}
struct Resolved {
    name: String,
    label: String,
    shop: String,
    old: Option<usize>,
    file: FileRef,
    texture: TextureInfo,
}
fn taken_models(ws: &Workspace) -> HashSet<String> {
    let mut taken: HashSet<String> = ws.stream_index.keys().cloned().collect();
    for resource in &ws.resources {
        for meta in &resource.metas {
            for kit in &meta.data.kits {
                for part in &kit.mods {
                    taken.insert(format!("{}.yft", part.model_name).to_ascii_lowercase());
                }
            }
        }
    }
    taken
}
fn texture_write_issue(t: &TextureInfo) -> Option<String> {
    use formats::TextureFormat::*;
    let (w, h) = (u32::from(t.width), u32::from(t.height));
    if !matches!(
        t.format,
        Dxt1 | Dxt3 | Dxt5 | Ati1 | Ati2 | Bc7 | A8R8G8B8 | A8B8G8R8 | X8R8G8B8 | A8 | L8
    ) {
        return Some(
            "This template's texture format cannot be written. Choose another template.".into(),
        );
    }
    if w == 0
        || h == 0
        || t.depth > 1
        || t.data_ptr == 0
        || t.mips == 0
        || u32::from(t.mips) > 32 - w.max(h).leading_zeros()
    {
        return Some(
            "This template has invalid texture dimensions or mip levels. Choose another template."
                .into(),
        );
    }
    if t.format.is_block_compressed() && (w % 4 != 0 || h % 4 != 0) {
        return Some(
            "This compressed template needs dimensions divisible by four. Choose another template."
                .into(),
        );
    }
    if formats::writable_size(t).is_none() {
        return Some(format!(
            "This template's {w}x{h} texture has an unusual mip layout and no smaller size fits in its place. It cannot be changed safely; choose another template."
        ));
    }
    None
}

/// The size the livery texture is written at: the template's own, or for an unusual legacy
/// layout (2056, 4000, 6000 px) the largest exact size that fits in its place.
fn write_size(t: &TextureInfo) -> Result<(u32, u32, u8)> {
    formats::writable_size(t).ok_or_else(|| Error("This template's texture cannot be changed safely; choose another template.".into()))
}
fn resolve(job: &Job) -> Result<Vec<Resolved>> {
    let ws = job.workspace;
    let car = &job.car;
    if car.car_index >= ws.vehicles.len() || car.kit.res >= ws.resources.len() {
        return Err(Error(
            "The selected car is no longer available. Scan again.".into(),
        ));
    }
    let t = car
        .liveries
        .get(job.template_livery)
        .ok_or_else(|| Error("Choose a template livery.".into()))?;
    if t.escrowed {
        return Err(Error(
            "The template is locked by FiveM Asset Escrow. Choose an unlocked livery.".into(),
        ));
    }
    let mut naming = naming::Naming::for_car(ws, car, job.template_livery);
    let mut taken = taken_models(ws);
    let mut labels = HashSet::new();
    let mut used = HashSet::new();
    let mut result = Vec::new();
    for item in &job.items {
        let old = match item.save_as {
            SaveAs::Replace { existing_livery } => Some(existing_livery),
            _ => None,
        };
        let source = if let Some(i) = old {
            car.liveries
                .get(i)
                .ok_or_else(|| Error("Choose an existing livery to replace.".into()))?
        } else {
            t
        };
        if source.escrowed {
            return Err(Error(
                "The template is locked by FiveM Asset Escrow. Choose an unlocked livery.".into(),
            ));
        }
        let file = source
            .file
            .ok_or_else(|| Error("The template livery file is missing.".into()))?;
        // Read current file rather than trusting preview metadata.
        let ts = textures(&ws.file_path(file))?;
        let texture = ts
            .iter()
            .find(|t| {
                t.name_or_empty()
                    .eq_ignore_ascii_case(&job.template_texture)
            })
            .or_else(|| if old.is_some() { ts.first() } else { None })
            .cloned()
            .ok_or_else(|| Error("Choose a texture embedded in the template livery.".into()))?;
        if let Some(issue) = texture_write_issue(&texture) {
            return Err(Error(issue));
        }
        let name = match &item.save_as {
            SaveAs::Replace { .. } => source.model_name.clone(),
            SaveAs::New { model_name } => {
                if model_name.trim().is_empty() {
                    while taken
                        .contains(&format!("{}.yft", naming.model_name()).to_ascii_lowercase())
                    {
                        naming.next_number += 1;
                    }
                    let n = naming.model_name();
                    naming.next_number += 1;
                    n
                } else {
                    model_name.clone()
                }
            }
        };
        if !naming::valid_model_name(&name)
            || matches!(
                name.to_ascii_uppercase().as_str(),
                "CON" | "PRN" | "AUX" | "NUL"
            )
            || (name.len() == 4
                && (name[..3].eq_ignore_ascii_case("COM") || name[..3].eq_ignore_ascii_case("LPT"))
                && name.as_bytes()[3].is_ascii_digit())
        {
            return Err(Error("Use a file name of 1-63 letters, numbers, underscores or hyphens, without a Windows reserved name.".into()));
        }
        let key = format!("{name}.yft").to_ascii_lowercase();
        if !used.insert(key.clone()) || (old.is_none() && taken.contains(&key)) {
            return Err(Error(format!(
                "{name}.yft is already taken. Choose another name or Replace."
            )));
        }
        taken.insert(key);
        let shop = if item.shop_name.trim().is_empty() {
            if old.is_some() {
                source.shop_name.clone()
            } else {
                item.image_path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .replace('_', " ")
            }
        } else {
            item.shop_name.clone()
        };
        let label = item
            .label
            .clone()
            .unwrap_or_else(|| naming.take_label(&ws.labels, &labels, &shop));
        if label.is_empty() {
            return Err(Error(
                "Enter a mod shop label or leave it on automatic.".into(),
            ));
        }
        if !labels.insert(label.to_ascii_lowercase()) {
            return Err(Error(
                "Two items use the same mod shop label. Choose separate labels.".into(),
            ));
        }
        if !label.chars().any(char::is_whitespace)
            && old.is_none()
            && ws.labels.get(&label).is_some()
        {
            return Err(Error(format!(
                "The label {label} is already used. Choose another label."
            )));
        }
        result.push(Resolved {
            name,
            label,
            shop,
            old,
            file,
            texture,
        });
    }
    Ok(result)
}
/// Read-only validation. Never creates folders, backups or output files.
pub fn check(job: &Job) -> Check {
    let mut c = Check::default();
    if job.items.is_empty() {
        c.issues.push("Add at least one artwork image.".into());
    }
    match resolve(job) {
        Ok(r) => {
            for (i, r) in job.items.iter().zip(r) {
                let mut issues = Vec::new();
                if let Err(e) = imaging::load(&i.image_path) {
                    issues.push(e.to_string());
                }
                c.items.push(ItemStatus {
                    model_name: Some(r.name),
                    issues,
                });
            }
        }
        Err(e) => {
            c.issues.push(e.to_string());
            for item in &job.items {
                let single = Job {
                    workspace: job.workspace,
                    car: job.car.clone(),
                    template_livery: job.template_livery,
                    template_texture: job.template_texture.clone(),
                    items: vec![item.clone()],
                    output: job.output.clone(),
                    save_dds: job.save_dds,
                };
                let mut issues = Vec::new();
                let model_name = match resolve(&single) {
                    Ok(r) => r.first().map(|r| r.name.clone()),
                    Err(e) => {
                        issues.push(e.to_string());
                        None
                    }
                };
                if let Err(e) = imaging::load(&item.image_path) {
                    issues.push(e.to_string());
                }
                c.items.push(ItemStatus { model_name, issues });
            }
        }
    }
    if let Output::NewFolder(p) = &job.output {
        if p.exists() {
            c.issues
                .push("Choose a new output folder that does not already exist.".into());
        }
    }
    c
}
fn read_text(p: &Path) -> Result<String> {
    fs::read_to_string(p).map_err(Into::into)
}
fn artwork_dds(
    img: &image::RgbaImage,
    format: formats::TextureFormat,
    mips: u8,
) -> Result<Vec<u8>> {
    let format = match format {
        formats::TextureFormat::A8 | formats::TextureFormat::L8 => formats::TextureFormat::A8B8G8R8,
        other => other,
    };
    let data = formats::encode_texture(img.as_raw(), img.width(), img.height(), format, mips)?;
    let bytes = formats::dds_file(img.width(), img.height(), format, mips, &data);
    if bytes.is_empty() {
        return Err(Error(
            "The artwork could not be exported as DDS. Nothing was installed.".into(),
        ));
    }
    Ok(bytes)
}
/// Builds every byte in memory, then backs up every changed file before writing any changes.
pub fn make(job: &Job, progress: &mut dyn FnMut(f32, &str)) -> Result<Report> {
    // Snapshot possible replacements before validation reads any of them.
    let mut expected = BTreeMap::new();
    let ws = job.workspace;
    if let Some(resource) = ws.resources.get(job.car.kit.res) {
        if let Some(meta) = resource.metas.get(job.car.kit.meta) {
            let path = resource.root.join(&meta.rel);
            expected.insert(path.clone(), fs::read(path)?);
        }
    }
    for item in &job.items {
        if let SaveAs::Replace { existing_livery } = item.save_as {
            if let Some(file) = job.car.liveries.get(existing_livery).and_then(|l| l.file) {
                if ws
                    .resources
                    .get(file.res)
                    .is_some_and(|r| file.file < r.files.len())
                {
                    let path = ws.file_path(file);
                    expected.insert(path.clone(), fs::read(path)?);
                }
            }
        }
    }
    if let Some(resource) = ws
        .vehicles
        .get(job.car.car_index)
        .and_then(|v| ws.resources.get(v.res))
    {
        for file in &resource.files {
            if file.kind == garagekit_meta::resource::FileKind::Lua && !file.escrowed {
                let path = resource.root.join(&file.rel);
                expected.insert(path.clone(), fs::read(path)?);
            }
        }
    }
    let validation = check(job);
    if !validation.is_ok() {
        return Err(Error(
            validation
                .issues
                .iter()
                .chain(validation.items.iter().flat_map(|i| &i.issues))
                .cloned()
                .collect::<Vec<_>>()
                .join("\n"),
        ));
    }
    let resolved = resolve(job)?;
    let ws = job.workspace;
    let car = &job.car;
    let kit = ws.kit(car.kit);
    let meta = &ws.resources[car.kit.res].metas[car.kit.meta];
    let kit_path = ws.resources[car.kit.res].root.join(&meta.rel);
    let current = fs::read(&kit_path)?;
    let loaded = garagekit_meta::metas::read(&meta.rel, &current);
    if loaded.text != meta.text {
        return Err(Error(
            "The car's metadata changed since the scan. Scan again before making liveries.".into(),
        ));
    }
    let mut overwrite = HashSet::from([kit_path.clone()]);
    let mut changes: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();
    let mut notes = Vec::new();
    let mut resource_ids = HashSet::from([ws.vehicles[car.car_index].res, car.kit.res]);
    let run = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let into = matches!(job.output, Output::IntoResource);
    let root = match &job.output {
        Output::NewFolder(p) => p.clone(),
        Output::IntoResource => ws.resources[ws.vehicles[car.car_index].res]
            .root
            .join(".garagekit-livery")
            .join(run.to_string()),
    };
    let mut entries = Vec::new();
    let mut label_entries = Vec::new();
    let mut dds = Vec::new();
    for (i, (item, r)) in job.items.iter().zip(&resolved).enumerate() {
        progress(
            i as f32 / (resolved.len() + 2) as f32,
            &format!("Making {}", r.name),
        );
        resource_ids.insert(r.file.res);
        let t = &r.texture;
        let (width, height, mips) = write_size(t)?;
        if (width, height, mips) != (t.width as u32, t.height as u32, t.mips) {
            notes.push(format!(
                "{}: the template's {}x{} texture ({} mipmaps) has an unusual mip layout, so the livery was made at {width}x{height} with {mips} mipmaps, which fits in its place.",
                r.name, t.width, t.height, t.mips
            ));
        }
        let mut img = imaging::resize(&imaging::load(&item.image_path)?, width, height);
        imaging::transparent_fill(&mut img);
        let source = ws.file_path(r.file);
        let bytes = fs::read(&source)?;
        let output = match formats::replace_texture(
            &bytes,
            t.name_or_empty(),
            img.as_raw(),
            width,
            height,
            Some(&r.name),
            Some(&r.name),
        ) {
            Ok(b) => b,
            Err(_) => {
                let b = formats::replace_texture(
                    &bytes,
                    t.name_or_empty(),
                    img.as_raw(),
                    width,
                    height,
                    None,
                    None,
                )?;
                notes.push(format!("{}: kept the template's internal texture and fragment names because the new names did not fit in place.",r.name));
                b
            }
        };
        let target = if r.old.is_some() {
            source
        } else {
            source.with_file_name(format!("{}.yft", r.name))
        };
        if r.old.is_none() && target.exists() {
            return Err(Error(format!(
                "{} already exists. Nothing was written.",
                target.display()
            )));
        }
        if r.old.is_some() {
            overwrite.insert(target.clone());
        }
        changes.insert(target, output);
        if job.save_dds {
            if matches!(
                t.format,
                formats::TextureFormat::A8 | formats::TextureFormat::L8
            ) {
                notes.push(format!("{}: exported the DDS artwork as RGBA; the YFT keeps its original {} texture format.",r.name,t.format.friendly_name()));
            }
            dds.push((
                format!("{}.dds", r.name),
                artwork_dds(&img, t.format, mips)?,
            ));
        }
        entries.push((
            r.old.map(|i| car.liveries[i].model_name.clone()),
            r.name.clone(),
            r.label.clone(),
        ));
        if r.label != r.shop {
            label_entries.push((r.label.clone(), r.shop.clone()));
        }
    }
    let template = &car.liveries[job.template_livery].model_name;
    changes.insert(
        kit_path,
        patching::patch_kit(&loaded.text, kit.span.clone(), template, &entries)?.into_bytes(),
    );
    // Prefer the names script that already registers the template label, then vehicle_names.lua.
    if !label_entries.is_empty() {
        let res = &ws.resources[ws.vehicles[car.car_index].res];
        let template_label = car.liveries[job.template_livery]
            .label
            .as_deref()
            .unwrap_or("");
        let script = res
            .files
            .iter()
            .filter(|f| f.kind == garagekit_meta::resource::FileKind::Lua && !f.escrowed)
            .find(|f| {
                read_text(&res.root.join(&f.rel)).is_ok_and(|s| {
                    garagekit_meta::labels::scan_lua(&s)
                        .iter()
                        .any(|(k, _)| k.eq_ignore_ascii_case(template_label))
                })
            })
            .or_else(|| {
                res.files
                    .iter()
                    .find(|f| f.name_lower == "vehicle_names.lua" && !f.escrowed)
            });
        if let Some(f) = script {
            let p = res.root.join(&f.rel);
            match patching::patch_lua(&read_text(&p)?, &label_entries) {
                Ok(patched) => {
                    overwrite.insert(p.clone());
                    changes.insert(p, patched.into_bytes());
                }
                Err(e) => {
                    for entry in &mut entries {
                        if let Some((_, shop)) =
                            label_entries.iter().find(|(key, _)| *key == entry.2)
                        {
                            entry.2 = shop.clone();
                        }
                    }
                    changes.insert(
                        ws.resources[car.kit.res].root.join(&meta.rel),
                        patching::patch_kit(&loaded.text, kit.span.clone(), template, &entries)?
                            .into_bytes(),
                    );
                    notes.push(format!("Used plain mod shop labels because the names script could not be safely patched: {e}"));
                }
            }
        } else {
            // Plain labels need no new script or manifest registration.
            for e in &mut entries {
                if let Some((_, shop)) = label_entries.iter().find(|(key, _)| *key == e.2) {
                    e.2 = shop.clone();
                }
            }
            changes.insert(
                ws.resources[car.kit.res].root.join(&meta.rel),
                patching::patch_kit(&loaded.text, kit.span.clone(), template, &entries)?
                    .into_bytes(),
            );
            notes
                .push("No readable names script was available; used plain mod shop labels.".into());
        }
    }
    let mut ids: Vec<_> = resource_ids.into_iter().collect();
    ids.sort_unstable();
    let multiple = ids.len() > 1;
    let relative = |p: &Path| -> Result<PathBuf> {
        for id in &ids {
            let r = &ws.resources[*id];
            if let Ok(rel) = p.strip_prefix(&r.root) {
                return Ok(if multiple {
                    PathBuf::from(&r.name).join(rel)
                } else {
                    rel.to_path_buf()
                });
            }
        }
        Err(Error(
            "An output file is outside the selected resources.".into(),
        ))
    };
    let mut plan = BTreeMap::new();
    let mut backups = Vec::new();
    if !into {
        for id in &ids {
            let r = &ws.resources[*id];
            for f in &r.files {
                let p = r.root.join(&f.rel);
                if !f.rel.starts_with(".garagekit-livery/") {
                    plan.insert(root.join(relative(&p)?), fs::read(&p)?);
                }
            }
        }
    }
    for (p, b) in &changes {
        plan.insert(
            if into {
                p.clone()
            } else {
                root.join(relative(p)?)
            },
            b.clone(),
        );
    }
    for (name, b) in dds {
        plan.insert(root.join("dds").join(name), b);
    }
    let instructions_path = root.join("HOW_TO_INSTALL.txt");
    let changes_path = root.join("WHAT_CHANGED.txt");
    let instructions = if into {
        "Liveries installed. Restart the resource (or server), then select Livery in the mod shop. Backups are in this folder's backups directory. Remove the .bak suffix and restore them to their original relative paths to undo changes."
    } else {
        "Copy this folder's resource files over the original resource, keeping the same folder layout. For split resources, copy each named resource folder over its matching resource. Restart the resource (or server), then select Livery in the mod shop. DDS files are optional artwork exports."
    };
    plan.insert(instructions_path.clone(), instructions.as_bytes().to_vec());
    let summary = changes
        .keys()
        .map(|p| relative(p).map(|p| p.display().to_string()))
        .collect::<Result<Vec<_>>>()?
        .join("\n");
    plan.insert(
        changes_path.clone(),
        format!("Changed files:\n{summary}\n\n{}\n", notes.join("\n")).into_bytes(),
    );
    // Refuse symlinks and stale/new destinations before any write. Snapshot backups first.
    for p in plan.keys() {
        let mut a = Some(p.as_path());
        while let Some(v) = a {
            if fs::symlink_metadata(v).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(Error(
                    "Choose an output location without symbolic links.".into(),
                ));
            }
            a = v.parent();
        }
        if p.exists() && !(into && overwrite.contains(p)) {
            return Err(Error(format!(
                "{} already exists and is not part of this change plan.",
                p.display()
            )));
        }
    }
    if into {
        for p in changes.keys() {
            if p.exists() {
                let rel = relative(p)?;
                let b = root
                    .join("backups")
                    .join(format!("{}.bak", rel.to_string_lossy()));
                plan.insert(
                    b.clone(),
                    expected
                        .get(p)
                        .ok_or_else(|| Error("A changed file was not snapshotted.".into()))?
                        .clone(),
                );
                backups.push(b);
            }
        }
    }
    progress(0.9, "Writing liveries and metadata");
    let expected: BTreeMap<_, _> = if into {
        expected
            .into_iter()
            .filter(|(p, _)| plan.contains_key(p))
            .collect()
    } else {
        BTreeMap::new()
    };
    let (installed, cleanup_notes) = transaction::install(&plan, &expected)?;
    notes.extend(cleanup_notes);
    let written = installed
        .into_iter()
        .filter(|p| !backups.contains(p))
        .collect();
    progress(1., "Liveries are ready");
    Ok(Report {
        written,
        backups,
        instructions_path,
        changes_path,
        notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alpha_and_grey_templates_export_valid_rgba_dds() {
        let temp = tempfile::tempdir().unwrap();
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([210, 50, 90, 128]));
        for format in [formats::TextureFormat::A8, formats::TextureFormat::L8] {
            let bytes = artwork_dds(&img, format, 4).unwrap();
            assert_eq!(&bytes[..4], b"DDS ");
            assert_eq!(bytes.len(), 128 + (64 + 16 + 4 + 1) * 4);
            let path = temp.path().join("art.dds");
            fs::write(&path, bytes).unwrap();
            assert_eq!(imaging::load(&path).unwrap(), img);
        }
    }
    #[test]
    fn unusual_real_world_mip_layout_is_written_at_the_largest_exact_size() {
        let mut t = TextureInfo {
            name: Some("gstecstasy1_livery1".into()),
            width: 6000,
            height: 6000,
            depth: 1,
            mips: 11,
            format: formats::TextureFormat::Dxt5,
            stride: 6000,
            gen9_format: None,
            usage: 0,
            data_bytes: 48_000_000,
            data_ptr: 0x60000000,
        };
        // 6000 px DXT5: level 3 would be 187.5 blocks wide, so it is written at 5632 px (8 exact levels).
        assert!(texture_write_issue(&t).is_none());
        assert_eq!(write_size(&t).unwrap(), (5632, 5632, 8));
        // Real 2056 and 4000 px templates.
        let sized = |w: u16, mips: u8| TextureInfo { width: w, height: w, stride: w, mips, data_bytes: w as u64 * w as u64 * 4 / 3, ..t.clone() };
        assert_eq!(write_size(&sized(2056, 12)).unwrap(), (2048, 2048, 10));
        assert_eq!(write_size(&sized(4000, 12)).unwrap(), (3840, 3840, 7));
        // Non-square: both sides stay within 90% rather than squashing the short side.
        let wide = TextureInfo { width: 460, height: 120, stride: 460, mips: 9, data_bytes: 460 * 120 * 4 / 3, ..t.clone() };
        assert_eq!(write_size(&wide).unwrap(), (448, 112, 3));
        // Nothing fits when the pixel data is too small even for the shrunk chain.
        let starved = TextureInfo { data_bytes: 1024, ..t.clone() };
        assert!(texture_write_issue(&starved).is_some());
        t.width = 2048;
        t.height = 2048;
        t.stride = 2048;
        t.mips = 12;
        assert!(texture_write_issue(&t).is_none()); // valid legacy chain with preserved tiny tails
        t.gen9_format = Some(77);
        assert!(texture_write_issue(&t).is_none()); // gen9 stores full blocks down to 1x1
    }
    #[test]
    fn livery_texture_lists_come_from_the_cache_only_while_the_file_is_unchanged() {
        let t = tempfile::tempdir().unwrap();
        let (root, dir) = (t.path().join("addons"), t.path().join("cache"));
        fs::create_dir_all(root.join("car/stream")).unwrap();
        let car = root.join("car");
        fs::write(car.join("fxmanifest.lua"), "data_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'\ndata_file 'CARCOLS_FILE' 'carcols.meta'\ndata_file 'VEHICLE_VARIATION_FILE' 'carvariations.meta'").unwrap();
        // Two cars sharing one kit, so one livery file.
        fs::write(car.join("vehicles.meta"), "<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>a</modelName></Item><Item><modelName>b</modelName></Item></InitDatas></CVehicleModelInfo__InitDataList>").unwrap();
        fs::write(car.join("carvariations.meta"), "<CVehicleModelInfoVariation><variationData><Item><modelName>a</modelName><kits><Item>1_kit</Item></kits></Item><Item><modelName>b</modelName><kits><Item>1_kit</Item></kits></Item></variationData></CVehicleModelInfoVariation>").unwrap();
        fs::write(car.join("carcols.meta"), "<CVehicleModelInfoVarGlobal><Kits><Item><kitName>1_kit</kitName><visibleMods><Item><modelName>a_liv1</modelName><type>VMT_LIVERY_MOD</type></Item></visibleMods></Item></Kits></CVehicleModelInfoVarGlobal>").unwrap();
        let liv = car.join("stream/a_liv1.yft");
        fs::write(&liv, b"RSC7 not really a model").unwrap();
        let ws = Workspace::load(&root);
        let names = |cars: &[Car]| cars.iter().map(|c| (c.model_name.clone(), c.liveries[0].textures.iter().map(|t| t.name_or_empty().to_string()).collect::<Vec<_>>(), c.liveries[0].issue.is_some())).collect::<Vec<_>>();
        let (cars, next) = list_cars_cached(&ws, None);
        assert_eq!(names(&cars), vec![("a".into(), vec![], true), ("b".into(), vec![], true)]);
        assert!(next.is_empty(), "unreadable liveries are not cached");

        // An entry for the file as it is now is believed (and keeps data_ptr and the format).
        let tex = TextureInfo { name: Some("a_sign_1".into()), width: 512, height: 256, depth: 1, mips: 9, format: formats::TextureFormat::Other(77), stride: 1024, gen9_format: Some(3), usage: 2, data_bytes: 99, data_ptr: 0x6000_1000 };
        let f = ws.vehicles[0].mods[0].file.unwrap();
        let mut cache = LiveryCache::new(&root);
        cache.insert(&liv, ws.file(f).stamp(), LiveryTextures(vec![CachedTexture::from(&tex)]));
        cache.save(&dir).unwrap();
        let (cars, next) = list_cars_cached(&ws, Some(&LiveryCache::load(&dir, &root)));
        assert_eq!(names(&cars), vec![("a".into(), vec!["a_sign_1".into()], false), ("b".into(), vec!["a_sign_1".into()], false)]);
        let back = &cars[1].liveries[0].textures[0];
        assert_eq!((back.data_ptr, back.format, back.gen9_format, back.stride), (0x6000_1000, formats::TextureFormat::Other(77), Some(3), 1024));
        assert_eq!(next.len(), 1);

        // Once the file changes the cached list is ignored.
        fs::write(&liv, b"RSC7 not really a model, edited").unwrap();
        let ws = Workspace::load(&root);
        let (cars, _) = list_cars_cached(&ws, Some(&LiveryCache::load(&dir, &root)));
        assert!(cars.iter().all(|c| c.liveries[0].issue.is_some()));
    }
    #[test]
    fn discovery_uses_joined_kits_and_retains_locked_files() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        fs::create_dir(root.join("stream")).unwrap();
        fs::write(root.join("fxmanifest.lua"),"data_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'\ndata_file 'CARCOLS_FILE' 'carcols.meta'\ndata_file 'VEHICLE_VARIATION_FILE' 'carvariations.meta'").unwrap();
        fs::write(root.join("vehicles.meta"),"<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>test</modelName></Item></InitDatas></CVehicleModelInfo__InitDataList>").unwrap();
        fs::write(root.join("carvariations.meta"),"<CVehicleModelInfoVariation><variationData><Item><modelName>test</modelName><kits><Item>1_test</Item></kits></Item></variationData></CVehicleModelInfoVariation>").unwrap();
        fs::write(root.join("carcols.meta"),"<CVehicleModelInfoVarGlobal><Kits><Item><kitName>1_test</kitName><visibleMods><Item><modelName>test_liv1</modelName><modShopLabel>TEST_LIV1</modShopLabel><type>VMT_LIVERY_MOD</type></Item></visibleMods></Item></Kits></CVehicleModelInfoVarGlobal>").unwrap();
        fs::write(
            root.join("vehicle_names.lua"),
            "AddTextEntry('TEST_LIV1', 'Old livery')",
        )
        .unwrap();
        fs::write(root.join("stream/test_liv1.yft"), b"FXAPlocked").unwrap();
        let ws = Workspace::load(root);
        let car = list_cars(&ws).remove(0);
        assert!(taken_models(&ws).contains("test_liv1.yft"));
        let mut missing = Workspace::load(root);
        missing.stream_index.clear();
        missing.vehicles.clear(); // reserve unlinked kit entries too
        assert!(taken_models(&missing).contains("test_liv1.yft"));
        assert!(car.liveries[0].escrowed);
        assert_eq!(car.liveries[0].shop_name, "Old livery");
        let naming = naming::Naming::for_car(&ws, &car, 0);
        assert_eq!(naming.model_name(), "test_liv2");
        assert_eq!(naming.label("New"), "TEST_LIV2");
        let output = root.join("output");
        let mut job = Job {
            workspace: &ws,
            car,
            template_livery: 0,
            template_texture: "livery".into(),
            items: vec![Item {
                image_path: root.join("missing.png"),
                save_as: SaveAs::New {
                    model_name: String::new(),
                },
                shop_name: String::new(),
                label: None,
            }],
            output: Output::NewFolder(output.clone()),
            save_dds: false,
        };
        assert!(!check(&job).is_ok());
        assert!(make(&job, &mut |_, _| {}).is_err());
        assert!(!output.exists());
        assert_eq!(
            fs::read(root.join("stream/test_liv1.yft")).unwrap(),
            b"FXAPlocked"
        );
        let mut other = job.car.liveries[0].clone();
        other.escrowed = false;
        job.car.liveries.push(other);
        job.items[0].save_as = SaveAs::Replace { existing_livery: 1 };
        assert!(
            check(&job)
                .issues
                .iter()
                .any(|s| s.contains("Asset Escrow"))
        );
    }
}
