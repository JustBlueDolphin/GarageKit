//! RSC7 resource container: 16-byte header, page flags, raw-deflate payload,
//! and a bounds-checked reader over the virtual (system) / physical (graphics)
//! address spaces.
//!
//! Read semantics deliberately mirror CodeWalker's `ResourceDataReader` so that
//! both tools agree on what a damaged file looks like:
//! * an address belongs to the system segment when `addr & 0x50000000 ==
//!   0x50000000`, otherwise to the graphics segment when `addr & 0x60000000 ==
//!   0x60000000`, otherwise it is an "illegal position" error;
//! * reading past the end of a segment yields zero bytes rather than an error
//!   (that is what a short `MemoryStream.Read` produces in CodeWalker).

use std::cell::Cell;
use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use flate2::{Decompress, FlushDecompress, Status};
use serde::Serialize;

/// "RSC7" little-endian.
pub const RSC7_MAGIC: u32 = 0x3743_5352;
/// FiveM asset escrow container magic.
pub const FXAP_MAGIC: [u8; 4] = *b"FXAP";
/// Size of the RSC7 header that precedes the compressed payload.
pub const HEADER_LEN: usize = 16;

pub const SYSTEM_BASE: u64 = 0x5000_0000;
pub const GRAPHICS_BASE: u64 = 0x6000_0000;

/// Upper bound on structure visits per file; protects against pathological
/// pointer graphs (e.g. 65535 models each pointing at 65535 geometries).
const DEFAULT_BUDGET: u64 = 20_000_000;

/// Raw DEFLATE never expands better than ~1032:1, so a header that claims
/// more than this from the available compressed bytes is lying; we refuse it
/// before allocating anything.
const MAX_DEFLATE_RATIO: u64 = 1032;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormatError(pub String);

impl FormatError {
    pub fn new(msg: impl Into<String>) -> Self {
        FormatError(msg.into())
    }
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FormatError {}

pub type Result<T> = std::result::Result<T, FormatError>;

/// One of the two page-flag words of an RSC7 header (`RpfResourcePageFlags`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct PageFlags(pub u32);

impl PageFlags {
    /// The 4-bit version nibble stored in the top bits.
    pub fn version_nibble(self) -> u32 {
        (self.0 >> 28) & 0xF
    }

    /// Decompressed segment size, computed exactly like CodeWalker's
    /// `RpfResourcePageFlags.Size` (32-bit wrapping arithmetic).
    pub fn size(self) -> u32 {
        let f = self.0;
        let s0 = (f >> 27) & 0x1;
        let s1 = ((f >> 26) & 0x1) << 1;
        let s2 = ((f >> 25) & 0x1) << 2;
        let s3 = ((f >> 24) & 0x1) << 3;
        let s4 = ((f >> 17) & 0x7F) << 4;
        let s5 = ((f >> 11) & 0x3F) << 5;
        let s6 = ((f >> 7) & 0xF) << 6;
        let s7 = ((f >> 5) & 0x3) << 7;
        let s8 = ((f >> 4) & 0x1) << 8;
        let ss = f & 0xF;
        let base = 0x200u32 << ss;
        base.wrapping_mul(s0 + s1 + s2 + s3 + s4 + s5 + s6 + s7 + s8)
    }

    /// Number of pages described by the flags.
    pub fn page_count(self) -> u32 {
        let f = self.0;
        ((f >> 4) & 0x1)
            + ((f >> 5) & 0x3)
            + ((f >> 7) & 0xF)
            + ((f >> 11) & 0x3F)
            + ((f >> 17) & 0x7F)
            + ((f >> 24) & 0x1)
            + ((f >> 25) & 0x1)
            + ((f >> 26) & 0x1)
            + ((f >> 27) & 0x1)
    }
}

/// The 16-byte RSC7 header.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RscHeader {
    /// The `version` field (offset 4), e.g. 162 for a legacy .yft, 13 for a legacy .ytd.
    pub version: u32,
    pub system_flags: PageFlags,
    pub graphics_flags: PageFlags,
}

