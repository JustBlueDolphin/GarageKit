//! Typed views of the vehicle `.meta` files. Each item keeps its line and its byte span in the
//! (possibly repaired) text, so the pack manager can copy blocks verbatim.

use crate::xml::{self, Lines, child, items, node_text, text, value};
use serde::Serialize;
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, PartialOrd, Ord)]
pub enum MetaKind {
    Vehicles,
    Carcols,
    Carvariations,
    Handling,
    Layouts,
    DlcText,
    ContentUnlocks,
    ShopData,
    Other,
}

impl MetaKind {
    pub fn from_root(root: &str) -> MetaKind {
        match root {
            "CVehicleModelInfo__InitDataList" => MetaKind::Vehicles,
            "CVehicleModelInfoVarGlobal" => MetaKind::Carcols,
            "CVehicleModelInfoVariation" => MetaKind::Carvariations,
            "CHandlingDataMgr" => MetaKind::Handling,
            "CVehicleMetadataMgr" => MetaKind::Layouts,
            "CExtraTextMetaFile" => MetaKind::DlcText,
            "CContentUnlocks" => MetaKind::ContentUnlocks,
            "CVehicleShopData" | "CShopVehicleDataArray" => MetaKind::ShopData,
            _ => MetaKind::Other,
        }
    }

