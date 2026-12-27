//! Engine sound diagnostics. Build once, then use `for_car` in vehicle details.
//! Audio lookup is static: scripts can override it and resource start order is unknown.
use crate::{
    checks::{Level, fivem_match},
    conflicts::Place,
    labels::joaat,
    manifest::normalize_rel,
    workspace::Workspace,
};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    hash::Hasher,
    io::Read,
};

#[derive(Debug, Clone, Serialize)]
pub struct Provider {
    pub res: usize,
    pub files: Vec<String>,
    /// Confirmed DAT151 CarAudioSettings record, not just a sound or wavebank label.
    pub car_profile: bool,
    /// Name from a declared and packaged <name>.awc or <name>_npc.awc.
    pub wave_name: bool,
    pub fingerprint: Vec<(String, u64, u64)>,
}
#[derive(Debug, Default)]
pub struct SoundIndex {
    pub names: BTreeMap<String, Vec<Provider>>,
    pub unreadable: Vec<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum SoundKind {
    LinkedCustom,
    ProviderConflict,
    ImplicitCustom,
    ImplicitBaseVehicle,
    MissingSound,
    LocalPackMismatch,
}
#[derive(Debug, Clone, Serialize)]
pub struct SoundFinding {
    pub car: usize,
    pub kind: SoundKind,
    pub level: Level,
    pub sound: String,
    pub text: String,
    pub places: Vec<Place>,
    pub suggested_sound: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum SoundSource {
    /// Representative provider in workspace order, not a claim about runtime load order.
    Custom {
        res: usize,
        linked_by_name: bool,
    },
    BaseGameOrUnknown,
}
#[derive(Debug, Clone, Serialize)]
pub struct SoundInfo {
    pub name: String,
    pub source: SoundSource,
    pub issues: Vec<SoundFinding>,
}
/// Convenience API. For a car list, build SoundIndex once and call its effective_sound.
pub fn effective_sound(ws: &Workspace, car: usize) -> SoundInfo {
    SoundIndex::build(ws).effective_sound(ws, car)
}
/// Explicit audioNameHash, otherwise modelName. Name-linking across resources is normal:
/// the user confirmed gb811s2 against gb_vehicles_audio in game (2026-11-11).
pub fn effective_name(ws: &Workspace, car: usize) -> Option<String> {
    let v = ws.vehicles.get(car)?;
    let e = ws.vehicle_entry(v);
    Some(
        e.audio_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&e.model_name)
            .to_ascii_lowercase(),
    )
}
fn word(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
/// Sidecar format observed on real DAT151/DAT54 nametables: UTF-8/ASCII, NUL terminated.
/// Invalid or unterminated lists are rejected rather than guessed from arbitrary bytes.
pub fn nametable(bytes: &[u8]) -> Vec<String> {
    if bytes.last() != Some(&0) {
        return Vec::new();
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Vec::new();
    };
    text.split('\0')
        .filter(|s| word(s))
        .map(str::to_ascii_lowercase)
        .collect()
}
fn u32_at(b: &[u8], p: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(p..p.checked_add(4)?)?.try_into().ok()?,
    ))
}
// High confidence layout: CodeWalker's RelFile.Load and Dat151RelType.CarAudioSettings=3.
// https://github.com/dexyfex/CodeWalker/blob/master/CodeWalker.Core/GameFiles/FileTypes/RelFile.cs
fn car_hashes(b: &[u8]) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    let parse = || -> Option<Vec<u32>> {
        if u32_at(b, 0)? != 151 {
            return None;
        }
        let len = u32_at(b, 4)? as usize;
        let names = 8usize.checked_add(len)?;
        let index = names
            .checked_add(4)?
            .checked_add(u32_at(b, names)? as usize)?;
        let count = u32_at(b, index)? as usize;
        if count > b.len() / 12 {
            return None;
        }
        let mut found = Vec::new();
        for i in 0..count {
            let p = index.checked_add(4)?.checked_add(i.checked_mul(12)?)?;
            let hash = u32_at(b, p)?;
            let offset = u32_at(b, p + 4)? as usize;
            let size = u32_at(b, p + 8)? as usize;
            if size == 0 || offset.checked_add(size)? > len {
                return None;
            }
            if *b.get(8 + offset)? == 3 {
                found.push(hash);
            }
        }
        Some(found)
    };
    if let Some(found) = parse() {
        out.extend(found);
    }
    out
}
fn pack_key(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    let stem = file.split(".dat").next().unwrap_or(file);
    stem.strip_suffix("_game")
        .or_else(|| stem.strip_suffix("_sounds"))
        .or_else(|| stem.strip_suffix("_amp"))
        .unwrap_or(stem)
        .trim_start_matches("dlc_")
        .to_ascii_lowercase()
}
fn fingerprint(path: &std::path::Path) -> std::io::Result<(u64, u64)> {
    let mut f = fs::File::open(path)?;
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    let mut buf = [0u8; 65536];
    let mut len = 0;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.write(&buf[..n]);
        len += n as u64;
    }
    Ok((len, hash.finish()))
}
impl SoundIndex {
    /// Only declared, packaged audio assets count. Nametables are lookup sidecars,
    /// not runtime assets: they need not themselves appear in `files`.
    pub fn build(ws: &Workspace) -> Self {
        let mut out = Self::default();
        let mut requested: BTreeMap<u32, BTreeSet<String>> = BTreeMap::new();
        for car in 0..ws.vehicles.len() {
            if let Some(name) = effective_name(ws, car) {
                requested.entry(joaat(&name)).or_default().insert(name);
            }
        }
        for (ri, r) in ws.resources.iter().enumerate() {
            let Some(man) = r.manifest.as_ref().filter(|m| m.unreadable.is_none()) else {
                continue;
            };
            let mut groups: BTreeMap<
                String,
                (BTreeMap<String, bool>, Vec<String>, Vec<(String, u64, u64)>),
            > = BTreeMap::new();
            let mut wave_names: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
            let inventory: BTreeMap<_, _> = r
                .files
                .iter()
                .map(|f| (f.rel.to_ascii_lowercase(), f))
                .collect();
            for f in &r.files {
                if f.escrowed || !man.files.iter().any(|p| fivem_match(p, &f.rel)) {
                    continue;
                }
                let low = f.rel.to_ascii_lowercase();
                let mut selected = None;
                for d in &man.data_files {
                    let kind = d.kind.to_ascii_uppercase();
                    let path = normalize_rel(&d.path);
                    let suffix = match kind.as_str() {
                        "AUDIO_GAMEDATA" => "151.rel",
                        "AUDIO_SOUNDDATA" => "54.rel",
                        "AUDIO_SYNTHDATA" => "10.rel",
                        _ => "",
                    };
                    if !suffix.is_empty() && low.ends_with(suffix) {
                        let logical = &f.rel[..f.rel.len() - suffix.len()];
                        if fivem_match(&path, logical) || fivem_match(&path, &f.rel) {
                            selected = Some((pack_key(logical), kind));
                            break;
                        }
                    } else if kind == "AUDIO_WAVEPACK" && low.ends_with(".awc") {
                        let folder = f.rel.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
                        if fivem_match(path.trim_end_matches('/'), folder) {
                            selected = Some((pack_key(folder), kind));
                            break;
                        }
                    }
                }
                let Some((key, kind)) = selected else {
                    continue;
                };
                let Ok((size, hash)) = fingerprint(&r.root.join(&f.rel)) else {
                    out.unreadable.push(format!("{}/{}", r.name, f.rel));
                    continue;
                };
                let group = groups.entry(key.clone()).or_default();
                group.1.push(f.rel.clone());
                group.2.push((f.name_lower.clone(), size, hash));
                if kind == "AUDIO_WAVEPACK" {
                    group.0.entry(key.clone()).or_insert(false);
                    let stem = f.name_lower.strip_suffix(".awc").unwrap_or(&f.name_lower);
                    let name = stem.strip_suffix("_npc").unwrap_or(stem).to_owned();
                    if word(&name) {
                        group.0.entry(name.clone()).or_insert(false);
                        wave_names.entry(key).or_default().insert(name);
                    }
                    continue;
                }
                if kind == "AUDIO_SYNTHDATA" {
                    continue;
                }
                let hashes = if kind == "AUDIO_GAMEDATA" {
                    fs::read(r.root.join(&f.rel))
                        .map(|b| car_hashes(&b))
                        .unwrap_or_default()
                } else {
                    BTreeSet::new()
                };
                // RELs work without nametables. Resolve known car lookup names by hash,
                // and verify the filename-derived candidate before using it as a fix.
                if hashes.contains(&joaat(&key)) {
                    group.0.insert(key.clone(), true);
                }
                for hash in &hashes {
                    if let Some(names) = requested.get(hash) {
                        for name in names {
                            group.0.insert(name.clone(), true);
                        }
                    }
                }
                let side = format!("{}nametable", &low[..low.len() - 3]);
                let Some(side) = inventory.get(&side).filter(|s| !s.escrowed) else {
                    continue;
                };
                let Ok(raw) = fs::read(r.root.join(&side.rel)) else {
                    continue;
                };
                for name in nametable(&raw) {
                    let profile = hashes.contains(&joaat(&name));
                    *group.0.entry(name).or_default() |= profile;
                }
            }
            for (key, (names, mut files, mut fingerprints)) in groups {
                files.sort();
                fingerprints.sort();
                for (name, car_profile) in names {
                    let wave_name = wave_names
                        .get(&key)
                        .is_some_and(|names| names.contains(&name));
                    out.names.entry(name).or_default().push(Provider {
                        res: ri,
                        files: files.clone(),
                        car_profile,
                        wave_name,
                        fingerprint: fingerprints.clone(),
                    });
                }
            }
        }
        out
    }
    pub fn for_car(&self, ws: &Workspace, car: usize) -> Vec<SoundFinding> {
        let Some(v) = ws.vehicles.get(car) else {
            return Vec::new();
        };
        let e = ws.vehicle_entry(v);
        let sound = effective_name(ws, car).unwrap();
        let explicit = e
            .audio_name
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        let providers = self.names.get(&sound).map(Vec::as_slice).unwrap_or(&[]);
        let engines: Vec<_> = providers
            .iter()
            .filter(|p| p.car_profile || p.wave_name)
            .collect();
        let mut places = vec![Place {
            res: v.entry.res,
            file: ws.resources[v.entry.res].metas[v.entry.meta].rel.clone(),
            line: Some(e.line),
            definition_span: None,
            detail: format!(
                "{}: audioNameHash {}",
                e.model_name,
                if explicit {
                    sound.as_str()
                } else {
                    "empty; model-name lookup"
                }
            ),
        }];
        for p in providers {
            for file in &p.files {
                places.push(Place {
                    res: p.res,
                    file: file.clone(),
                    line: None,
                    definition_span: None,
                    detail: format!("audio provider {}", ws.resources[p.res].name),
                });
            }
        }
        let mut out = Vec::new();
        let mut emit = |kind, level, text: String, suggested_sound| {
            out.push(SoundFinding {
                car,
                kind,
                level,
                sound: sound.clone(),
                text,
                places: places.clone(),
                suggested_sound,
            })
        };
        if !engines.is_empty() {
            let names: BTreeSet<_> = engines
                .iter()
                .map(|p| ws.resources[p.res].name.as_str())
                .collect();
            emit(
                SoundKind::LinkedCustom,
                Level::Info,
                format!(
                    "Engine sound: {sound} (custom, from {}{})",
                    names.into_iter().collect::<Vec<_>>().join(", "),
                    if explicit { "" } else { ", linked by name" }
                ),
                None,
            );
        } else if explicit && !known_base(&sound) {
            emit(
                SoundKind::MissingSound,
                Level::Warning,
                format!(
                    "{sound} has no verified car-audio profile in these resources; fine if it is a base-game engine sound like ADDER or an opaque sound pack. If unavailable at runtime, the car may use another/default sound or be silent."
                ),
                None,
            );
        } else if !explicit && known_base(&sound) {
            emit(
                SoundKind::ImplicitBaseVehicle,
                Level::Info,
                format!(
                    "audioNameHash is empty and {sound} is a known base-game vehicle name. The model-name lookup may borrow its original engine sound; fine if this is an intentional replacement."
                ),
                None,
            );
        }
        if let Some(first) = engines.first() {
            if engines
                .iter()
                .any(|p| p.res != first.res && p.fingerprint != first.fingerprint)
            {
                emit(
                    SoundKind::ProviderConflict,
                    Level::Warning,
                    format!(
                        "Several resources provide {sound} with different audio files. Load order can override the profile or wavebank, so the engine may sound different depending on which resource loads last."
                    ),
                    None,
                );
            }
        }
        // A valid name-linked or explicit sound never needs a fix. Co-location alone
        // is not evidence of a typo: separate audio resources are the normal setup.
        if explicit && providers.is_empty() && !known_base(&sound) {
            let model = e.model_name.to_ascii_lowercase();
            let candidates: Vec<_> = self
                .names
                .iter()
                .filter(|(name, ps)| {
                    ps.iter().any(|p| p.car_profile || p.wave_name)
                        && (name.as_str() == model
                            || (close_name(&sound, name)
                                && (close_name(&model, name) || ps.iter().any(|p| p.res == v.res)))
                            || rename_stem(name) == rename_stem(&model))
                })
                .collect();
            if candidates.len() == 1 {
                let (name, ps) = candidates[0];
                emit(
                    SoundKind::LocalPackMismatch,
                    Level::Warning,
                    format!(
                        "audioNameHash {sound} was not found in these resources. Custom sound {name} matches this car's spawn name or differs by a likely typo/rename suffix. If that is the intended engine, set audioNameHash to {name}; confirm the choice before applying."
                    ),
                    Some(name.clone()),
                );
                let finding = out.last_mut().unwrap();
                for p in ps.iter().filter(|p| p.car_profile || p.wave_name) {
                    for file in &p.files {
                        finding.places.push(Place {
                            res: p.res,
                            file: file.clone(),
                            line: None,
                            definition_span: None,
                            detail: format!(
                                "suggested sound {name}, from {}",
                                ws.resources[p.res].name
                            ),
                        });
                    }
                }
            }
        }
        out.sort_by_key(|f| (f.level, f.kind));
        out
    }
    /// Invalid car indices return an empty name and no issues.
    pub fn effective_sound(&self, ws: &Workspace, car: usize) -> SoundInfo {
        let name = effective_name(ws, car).unwrap_or_default();
        let source = ws
            .vehicles
            .get(car)
            .and_then(|v| {
                self.names
                    .get(&name)?
                    .iter()
                    .find(|p| p.car_profile || p.wave_name)
                    .map(|p| SoundSource::Custom {
                        res: p.res,
                        linked_by_name: ws
                            .vehicle_entry(v)
                            .audio_name
                            .as_deref()
                            .is_none_or(|s| s.trim().is_empty()),
                    })
            })
            .unwrap_or(SoundSource::BaseGameOrUnknown);
        SoundInfo {
            name,
            source,
            issues: self.for_car(ws, car),
        }
    }
    pub fn scan(&self, ws: &Workspace) -> Vec<SoundFinding> {
        (0..ws.vehicles.len())
            .flat_map(|car| self.for_car(ws, car))
            .collect()
    }
}
fn rename_stem(name: &str) -> &str {
    name.strip_suffix("_old")
        .or_else(|| name.strip_suffix("_new"))
        .unwrap_or(name)
}
// One insertion, deletion or substitution; avoid fuzzy suggestions for short names.
fn close_name(a: &str, b: &str) -> bool {
    if a.len() < 4 || b.len() < 4 || a.len().abs_diff(b.len()) > 1 {
        return false;
    }
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j, mut edits) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        if a[i] == b[j] {
            i += 1;
            j += 1;
            continue;
        }
        edits += 1;
        if edits > 1 {
            return false;
        }
        if a.len() >= b.len() {
            i += 1;
        }
        if b.len() >= a.len() {
            j += 1;
        }
    }
    edits + (i < a.len()) as usize + (j < b.len()) as usize <= 1
}
// Stock vehicle-name snapshot from FiveM VehicleHash.cs, retrieved 2026-11-11.
// Only enum names whose lowercase joaat equals their declared model hash are retained.
// This is a reliable positive allowlist, not proof that an absent name is non-stock.
// https://github.com/citizenfx/fivem/blob/master/code/client/clrcore/External/VehicleHash.cs
fn known_base(name: &str) -> bool {
    static NAMES: std::sync::OnceLock<BTreeSet<&'static str>> = std::sync::OnceLock::new();
    NAMES
        .get_or_init(|| STOCK_VEHICLES.split_whitespace().collect())
        .contains(name)
}
const STOCK_VEHICLES: &str = "
adder
airbus
airtug
akuma
alpha
ambulance
annihilator
apc
ardent
armytanker
armytrailer
armytrailer2
asea
asea2
asterope
avarus
bagger
baletrailer
baller
baller2
baller3
baller4
baller5
baller6
banshee
banshee2
barracks
barracks2
barracks3
bati
bati2
benson
besra
bestiagts
bf400
bfinjection
biff
bifta
bison
bison2
bison3
bjxl
blade
blazer
blazer2
blazer3
blazer4
blazer5
blimp
blimp2
blista
blista2
blista3
bmx
boattrailer
bobcatxl
bodhi2
boxville
boxville2
boxville3
boxville4
boxville5
brawler
brickade
brioso
btype
btype2
btype3
buccaneer
buccaneer2
buffalo
buffalo2
buffalo3
bulldozer
bullet
burrito
burrito2
burrito3
burrito4
burrito5
bus
buzzard
buzzard2
cablecar
caddy
caddy2
caddy3
camper
carbonizzare
carbonrs
cargobob
cargobob2
cargobob3
cargobob4
cargoplane
casco
cavalcade
cavalcade2
cheetah
cheetah2
chimera
chino
chino2
cliffhanger
coach
cog55
cog552
cogcabrio
cognoscenti
cognoscenti2
comet2
comet3
contender
coquette
coquette2
coquette3
cruiser
crusader
cuban800
cutter
daemon
daemon2
defiler
diablous
diablous2
dilettante
dilettante2
dinghy
dinghy2
dinghy3
dinghy4
dloader
docktrailer
docktug
dodo
dominator
dominator2
double
dubsta
dubsta2
dubsta3
dukes
dukes2
dump
dune
dune2
dune3
dune4
dune5
duster
elegy
elegy2
emperor
emperor2
emperor3
enduro
entityxf
esskey
exemplar
f620
faction
faction2
faction3
faggio
faggio2
faggio3
fbi
fbi2
fcr
fcr2
felon
felon2
feltzer2
feltzer3
firetruk
fixter
flatbed
fmj
forklift
fq2
freight
freightcar
freightcont1
freightcont2
freightgrain
freighttrailer
frogger
frogger2
fugitive
furoregt
fusilade
futo
gargoyle
gauntlet
gauntlet2
gburrito
gburrito2
glendale
gp1
graintrailer
granger
gresley
guardian
habanero
hakuchou
hakuchou2
halftrack
handler
hauler
hauler2
hexer
hotknife
huntley
hydra
infernus
infernus2
ingot
innovation
insurgent
insurgent2
insurgent3
intruder
issi2
italigtb
italigtb2
jackal
jb700
jester
jester2
jet
jetmax
journey
kalahari
khamelion
kuruma
kuruma2
landstalker
lazer
le7b
lectro
lguard
limo2
lurcher
luxor
luxor2
lynx
mamba
mammatus
manana
manchez
marquis
marshall
massacro
massacro2
maverick
mesa
mesa2
mesa3
metrotrain
miljet
minivan
minivan2
mixer
mixer2
monroe
monster
moonbeam
moonbeam2
mower
mule
mule2
mule3
nemesis
nero
nero2
nightblade
nightshade
nightshark
nimbus
ninef
ninef2
omnis
oppressor
oracle
oracle2
osiris
packer
panto
paradise
patriot
pbus
pcj
penetrator
penumbra
peyote
pfister811
phantom
phantom2
phantom3
phoenix
picador
pigalle
police
police2
police3
police4
policeb
policeold1
policeold2
policet
polmav
pony
pony2
pounder
prairie
pranger
predator
premier
primo
primo2
proptrailer
prototipo
radi
raketrailer
rallytruck
rancherxl
rancherxl2
rapidgt
rapidgt2
raptor
ratbike
ratloader
ratloader2
reaper
rebel
rebel2
regina
rentalbus
rhapsody
rhino
riot
ripley
rocoto
romero
rubble
ruffian
ruiner
ruiner2
ruiner3
rumpo
rumpo2
rumpo3
ruston
sabregt
sabregt2
sadler
sadler2
sanchez
sanchez2
sanctus
sandking
sandking2
savage
schafter2
schafter3
schafter4
schafter5
schafter6
schwarzer
scorcher
scrap
seashark
seashark2
seashark3
seminole
sentinel
sentinel2
serrano
seven70
shamal
sheava
sheriff
sheriff2
shotaro
skylift
slamvan
slamvan2
slamvan3
sovereign
specter
specter2
speeder
speeder2
speedo
speedo2
squalo
stalion
stalion2
stanier
stinger
stingergt
stockade
stockade3
stratum
stretch
stunt
submersible
submersible2
sultan
sultanrs
suntrap
superd
supervolito
supervolito2
surano
surfer
surfer2
surge
swift
swift2
t20
taco
tailgater
tampa
tampa2
tampa3
tanker
tanker2
tankercar
taxi
technical
technical2
technical3
tempesta
thrust
tiptruck
tiptruck2
titan
torero
tornado
tornado2
tornado3
tornado4
tornado5
tornado6
toro
toro2
tourbus
towtruck
towtruck2
tr2
tr3
tr4
tractor
tractor2
tractor3
trailerlarge
trailerlogs
trailers
trailers2
trailers3
trailers4
trailersmall
trailersmall2
trash
trash2
trflat
tribike
tribike2
tribike3
trophytruck
trophytruck2
tropic
tropic2
tropos
tug
turismo2
turismor
tvtrailer
tyrus
utillitruck
utillitruck2
utillitruck3
vacca
vader
vagner
valkyrie
valkyrie2
velum
velum2
verlierer2
vestra
vigero
vindicator
virgo
virgo2
virgo3
volatus
voltic
voltic2
voodoo
voodoo2
vortex
warrener
washington
wastelander
windsor
windsor2
wolfsbane
xa21
xls
xls2
youga
youga2
zentorno
zion
zion2
zombiea
zombieb
ztype
";