impl RscHeader {
    /// Parse the header from the start of a file. Fails on short input or a
    /// magic other than RSC7 (escrowed files are reported distinctly).
    pub fn parse(bytes: &[u8]) -> Result<RscHeader> {
        if bytes.len() < 4 {
            return Err(FormatError::new(format!(
                "file too short for a resource header ({} bytes)",
                bytes.len()
            )));
        }
        if bytes[..4] == FXAP_MAGIC {
            return Err(FormatError::new("file is FiveM-escrow encrypted (FXAP)"));
        }
        let magic = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if magic != RSC7_MAGIC {
            return Err(FormatError::new(format!(
                "not an RSC7 resource (magic {})",
                describe_magic(&bytes[..4])
            )));
        }
        if bytes.len() < HEADER_LEN {
            return Err(FormatError::new(format!(
                "truncated RSC7 header ({} of {HEADER_LEN} bytes)",
                bytes.len()
            )));
        }
        let rd = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
        Ok(RscHeader {
            version: rd(4),
            system_flags: PageFlags(rd(8)),
            graphics_flags: PageFlags(rd(12)),
        })
    }

    pub fn system_size(&self) -> u32 {
        self.system_flags.size()
    }

    pub fn graphics_size(&self) -> u32 {
        self.graphics_flags.size()
    }

    /// Combined decompressed size of both segments.
    pub fn total_size(&self) -> u64 {
        self.system_size() as u64 + self.graphics_size() as u64
    }
}

fn describe_magic(m: &[u8]) -> String {
    if m.iter().all(|b| b.is_ascii_graphic()) {
        format!("\"{}\"", String::from_utf8_lossy(m))
    } else {
        format!("0x{:02X}{:02X}{:02X}{:02X}", m[0], m[1], m[2], m[3])
    }
}

/// True when the bytes start with the FiveM escrow magic "FXAP".
pub fn is_escrow(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && bytes[..4] == FXAP_MAGIC
}

/// Result of [`peek_header`]: what a file is, judged from its first 16 bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HeaderPeek {
    /// A plain RSC7 resource.
    Rsc7 {
        #[serde(flatten)]
        header: RscHeader,
        system_size: u32,
        graphics_size: u32,
    },
    /// A FiveM escrow (FXAP) encrypted file; contents are not readable.
    Escrow,
    /// Anything else (wrong magic or too short).
    Unknown { reason: String },
}

/// Cheap classification for folder scans: reads at most 16 bytes.
pub fn peek_header(path: &Path) -> io::Result<HeaderPeek> {
    let mut f = File::open(path)?;
    let mut buf = [0u8; HEADER_LEN];
    let mut n = 0;
    while n < HEADER_LEN {
        let r = f.read(&mut buf[n..])?;
        if r == 0 {
            break;
        }
        n += r;
    }
    Ok(peek_bytes(&buf[..n]))
}

/// [`peek_header`] over an in-memory prefix.
pub fn peek_bytes(bytes: &[u8]) -> HeaderPeek {
    if is_escrow(bytes) {
        return HeaderPeek::Escrow;
    }
    match RscHeader::parse(bytes) {
        Ok(h) => HeaderPeek::Rsc7 {
            system_size: h.system_size(),
            graphics_size: h.graphics_size(),
            header: h,
        },
        Err(e) => HeaderPeek::Unknown { reason: e.0 },
    }
}

/// Whether the graphics (physical) segment is kept in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphicsMode {
    /// Keep the decompressed graphics bytes (texture pixels, vertex/index data).
    Load,
    /// Inflate and length-check the graphics segment but discard its bytes.
    /// Enough for every statistic; keeps memory to the system segment only.
    Skip,
}

/// A decompressed resource.
pub struct Resource {
    pub header: RscHeader,
    pub system: Vec<u8>,
    /// `None` when loaded with [`GraphicsMode::Skip`].
    pub graphics: Option<Vec<u8>>,
    graphics_len: usize,
}

