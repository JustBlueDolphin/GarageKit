//! Textures and texture dictionaries (`rage::grcTexture`, `pgDictionary<grcTexture>`).

use std::borrow::Cow;

use serde::Serialize;

use super::rsc::{FormatError, Reader, Result};

/// Legacy (D3D9-style) texture format codes, as named by CodeWalker's `TextureFormat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextureFormat {
    A8R8G8B8,
    X8R8G8B8,
    A1R5G5B5,
    A8,
    A8B8G8R8,
    L8,
    Dxt1,
    Dxt3,
    Dxt5,
    Ati1,
    Ati2,
    Bc7,
    /// A value CodeWalker has no name for (printed as its decimal value).
    Other(u32),
}

impl TextureFormat {
    pub fn from_raw(v: u32) -> TextureFormat {
        use TextureFormat::*;
        match v {
            21 => A8R8G8B8,
            22 => X8R8G8B8,
            25 => A1R5G5B5,
            28 => A8,
            32 => A8B8G8R8,
            50 => L8,
            0x3154_5844 => Dxt1,
            0x3354_5844 => Dxt3,
            0x3554_5844 => Dxt5,
            0x3149_5441 => Ati1,
            0x3249_5441 => Ati2,
            0x2037_4342 => Bc7,
            other => Other(other),
        }
    }

    pub fn raw(self) -> u32 {
        use TextureFormat::*;
        match self {
            A8R8G8B8 => 21,
            X8R8G8B8 => 22,
            A1R5G5B5 => 25,
            A8 => 28,
            A8B8G8R8 => 32,
            L8 => 50,
            Dxt1 => 0x3154_5844,
            Dxt3 => 0x3354_5844,
            Dxt5 => 0x3554_5844,
            Ati1 => 0x3149_5441,
            Ati2 => 0x3249_5441,
            Bc7 => 0x2037_4342,
            Other(v) => v,
        }
    }

    /// CodeWalker enum name, e.g. "D3DFMT_DXT5" (decimal value when unnamed).
    pub fn codewalker_name(self) -> Cow<'static, str> {
        use TextureFormat::*;
        Cow::Borrowed(match self {
            A8R8G8B8 => "D3DFMT_A8R8G8B8",
            X8R8G8B8 => "D3DFMT_X8R8G8B8",
            A1R5G5B5 => "D3DFMT_A1R5G5B5",
            A8 => "D3DFMT_A8",
            A8B8G8R8 => "D3DFMT_A8B8G8R8",
            L8 => "D3DFMT_L8",
            Dxt1 => "D3DFMT_DXT1",
            Dxt3 => "D3DFMT_DXT3",
            Dxt5 => "D3DFMT_DXT5",
            Ati1 => "D3DFMT_ATI1",
            Ati2 => "D3DFMT_ATI2",
            Bc7 => "D3DFMT_BC7",
            Other(v) => return Cow::Owned(v.to_string()),
        })
    }

    /// Short name for people, e.g. "DXT5", "BC5 (ATI2)", "A8R8G8B8".
    pub fn friendly_name(self) -> Cow<'static, str> {
        use TextureFormat::*;
        Cow::Borrowed(match self {
            A8R8G8B8 => "A8R8G8B8",
            X8R8G8B8 => "X8R8G8B8",
            A1R5G5B5 => "A1R5G5B5",
            A8 => "A8",
            A8B8G8R8 => "A8B8G8R8",
            L8 => "L8",
            Dxt1 => "DXT1",
            Dxt3 => "DXT3",
            Dxt5 => "DXT5",
            Ati1 => "BC4 (ATI1)",
            Ati2 => "BC5 (ATI2)",
            Bc7 => "BC7",
            Other(v) => return Cow::Owned(format!("unknown ({v})")),
        })
    }

    /// Storage bits per pixel (block-compressed formats averaged over a 4x4 block).
    pub fn bits_per_pixel(self) -> Option<u32> {
        use TextureFormat::*;
        Some(match self {
            Dxt1 | Ati1 => 4,
            Dxt3 | Dxt5 | Ati2 | Bc7 => 8,
            A8R8G8B8 | X8R8G8B8 | A8B8G8R8 => 32,
            A1R5G5B5 => 16,
            A8 | L8 => 8,
            Other(_) => return None,
        })
    }

    pub fn is_block_compressed(self) -> bool {
        use TextureFormat::*;
        matches!(self, Dxt1 | Dxt3 | Dxt5 | Ati1 | Ati2 | Bc7)
    }

    /// Bytes per 4x4 block for block-compressed formats.
    fn block_bytes(self) -> Option<u32> {
        use TextureFormat::*;
        match self {
            Dxt1 | Ati1 => Some(8),
            Dxt3 | Dxt5 | Ati2 | Bc7 => Some(16),
            _ => None,
        }
    }

    /// CodeWalker's `GetLegacyFormat(TextureFormatG9)`.
    pub fn from_gen9(g9: u8) -> TextureFormat {
        use TextureFormat::*;
        match g9 {
            0x00 => Other(0),
            0x1C => A8B8G8R8, // R8G8B8A8_UNORM
            0x57 => A8R8G8B8, // B8G8R8A8_UNORM
            0x41 => A8,       // A8_UNORM
            0x3D => L8,       // R8_UNORM
            0x56 => A1R5G5B5, // B5G5R5A1_UNORM
            0x47 => Dxt1,     // BC1_UNORM
            0x4A => Dxt3,     // BC2_UNORM
            0x4D => Dxt5,     // BC3_UNORM
            0x50 => Ati1,     // BC4_UNORM
            0x53 => Ati2,     // BC5_UNORM
            0x62 => Bc7,      // BC7_UNORM
            0x63 => Bc7,      // BC7_UNORM_SRGB
            0x4E => Dxt5,     // BC3_UNORM_SRGB
            0x38 => A8,       // R16_UNORM (CodeWalker TODO mapping)
            _ => A8R8G8B8,
        }
    }

    /// `DDSIO.DXTex.ComputePitch` slice pitch (bytes of one mip level) for the
    /// DXGI format CodeWalker maps this legacy format to. `None` if unmapped.
    fn slice_pitch(self, width: i32, height: i32) -> Option<i32> {
        if let Some(bb) = self.block_bytes() {
            let nbw = ((width.wrapping_add(3)) / 4).max(1);
            let nbh = ((height.wrapping_add(3)) / 4).max(1);
            return Some(nbw.wrapping_mul(bb as i32).wrapping_mul(nbh));
        }
        let bpp = self.bits_per_pixel()? as i32;
        let row = width.wrapping_mul(bpp).wrapping_add(7) / 8;
        Some(row.wrapping_mul(height))
    }
}

