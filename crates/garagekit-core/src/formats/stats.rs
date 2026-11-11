//! Flat per-file statistics, one JSON object per asset.
//!
//! The shape is the contract shared with the CodeWalker oracle (stats-schema.md),
//! so `serde_json::to_string(&stats)` is directly comparable with its output.

use std::path::Path;

use serde::Serialize;

use super::drawable::DrawableInfo;
use super::rsc::GraphicsMode;
use super::texture::TextureInfo;
use super::{Asset, AssetKind, LoadError, load_asset};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum StatsStatus {
    Ok,
    Escrow,
    Error,
}

/// Statistics for one .yft / .ytd.
#[derive(Debug, Clone, Serialize)]
pub struct AssetStats {
    pub path: String,
    pub kind: AssetKind,
    pub status: StatsStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(flatten)]
    pub header: Option<HeaderStats>,
    #[serde(flatten)]
    pub detail: Option<Detail>,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct HeaderStats {
    pub rsc_version: u32,
    pub gen9: bool,
    pub system_size: u32,
    pub graphics_size: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum Detail {
    Ytd { textures: Vec<TextureStats> },
    Yft(YftStats),
}

#[derive(Debug, Clone, Serialize)]
pub struct TextureStats {
    pub name: String,
    pub width: u16,
    pub height: u16,
    pub format: String,
    pub mips: u8,
    pub data_bytes: u64,
    /// Real GPU memory of the mip chain; not in the JSON, which matches CodeWalker.
    #[serde(skip)]
    pub memory_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct LodStats {
    pub lod: &'static str,
    pub models: u32,
    pub geometries: u32,
    pub vertices: u64,
    pub triangles: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct YftStats {
    pub name: String,
    pub lods: Vec<LodStats>,
    pub bones: u32,
    pub shaders: u32,
    pub fragment_children: u32,
    pub fragment_groups: u32,
    pub physics_lods: u32,
    pub drawable_array: u32,
    pub has_cloth_drawable: bool,
    pub glass_windows: u32,
    pub lights: u32,
    pub embedded_textures: Vec<TextureStats>,
}

/// Absolute path, forward slashes, lowercased: the key both tools agree on.
pub fn normalize_path(path: &Path) -> String {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    abs.to_string_lossy().replace('\\', "/").to_lowercase()
}

/// Read a file from disk and compute its stats. `None` if it is not a .yft/.ytd.
pub fn read_stats(path: &Path) -> Option<AssetStats> {
    let kind = AssetKind::from_path(path)?;
    let key = normalize_path(path);
    Some(match std::fs::read(path) {
        Ok(bytes) => stats_from_bytes(key, kind, &bytes),
        Err(e) => failed(key, kind, StatsStatus::Error, Some(format!("cannot read file: {e}"))),
    })
}

/// Stats for an in-memory file.
pub fn stats_from_bytes(path: String, kind: AssetKind, bytes: &[u8]) -> AssetStats {
    let asset = match load_asset(bytes, kind, GraphicsMode::Skip) {
        Ok(a) => a,
        Err(LoadError::Escrow) => return failed(path, kind, StatsStatus::Escrow, None),
        Err(LoadError::Format(e)) => return failed(path, kind, StatsStatus::Error, Some(e.0)),
    };
    let (header, gen9, detail) = match asset {
        Asset::Ytd(y) => (y.header, y.gen9, Detail::Ytd { textures: textures(&y.dictionary.textures) }),
        Asset::Yft(y) => {
            let f = &y.fragment;
            let lod1 = f.physics_lod1();
            let d: Option<&DrawableInfo> = f.drawable.as_ref();
            (
                y.header,
                y.gen9,
                Detail::Yft(YftStats {
                    name: f.name.clone().unwrap_or_default(),
                    lods: d
                        .map(|d| {
                            d.lods
                                .iter()
                                .filter(|l| l.models > 0)
                                .map(|l| LodStats {
                                    lod: l.lod.as_str(),
                                    models: l.models,
                                    geometries: l.geometries,
                                    vertices: l.vertices,
                                    triangles: l.triangles,
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    bones: d.map_or(0, |d| d.bones),
                    shaders: d.map_or(0, |d| d.shaders),
                    fragment_children: lod1.map_or(0, |l| l.children),
                    fragment_groups: lod1.map_or(0, |l| l.groups),
                    physics_lods: f.physics_lod_count(),
                    drawable_array: f.drawable_array,
                    has_cloth_drawable: f.has_cloth_drawable,
                    glass_windows: f.glass_windows + f.vehicle_glass_windows,
                    lights: f.lights,
                    embedded_textures: d
                        .and_then(|d| d.embedded_textures.as_ref())
                        .map(|t| textures(&t.textures))
                        .unwrap_or_default(),
                }),
            )
        }
    };
    AssetStats {
        path,
        kind,
        status: StatsStatus::Ok,
        error: None,
        header: Some(HeaderStats {
            rsc_version: header.version,
            gen9,
            system_size: header.system_size(),
            graphics_size: header.graphics_size(),
        }),
        detail: Some(detail),
    }
}

fn failed(path: String, kind: AssetKind, status: StatsStatus, error: Option<String>) -> AssetStats {
    AssetStats { path, kind, status, error, header: None, detail: None }
}

fn textures(list: &[TextureInfo]) -> Vec<TextureStats> {
    let mut out: Vec<TextureStats> = list
        .iter()
        .map(|t| TextureStats {
            name: t.name_or_empty().to_string(),
            width: t.width,
            height: t.height,
            format: t.format.codewalker_name().into_owned(),
            mips: t.mips,
            data_bytes: t.data_bytes,
            memory_bytes: t.memory_bytes(),
        })
        .collect();
    out.sort_by_cached_key(|t| t.name.to_lowercase());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escrow_and_garbage_are_classified() {
        let e = stats_from_bytes("x.yft".into(), AssetKind::Yft, b"FXAP\0\0\0\0");
        assert_eq!(e.status, StatsStatus::Escrow);
        assert_eq!(serde_json::to_string(&e).unwrap(), r#"{"path":"x.yft","kind":"yft","status":"escrow"}"#);
        let g = stats_from_bytes("x.ytd".into(), AssetKind::Ytd, b"");
        assert_eq!(g.status, StatsStatus::Error);
        assert!(g.error.is_some());
    }
}
