//! The joined view: every car, with the meta entries, kits, mod parts and stream files that
//! belong to it, resolved the way FiveM resolves them (stream files by name across all
//! resources, kits by name, handling by id).

use crate::cache::{ScanCache, ScanEntry, Stamp};
use crate::labels::{LabelIndex, scan_lua};
use crate::metas::{KitEntry, MetaKind};
use crate::resource::{self, FileKind, Resource};
use rayon::prelude::*;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct FileRef {
    pub res: usize,
    pub file: usize,
}

/// An item inside a meta file: resource, meta file, index in that meta's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct MetaRef {
    pub res: usize,
    pub meta: usize,
    pub idx: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModPart {
    pub kit: String,
    pub model_name: String,
    pub mod_type: Option<String>,
    pub label: Option<String>,
    pub file: Option<FileRef>,
}

#[derive(Debug, Clone, Serialize)]
pub struct KitLink {
    pub name: String,
    pub kit: Option<MetaRef>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct VehicleFiles {
    pub yft: Option<FileRef>,
    pub yft_hi: Option<FileRef>,
    pub ytd: Option<FileRef>,
    pub ytd_hi: Option<FileRef>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Vehicle {
    /// Spawn name as written in vehicles.meta.
    pub model: String,
    pub key: String,
    pub res: usize,
    pub entry: MetaRef,
    pub display_name: Option<String>,
    pub make: Option<String>,
    pub handling: Option<MetaRef>,
    pub variation: Option<MetaRef>,
    pub kits: Vec<KitLink>,
    pub mods: Vec<ModPart>,
    pub files: VehicleFiles,
}

#[derive(Debug, Default)]
pub struct Workspace {
    pub root: PathBuf,
    pub resources: Vec<Resource>,
    pub vehicles: Vec<Vehicle>,
    pub labels: LabelIndex,
    /// Lowercase stream file name -> every copy of it.
    pub stream_index: HashMap<String, Vec<FileRef>>,
    pub kit_index: HashMap<String, Vec<MetaRef>>,
    pub handling_index: HashMap<String, Vec<MetaRef>>,
    pub variation_index: HashMap<String, Vec<MetaRef>>,
    /// Lowercase child txd -> lowercase parent txd, from every txdRelationships block.
    pub txd_parents: HashMap<String, String>,
}

impl Workspace {
    pub fn load(root: &Path) -> Workspace {
        let resources = resource::load_all(root);
        Self::from_resources(root, resources)
    }

    pub fn from_resources(root: &Path, resources: Vec<Resource>) -> Workspace {
        Self::build(root, resources, None).0
    }

    /// [`Workspace::load`] reusing `cache` for every file that hasn't changed, and the cache to
    /// save for next time (only this scan's files, so deleted ones drop out).
    pub fn load_cached(root: &Path, cache: &ScanCache) -> (Workspace, ScanCache) {
        Self::load_cached_skipping(root, cache, &[])
    }

    /// [`Workspace::load_cached`] without the resources whose folder is in `skip`: copies the user
    /// said aren't on their server. Their files are never touched, only left out.
    pub fn load_cached_skipping(root: &Path, cache: &ScanCache, skip: &[PathBuf]) -> (Workspace, ScanCache) {
        let mut resources = resource::load_all_cached(root, Some(cache));
        resources.retain(|r| !skip.contains(&r.root));
        let (ws, mut lua) = Self::build(root, resources, Some(cache));
        let mut next = ScanCache::new(root);
        for (ri, res) in ws.resources.iter().enumerate() {
            // A sharing violation must not become a cached "unlocked" header.
            if res.inventory_error.is_some() { continue; }
            for (fi, f) in res.files.iter().enumerate() {
                let labels = lua.remove(&FileRef { res: ri, file: fi });
                next.insert(&res.root.join(&f.rel), f.stamp(), ScanEntry { escrowed: f.escrowed, labels });
            }
        }
        (ws, next)
    }

    fn build(root: &Path, resources: Vec<Resource>, cache: Option<&ScanCache>) -> (Workspace, HashMap<FileRef, Vec<(String, String)>>) {
        let mut ws = Workspace { root: root.to_path_buf(), resources, ..Default::default() };
        let lua = ws.lua_labels(cache);
        ws.index();
        ws.join_vehicles();
        (ws, lua)
    }

    /// Labels registered in every readable .lua file, in resource then file order (the first
    /// registration of a key wins), taken from `cache` where the file is unchanged.
    fn lua_labels(&mut self, cache: Option<&ScanCache>) -> HashMap<FileRef, Vec<(String, String)>> {
        let luas: Vec<(FileRef, PathBuf, Stamp)> = self
            .resources
            .iter()
            .enumerate()
            .flat_map(|(ri, res)| res.files.iter().enumerate().map(move |(fi, f)| (ri, fi, res, f)))
            .filter(|(_, _, _, f)| f.kind == FileKind::Lua && !f.escrowed && f.size < 4 * 1024 * 1024)
            .map(|(ri, fi, res, f)| (FileRef { res: ri, file: fi }, res.root.join(&f.rel), f.stamp()))
            .collect();
        // Scanned on every core; collect() keeps the order, so the same registration wins.
        let scanned: Vec<(FileRef, Option<Vec<(String, String)>>)> = luas
            .into_par_iter()
            .map(|(r, path, stamp)| {
                let labels = match cache.and_then(|c| c.get(&path, stamp)).and_then(|e| e.labels.clone()) {
                    Some(l) => Some(l),
                    // Unreadable files aren't cached either, so they get scanned once readable.
                    None => std::fs::read(&path).ok().map(|src| scan_lua(&String::from_utf8_lossy(&src))),
                };
                (r, labels)
            })
            .collect();
        let mut found = HashMap::new();
        for (r, labels) in scanned {
            let Some(labels) = labels else { continue };
            for (k, v) in &labels {
                self.labels.insert_key(k, v.clone());
            }
            found.insert(r, labels);
        }
        found
    }

    pub fn file(&self, r: FileRef) -> &resource::ResFile {
        &self.resources[r.res].files[r.file]
    }
    pub fn file_path(&self, r: FileRef) -> PathBuf {
        let res = &self.resources[r.res];
        res.root.join(&res.files[r.file].rel)
    }
    pub fn kit(&self, r: MetaRef) -> &KitEntry {
        &self.resources[r.res].metas[r.meta].data.kits[r.idx]
    }
    pub fn vehicle_entry(&self, v: &Vehicle) -> &crate::metas::VehicleEntry {
        let e = v.entry;
        &self.resources[e.res].metas[e.meta].data.vehicles[e.idx]
    }
    pub fn handling(&self, r: MetaRef) -> &crate::metas::HandlingEntry {
        &self.resources[r.res].metas[r.meta].data.handling[r.idx]
    }
    pub fn variation(&self, r: MetaRef) -> &crate::metas::VariationEntry {
        &self.resources[r.res].metas[r.meta].data.variations[r.idx]
    }

    fn index(&mut self) {
        for (ri, res) in self.resources.iter().enumerate() {
            for (fi, f) in res.files.iter().enumerate() {
                if f.in_stream && f.kind.is_streamed() {
                    self.stream_index.entry(f.name_lower.clone()).or_default().push(FileRef { res: ri, file: fi });
                }
            }
            for (mi, m) in res.metas.iter().enumerate() {
                let d = &m.data;
                for (i, k) in d.kits.iter().enumerate() {
                    self.kit_index.entry(k.kit_name.to_ascii_lowercase()).or_default().push(MetaRef { res: ri, meta: mi, idx: i });
                }
                for (i, h) in d.handling.iter().enumerate() {
                    self.handling_index.entry(h.handling_name.to_ascii_lowercase()).or_default().push(MetaRef { res: ri, meta: mi, idx: i });
                }
                for t in &d.txd_relationships {
                    self.txd_parents.insert(t.child.to_ascii_lowercase(), t.parent.to_ascii_lowercase());
                }
                for (i, v) in d.variations.iter().enumerate() {
                    self.variation_index.entry(v.model_name.to_ascii_lowercase()).or_default().push(MetaRef { res: ri, meta: mi, idx: i });
                }
                if m.kind == MetaKind::DlcText {
                    // dlctext.meta is just a list of gxt files; nothing to index.
                }
            }
        }
    }

    /// Prefer a match from the same resource, then any.
    fn pick<T: Copy + HasRes>(list: Option<&Vec<T>>, res: usize) -> Option<T> {
        let list = list?;
        list.iter().copied().find(|r| r.res_index() == res).or_else(|| list.first().copied())
    }

    /// Like [`Self::pick`], but within the resource a meta the game loads wins over one it skips:
    /// downloads often ship a spare copy ("handling DELETE OTHER….meta") next to the real one.
    fn pick_meta(&self, list: Option<&Vec<MetaRef>>, res: usize) -> Option<MetaRef> {
        let own = list?.iter().copied().filter(|r| r.res == res);
        own.clone().find(|r| crate::checks::meta_problem(&self.resources[r.res], r.meta).is_none()).or_else(|| Self::pick(list, res))
    }

    fn stream_file(&self, name: &str, res: usize) -> Option<FileRef> {
        Self::pick(self.stream_index.get(&name.to_ascii_lowercase()), res)
    }

    fn join_vehicles(&mut self) {
        let mut vehicles = Vec::new();
        for (ri, res) in self.resources.iter().enumerate() {
            for (mi, m) in res.metas.iter().enumerate() {
                for (i, e) in m.data.vehicles.iter().enumerate() {
                    let key = e.model_name.to_ascii_lowercase();
                    let entry = MetaRef { res: ri, meta: mi, idx: i };
                    let handling = e.handling_id.as_ref().and_then(|h| self.pick_meta(self.handling_index.get(&h.to_ascii_lowercase()), ri));
                    let variation = self.pick_meta(self.variation_index.get(&key), ri);
                    let kits: Vec<KitLink> = variation
                        .map(|v| self.variation(v).kits.clone())
                        .unwrap_or_default()
                        .into_iter()
                        .map(|name| {
                            let kit = self.pick_meta(self.kit_index.get(&name.to_ascii_lowercase()), ri);
                            KitLink { name, kit }
                        })
                        .collect();
                    let mut mods = Vec::new();
                    for k in &kits {
                        let Some(kr) = k.kit else { continue };
                        for m in &self.kit(kr).mods {
                            mods.push(ModPart {
                                kit: k.name.clone(),
                                model_name: m.model_name.clone(),
                                mod_type: m.mod_type.clone(),
                                label: m.label.clone(),
                                file: self.stream_file(&format!("{}.yft", m.model_name), ri),
                            });
                        }
                    }
                    let txd = e.txd_name.clone().unwrap_or_else(|| e.model_name.clone());
                    let files = VehicleFiles {
                        yft: self.stream_file(&format!("{key}.yft"), ri),
                        yft_hi: self.stream_file(&format!("{key}_hi.yft"), ri),
                        ytd: self.stream_file(&format!("{txd}.ytd"), ri),
                        ytd_hi: self.stream_file(&format!("{txd}+hi.ytd"), ri),
                    };
                    let display_name = e
                        .game_name
                        .as_deref()
                        .and_then(|g| self.labels.get(g))
                        .or_else(|| self.labels.get(&e.model_name))
                        .map(String::from);
                    let make = e.make_name.as_deref().map(|m| self.labels.get(m).map(String::from).unwrap_or_else(|| pretty_make(m)));
                    vehicles.push(Vehicle {
                        model: e.model_name.clone(),
                        key,
                        res: ri,
                        entry,
                        display_name,
                        make,
                        handling,
                        variation,
                        kits,
                        mods,
                        files,
                    });
                }
            }
        }
        vehicles.sort_by(|a, b| a.key.cmp(&b.key));
        self.vehicles = vehicles;
    }

    /// The name to show for a car: its label, else a tidied spawn name.
    pub fn nice_name(&self, v: &Vehicle) -> String {
        v.display_name.clone().unwrap_or_else(|| v.model.clone())
    }
}

trait HasRes {
    fn res_index(&self) -> usize;
}
impl HasRes for FileRef {
    fn res_index(&self) -> usize {
        self.res
    }
}
impl HasRes for MetaRef {
    fn res_index(&self) -> usize {
        self.res
    }
}

/// vehicleMakeName is cut to 8 characters in many metas; expand the usual ones.
pub fn pretty_make(raw: &str) -> String {
    let up = raw.trim().to_ascii_uppercase();
    let known = [
        ("DUNDREAR", "Dundreary"),
        ("UBERMACH", "Übermacht"),
        ("DEWBAUCH", "Dewbauchee"),
        ("BENEFAC", "Benefactor"),
        ("BENEFACT", "Benefactor"),
        ("LAMPADAT", "Lampadati"),
        ("ZIRCONIU", "Zirconium"),
        ("BUCKINGH", "Buckingham"),
        ("WESTERNC", "Western"),
        ("CLASSIQU", "Classique"),
        ("PROGENIT", "Progen"),
        ("PROGEN", "Progen"),
        ("OBEY", "Obey"),
        ("BF", "BF"),
        ("MTL", "MTL"),
        ("HVY", "HVY"),
        ("JOBUILT", "JoBuilt"),
    ];
    if let Some((_, nice)) = known.iter().find(|(k, _)| *k == up) {
        return nice.to_string();
    }
    if up.is_empty() || up == "NULL" {
        return String::new();
    }
    up.split('-')
        .map(|p| {
            let mut c = p.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase()).unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join("-")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn joins_metas_kits_and_stream_files_across_resources() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("foo_data");
        fs::create_dir_all(&data).unwrap();
        fs::write(
            data.join("fxmanifest.lua"),
            "data_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'\ndata_file 'CARCOLS_FILE' 'carcols.meta'\ndata_file 'VEHICLE_VARIATION_FILE' 'carvariations.meta'\ndata_file 'HANDLING_FILE' 'handling.meta'",
        )
        .unwrap();
        fs::write(data.join("vehicles.meta"), "<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>Foo</modelName><handlingId>FOOH</handlingId><gameName>FOO</gameName><vehicleMakeName>UBERMACH</vehicleMakeName></Item></InitDatas></CVehicleModelInfo__InitDataList>").unwrap();
        fs::write(data.join("carvariations.meta"), "<CVehicleModelInfoVariation><variationData><Item><modelName>foo</modelName><kits><Item>9_foo_modkit</Item><Item>missing_kit</Item></kits></Item></variationData></CVehicleModelInfoVariation>").unwrap();
        fs::write(data.join("carcols.meta"), "<CVehicleModelInfoVarGlobal><Kits><Item><kitName>9_foo_modkit</kitName><id value=\"9\"/><visibleMods><Item><modelName>foo_bumf</modelName><type>VMT_BUMPER_F</type></Item><Item><modelName>foo_wing</modelName></Item></visibleMods></Item></Kits></CVehicleModelInfoVarGlobal>").unwrap();
        fs::write(data.join("handling.meta"), "<CHandlingDataMgr><HandlingData><Item type=\"CHandlingData\"><handlingName>fooh</handlingName></Item></HandlingData></CHandlingDataMgr>").unwrap();
        fs::write(data.join("labels.lua"), "AddTextEntry('FOO', 'Foo GT')").unwrap();
        // Model files live in a different resource, as in split packs.
        let stream = t.path().join("foo_stream/stream");
        fs::create_dir_all(&stream).unwrap();
        fs::write(t.path().join("foo_stream/fxmanifest.lua"), "").unwrap();
        for f in ["foo.yft", "foo_hi.yft", "foo.ytd", "foo_bumf.yft"] {
            fs::write(stream.join(f), b"RSC7").unwrap();
        }

        let ws = Workspace::load(t.path());
        assert_eq!(ws.vehicles.len(), 1);
        let v = &ws.vehicles[0];
        assert_eq!((v.key.as_str(), ws.nice_name(v).as_str(), v.make.as_deref()), ("foo", "Foo GT", Some("Übermacht")));
        assert!(v.handling.is_some() && v.variation.is_some());
        assert_eq!(v.kits.iter().map(|k| k.kit.is_some()).collect::<Vec<_>>(), vec![true, false]);
        assert_eq!(v.mods.len(), 2);
        assert!(v.mods[0].file.is_some() && v.mods[1].file.is_none());
        let f = &v.files;
        assert!(f.yft.is_some() && f.yft_hi.is_some() && f.ytd.is_some() && f.ytd_hi.is_none());
        assert_eq!(ws.file(f.yft.unwrap()).name_lower, "foo.yft");
    }

    #[test]
    fn a_loaded_meta_wins_over_a_spare_copy() {
        let t = tempfile::tempdir().unwrap();
        let car = t.path().join("car");
        fs::create_dir_all(&car).unwrap();
        fs::write(car.join("fxmanifest.lua"), "files { 'vehicles.meta', 'handling.meta' }
data_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'
data_file 'HANDLING_FILE' 'handling.meta'").unwrap();
        fs::write(car.join("vehicles.meta"), "<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>foo</modelName><handlingId>FOO</handlingId></Item></InitDatas></CVehicleModelInfo__InitDataList>").unwrap();
        let handling = "<CHandlingDataMgr><HandlingData><Item type=\"CHandlingData\"><handlingName>FOO</handlingName></Item></HandlingData></CHandlingDataMgr>";
        // Sorts before handling.meta, and no data_file line loads it.
        fs::write(car.join("handling DELETE OTHER.meta"), handling).unwrap();
        fs::write(car.join("handling.meta"), handling).unwrap();
        let ws = Workspace::load(t.path());
        let h = ws.vehicles[0].handling.unwrap();
        assert_eq!(ws.resources[h.res].metas[h.meta].rel, "handling.meta");
        assert!(crate::checks::vehicle_issues(&ws, &ws.vehicles[0]).iter().all(|i| i.fix.is_none()), "nothing to register");
    }

    #[test]
    fn first_label_registration_wins_across_many_files() {
        let t = tempfile::tempdir().unwrap();
        fs::create_dir_all(t.path().join("car")).unwrap();
        fs::write(t.path().join("car/fxmanifest.lua"), "data_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'").unwrap();
        fs::write(t.path().join("car/vehicles.meta"), "<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>foo</modelName><gameName>SAME</gameName></Item></InitDatas></CVehicleModelInfo__InitDataList>").unwrap();
        for i in 0..64 {
            let r = t.path().join(format!("r{i:02}"));
            fs::create_dir_all(&r).unwrap();
            fs::write(r.join("fxmanifest.lua"), "").unwrap();
            for j in 0..3 {
                fs::write(r.join(format!("l{j}.lua")), format!("AddTextEntry('SAME', 'r{i:02} l{j}')")).unwrap();
            }
        }
        let ws = Workspace::load(t.path());
        assert_eq!(ws.nice_name(&ws.vehicles[0]), "r00 l0");
    }

    #[test]
    fn cached_load_matches_and_follows_changes() {
        let t = tempfile::tempdir().unwrap();
        let (root, cache_dir) = (t.path().join("addons"), t.path().join("cache"));
        let car = root.join("foo");
        fs::create_dir_all(car.join("stream")).unwrap();
        fs::write(car.join("fxmanifest.lua"), "data_file 'VEHICLE_METADATA_FILE' 'vehicles.meta'").unwrap();
        fs::write(car.join("vehicles.meta"), "<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>foo</modelName><gameName>FOO</gameName></Item></InitDatas></CVehicleModelInfo__InitDataList>").unwrap();
        fs::write(car.join("labels.lua"), "AddTextEntry('FOO', 'Foo GT')").unwrap();
        fs::write(car.join("stream/foo.yft"), b"FXAP....").unwrap();
        let summary = |ws: &Workspace| (ws.nice_name(&ws.vehicles[0]), ws.resources[0].files.iter().map(|f| (f.rel.clone(), f.escrowed)).collect::<Vec<_>>());

        let plain = Workspace::load(&root);
        let (first, cache) = Workspace::load_cached(&root, &ScanCache::load(&cache_dir, &root));
        assert_eq!(summary(&first), summary(&plain));
        assert_eq!(cache.len(), 4);
        cache.save(&cache_dir).unwrap();
        let (second, _) = Workspace::load_cached(&root, &ScanCache::load(&cache_dir, &root));
        assert_eq!(summary(&second), summary(&plain));

        // A cached entry is used only while its file is unchanged: give the cache a wrong answer
        // for each file and only the unchanged one is believed.
        let mut lie = ScanCache::new(&root);
        for f in &plain.resources[0].files {
            let labels = (f.name_lower == "labels.lua").then(|| vec![("FOO".to_string(), "From cache".to_string())]);
            lie.insert(&car.join(&f.rel), f.stamp(), ScanEntry { escrowed: false, labels });
        }
        let (ws, _) = Workspace::load_cached(&root, &lie);
        assert_eq!(ws.nice_name(&ws.vehicles[0]), "From cache");
        assert!(!ws.resources[0].files.iter().any(|f| f.escrowed));
        fs::write(car.join("labels.lua"), "AddTextEntry('FOO', 'Foo GT Mk2')").unwrap();
        fs::write(car.join("stream/foo.yft"), b"FXAP.....").unwrap();
        let (ws, _) = Workspace::load_cached(&root, &lie);
        assert_eq!(ws.nice_name(&ws.vehicles[0]), "Foo GT Mk2");
        assert!(ws.resources[0].files.iter().find(|f| f.name_lower == "foo.yft").unwrap().escrowed);
    }
}
