//! Shrink an oversized resource (a livery `.yft`, or a `.ytd`) so its graphics memory fits a limit.
//!
//! FiveM reports a resource's memory as the size of its pages, not its content: a 4096x4096 DXT5
//! livery (22 MB of pixels) sits in a 32 MiB page, a 6000x6000 one in 64 MiB, and FiveM warns about
//! anything over 16 MiB ("Oversized assets can and WILL lead to streaming issues"). Writing smaller
//! pixels in place changes nothing, so this rebuilds the graphics segment:
//!
//! 1. Every pointer from the system segment into the graphics segment must be a texture's pixel
//!    data; anything else (model data) is refused, nothing is guessed.
//! 2. The biggest textures are halved until the new layout fits. A texture with an exact legacy
//!    layout keeps its own smaller mip levels byte for byte (no re-encoding); an unusual one
//!    (2056, 4000, 6000 px) is resampled and encoded again.
//! 3. Pages are assigned like CodeWalker's `ResourceBuilder.AssignPositions2`, pointers, texture
//!    sizes and the page count in the resource's pages info are updated, and the file is packed.
//!
//! The result is read back and checked before it is returned.

use std::collections::BTreeMap;
use std::io::Write;

use flate2::Compression;
use flate2::write::DeflateEncoder;

use super::encode::{encode_texture, level_bytes, max_mips};
use super::patch::{Located, locate};
use super::pixels::decode_rgba;
use super::rsc::{FormatError, GRAPHICS_BASE, GraphicsMode, HEADER_LEN, PageFlags, Resource, Result, SYSTEM_BASE, Segment, is_escrow};
use super::texture::TextureFormat;

/// FiveM warns about resources whose memory is above this.
pub const FIVEM_LIMIT: u32 = 16 * 1024 * 1024;
const ALIGN: u64 = 16;

/// One texture the shrink changed: `(name, old (w, h, mips), new (w, h, mips))`.
pub type Resized = (String, (u32, u32, u8), (u32, u32, u8));

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShrinkReport {
    pub old_graphics: u32,
    pub new_graphics: u32,
    pub resized: Vec<Resized>,
}

/// Pages for blocks of the given sizes, assigned like CodeWalker's `AssignPositions2` for a
/// graphics segment: returns each block's offset in the segment and the page flags (without the
/// version nibble). `max_pages` caps the page count.
fn layout(sizes: &[u64], max_pages: u32) -> Result<(Vec<u64>, u32)> {
    const MAX_MULT: u64 = 16;
    let max_block = sizes.iter().copied().max().unwrap_or(0);
    let min_block = sizes.iter().copied().min().unwrap_or(0);
    let mut shift = 0u32;
    let mut base = 0x2000u64;
    while (base < min_block || base * MAX_MULT < max_block) && shift < 0xF {
        shift += 1;
        base = 0x2000 << shift;
    }
    if base * MAX_MULT < max_block {
        return Err(FormatError::new("a texture is too big for any page layout"));
    }
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by(|&a, &b| sizes[b].cmp(&sizes[a]));
    loop {
        let mut pages: [Vec<u64>; 5] = Default::default();
        let mut at = vec![(0usize, 0usize, 0u64); sizes.len()];
        let mut largest_i = 0;
        let mut largest = base;
        while largest < max_block {
            largest_i += 1;
            largest *= 2;
        }
        for (n, &b) in order.iter().enumerate() {
            let size = sizes[b];
            if n == 0 {
                pages[largest_i] = vec![size];
                at[b] = (largest_i, 0, 0);
                continue;
            }
            let (mut i, mut page) = (0usize, base);
            while size > page && i < largest_i {
                i += 1;
                page *= 2;
            }
            let mut found = false;
            let (mut ti, mut tpage) = (i, page);
            while !found && ti <= largest_i {
                for (p, used) in pages[ti].iter_mut().enumerate() {
                    let o = used.div_ceil(ALIGN) * ALIGN;
                    if o + size <= tpage {
                        *used = o + size;
                        at[b] = (ti, p, o);
                        found = true;
                        break;
                    }
                }
                ti += 1;
                tpage *= 2;
            }
            if !found {
                at[b] = (i, pages[i].len(), 0);
                pages[i].push(size);
            }
        }
        let counts: Vec<u32> = pages.iter().map(|p| p.len() as u32).collect();
        let total: u32 = counts.iter().sum();
        let fits = total <= max_pages && counts[0] <= 0x7F && counts[1] <= 0x3F && counts[2] <= 0xF && counts[3] <= 3 && counts[4] <= 1;
        if fits {
            let mut offsets = [0u64; 5];
            let mut pos = 0u64;
            for i in (0..5).rev() {
                offsets[i] = pos;
                pos += (base << i) * counts[i] as u64;
            }
            let positions = at.iter().map(|&(i, p, o)| offsets[i] + (base << i) * p as u64 + o).collect();
            let flags = shift | (counts[4] & 1) << 4 | (counts[3] & 3) << 5 | (counts[2] & 0xF) << 7 | (counts[1] & 0x3F) << 11 | (counts[0] & 0x7F) << 17;
            return Ok((positions, flags));
        }
        if shift >= 0xF {
            return Err(FormatError::new("the textures cannot be packed into the pages a resource allows"));
        }
        shift += 1;
        base = 0x2000 << shift;
    }
}

