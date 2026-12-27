//! Server-wide collisions. Reads only the loaded workspace; never changes pack files.
//! All discovered resources are considered together, including inactive/unregistered metas.
//! Missing vanilla assets cannot be proved without the target game build's archives.
use crate::{checks::Level, workspace::Workspace, xml};
use serde::Serialize;
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
pub enum ConflictKind {
    ModKitId,
    ModKitName,
    MissingModKit,
    ModKitRange,
    SirenId,
    MissingSiren,
    SirenRange,
    LightId,
    MissingLight,
    LightRange,
    SpawnName,
    HandlingName,
    StreamFile,
    SharedModPart,
    ModPartFile,
    TxdParent,
    VariationName,
    AudioLimit,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Place {
    pub res: usize,
    pub file: String,
    pub line: Option<u32>,
    pub detail: String,
    /// Exact definition in the scanned meta text. A display line can contain many items.
    /// Non-definition locations (a car referring to an ID, for example) never identify a write target.
    #[serde(skip)]
    pub(crate) definition_span: Option<std::ops::Range<usize>>,
}

impl Place {
    fn definition(mut self, span: &std::ops::Range<usize>) -> Self {
        self.definition_span = Some(span.clone());
        self
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Conflict {
    pub kind: ConflictKind,
    pub level: Level,
    pub key: String,
    pub text: String,
    pub places: Vec<Place>,
}
struct Definition<'a> {
    place: Place,
    body: &'a str,
}
type Definitions<'a> = HashMap<String, Vec<Definition<'a>>>;
type Places = HashMap<String, Vec<Place>>;
fn add<'a>(map: &mut Definitions<'a>, key: &str, place: Place, body: &'a str) {
    map.entry(key.to_ascii_lowercase())
        .or_default()
        .push(Definition { place, body });
}
fn push(
    out: &mut Vec<Conflict>,
    kind: ConflictKind,
    level: Level,
    key: String,
    text: &str,
    places: Vec<Place>,
) {
    out.push(Conflict {
        kind,
        level,
        key,
        text: text.into(),
        places,
    });
}
// Structural equality ignores comments, indentation and attribute order, but preserves
// text case, child order and values. No lossy hash determines whether two blocks agree.
pub(crate) fn canonical(src: &str) -> String {
    fn token(out: &mut String, value: &str) {
        out.push_str(&value.len().to_string());
        out.push(':');
        out.push_str(value);
    }
    let Some(doc) = xml::parse(src) else { return src.to_owned() };
    let mut result = String::new();
    let mut stack = vec![(doc.root_element(), false)];
    while let Some((n, closing)) = stack.pop() {
        if closing {
            result.push('/');
        } else if n.is_element() {
            result.push('<');
            token(&mut result, n.tag_name().name());
            let mut attrs: Vec<_> = n.attributes().map(|a| (a.name(), a.value())).collect();
            attrs.sort_unstable();
            for (k, v) in attrs {
                token(&mut result, k);
                token(&mut result, v);
            }
            result.push('>');
            stack.push((n, true));
            stack.extend(n.children().rev().map(|child| (child, false)));
        } else if n.is_text() {
            let t = n.text().unwrap_or("").trim();
            if !t.is_empty() {
                token(&mut result, t);
            }
        }
    }
    result
}
fn duplicates(
    out: &mut Vec<Conflict>,
    map: Definitions<'_>,
    kind: ConflictKind,
    level: Level,
    consequence: &str,
) {
    for (key, defs) in map {
        if defs.len() < 2 {
            continue;
        }
        let first = std::cell::OnceCell::new();
        let same = defs[1..].iter().all(|d| {
            d.body == defs[0].body
                || canonical(d.body) == *first.get_or_init(|| canonical(defs[0].body))
        });
        push(
            out,
            kind,
            if same { Level::Info } else { level },
            key,
            if same {
                "The same definition is present more than once. Fine if these are intentional copies; keeping both is redundant."
            } else {
                consequence
            },
            defs.into_iter().map(|d| d.place).collect(),
        );
    }
}

/// Scan in-memory metadata and the stream inventory. Results and places have stable ordering.
/// Missing references are qualified: this folder is not a complete inventory of GTA V.
/// Cost is linear in inventory/XML size, plus sorting the reported findings.
pub fn scan(ws: &Workspace) -> Vec<Conflict> {
    use ConflictKind::*;
    let mut out = Vec::new();
    let (mut kits, mut kit_ids, mut sirens, mut lights, mut spawns, mut handling, mut variations) = (
        Definitions::new(),
        Definitions::new(),
        Definitions::new(),
        Definitions::new(),
        Definitions::new(),
        Definitions::new(),
        Definitions::new(),
    );
    let (mut kit_refs, mut siren_refs, mut light_refs, mut parents, mut parts) = (
        Places::new(),
        Places::new(),
        Places::new(),
        Places::new(),
        Places::new(),
    );
    let mut kit_cars: HashMap<String, HashSet<String>> = HashMap::new();
    let mut ranges: HashMap<(ConflictKind, LevelKey, String), Vec<Place>> = HashMap::new();
    for (ri, r) in ws.resources.iter().enumerate() {
        for m in &r.metas {
            let p = |line, detail: String| Place {
                res: ri,
                file: m.rel.clone(),
                line: Some(line),
                detail,
                definition_span: None,
            };
            let body = |span: &std::ops::Range<usize>| m.text.get(span.clone()).unwrap_or("");
            for k in &m.data.kits {
                let place = p(
                    k.line,
                    format!(
                        "kit {} (id {})",
                        k.kit_name,
                        k.id_raw.as_deref().unwrap_or("missing")
                    ),
                ).definition(&k.span);
                add(&mut kits, &k.kit_name, place.clone(), body(&k.span));
                if let Some(id) = k.id {
                    add(&mut kit_ids, &id.to_string(), place.clone(), body(&k.span));
                }
                if let Some(raw) = &k.id_raw {
                    // High confidence: FiveM ModKitIdRelocation.cpp uses uint16_t and
                    // NUM_MODKIT_INDICES=65536 (vanilla's 1024-slot limit does not apply).
                    // https://github.com/citizenfx/fivem/blob/master/code/components/gta-streaming-five/src/ModKitIdRelocation.cpp
                    if invalid_kit_id(k.id) {
                        ranges
                            .entry((ModKitRange, LevelKey::Error, raw.clone()))
                            .or_default()
                            .push(place);
                    }
                }
                for part in &k.mods {
                    parts
                        .entry(part.model_name.to_ascii_lowercase())
                        .or_default()
                        .push(p(part.line, k.kit_name.to_ascii_lowercase()));
                }
            }
            for (blocks, map, kind, is_siren) in [
                (&m.data.sirens, &mut sirens, SirenRange, true),
                (&m.data.lights, &mut lights, LightRange, false),
            ] {
                for b in blocks {
                    let Some(id) = b.id else { continue };
                    let place = p(
                        b.line,
                        format!(
                            "{} id {id} ({})",
                            if is_siren { "siren" } else { "light" },
                            b.name.as_deref().unwrap_or("unnamed")
                        ),
                    ).definition(&b.span);
                    add(map, &id.to_string(), place.clone(), body(&b.span));
                    check_range(&mut ranges, kind, id, place, true);
                }
            }
            for v in &m.data.variations {
                let place = p(v.line, format!("car {}", v.model_name));
                add(&mut variations, &v.model_name, place.clone(), body(&v.span));
                for kit in &v.kits {
                    let key = kit.to_ascii_lowercase();
                    kit_refs.entry(key.clone()).or_default().push(place.clone());
                    kit_cars
                        .entry(key)
                        .or_default()
                        .insert(v.model_name.to_ascii_lowercase());
                }
                for (id, refs, kind) in [
                    (v.siren_settings, &mut siren_refs, SirenRange),
                    (v.light_settings, &mut light_refs, LightRange),
                ] {
                    if let Some(id) = id {
                        refs.entry(id.to_string()).or_default().push(place.clone());
                        check_range(&mut ranges, kind, id, place.clone(), false);
                    }
                }
            }
            for v in &m.data.vehicles {
                add(
                    &mut spawns,
                    &v.model_name,
                    p(v.line, v.model_name.clone()),
                    body(&v.span),
                );
            }
            for h in &m.data.handling {
                add(
                    &mut handling,
                    &h.handling_name,
                    p(h.line, h.handling_name.clone()).definition(&h.span),
                    body(&h.span),
                );
            }
            for t in &m.data.txd_relationships {
                parents
                    .entry(t.child.to_ascii_lowercase())
                    .or_default()
                    .push(p(t.line, t.parent.to_ascii_lowercase()));
            }
        }
    }
    for (key, places) in kit_refs {
        if key != "0_default_modkit" && !kits.contains_key(&key) {
            push(
                &mut out,
                MissingModKit,
                Level::Info,
                key,
                "This kit is not defined in the scanned folder, so its tuning options may be unavailable. Fine if it is supplied by GTA V or another resource outside this scan.",
                places,
            );
        }
    }
    // No invented base-game lists: absent byte-sized IDs are deliberately left alone.
    // Extended siren IDs are custom; they can be checked against this folder reliably.
    for (refs, defs, kind) in [
        (siren_refs, &sirens, MissingSiren),
        (light_refs, &lights, MissingLight),
    ] {
        for (key, places) in refs {
            if key.parse::<u64>().is_ok_and(|id| id > 255) && !defs.contains_key(&key) {
                push(
                    &mut out,
                    kind,
                    Level::Warning,
                    key,
                    "No matching setting exists in the scanned folder. The car's lights may be missing or use the wrong pattern. Fine if another loaded resource supplies it; the ID range must also be supported.",
                    places,
                );
            }
        }
    }
    // Same-name kit duplicates are reported once under ModKitName, not again by ID.
    kit_ids.retain(|_, defs| {
        defs.iter()
            .map(|d| &d.place.detail)
            .collect::<HashSet<_>>()
            .len()
            > 1
    });
    duplicates(
        &mut out,
        kit_ids,
        ModKitId,
        Level::Error,
        "Different kits use the same numeric ID. Tuning options can disappear or fit the wrong car; assign each distinct kit its own ID.",
    );
    duplicates(
        &mut out,
        kits,
        ModKitName,
        Level::Error,
        "Different definitions use the same kit name. Cars referencing it can receive the wrong tuning parts.",
    );
    duplicates(
        &mut out,
        sirens,
        SirenId,
        Level::Warning,
        "Different siren blocks use the same ID. Emergency lights can flash another vehicle's pattern.",
    );
    duplicates(
        &mut out,
        lights,
        LightId,
        Level::Warning,
        "Different light blocks use the same ID. Headlights and tail lights can use the wrong colors or settings.",
    );
    duplicates(
        &mut out,
        spawns,
        SpawnName,
        Level::Warning,
        "Several vehicle definitions use this spawn name. Only one can apply; the car can use another pack's settings. Fine if this is an intentional replacement.",
    );
    duplicates(
        &mut out,
        handling,
        HandlingName,
        Level::Warning,
        "Several handling definitions use this name. Cars can get another pack's physics. Fine if this is an intentional handling replacement.",
    );
    duplicates(
        &mut out,
        variations,
        VariationName,
        Level::Warning,
        "Different variation blocks name the same car. Its colors, tuning kit and lighting can come from the wrong pack.",
    );
    for (key, places) in parents {
        if places
            .iter()
            .map(|p| &p.detail)
            .collect::<HashSet<_>>()
            .len()
            > 1
        {
            push(
                &mut out,
                TxdParent,
                Level::Warning,
                key,
                "The same texture dictionary has different parents. Shared textures may be missing or come from another pack.",
                places,
            );
        }
    }
    for (key, places) in &parts {
        let owners: HashSet<_> = places
            .iter()
            .filter_map(|p| kit_cars.get(&p.detail))
            .flatten()
            .collect();
        let kit_count = places
            .iter()
            .map(|p| &p.detail)
            .collect::<HashSet<_>>()
            .len();
        if owners.len() > 1 && kit_count > 1 {
            push(
                &mut out,
                SharedModPart,
                Level::Info,
                key.clone(),
                "Kits for different cars use this visible mod model. They will share its streamed geometry; fine if this is an intentional shared part.",
                places.clone(),
            );
        }
    }
    for (key, files) in &ws.stream_index {
        if files.len() < 2 {
            continue;
        }
        let first = ws.file(files[0]);
        if files.iter().all(|f| ws.file(*f).size == first.size) {
            continue;
        }
        let places = files
            .iter()
            .map(|f| {
                let file = ws.file(*f);
                Place {
                    res: f.res,
                    file: file.rel.clone(),
                    line: None,
                    detail: format!("{} bytes", file.size),
                    definition_span: None,
                }
            })
            .collect();
        let kind = if key
            .strip_suffix(".yft")
            .is_some_and(|stem| parts.contains_key(stem))
        {
            ModPartFile
        } else {
            StreamFile
        };
        push(
            &mut out,
            kind,
            Level::Warning,
            key.clone(),
            "Different-sized files use the same streamed name. Only one asset can resolve under that name; cars or tuning parts can show the wrong model or textures. Fine if this is an intentional replacement.",
            places,
        );
    }
    for ((kind, level, key), places) in ranges {
        let text = match kind {
            ModKitRange => {
                "This kit ID is outside FiveM's unsigned 16-bit range (0..65535). Its tuning options cannot be addressed reliably."
            }
            LightRange => {
                "This light setting ID exceeds the byte-sized range (0..255). The car can use the wrong lighting settings."
            }
            _ if level == LevelKey::Warning => {
                "This siren ID exceeds the normal 1..254 range. Emergency lights can use the wrong pattern on unmodified clients. Fine if every client has a compatible SirenSetting Limit Adjuster (extended IDs 256..65534)."
            }
            _ => {
                "This siren ID is reserved (0, 255 or 65535) or exceeds the extended limit (65534). Emergency lighting cannot resolve it reliably."
            }
        };
        push(
            &mut out,
            kind,
            if level == LevelKey::Error {
                Level::Error
            } else {
                Level::Warning
            },
            key,
            text,
            places,
        );
    }
    audio_limit(ws, &mut out);
    for c in &mut out {
        c.places.sort_by(|a, b| {
            (&a.res, &a.file, &a.line, &a.detail).cmp(&(&b.res, &b.file, &b.line, &b.detail))
        });
        c.places.dedup();
    }
    out.sort_by(|a, b| (a.level, a.kind, &a.key).cmp(&(b.level, b.kind, &b.key)));
    out
}
/// Add-on audio data files FiveM loads reliably per kind. Each `AUDIO_GAMEDATA`, `AUDIO_SOUNDDATA`
/// and `AUDIO_SYNTHDATA` file takes one slot of its kind; slot numbers are 8 bits (256) and the
/// game itself uses part of them, so servers lose sounds from about 175-190 add-on files
/// (citizenfx/fivem#2515, #2184, PR #4264).
pub const AUDIO_FILE_LIMIT: usize = 175;
const AUDIO_FILE_WARN: usize = 150;

/// One finding per audio data kind in use: how many of its slots these resources take.
fn audio_limit(ws: &Workspace, out: &mut Vec<Conflict>) {
    for (kind, suffix, what) in [
        ("AUDIO_GAMEDATA", "151.rel", "game data (_game.dat)"),
        ("AUDIO_SOUNDDATA", "54.rel", "sound data (_sounds.dat)"),
        ("AUDIO_SYNTHDATA", "10.rel", "synth data (_amp.dat)"),
    ] {
        let mut places = Vec::new();
        for (ri, r) in ws.resources.iter().enumerate() {
            let Some(m) = &r.manifest else { continue };
            let mut seen = HashSet::new();
            for df in m.data_files.iter().filter(|d| d.kind.eq_ignore_ascii_case(kind)) {
                let pattern = format!("{}{suffix}", df.path).to_ascii_lowercase();
                for f in &r.files {
                    let rel = f.rel.to_ascii_lowercase();
                    if crate::checks::fivem_match(&pattern, &rel) && seen.insert(rel) {
                        places.push(Place {
                            res: ri,
                            file: m.file_name.clone(),
                            line: Some(df.line as u32),
                            detail: f.rel.clone(),
                            definition_span: None,
                        });
                    }
                }
            }
        }
        let n = places.len();
        if n == 0 {
            continue;
        }
        // Where the slots go: the biggest users first.
        let mut per_res: HashMap<usize, usize> = HashMap::new();
        for p in &places {
            *per_res.entry(p.res).or_default() += 1;
        }
        let mut top: Vec<(usize, usize)> = per_res.into_iter().collect();
        top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        let mut users: Vec<String> = top.iter().take(5).map(|(r, c)| format!("{} {c}", ws.resources[*r].name)).collect();
        if top.len() > 5 {
            users.push(format!("{} more resources {}", top.len() - 5, top[5..].iter().map(|t| t.1).sum::<usize>()));
        }
        let users = format!(" Used by: {}.", users.join(", "));
        let (level, text) = if n > AUDIO_FILE_LIMIT {
            (Level::Error, format!("{n} add-on audio {what} files. FiveM only loads about {AUDIO_FILE_LIMIT} of each kind (256 slots, part of them used by the game); past that, some add-on engine and siren sounds go silent or play the wrong sound, with nothing in the logs. Merge your own sound resources with Packs, which combines their audio files into one of each kind, or stop the ones you don't use. Only resources you start count.{users}"))
        } else if n > AUDIO_FILE_WARN {
            (Level::Warning, format!("{n} add-on audio {what} files, close to FiveM's limit of about {AUDIO_FILE_LIMIT} of each kind. Past it, some add-on sounds go silent or play the wrong sound. Packs can merge your own sound resources into one file of each kind. Only resources you start count.{users}"))
        } else {
            (Level::Info, format!("{n} add-on audio {what} files, of about {AUDIO_FILE_LIMIT} FiveM can load of each kind ({} left). Only resources you start count.{users}", AUDIO_FILE_LIMIT - n))
        };
        out.push(Conflict { kind: ConflictKind::AudioLimit, level, key: format!("{n} {what} files"), text, places });
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum LevelKey {
    Error,
    Warning,
}
pub(crate) fn invalid_kit_id(id: Option<u64>) -> bool {
    id.is_none_or(|id| id > u16::MAX as u64)
}

/// Pack checks and the scanner must agree, including on zero as a reference.
pub(crate) fn setting_level(siren: bool, id: u64, definition: bool) -> Option<Level> {
    // CodeWalker PSO schema gives lightSettings and sirenSettings UByte storage (high confidence).
    // https://github.com/dexyfex/CodeWalker/blob/master/CodeWalker.Core/GameFiles/MetaTypes/PsoTypes.cs
    // SSLA's author documents reserved 0/255/65535 and per-client installation.
    // 0 is allowed here as the carvariations "no siren" sentinel.
    // https://github.com/cpast/SirenSetting_Limit_Remover/blob/master/README.md
    if siren {
        if (definition && id == 0) || id == 255 || id >= 65535 {
            Some(Level::Error)
        } else if id > 255 {
            Some(Level::Warning)
        } else {
            None
        }
    } else if id > 255 {
        Some(Level::Error)
    } else {
        None
    }
}

fn check_range(
    ranges: &mut HashMap<(ConflictKind, LevelKey, String), Vec<Place>>,
    kind: ConflictKind,
    id: u64,
    place: Place,
    definition: bool,
) {
    if let Some(severity) = setting_level(kind == ConflictKind::SirenRange, id, definition) {
        let level = if severity == Level::Error { LevelKey::Error } else { LevelKey::Warning };
        ranges
            .entry((kind, level, id.to_string()))
            .or_default()
            .push(place);
    }
}