impl Serialize for TextureFormat {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str(&self.codewalker_name())
    }
}

/// One texture as stored in a dictionary.
#[derive(Debug, Clone, Serialize)]
pub struct TextureInfo {
    /// Name as stored (original case). `None` if the name pointer is null.
    pub name: Option<String>,
    pub width: u16,
    pub height: u16,
    pub depth: u16,
    /// Mip level count.
    pub mips: u8,
    pub format: TextureFormat,
    /// Row stride of the top mip in bytes.
    pub stride: u16,
    /// Gen9 (Enhanced) `rage::sga::BufferFormat`, when read from a gen9 resource.
    pub gen9_format: Option<u8>,
    /// Usage class (`TextureUsage`, low 5 bits of the usage word).
    pub usage: u8,
    /// Total pixel data bytes over all mips, as CodeWalker sizes the data block
    /// (0 when the texture has no data pointer).
    pub data_bytes: u64,
    /// Address of the pixel data (0 when absent); used by `decode_rgba`, not part of the stats JSON.
    #[serde(skip)]
    pub data_ptr: u64,
}

impl TextureInfo {
    /// GPU memory of the whole mip chain (block-compressed levels round up to 4x4 blocks).
    /// `data_bytes` follows CodeWalker's block sizing, which under-reports some formats.
    pub fn memory_bytes(&self) -> u64 {
        let Some(bpp) = self.format.bits_per_pixel() else { return self.data_bytes };
        let (bc, depth) = (self.format.is_block_compressed(), self.depth.max(1) as u64);
        (0..self.mips.max(1) as u32)
            .map(|i| {
                // checked_shr: a corrupt header can claim more than 64 mips.
                let (w, h) = ((self.width as u64).checked_shr(i).unwrap_or(0).max(1), (self.height as u64).checked_shr(i).unwrap_or(0).max(1));
                if bc { w.div_ceil(4) * h.div_ceil(4) * 2 * bpp as u64 } else { w * h * bpp as u64 / 8 }
            })
            .sum::<u64>()
            * depth
    }

    pub fn name_or_empty(&self) -> &str {
        self.name.as_deref().unwrap_or("")
    }
}

/// Read a `Texture` block (legacy layout: 144 bytes; gen9: 128 bytes).
pub fn read_texture(r: &Reader, addr: u64, gen9: bool) -> Result<TextureInfo> {
    if gen9 {
        read_texture_gen9(r, addr)
    } else {
        read_texture_legacy(r, addr)
    }
}