impl Resource {
    /// Parse the header and inflate the payload. Fails if the payload does not
    /// decompress to at least `system_size + graphics_size` bytes (the same
    /// condition under which CodeWalker refuses a file).
    pub fn from_bytes(bytes: &[u8], mode: GraphicsMode) -> Result<Resource> {
        let header = RscHeader::parse(bytes)?;
        let payload = &bytes[HEADER_LEN..];
        let (sys, gfx) = segment_sizes(&header, payload.len() as u64)?;
        let want = sys as u64 + gfx as u64;

        let mut inflater = Decompress::new(false);
        let mut system = vec![0u8; sys];
        inflate_into(&mut inflater, payload, &mut system, want)?;
        let graphics = match mode {
            GraphicsMode::Load => {
                let mut g = vec![0u8; gfx];
                inflate_into(&mut inflater, payload, &mut g, want)?;
                Some(g)
            }
            GraphicsMode::Skip => {
                let mut scratch = vec![0u8; 256 * 1024];
                let mut left = gfx;
                while left > 0 {
                    let n = left.min(scratch.len());
                    inflate_into(&mut inflater, payload, &mut scratch[..n], want)?;
                    left -= n;
                }
                None
            }
        };
        Ok(Resource { header, system, graphics, graphics_len: gfx })
    }

    /// Only the system segment (every structure, name and texture header; no pixel or vertex
    /// data), reading the file just as far as the compressed stream needs to fill it. Much
    /// cheaper than [`Resource::from_bytes`] for listing textures, but the graphics segment is
    /// neither read nor checked, so a file truncated inside it still opens here.
    pub fn system_only_from_file(path: &Path) -> Result<Resource> {
        let io = |e: io::Error| FormatError::new(format!("cannot read file: {e}"));
        let mut f = File::open(path).map_err(io)?;
        let file_len = f.metadata().map_err(io)?.len();
        let mut head = [0u8; HEADER_LEN];
        let mut n = 0;
        while n < HEADER_LEN {
            match f.read(&mut head[n..]).map_err(io)? {
                0 => break,
                r => n += r,
            }
        }
        let header = RscHeader::parse(&head[..n])?;
        let (sys, gfx) = segment_sizes(&header, file_len.saturating_sub(HEADER_LEN as u64))?;
        let mut d = Decompress::new(false);
        let mut system = vec![0u8; sys];
        let mut buf = vec![0u8; 64 * 1024];
        let (mut filled, mut have, mut pos) = (0usize, 0usize, 0usize);
        while filled < sys {
            if pos == have {
                have = f.read(&mut buf).map_err(io)?;
                pos = 0;
                if have == 0 {
                    return Err(FormatError::new(format!("truncated: payload decompresses to {filled} of {sys} system bytes")));
                }
            }
            let (before_in, before_out) = (d.total_in(), d.total_out());
            let status = d
                .decompress(&buf[pos..have], &mut system[filled..], FlushDecompress::None)
                .map_err(|e| FormatError::new(format!("corrupt compressed data: {e}")))?;
            let (consumed, produced) = ((d.total_in() - before_in) as usize, (d.total_out() - before_out) as usize);
            pos += consumed;
            filled += produced;
            if filled < sys && (status == Status::StreamEnd || (consumed == 0 && produced == 0)) {
                return Err(FormatError::new(format!("truncated: payload decompresses to {filled} of {sys} system bytes")));
            }
        }
        Ok(Resource { header, system, graphics: None, graphics_len: gfx })
    }

    pub fn system_len(&self) -> usize {
        self.system.len()
    }

    pub fn graphics_len(&self) -> usize {
        self.graphics_len
    }

    pub fn reader(&self) -> Reader<'_> {
        Reader { res: self, budget: Cell::new(DEFAULT_BUDGET) }
    }
}