/// Legacy `TextureData` length: `stride * height`, quartered per level (CodeWalker's block length).
fn legacy_len(stride: u32, height: u32, mips: u8) -> u64 {
    let (mut full, mut len) = (0u64, stride as u64 * height as u64);
    for _ in 0..mips {
        full += len;
        len /= 4;
    }
    full
}

fn exact(format: TextureFormat, w: u32, h: u32, stride: u32, mips: u8) -> bool {
    let levels = mips.min(max_mips(w, h, format));
    let mut slot = stride as usize * h as usize;
    for l in 0..mips {
        let want = level_bytes(format, (w >> l).max(1) as usize, (h >> l).max(1) as usize);
        if (l < levels && slot != want) || (l >= levels && slot > 16) {
            return false;
        }
        slot /= 4;
    }
    true
}

/// A graphics block to place: its old offset and length, and for a shrunk texture its new form.
struct Block {
    old: u64,
    len: u64,
    tex: Option<usize>,
    new: Option<(u32, u32, u8, u32)>,
}

impl Block {
    fn size(&self) -> u64 {
        match self.new {
            Some((_, h, mips, stride)) => legacy_len(stride, h, mips),
            None => self.len,
        }
    }
}

/// The next smaller size for a texture: half for an exact layout (its own lower levels), else the
/// largest power-of-two-scaled size below it, re-encoded.
fn next_smaller(t: &super::texture::TextureInfo, cur: (u32, u32, u8, u32)) -> Option<(u32, u32, u8, u32)> {
    let (w, h, mips, _) = cur;
    let bpp = t.format.bits_per_pixel()?;
    let floor = if t.format.is_block_compressed() { 4 } else { 1 };
    let (nw, nh) = if w.is_power_of_two() && h.is_power_of_two() {
        (w / 2, h / 2)
    } else {
        let side = w.max(h);
        let target = 1u32 << (31 - side.leading_zeros());
        let target = if target == side { side / 2 } else { target };
        let scale = |v: u32| ((v as u64 * target as u64 / side as u64) as u32 / floor * floor).max(floor);
        (scale(w), scale(h))
    };
    if nw < 64 || nh < 64 || (nw * bpp) % 8 != 0 {
        return None;
    }
    let stride = nw * bpp / 8;
    let mut m = mips.min(max_mips(nw, nh, t.format)).max(1);
    while m > 1 && !exact(t.format, nw, nh, stride, m) {
        m -= 1;
    }
    exact(t.format, nw, nh, stride, m).then_some((nw, nh, m, stride))
}

/// Area-average resample of RGBA8 to a smaller size.
fn resample(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let mut out = vec![0u8; (dw * dh * 4) as usize];
    for y in 0..dh {
        let (y0, y1) = ((y as u64 * sh as u64 / dh as u64) as u32, (((y + 1) as u64 * sh as u64).div_ceil(dh as u64)) as u32);
        for x in 0..dw {
            let (x0, x1) = ((x as u64 * sw as u64 / dw as u64) as u32, (((x + 1) as u64 * sw as u64).div_ceil(dw as u64)) as u32);
            let mut acc = [0u64; 4];
            for sy in y0..y1.min(sh) {
                for sx in x0..x1.min(sw) {
                    let i = ((sy * sw + sx) * 4) as usize;
                    for c in 0..4 {
                        acc[c] += src[i + c] as u64;
                    }
                }
            }
            let n = ((y1.min(sh) - y0) * (x1.min(sw) - x0)).max(1) as u64;
            let o = ((y * dw + x) * 4) as usize;
            for c in 0..4 {
                out[o + c] = ((acc[c] + n / 2) / n) as u8;
            }
        }
    }
    out
}

