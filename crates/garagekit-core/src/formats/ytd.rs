//! `.ytd` texture dictionary files.

use serde::Serialize;

use super::AssetKind;
use super::rsc::{RscHeader, Resource, Result, SYSTEM_BASE};
use super::texture::{TextureDictionaryInfo, read_texture_dictionary};

/// A parsed .ytd.
#[derive(Debug, Clone, Serialize)]
pub struct YtdFile {
    pub header: RscHeader,
    pub gen9: bool,
    pub dictionary: TextureDictionaryInfo,
}

/// Parse a decompressed .ytd resource (root block at the system base).
pub fn parse_ytd(res: &Resource) -> Result<YtdFile> {
    let gen9 = AssetKind::Ytd.is_gen9_version(res.header.version);
    let r = res.reader();
    let dictionary = read_texture_dictionary(&r, SYSTEM_BASE, gen9)?;
    Ok(YtdFile { header: res.header, gen9, dictionary })
}