/// Segment sizes from the page flags, refused before anything is allocated when they are
/// negative or more than `payload_len` compressed bytes could possibly inflate to.
fn segment_sizes(header: &RscHeader, payload_len: u64) -> Result<(usize, usize)> {
    let (sys, gfx) = (header.system_size(), header.graphics_size());
    if (sys as i32) < 0 || (gfx as i32) < 0 {
        return Err(FormatError::new(format!(
            "invalid page flags (system 0x{:08X}, graphics 0x{:08X})",
            header.system_flags.0, header.graphics_flags.0
        )));
    }
    let want = sys as u64 + gfx as u64;
    let max_possible = payload_len.saturating_mul(MAX_DEFLATE_RATIO) + 64 * 1024;
    if want > max_possible {
        return Err(FormatError::new(format!(
            "truncated: header declares {want} bytes but only {payload_len} compressed bytes are present"
        )));
    }
    Ok((sys as usize, gfx as usize))
}

/// Fill `out` completely from the deflate stream, or fail with a truncation error.
fn inflate_into(d: &mut Decompress, input: &[u8], out: &mut [u8], want: u64) -> Result<()> {
    let mut filled = 0usize;
    while filled < out.len() {
        let in_pos = (d.total_in() as usize).min(input.len());
        let before_in = d.total_in();
        let before_out = d.total_out();
        let status = d
            .decompress(&input[in_pos..], &mut out[filled..], FlushDecompress::None)
            .map_err(|e| FormatError::new(format!("corrupt compressed data: {e}")))?;
        let produced = (d.total_out() - before_out) as usize;
        filled += produced;
        if filled >= out.len() {
            break;
        }
        let consumed = d.total_in() - before_in;
        if status == Status::StreamEnd || (produced == 0 && consumed == 0) {
            return Err(FormatError::new(format!(
                "truncated: payload decompresses to {} of {want} bytes",
                d.total_out()
            )));
        }
    }
    Ok(())
}

/// Which segment an address resolved to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment {
    System,
    Graphics,
}

/// Address-space reader over a [`Resource`]. All reads are bounds checked;
/// bytes outside a segment read as zero (CodeWalker semantics).
pub struct Reader<'a> {
    res: &'a Resource,
    budget: Cell<u64>,
}

impl<'a> Reader<'a> {
    /// Resolve a virtual address to (segment, offset) following CodeWalker's
    /// mask rules. Errors for addresses CodeWalker would also reject.
    pub fn resolve(&self, addr: u64) -> Result<(Segment, u64)> {
        let pos = addr as i64;
        let (seg, off) = if (addr & SYSTEM_BASE) == SYSTEM_BASE {
            (Segment::System, pos & !(SYSTEM_BASE as i64))
        } else if (addr & GRAPHICS_BASE) == GRAPHICS_BASE {
            (Segment::Graphics, pos & !(GRAPHICS_BASE as i64))
        } else {
            return Err(FormatError::new(format!("illegal pointer 0x{addr:X}")));
        };
        if !(0..=i32::MAX as i64).contains(&off) {
            return Err(FormatError::new(format!("pointer 0x{addr:X} out of range")));
        }
        Ok((seg, off as u64))
    }

    /// Charge one unit of work; fails once the per-file budget is exhausted.
    pub fn tick(&self, units: u64) -> Result<()> {
        let b = self.budget.get();
        if b < units {
            return Err(FormatError::new(
                "resource structure too large or self-referencing (work budget exceeded)",
            ));
        }
        self.budget.set(b - units);
        Ok(())
    }

