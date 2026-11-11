//! `.yft` fragment files.

use serde::Serialize;

use super::AssetKind;
use super::frag::{FragmentInfo, read_fragment};
use super::rsc::{RscHeader, Resource, Result, SYSTEM_BASE};

/// A parsed .yft.
#[derive(Debug, Clone, Serialize)]
pub struct YftFile {
    pub header: RscHeader,
    pub gen9: bool,
    pub fragment: FragmentInfo,
}

/// Parse a decompressed .yft resource (root `FragType` at the system base).
pub fn parse_yft(res: &Resource) -> Result<YftFile> {
    let gen9 = AssetKind::Yft.is_gen9_version(res.header.version);
    let r = res.reader();
    let fragment = read_fragment(&r, SYSTEM_BASE, gen9)?;
    Ok(YftFile { header: res.header, gen9, fragment })
}