/// Graphics memory a legacy resource needs, from its header (what FiveM reports).
pub fn graphics_memory(file: &[u8]) -> Result<u32> {
    Ok(super::rsc::RscHeader::parse(file)?.graphics_size())
}

/// Rebuild `file` so its graphics memory is at most `limit`, shrinking its biggest textures as
/// little as needed. Returns the new file and what changed. Errors (nothing is returned) for
/// escrowed or gen9 files, files whose graphics memory holds anything but texture pixels, files
/// already within the limit, and anything the read-back check finds wrong.
pub fn shrink_textures(file: &[u8], limit: u32) -> Result<(Vec<u8>, ShrinkReport)> {
    if is_escrow(file) {
        return Err(FormatError::new("the file is escrow-encrypted"));
    }
    let res = Resource::from_bytes(file, GraphicsMode::Load)?;
    let old_graphics = res.header.graphics_size();
    if old_graphics <= limit {
        return Err(FormatError::new(format!("it already fits ({} MiB)", old_graphics >> 20)));
    }
    if !matches!(res.header.version, 162 | 13) {
        return Err(FormatError::new(format!("version {} files (gen9) are not supported yet", res.header.version)));
    }
    let gsize = res.graphics_len() as u64;
    let graphics = res.graphics.as_deref().unwrap_or(&[]);
    let found: Vec<Located> = locate(&res)?;

    // Every pointer into graphics memory, by target.
    let mut refs: BTreeMap<u64, Vec<usize>> = BTreeMap::new();
    for (i, c) in res.system.chunks_exact(8).enumerate() {
        let v = u64::from_le_bytes(c.try_into().unwrap());
        if (GRAPHICS_BASE..GRAPHICS_BASE + gsize).contains(&v) {
            refs.entry(v).or_default().push(i * 8);
        }
    }
    let mut blocks: Vec<Block> = Vec::new();
    for (&target, _) in &refs {
        let users: Vec<usize> = found.iter().enumerate().filter(|(_, l)| l.info.data_ptr == target).map(|(i, _)| i).collect();
        let Some(&first) = users.first() else {
            return Err(FormatError::new("its graphics memory holds more than textures (model data), so it can't be shrunk safely"));
        };
        let info = &found[first].info;
        if info.gen9_format.is_some() || info.depth > 1 {
            return Err(FormatError::new("it has a texture type that can't be shrunk"));
        }
        // A pixel block shared by two different headers is moved but never resized.
        let shared = users.iter().any(|&u| found[u].tex_addr != found[first].tex_addr);
        let len = info.data_bytes;
        if target - GRAPHICS_BASE + len > gsize {
            return Err(FormatError::new("a texture's pixels run past the end of graphics memory"));
        }
        blocks.push(Block { old: target - GRAPHICS_BASE, len, tex: (!shared).then_some(first), new: None });
    }
    for w in blocks.windows(2) {
        if w[0].old + w[0].len > w[1].old {
            return Err(FormatError::new("two textures' pixels overlap, so they can't be moved apart"));
        }
    }

    // The pages info lists every page; the rebuilt file may not need more than the original had room for.
    let r = res.reader();
    let info_ptr = r.u64(SYSTEM_BASE + 0x8)?;
    let info_off = info_ptr.checked_sub(SYSTEM_BASE).filter(|&o| o + 16 <= res.system.len() as u64).ok_or_else(|| FormatError::new("the resource's pages info is missing"))? as usize;
    let (sys_pages, gfx_pages) = (res.system[info_off + 8] as u32, res.system[info_off + 9] as u32);
    if sys_pages != res.header.system_flags.page_count() || gfx_pages != res.header.graphics_flags.page_count() {
        return Err(FormatError::new("the resource's pages info doesn't match its header"));
    }
    let max_pages = (128 - sys_pages).min(gfx_pages.max(1));

    // Halve the biggest shrinkable texture until the layout fits.
    let mut resized: Vec<Resized> = Vec::new();
    let (positions, flags) = loop {
        let sizes: Vec<u64> = blocks.iter().map(Block::size).collect();
        let attempt = layout(&sizes, max_pages);
        if let Ok((pos, f)) = &attempt
            && PageFlags(*f).size() <= limit
        {
            break (pos.clone(), *f);
        }
        let pick = blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.tex.is_some())
            .filter_map(|(i, b)| {
                let t = &found[b.tex.unwrap()].info;
                let cur = b.new.unwrap_or((t.width as u32, t.height as u32, t.mips, t.stride as u32));
                next_smaller(t, cur).map(|n| (i, b.size(), n))
            })
            .max_by_key(|&(_, size, _)| size);
        let Some((i, _, n)) = pick else {
            return Err(FormatError::new(format!("it can't be brought under {} MiB by shrinking its textures", limit >> 20)));
        };
        blocks[i].new = Some(n);
    };

    // The new graphics segment.
    let mut new_graphics = vec![0u8; PageFlags(flags).size() as usize];
    for (b, &pos) in blocks.iter().zip(&positions) {
        let bytes: Vec<u8> = match (b.new, b.tex) {
            (Some((nw, nh, mips, stride)), Some(ti)) => {
                let t = &found[ti].info;
                let (w, h) = (t.width as u32, t.height as u32);
                let k = (w / nw).trailing_zeros() as u8;
                let lossless = w.is_power_of_two() && h.is_power_of_two() && nw == w >> k && nh == h >> k && exact(t.format, w, h, t.stride as u32, t.mips) && mips + k <= t.mips;
                let data = if lossless {
                    // Its own lower levels, as they are.
                    let start = legacy_len(t.stride as u32, h, k) as usize;
                    graphics[b.old as usize + start..b.old as usize + start + legacy_len(stride, nh, mips) as usize].to_vec()
                } else {
                    let (sw, sh, rgba) = decode_rgba(&res, t, 0)?;
                    encode_texture(&resample(&rgba, sw, sh, nw, nh), nw, nh, t.format, mips)?
                };
                if data.len() as u64 != legacy_len(stride, nh, mips) {
                    return Err(FormatError::new("internal error: shrunk texture has the wrong size"));
                }
                resized.push((t.name_or_empty().to_string(), (w, h, t.mips), (nw, nh, mips)));
                data
            }
            _ => graphics[b.old as usize..(b.old + b.len) as usize].to_vec(),
        };
        new_graphics[pos as usize..pos as usize + bytes.len()].copy_from_slice(&bytes);
    }

    // Pointers, texture sizes and the page count.
    let mut system = res.system.clone();
    for (b, &pos) in blocks.iter().zip(&positions) {
        for &slot in &refs[&(GRAPHICS_BASE + b.old)] {
            system[slot..slot + 8].copy_from_slice(&(GRAPHICS_BASE + pos).to_le_bytes());
        }
        if let (Some((nw, nh, mips, stride)), Some(ti)) = (b.new, b.tex) {
            let (seg, t) = r.resolve(found[ti].tex_addr)?;
            let t = t as usize;
            if seg != Segment::System || t + 0x5E > system.len() {
                return Err(FormatError::new("a texture header is not where it should be"));
            }
            system[t + 0x50..t + 0x52].copy_from_slice(&(nw as u16).to_le_bytes());
            system[t + 0x52..t + 0x54].copy_from_slice(&(nh as u16).to_le_bytes());
            system[t + 0x56..t + 0x58].copy_from_slice(&(stride as u16).to_le_bytes());
            system[t + 0x5D] = mips;
        }
    }
    system[info_off + 9] = PageFlags(flags).page_count() as u8;

    let mut header = file[..HEADER_LEN].to_vec();
    let gflags = flags | (res.header.graphics_flags.0 & 0xF000_0000);
    header[12..16].copy_from_slice(&gflags.to_le_bytes());
    let mut enc = DeflateEncoder::new(header, Compression::default());
    let out = enc
        .write_all(&system)
        .and_then(|_| enc.write_all(&new_graphics))
        .and_then(|_| enc.finish())
        .map_err(|e| FormatError::new(format!("compression failed: {e}")))?;

    // Read it back: same textures, the new sizes, every pixel block where its header says.
    let check = || -> Result<()> {
        let back = Resource::from_bytes(&out, GraphicsMode::Load)?;
        let after = locate(&back)?;
        if after.len() != found.len() {
            return Err(FormatError::new("texture count changed"));
        }
        let back_gfx = back.graphics.as_deref().unwrap_or(&[]);
        for (a, b) in found.iter().zip(&after) {
            if a.info.name != b.info.name || a.info.format != b.info.format {
                return Err(FormatError::new("a texture changed name or format"));
            }
            let shrunk = resized.iter().find(|r| a.info.name_or_empty() == r.0);
            let want = shrunk.map(|r| r.2).unwrap_or((a.info.width as u32, a.info.height as u32, a.info.mips));
            if (b.info.width as u32, b.info.height as u32, b.info.mips) != want {
                return Err(FormatError::new("a texture has the wrong size after shrinking"));
            }
            if shrunk.is_none() && a.info.data_ptr >= GRAPHICS_BASE {
                let old = &graphics[(a.info.data_ptr - GRAPHICS_BASE) as usize..][..a.info.data_bytes as usize];
                let new = &back_gfx[(b.info.data_ptr - GRAPHICS_BASE) as usize..][..b.info.data_bytes as usize];
                if old != new {
                    return Err(FormatError::new("a texture that wasn't shrunk changed"));
                }
            }
            decode_rgba(&back, &b.info, 0)?;
        }
        if back.header.graphics_size() > limit || back.system != system {
            return Err(FormatError::new("the rebuilt file doesn't read back as written"));
        }
        Ok(())
    };
    check().map_err(|e| FormatError::new(format!("self-check failed, nothing was written: {e}")))?;
    Ok((out, ShrinkReport { old_graphics, new_graphics: PageFlags(flags).size(), resized }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_matches_codewalker_for_single_and_mixed_blocks() {
        // One 5.6 MB block: base 0x2000 << 6 = 512 KiB, the block needs a 8 MiB page (16x base).
        let (pos, f) = layout(&[5_592_416], 128).unwrap();
        assert_eq!(pos, [0]);
        assert_eq!(PageFlags(f).size(), 8 << 20);
        assert_eq!(PageFlags(f).page_count(), 1);
        // Smaller blocks share pages after the largest, 16-byte aligned.
        let (pos, f) = layout(&[100_000, 40_000, 40_000, 3], 128).unwrap();
        assert_eq!(pos[0], 0);
        assert!(pos.iter().all(|p| p % 16 == 0));
        let size = PageFlags(f).size() as u64;
        let mut spans: Vec<(u64, u64)> = pos.iter().zip([100_000u64, 40_000, 40_000, 3]).map(|(&p, l)| (p, p + l)).collect();
        spans.sort();
        assert!(spans.windows(2).all(|w| w[0].1 <= w[1].0), "no overlaps: {spans:?}");
        assert!(spans.last().unwrap().1 <= size);
    }

    #[test]
    fn next_sizes_halve_exact_textures_and_snap_odd_ones_to_powers_of_two() {
        let t = |w: u16, h: u16, mips: u8| super::super::texture::TextureInfo {
            name: Some("t".into()),
            width: w,
            height: h,
            depth: 1,
            mips,
            format: TextureFormat::Dxt5,
            stride: w,
            gen9_format: None,
            usage: 0,
            data_bytes: 0,
            data_ptr: 0,
        };
        let a = t(4096, 4096, 13);
        assert_eq!(next_smaller(&a, (4096, 4096, 13, 4096)), Some((2048, 2048, 10, 2048)));
        let b = t(6000, 6000, 13);
        assert_eq!(next_smaller(&b, (6000, 6000, 13, 6000)), Some((4096, 4096, 11, 4096)));
        let c = t(4096, 2048, 12);
        assert_eq!(next_smaller(&c, (4096, 2048, 12, 4096)), Some((2048, 1024, 9, 2048)));
        assert_eq!(next_smaller(&t(64, 64, 5), (64, 64, 5, 64)), None, "never below 64 px");
    }

    #[test]
    fn resample_averages_areas() {
        let src: Vec<u8> = [[0, 0, 0, 255], [200, 100, 50, 255], [0, 0, 0, 255], [200, 100, 50, 255]].concat();
        assert_eq!(resample(&src, 2, 2, 1, 1), [100, 50, 25, 255]);
        let same = resample(&src, 2, 2, 2, 2);
        assert_eq!(same, src);
    }
}