    fn segment_bytes(&self, seg: Segment) -> Result<&'a [u8]> {
        match seg {
            Segment::System => Ok(&self.res.system),
            Segment::Graphics => match &self.res.graphics {
                Some(g) => Ok(g),
                None => Err(FormatError::new(
                    "structure points into the graphics segment, which was not loaded",
                )),
            },
        }
    }

    /// Copy `out.len()` bytes from `addr`, zero-filling past the segment end.
    pub fn read_into(&self, addr: u64, out: &mut [u8]) -> Result<()> {
        let (seg, off) = self.resolve(addr)?;
        let data = self.segment_bytes(seg)?;
        out.fill(0);
        if (off as usize) < data.len() {
            let start = off as usize;
            let n = out.len().min(data.len() - start);
            out[..n].copy_from_slice(&data[start..start + n]);
        }
        Ok(())
    }

    pub fn u8(&self, addr: u64) -> Result<u8> {
        let mut b = [0u8; 1];
        self.read_into(addr, &mut b)?;
        Ok(b[0])
    }

    pub fn u16(&self, addr: u64) -> Result<u16> {
        let mut b = [0u8; 2];
        self.read_into(addr, &mut b)?;
        Ok(u16::from_le_bytes(b))
    }

    pub fn u32(&self, addr: u64) -> Result<u32> {
        let mut b = [0u8; 4];
        self.read_into(addr, &mut b)?;
        Ok(u32::from_le_bytes(b))
    }

    pub fn i32(&self, addr: u64) -> Result<i32> {
        Ok(self.u32(addr)? as i32)
    }

    pub fn u64(&self, addr: u64) -> Result<u64> {
        let mut b = [0u8; 8];
        self.read_into(addr, &mut b)?;
        Ok(u64::from_le_bytes(b))
    }

    pub fn f32(&self, addr: u64) -> Result<f32> {
        Ok(f32::from_bits(self.u32(addr)?))
    }

    /// Fetch a fixed-size struct image, so field access is plain slicing.
    pub fn block<const N: usize>(&self, addr: u64) -> Result<Block<N>> {
        self.tick(1)?;
        let mut b = [0u8; N];
        self.read_into(addr, &mut b)?;
        Ok(Block(b))
    }

    /// `ReadBlockAt` semantics: a zero pointer means "absent"; any other value
    /// must be a resolvable address.
    pub fn block_ptr(&self, ptr: u64) -> Result<Option<u64>> {
        if ptr == 0 {
            return Ok(None);
        }
        self.resolve(ptr)?;
        Ok(Some(ptr))
    }

    /// `Read*At(ptr, count)` array semantics: absent when ptr or count is 0;
    /// an error when the pointer is negative as a signed value (CodeWalker
    /// then copies from a null buffer) or unresolvable.
    pub fn array_ptr(&self, ptr: u64, count: u64) -> Result<Option<u64>> {
        if ptr == 0 || count == 0 {
            return Ok(None);
        }
        if (ptr as i64) <= 0 {
            return Err(FormatError::new(format!("array pointer 0x{ptr:X} out of range")));
        }
        self.resolve(ptr)?;
        Ok(Some(ptr))
    }

    /// Read `count` u64 pointers starting at `ptr` (`ReadUlongsAt`). Returns
    /// `None` for an absent array. `count` is capped by the caller's type (u16/u8/u32).
    pub fn ptr_array(&self, ptr: u64, count: u64) -> Result<Option<Vec<u64>>> {
        let Some(base) = self.array_ptr(ptr, count)? else {
            return Ok(None);
        };
        self.tick(count)?;
        let (seg, off) = self.resolve(base)?;
        let data = self.segment_bytes(seg)?;
        // Entries beyond the segment end read as zero; never allocate more
        // than the segment could actually back plus a bounded tail.
        let avail = (data.len() as u64).saturating_sub(off) / 8;
        if count > avail + (1 << 20) {
            return Err(FormatError::new(format!(
                "pointer array of {count} entries at 0x{ptr:X} runs far past the end of its segment"
            )));
        }
        let mut v = Vec::with_capacity(count as usize);
        for i in 0..count {
            let o = off + i * 8;
            let val = if o + 8 <= data.len() as u64 {
                let s = o as usize;
                u64::from_le_bytes(data[s..s + 8].try_into().unwrap())
            } else {
                0
            };
            v.push(val);
        }
        Ok(Some(v))
    }

    /// `ReadStringAt`: NUL-terminated UTF-8 (lossy); `None` for a null or
    /// negative pointer. The segment end acts as a terminator.
    pub fn string_at(&self, ptr: u64) -> Result<Option<String>> {
        if (ptr as i64) <= 0 {
            return Ok(None);
        }
        let (seg, off) = self.resolve(ptr)?;
        let data = self.segment_bytes(seg)?;
        if off as usize >= data.len() {
            return Ok(Some(String::new()));
        }
        let tail = &data[off as usize..];
        let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
        Ok(Some(String::from_utf8_lossy(&tail[..end]).into_owned()))
    }
}