fn read_texture_legacy(r: &Reader, addr: u64) -> Result<TextureInfo> {
    let b = r.block::<144>(addr)?;
    let name_ptr = b.u64(0x28);
    let usage_data = b.u32(0x40);
    let width = b.u16(0x50);
    let height = b.u16(0x52);
    let depth = b.u16(0x54);
    let stride = b.u16(0x56);
    let format = TextureFormat::from_raw(b.u32(0x58));
    let mips = b.u8(0x5D);
    let data_ptr = b.u64(0x70);

    let name = r.string_at(name_ptr)?;
    let data_bytes = match r.block_ptr(data_ptr)? {
        None => 0,
        Some(_) => {
            // TextureData.Read (legacy): stride*height, quartered per level, in i32.
            let mut full: i32 = 0;
            let mut len: i32 = (stride as i32).wrapping_mul(height as i32);
            for _ in 0..mips {
                full = full.wrapping_add(len);
                len /= 4;
            }
            if full < 0 {
                return Err(FormatError::new(format!(
                    "texture {:?}: data size overflows ({stride} x {height}, {mips} mips)",
                    name.as_deref().unwrap_or("")
                )));
            }
            full as u64
        }
    };
    Ok(TextureInfo {
        name,
        width,
        height,
        depth,
        mips,
        format,
        stride,
        gen9_format: None,
        usage: (usage_data & 0x1F) as u8,
        data_bytes,
        data_ptr,
    })
}

fn read_texture_gen9(r: &Reader, addr: u64) -> Result<TextureInfo> {
    // TextureBase gen9 layout (rage::sga::ImageParams at 0x18) + Texture tail.
    let b = r.block::<128>(addr)?;
    let width = b.u16(0x18);
    let height = b.u16(0x1A);
    let depth = b.u16(0x1C);
    let g9_format = b.u8(0x1F);
    let mips = b.u8(0x22);
    let name_ptr = b.u64(0x28);
    let srv_ptr = b.u64(0x30);
    let data_ptr = b.u64(0x38);
    let usage_data = b.u32(0x40);

    let format = TextureFormat::from_gen9(g9_format);
    let stride = row_pitch(format, width as i32) as u16;
    let name = r.string_at(name_ptr)?;
    let data_bytes = match r.block_ptr(data_ptr)? {
        None => 0,
        Some(_) => calc_data_size_gen9(format, width, height, depth, mips, name.as_deref())?,
    };
    r.block_ptr(srv_ptr)?;
    Ok(TextureInfo {
        name,
        width,
        height,
        depth,
        mips,
        format,
        stride,
        gen9_format: Some(g9_format),
        usage: (usage_data & 0x1F) as u8,
        data_bytes,
        data_ptr,
    })
}

fn row_pitch(f: TextureFormat, width: i32) -> i32 {
    if let Some(bb) = f.block_bytes() {
        return ((width + 3) / 4).max(1) * bb as i32;
    }
    match f.bits_per_pixel() {
        Some(bpp) => (width * bpp as i32 + 7) / 8,
        None => 0,
    }
}

/// `TextureBase.CalcDataSize` (gen9 path).
fn calc_data_size_gen9(
    format: TextureFormat,
    width: u16,
    height: u16,
    depth: u16,
    mips: u8,
    name: Option<&str>,
) -> Result<u64> {
    if format == TextureFormat::Other(0) {
        return Ok(0);
    }
    if mips > 31 {
        // CodeWalker's `div *= 2` reaches 0 and divides by zero.
        return Err(FormatError::new(format!(
            "texture {:?}: {mips} mip levels is invalid",
            name.unwrap_or("")
        )));
    }
    let mut len: i32 = 0;
    let mut div: i32 = 1;
    for _ in 0..mips {
        let w = width as i32 / div;
        let h = height as i32 / div;
        let sp = format.slice_pitch(w, h).unwrap_or(0);
        len = len.wrapping_add(sp);
        div = div.wrapping_mul(2);
    }
    let total = len.wrapping_mul(depth as i32);
    if total < 0 {
        return Err(FormatError::new(format!(
            "texture {:?}: data size overflows",
            name.unwrap_or("")
        )));
    }
    Ok(total as u64)
}

/// A texture dictionary (.ytd root, or a drawable's embedded dictionary).
#[derive(Debug, Clone, Default, Serialize)]
pub struct TextureDictionaryInfo {
    /// Textures in file order. `None` entries are null pointers in the list.
    pub textures: Vec<TextureInfo>,
    /// Number of null entries skipped.
    pub null_entries: u32,
}