    /// The `data_file` type FiveM needs for this meta.
    pub fn data_file_type(self) -> Option<&'static str> {
        Some(match self {
            MetaKind::Vehicles => "VEHICLE_METADATA_FILE",
            MetaKind::Carcols => "CARCOLS_FILE",
            MetaKind::Carvariations => "VEHICLE_VARIATION_FILE",
            MetaKind::Handling => "HANDLING_FILE",
            MetaKind::Layouts => "VEHICLE_LAYOUTS_FILE",
            MetaKind::DlcText => "DLCTEXT_FILE",
            MetaKind::ContentUnlocks => "CONTENT_UNLOCKING_META_FILE",
            MetaKind::ShopData => "VEHICLE_SHOP_DLC_FILE",
            MetaKind::Other => return None,
        })
    }

    pub fn from_data_file_type(t: &str) -> Option<MetaKind> {
        [
            MetaKind::Vehicles,
            MetaKind::Carcols,
            MetaKind::Carvariations,
            MetaKind::Handling,
            MetaKind::Layouts,
            MetaKind::DlcText,
            MetaKind::ContentUnlocks,
            MetaKind::ShopData,
        ]
        .into_iter()
        .find(|k| k.data_file_type().is_some_and(|d| d.eq_ignore_ascii_case(t)))
    }

    pub fn label(self) -> &'static str {
        match self {
            MetaKind::Vehicles => "vehicles.meta",
            MetaKind::Carcols => "carcols.meta",
            MetaKind::Carvariations => "carvariations.meta",
            MetaKind::Handling => "handling.meta",
            MetaKind::Layouts => "vehiclelayouts.meta",
            MetaKind::DlcText => "dlctext.meta",
            MetaKind::ContentUnlocks => "contentunlocks.meta",
            MetaKind::ShopData => "shop data",
            MetaKind::Other => "other meta",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct VehicleEntry {
    pub model_name: String,
    pub txd_name: Option<String>,
    pub handling_id: Option<String>,
    pub game_name: Option<String>,
    pub make_name: Option<String>,
    pub audio_name: Option<String>,
    pub layout: Option<String>,
    pub vehicle_type: Option<String>,
    pub vehicle_class: Option<String>,
    pub flags: Vec<String>,
    pub line: u32,
    #[serde(skip)]
    pub span: Range<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TxdRelationship {
    pub parent: String,
    pub child: String,
    pub line: u32,
    #[serde(skip)]
    pub span: Range<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModEntry {
    pub model_name: String,
    pub label: Option<String>,
    pub mod_type: Option<String>,
    pub bone: Option<String>,
    pub linked_models: Vec<String>,
    pub turn_off_bones: Vec<String>,
    pub line: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct KitEntry {
    pub kit_name: String,
    /// The number as written (may be out of range, e.g. "210626").
    pub id_raw: Option<String>,
    pub id: Option<u64>,
    pub kit_type: Option<String>,
    pub mods: Vec<ModEntry>,
    pub stat_mods: usize,
    pub line: u32,
    #[serde(skip)]
    pub span: Range<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct IdBlock {
    pub id: Option<u64>,
    pub name: Option<String>,
    pub line: u32,
    #[serde(skip)]
    pub span: Range<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VariationEntry {
    pub model_name: String,
    pub kits: Vec<String>,
    pub colors: usize,
    pub light_settings: Option<u64>,
    pub siren_settings: Option<u64>,
    pub line: u32,
    #[serde(skip)]
    pub span: Range<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HandlingEntry {
    pub handling_name: String,
    /// Every simple field: `(name, value)`. Vectors are `x,y,z`.
    pub fields: Vec<(String, String)>,
    pub sub_handling: Vec<String>,
    pub line: u32,
    #[serde(skip)]
    pub span: Range<usize>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct MetaData {
    pub vehicles: Vec<VehicleEntry>,
    pub txd_relationships: Vec<TxdRelationship>,
    pub kits: Vec<KitEntry>,
    pub sirens: Vec<IdBlock>,
    pub lights: Vec<IdBlock>,
    pub variations: Vec<VariationEntry>,
    pub handling: Vec<HandlingEntry>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MetaFile {
    /// Path relative to the resource root, forward slashes.
    pub rel: String,
    pub kind: MetaKind,
    pub root_element: String,
    pub repairs: Vec<String>,
    /// Set when the XML could not be read at all.
    pub error: Option<String>,
    pub data: MetaData,
    #[serde(skip)]
    pub text: String,
}

fn blank(rel: &str) -> MetaFile {
    MetaFile { rel: rel.to_string(), kind: MetaKind::Other, root_element: String::new(), repairs: Vec::new(), error: None, data: MetaData::default(), text: String::new() }
}

/// A meta that exists but couldn't be opened (locked, no permission): shown as an unreadable file
/// instead of silently vanishing from the resource.
pub fn unreadable(rel: &str, why: &str) -> MetaFile {
    MetaFile { error: Some(format!("the file could not be opened: {why}")), ..blank(rel) }
}

pub fn read(rel: &str, raw: &[u8]) -> MetaFile {
    let mut mf = blank(rel);
    // Well-formed text (almost every meta) is parsed once; only text that fails goes through
    // xml::load's repairs, which gives the same result as always loading through it.
    mf.text = xml::decode_text(raw);
    if fill(&mut mf) {
        return mf;
    }
    let loaded = match xml::load(raw) {
        Ok(l) => l,
        Err(e) => {
            mf.text.clear();
            mf.error = Some(format!("line {}, column {}: {}", e.line, e.col, e.message));
            return mf;
        }
    };
    mf.repairs = loaded.repairs;
    mf.text = loaded.text;
    if !fill(&mut mf) {
        mf.error = Some("could not read the XML".into());
    }
    mf
}

/// Parse `mf.text` and collect its entries; false, with nothing changed, if it isn't XML.
fn fill(mf: &mut MetaFile) -> bool {
    let Some(doc) = xml::parse(&mf.text) else {
        return false;
    };
    let lines = Lines::new(&mf.text);
    let root = doc.root_element();
    mf.root_element = root.tag_name().name().to_string();
    mf.kind = MetaKind::from_root(&mf.root_element);
    let d = &mut mf.data;
    match mf.kind {
        MetaKind::Vehicles => {
            for it in items(root, "InitDatas") {
                let Some(model_name) = text(it, "modelName") else { continue };
                d.vehicles.push(VehicleEntry {
                    model_name,
                    txd_name: text(it, "txdName"),
                    handling_id: text(it, "handlingId"),
                    game_name: text(it, "gameName"),
                    make_name: text(it, "vehicleMakeName"),
                    audio_name: text(it, "audioNameHash"),
                    layout: text(it, "layout"),
                    vehicle_type: text(it, "type"),
                    vehicle_class: text(it, "vehicleClass"),
                    flags: text(it, "flags").map(|f| f.split_whitespace().map(String::from).collect()).unwrap_or_default(),
                    line: lines.at(it.range().start),
                    span: it.range(),
                });
            }
            for it in items(root, "txdRelationships") {
                if let (Some(parent), Some(child_name)) = (text(it, "parent"), text(it, "child")) {
                    d.txd_relationships.push(TxdRelationship { parent, child: child_name, line: lines.at(it.range().start), span: it.range() });
                }
            }
        }
        MetaKind::Carcols => {
            for it in items(root, "Kits") {
                let id_raw = value(it, "id");
                d.kits.push(KitEntry {
                    kit_name: text(it, "kitName").unwrap_or_default(),
                    id: id_raw.as_deref().and_then(parse_uint),
                    id_raw,
                    kit_type: text(it, "kitType"),
                    mods: items(it, "visibleMods")
                        .into_iter()
                        .filter_map(|m| {
                            Some(ModEntry {
                                model_name: text(m, "modelName")?,
                                label: text(m, "modShopLabel"),
                                mod_type: text(m, "type"),
                                bone: text(m, "bone"),
                                linked_models: item_texts(m, "linkedModels"),
                                turn_off_bones: item_texts(m, "turnOffBones"),
                                line: lines.at(m.range().start),
                            })
                        })
                        .collect(),
                    stat_mods: items(it, "statMods").len(),
                    line: lines.at(it.range().start),
                    span: it.range(),
                });
            }
            let id_blocks = |name: &str| -> Vec<IdBlock> {
                items(root, name)
                    .into_iter()
                    .map(|it| IdBlock {
                        id: value(it, "id").as_deref().and_then(parse_uint),
                        name: text(it, "name"),
                        line: lines.at(it.range().start),
                        span: it.range(),
                    })
                    .collect()
            };
            d.sirens = id_blocks("Sirens");
            d.lights = id_blocks("Lights");
        }
        MetaKind::Carvariations => {
            for it in items(root, "variationData") {
                let Some(model_name) = text(it, "modelName") else { continue };
                d.variations.push(VariationEntry {
                    model_name,
                    kits: item_texts(it, "kits"),
                    colors: items(it, "colors").len(),
                    light_settings: value(it, "lightSettings").as_deref().and_then(parse_uint),
                    siren_settings: value(it, "sirenSettings").as_deref().and_then(parse_uint),
                    line: lines.at(it.range().start),
                    span: it.range(),
                });
            }
        }
        MetaKind::Handling => {
            for it in items(root, "HandlingData") {
                let Some(handling_name) = text(it, "handlingName") else { continue };
                let mut fields = Vec::new();
                for f in it.children().filter(|c| c.is_element()) {
                    let name = f.tag_name().name();
                    if name == "handlingName" || name == "SubHandlingData" {
                        continue;
                    }
                    if let Some(v) = f.attribute("value") {
                        fields.push((name.to_string(), v.to_string()));
                    } else if let (Some(x), Some(y), Some(z)) = (f.attribute("x"), f.attribute("y"), f.attribute("z")) {
                        fields.push((name.to_string(), format!("{x},{y},{z}")));
                    } else {
                        let t = node_text(f);
                        if !t.trim().is_empty() {
                            fields.push((name.to_string(), t.trim().to_string()));
                        }
                    }
                }
                let sub_handling = child(it, "SubHandlingData")
                    .map(|s| {
                        s.children()
                            .filter(|c| c.is_element())
                            .filter_map(|c| c.attribute("type").map(String::from))
                            .filter(|t| t != "NULL")
                            .collect()
                    })
                    .unwrap_or_default();
                d.handling.push(HandlingEntry { handling_name, fields, sub_handling, line: lines.at(it.range().start), span: it.range() });
            }
        }
        _ => {}
    }
    true
}

fn item_texts(n: roxmltree::Node, name: &str) -> Vec<String> {
    items(n, name).into_iter().map(|i| node_text(i).trim().to_string()).filter(|t| !t.is_empty()).collect()
}

/// Accepts "123", " 123 ", "0x1F", "123.000000".
pub fn parse_uint(s: &str) -> Option<u64> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return u64::from_str_radix(h, 16).ok();
    }
    if let Ok(v) = s.parse::<u64>() {
        return Some(v);
    }
    let f: f64 = s.parse().ok()?;
    (f >= 0.0 && f.fract() == 0.0 && f < 1e18).then_some(f as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carcols_and_variations() {
        let carcols = r#"<?xml version="1.0"?>
<CVehicleModelInfoVarGlobal>
  <Kits>
    <Item>
      <kitName>210626_car_modkit</kitName>
      <id value="210626" />
      <kitType>MKT_SPECIAL</kitType>
      <visibleMods>
        <!-- REAR -- FASCIA -->
        <Item>
          <modelName>car_liv1</modelName>
          <modShopLabel>White</modShopLabel>
          <linkedModels></linkedModels>
          <turnOffBones><Item>misc_a</Item></turnOffBones>
          <type>VMT_LIVERY_MOD</type>
          <bone>chassis</bone>
        </Item>
      </visibleMods>
      <statMods><Item/><Item/></statMods>
    </Item>
  </Kits>
  <Sirens><Item><id value="1234"/><name>police</name></Item></Sirens>
</CVehicleModelInfoVarGlobal>"#;
        let m = read("carcols.meta", carcols.as_bytes());
        assert_eq!(m.kind, MetaKind::Carcols);
        assert_eq!(m.repairs.len(), 1);
        let k = &m.data.kits[0];
        assert_eq!((k.kit_name.as_str(), k.id, k.stat_mods), ("210626_car_modkit", Some(210626), 2));
        assert_eq!(k.mods[0].model_name, "car_liv1");
        assert_eq!(k.mods[0].mod_type.as_deref(), Some("VMT_LIVERY_MOD"));
        assert_eq!(k.mods[0].turn_off_bones, vec!["misc_a"]);
        assert_eq!(m.data.sirens[0].id, Some(1234));
        assert!(m.text[k.span.clone()].starts_with("<Item>"));

        let var = r#"<CVehicleModelInfoVariation><variationData><Item>
          <modelName>car</modelName><colors><Item/><Item/></colors>
          <kits><Item>210626_car_modkit</Item></kits>
          <lightSettings value="172" /><sirenSettings value="0" />
        </Item></variationData></CVehicleModelInfoVariation>"#;
        let v = read("carvariations.meta", var.as_bytes());
        let e = &v.data.variations[0];
        assert_eq!((e.model_name.as_str(), e.colors, e.light_settings, e.siren_settings), ("car", 2, Some(172), Some(0)));
        assert_eq!(e.kits, vec!["210626_car_modkit"]);
    }

    #[test]
    fn handling_fields() {
        let h = r#"<CHandlingDataMgr><HandlingData><Item type="CHandlingData">
          <handlingName>CAR</handlingName><fMass value="1420.0" />
          <vecCentreOfMassOffset x="0" y="0.1" z="0" /><strModelFlags>440010</strModelFlags>
          <SubHandlingData><Item type="CCarHandlingData"/><Item type="NULL"/></SubHandlingData>
        </Item></HandlingData></CHandlingDataMgr>"#;
        let m = read("handling.meta", h.as_bytes());
        let e = &m.data.handling[0];
        assert_eq!(e.handling_name, "CAR");
        assert_eq!(
            e.fields,
            vec![
                ("fMass".to_string(), "1420.0".to_string()),
                ("vecCentreOfMassOffset".to_string(), "0,0.1,0".to_string()),
                ("strModelFlags".to_string(), "440010".to_string())
            ]
        );
        assert_eq!(e.sub_handling, vec!["CCarHandlingData"]);
    }

    #[test]
    fn broken_xml_reports_line() {
        let m = read("vehicles.meta", b"<CVehicleModelInfo__InitDataList>\n<InitDatas>\n<Item a=b>\n</InitDatas>");
        assert!(m.error.as_deref().unwrap().starts_with("line 3"), "{:?}", m.error);
        // An unclosed <Item> is repaired instead, and the vehicle is still read.
        let m = read("vehicles.meta", b"<CVehicleModelInfo__InitDataList>\n<InitDatas>\n<Item><modelName>car</modelName>\n</InitDatas></CVehicleModelInfo__InitDataList>");
        assert_eq!(m.data.vehicles[0].model_name, "car");
        assert_eq!(m.repairs.len(), 1);
    }
}