/// A little-endian struct image with typed field accessors.
pub struct Block<const N: usize>(pub [u8; N]);

impl<const N: usize> Block<N> {
    pub fn u8(&self, o: usize) -> u8 {
        self.0[o]
    }
    pub fn u16(&self, o: usize) -> u16 {
        u16::from_le_bytes([self.0[o], self.0[o + 1]])
    }
    pub fn u32(&self, o: usize) -> u32 {
        u32::from_le_bytes(self.0[o..o + 4].try_into().unwrap())
    }
    pub fn i32(&self, o: usize) -> i32 {
        self.u32(o) as i32
    }
    pub fn u64(&self, o: usize) -> u64 {
        u64::from_le_bytes(self.0[o..o + 8].try_into().unwrap())
    }
    pub fn f32(&self, o: usize) -> f32 {
        f32::from_bits(self.u32(o))
    }
}

#[cfg(test)]
pub(crate) mod test_util {
    /// A file in the temp dir that is removed again when dropped.
    pub struct TempFile(pub std::path::PathBuf);
    impl TempFile {
        pub fn new(name: &str, bytes: &[u8]) -> TempFile {
            let p = std::env::temp_dir().join(format!("gk-core-{}-{name}", std::process::id()));
            std::fs::write(&p, bytes).unwrap();
            TempFile(p)
        }
    }
    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    use flate2::Compression;
    use flate2::write::DeflateEncoder;
    use std::io::Write;

    /// Page flags encoding `size` as a whole number of 8 KiB pages (s4 field).
    pub fn flags_for(size: u32, version_nibble: u32) -> u32 {
        assert!(size % 0x2000 == 0 && size / 0x2000 < 128);
        ((size / 0x2000) << 17) | (version_nibble << 28)
    }

    /// Build an RSC7 file from raw segments (sizes must be multiples of 8 KiB).
    pub fn build_rsc7(version: u32, system: &[u8], graphics: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"RSC7");
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(&flags_for(system.len() as u32, 0).to_le_bytes());
        out.extend_from_slice(&flags_for(graphics.len() as u32, 0).to_le_bytes());
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(system).unwrap();
        enc.write_all(graphics).unwrap();
        out.extend_from_slice(&enc.finish().unwrap());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::test_util::*;
    use super::*;

    #[test]
    fn page_flag_sizes_match_codewalker_examples() {
        // ss:0, s4:1 -> 8192 (CodeWalker comment examples)
        assert_eq!(PageFlags(1 << 17).size(), 8192);
        // ss:1, s8:1 -> 262144
        assert_eq!(PageFlags(1 | (1 << 4)).size(), 262_144);
        // ss:2, s3:1, s4:2, s8:1 -> 606208
        assert_eq!(PageFlags(2 | (1 << 24) | (2 << 17) | (1 << 4)).size(), 606_208);
    }

    #[test]
    fn roundtrip_and_address_rules() {
        let mut sys = vec![0u8; 0x2000];
        sys[0x10..0x18].copy_from_slice(&0x5000_0020u64.to_le_bytes());
        sys[0x20..0x24].copy_from_slice(b"abc\0");
        let gfx = vec![7u8; 0x2000];
        let file = build_rsc7(13, &sys, &gfx);
        let res = Resource::from_bytes(&file, GraphicsMode::Load).unwrap();
        let r = res.reader();
        assert_eq!(r.u64(0x5000_0010).unwrap(), 0x5000_0020);
        assert_eq!(r.string_at(0x5000_0020).unwrap().as_deref(), Some("abc"));
        assert_eq!(r.u8(0x6000_0005).unwrap(), 7);
        // Past the end reads zero, like CodeWalker.
        assert_eq!(r.u32(0x5000_1FFE).unwrap(), 0);
        assert_eq!(r.u64(0x5010_0000).unwrap(), 0);
        // No segment base bits -> illegal.
        assert!(r.u32(0x1234).is_err());
        assert!(r.block_ptr(0x1234).is_err());
        assert_eq!(r.block_ptr(0).unwrap(), None);
        // Skip mode still verifies the graphics length.
        let res = Resource::from_bytes(&file, GraphicsMode::Skip).unwrap();
        assert_eq!(res.graphics_len(), 0x2000);
        assert!(res.reader().u8(0x6000_0000).is_err());
    }