impl TextureDictionaryInfo {
    pub fn total_data_bytes(&self) -> u64 {
        self.textures.iter().map(|t| t.data_bytes).sum()
    }
}

/// Read a `TextureDictionary` block (64 bytes).
pub fn read_texture_dictionary(r: &Reader, addr: u64, gen9: bool) -> Result<TextureDictionaryInfo> {
    let b = r.block::<64>(addr)?;
    read_pages_info(r, b.u64(0x08))?;
    // 0x20: ResourceSimpleList64_uint TextureNameHashes
    let hashes_ptr = b.u64(0x20);
    let hashes_count = b.u16(0x28);
    r.array_ptr(hashes_ptr, hashes_count as u64)?;
    // 0x30: ResourcePointerList64<Texture>
    let list_ptr = b.u64(0x30);
    let count = b.u16(0x38);
    let capacity = b.u16(0x3A);
    let ptrs = pointer_list(r, list_ptr, count, capacity, "texture list")?;
    let mut out = TextureDictionaryInfo::default();
    for p in ptrs {
        match r.block_ptr(p)? {
            Some(a) => out.textures.push(read_texture(r, a, gen9)?),
            None => out.null_entries += 1,
        }
    }
    Ok(out)
}

/// `ResourceFileBase` pages-info pointer: CodeWalker reads it, so an
/// unresolvable value is fatal there too.
pub(crate) fn read_pages_info(r: &Reader, ptr: u64) -> Result<()> {
    if let Some(a) = r.block_ptr(ptr)? {
        r.block::<16>(a)?;
    }
    Ok(())
}

/// `ResourcePointerList64<T>`: pointers are read for `capacity` entries and
/// the first `count` are used. Mirrors CodeWalker's failure when count >
/// capacity or the entry array is absent.
pub(crate) fn pointer_list(r: &Reader, ptr: u64, count: u16, capacity: u16, what: &str) -> Result<Vec<u64>> {
    let ptrs = r.ptr_array(ptr, capacity as u64)?;
    if count == 0 {
        return Ok(Vec::new());
    }
    match ptrs {
        None => Err(FormatError::new(format!(
            "{what}: {count} entries but no entry array"
        ))),
        Some(_) if count > capacity => Err(FormatError::new(format!(
            "{what}: count {count} exceeds capacity {capacity}"
        ))),
        Some(mut v) => {
            v.truncate(count as usize);
            Ok(v)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_names() {
        assert_eq!(TextureFormat::from_raw(0x3554_5844).codewalker_name(), "D3DFMT_DXT5");
        assert_eq!(TextureFormat::from_raw(0x3554_5844).friendly_name(), "DXT5");
        assert_eq!(TextureFormat::from_raw(7).codewalker_name(), "7");
        assert_eq!(TextureFormat::Dxt1.bits_per_pixel(), Some(4));
    }

    #[test]
    fn memory_counts_every_mip_in_whole_blocks() {
        let t = |w, h, mips, format| TextureInfo { name: None, width: w, height: h, depth: 1, mips, format, stride: 0, gen9_format: None, usage: 0, data_bytes: 7, data_ptr: 0 };
        // 1024x1024 ATI2: 1 MiB at the top, then 256K, 64K ... down to 1x1 (a 16-byte block each).
        let full: u64 = (0..11).map(|i| ((1024u64 >> i).max(1).div_ceil(4)).pow(2) * 16).sum();
        assert_eq!(t(1024, 1024, 11, TextureFormat::Ati2).memory_bytes(), full);
        assert_eq!(t(256, 128, 1, TextureFormat::Dxt1).memory_bytes(), 64 * 32 * 8);
        assert_eq!(t(4, 4, 3, TextureFormat::A8R8G8B8).memory_bytes(), (16 + 4 + 1) * 4);
        assert_eq!(t(4, 4, 1, TextureFormat::Other(9)).memory_bytes(), 7, "unknown formats fall back to data_bytes");
        // A corrupt mip count doesn't panic: the extra levels are 1x1 blocks.
        assert_eq!(t(4, 4, 200, TextureFormat::Dxt1).memory_bytes(), 200 * 8);
    }

    #[test]
    fn gen9_sizes() {
        // 256x256 BC3, 9 mips: 65536+16384+4096+1024+256+64+16+16+16
        let s = calc_data_size_gen9(TextureFormat::Dxt5, 256, 256, 1, 9, None).unwrap();
        assert_eq!(s, 87_408);
        assert!(calc_data_size_gen9(TextureFormat::Dxt5, 4, 4, 1, 40, None).is_err());
    }
}
