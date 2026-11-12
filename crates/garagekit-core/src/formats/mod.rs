//! Native readers for GTA V / FiveM resource files.
//!
//! Layouts are ported from CodeWalker (`CodeWalker.Core/GameFiles/Resources`).
//! Every read is bounds checked; malformed input produces a [`FormatError`],
//! never a panic or an unbounded allocation.

mod bc7;
pub mod drawable;
pub mod encode;
pub mod frag;
pub mod patch;
pub mod rel;
pub mod pixels;
pub mod rsc;
pub mod shrink;
pub mod stats;
pub mod texture;
pub mod yft;
pub mod ytd;

use std::path::Path;

use serde::Serialize;

pub use drawable::{DrawableInfo, GeometryInfo, LodInfo, LodLevel, ModelInfo};
pub use frag::{FragmentInfo, PhysicsLodInfo};
pub use encode::{dds_file, encode_texture};
pub use patch::{replace_texture, writable_size, yft_textures};
pub use pixels::{decode_rgba, pick_mip};
pub use rsc::{FormatError, GraphicsMode, HeaderPeek, PageFlags, Resource, RscHeader, is_escrow, peek_bytes, peek_header};
pub use stats::{AssetStats, StatsStatus, normalize_path, read_stats, stats_from_bytes};
pub use texture::{TextureDictionaryInfo, TextureFormat, TextureInfo};
pub use yft::{YftFile, parse_yft};
pub use ytd::{YtdFile, parse_ytd};

/// Resource file type, decided by extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetKind {
    Yft,
    Ytd,
}

impl AssetKind {
    /// Kind from a file extension (case-insensitive).
    pub fn from_path(path: &Path) -> Option<AssetKind> {
        let ext = path.extension()?.to_str()?;
        if ext.eq_ignore_ascii_case("yft") {
            Some(AssetKind::Yft)
        } else if ext.eq_ignore_ascii_case("ytd") {
            Some(AssetKind::Ytd)
        } else {
            None
        }
    }

    /// The RSC7 version CodeWalker writes for the legacy (gen8) game.
    pub fn legacy_version(self) -> u32 {
        match self {
            AssetKind::Yft => 162,
            AssetKind::Ytd => 13,
        }
    }

    /// The RSC7 version used by GTA V Enhanced (gen9).
    pub fn gen9_version(self) -> u32 {
        match self {
            AssetKind::Yft => 171,
            AssetKind::Ytd => 5,
        }
    }

    /// Whether a resource of this kind and header version uses gen9 layouts.
    pub fn is_gen9_version(self, version: u32) -> bool {
        version == self.gen9_version()
    }
}

/// A fully parsed asset.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Asset {
    Ytd(YtdFile),
    Yft(YftFile),
}

/// Why an asset could not be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    /// FiveM escrow (FXAP) encrypted; the contents are not readable.
    Escrow,
    /// The file is damaged or not a resource of the expected kind.
    Format(FormatError),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Escrow => f.write_str("file is FiveM-escrow encrypted (FXAP)"),
            LoadError::Format(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<FormatError> for LoadError {
    fn from(e: FormatError) -> Self {
        LoadError::Format(e)
    }
}

/// Decompress and parse a resource of the given kind.
pub fn load_asset(bytes: &[u8], kind: AssetKind, mode: GraphicsMode) -> Result<Asset, LoadError> {
    if is_escrow(bytes) {
        return Err(LoadError::Escrow);
    }
    let res = Resource::from_bytes(bytes, mode)?;
    Ok(match kind {
        AssetKind::Ytd => Asset::Ytd(parse_ytd(&res)?),
        AssetKind::Yft => Asset::Yft(parse_yft(&res)?),
    })
}