    #[test]
    fn truncated_payload_is_an_error() {
        let file = build_rsc7(13, &vec![1u8; 0x4000], &vec![2u8; 0x4000]);
        for cut in [3, 10, 16, 17, file.len() / 2, file.len() - 1] {
            let e = Resource::from_bytes(&file[..cut], GraphicsMode::Skip);
            assert!(e.is_err(), "cut at {cut} should fail");
        }
    }

    #[test]
    fn lying_header_does_not_allocate() {
        let mut file = build_rsc7(13, &vec![0u8; 0x2000], &[]);
        // Claim ~1.5 GiB of system data from a few dozen compressed bytes.
        file[8..12].copy_from_slice(&(0x7Fu32 << 17 | 0xB).to_le_bytes());
        let e = Resource::from_bytes(&file, GraphicsMode::Skip).err().unwrap();
        assert!(e.0.contains("truncated"), "{e}");
    }

    #[test]
    fn system_only_reads_just_the_system_segment() {
        let mut sys = vec![0u8; 0x4000];
        sys[0x20..0x24].copy_from_slice(b"abc\0");
        sys[0x3FFF] = 9;
        let file = build_rsc7(13, &sys, &vec![7u8; 0x8000]);
        let f = TempFile::new("sysonly.ytd", &file);
        let res = Resource::system_only_from_file(&f.0).unwrap();
        assert_eq!(res.system, sys);
        assert_eq!((res.graphics_len(), res.graphics.is_none()), (0x8000, true));
        assert_eq!(res.header, Resource::from_bytes(&file, GraphicsMode::Load).unwrap().header);
        assert!(res.reader().u8(0x6000_0000).is_err(), "graphics is not loaded");
    }

    #[test]
    fn system_only_truncation_escrow_and_lies() {
        let file = build_rsc7(13, &vec![1u8; 0x4000], &vec![2u8; 0x4000]);
        // Cut inside the header or the system part of the stream: an error, never a panic.
        for cut in [0, 3, 10, 16, 17, 20] {
            let f = TempFile::new(&format!("cut{cut}.yft"), &file[..cut]);
            assert!(Resource::system_only_from_file(&f.0).is_err(), "cut at {cut} should fail");
        }
        // Escrowed files are refused like everywhere else.
        let f = TempFile::new("fxap.yft", b"FXAP\x01\x02\x03\x04\x05\x06\x07\x08\x09\x0a\x0b\x0c\x0d");
        assert!(Resource::system_only_from_file(&f.0).err().unwrap().0.contains("escrow"));
        // A header claiming far more than the file could inflate to is refused before allocating.
        let mut lying = build_rsc7(13, &vec![0u8; 0x2000], &[]);
        lying[8..12].copy_from_slice(&(0x7Fu32 << 17 | 0xB).to_le_bytes());
        let f = TempFile::new("lying.yft", &lying);
        assert!(Resource::system_only_from_file(&f.0).err().unwrap().0.contains("truncated"));
        assert!(Resource::system_only_from_file(Path::new("Z:/does/not/exist.yft")).is_err());
    }

    #[test]
    fn magic_detection() {
        assert!(is_escrow(b"FXAP\x01\x02"));
        assert!(!is_escrow(b"RSC7"));
        assert_eq!(peek_bytes(b"FXAPxxxxxxxxxxxx"), HeaderPeek::Escrow);
        assert!(matches!(peek_bytes(b"PK\x03\x04aaaaaaaaaaaa"), HeaderPeek::Unknown { .. }));
        assert!(matches!(peek_bytes(b"RSC"), HeaderPeek::Unknown { .. }));
    }
}
