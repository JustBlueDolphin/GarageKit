//! Rewriting textures inside existing resources.
//!
//! The pixels are overwritten where they are, so no pointer, size or page flag changes.
//! Renames only touch bytes that already exist (name strings, the dictionary's sorted hash
//! array and its texture pointer list) and are refused when they would not fit.

use std::io::Write;
use std::ops::Range;

use flate2::Compression;
use flate2::write::DeflateEncoder;
use serde_json::Value;

use super::AssetKind;
use super::encode::{encode_texture, full_chain, level_bytes, max_mips, mip_chain};
use super::pixels::decode_rgba;
use super::rsc::{FormatError, GraphicsMode, HEADER_LEN, Reader, Resource, Result, SYSTEM_BASE, Segment, is_escrow};
use super::stats::stats_from_bytes;
use super::texture::{TextureFormat, TextureInfo, pointer_list, read_texture};

/// One embedded texture and where its blocks live.
pub(crate) struct Located {
    pub info: TextureInfo,
    pub tex_addr: u64,
    pub dict_addr: u64,
}

pub(crate) fn kind_of(res: &Resource) -> Result<AssetKind> {
    match res.header.version {
        162 | 171 => Ok(AssetKind::Yft),
        13 | 5 => Ok(AssetKind::Ytd),
        v => Err(FormatError::new(format!("unsupported resource version {v} (expected a .yft or .ytd)"))),
    }
}

/// A fragment's main drawable, cloth drawable and drawable array (non-null, unique).
fn fragment_drawables(r: &Reader) -> Result<Vec<u64>> {
    let f = r.block::<0x130>(SYSTEM_BASE)?;
    let mut drawables = vec![f.u64(0x30), f.u64(0xF8)];
    if let Some(arr) = r.block_ptr(f.u64(0x38))? {
        let count = f.u32(0x48);
        if count > 0x10000 {
            return Err(FormatError::new(format!("drawable array count {count} is implausible")));
        }
        drawables.extend(r.ptr_array(arr, count as u64)?.unwrap_or_default());
    }
    unique_blocks(r, drawables)
}

fn unique_blocks(r: &Reader, ptrs: Vec<u64>) -> Result<Vec<u64>> {
    let mut out = Vec::new();
    for p in ptrs {
        if let Some(p) = r.block_ptr(p)? {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    Ok(out)
}

/// Addresses of every embedded texture dictionary: a .ytd's root, or those of a fragment's
/// main drawable, drawable array and cloth drawable.
fn dictionaries(r: &Reader, kind: AssetKind) -> Result<Vec<u64>> {
    if kind == AssetKind::Ytd {
        return Ok(vec![SYSTEM_BASE]);
    }
    let mut dicts = Vec::new();
    for d in fragment_drawables(r)? {
        let Some(sg) = r.block_ptr(r.block::<0xA8>(d)?.u64(0x10))? else { continue };
        if let Some(dict) = r.block_ptr(r.block::<64>(sg)?.u64(0x08))? {
            if !dicts.contains(&dict) {
                dicts.push(dict);
            }
        }
    }
    Ok(dicts)
}

/// Every texture block a shader parameter points at, in any drawable of the fragment (the
/// dictionary's own textures, or name-only references to them): the main, cloth and array
/// drawables plus those of the physics children. Gen8 keeps `(type, pad, ptr)` records at the
/// shader's parameter pointer, type 0 being a texture; gen9 keeps a texture pointer array (one
/// copy per buffered frame) beside its parameter info.
fn texture_refs(r: &Reader, kind: AssetKind, gen9: bool) -> Result<Vec<u64>> {
    if kind == AssetKind::Ytd {
        return Ok(Vec::new());
    }
    let mut drawables = fragment_drawables(r)?;
    let f = r.block::<0x130>(SYSTEM_BASE)?;
    if let Some(pg) = r.block_ptr(f.u64(0xF0))? {
        let g = r.block::<48>(pg)?;
        for lod in [0x10, 0x18, 0x20] {
            let Some(lod) = r.block_ptr(g.u64(lod))? else { continue };
            let l = r.block::<0x130>(lod)?;
            let Some(kids) = r.ptr_array(l.u64(0xD0), l.u8(0x11D) as u64)? else { continue };
            for kid in unique_blocks(r, kids)? {
                let k = r.block::<0xB0>(kid)?;
                drawables.extend(unique_blocks(r, vec![k.u64(0xA0), k.u64(0xA8)])?);
            }
        }
    }
    let mut refs = Vec::new();
    for d in drawables {
        let Some(sg) = r.block_ptr(r.block::<0xA8>(d)?.u64(0x10))? else { continue };
        let g = r.block::<64>(sg)?;
        let Some(shaders) = r.ptr_array(g.u64(0x10), g.u16(0x18) as u64)? else { continue };
        for s in unique_blocks(r, shaders)? {
            let s = r.block::<64>(s)?;
            let ptrs = if gen9 {
                let info = r.block_ptr(s.u64(0x20))?.map(|i| r.block::<8>(i)).transpose()?;
                let n = info.map_or(0, |i| i.u8(1) as u64 * i.u8(7) as u64);
                r.ptr_array(s.u64(0x10), n)?.unwrap_or_default()
            } else {
                let mut v = Vec::new();
                if let Some(params) = r.block_ptr(s.u64(0))? {
                    for i in 0..s.u8(0x10) as u64 {
                        let rec = r.block::<16>(params + i * 16)?;
                        if rec.u8(0) == 0 {
                            v.push(rec.u64(8));
                        }
                    }
                }
                v
            };
            for t in unique_blocks(r, ptrs)? {
                if !refs.contains(&t) {
                    refs.push(t);
                }
            }
        }
    }
    Ok(refs)
}

pub(crate) fn locate(res: &Resource) -> Result<Vec<Located>> {
    let kind = kind_of(res)?;
    let gen9 = kind.is_gen9_version(res.header.version);
    let r = res.reader();
    let mut out: Vec<Located> = Vec::new();
    for dict_addr in dictionaries(&r, kind)? {
        let b = r.block::<64>(dict_addr)?;
        for p in pointer_list(&r, b.u64(0x30), b.u16(0x38), b.u16(0x3A), "texture list")? {
            if let Some(tex_addr) = r.block_ptr(p)? {
                if !out.iter().any(|l| l.tex_addr == tex_addr) {
                    out.push(Located { info: read_texture(&r, tex_addr, gen9)?, tex_addr, dict_addr });
                }
            }
        }
    }
    Ok(out)
}

/// Every embedded texture of a .yft (main drawable, drawable array and cloth) or .ytd, for
/// previews and template picking.
pub fn yft_textures(res: &Resource) -> Result<Vec<TextureInfo>> {
    Ok(locate(res)?.into_iter().map(|l| l.info).collect())
}

/// Jenkins one-at-a-time hash of the lower-cased name, which texture dictionaries sort by.
fn joaat(name: &str) -> u32 {
    let mut h = 0u32;
    for b in name.to_ascii_lowercase().bytes() {
        h = h.wrapping_add(b as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

/// Whether a legacy texture's levels sit exactly where the game expects them: each level's slot is
/// the previous one quartered, starting at `stride * height`. Levels past the block-format floor
/// (the legacy sub-4x4 tail) may only hold a 16-byte tail.
fn legacy_layout_exact(format: TextureFormat, width: u32, height: u32, stride: u32, mips: u8) -> bool {
    let levels = mips.min(max_mips(width, height, format));
    let mut slot = stride as usize * height as usize;
    for l in 0..mips {
        let dim = |v: u32| v.checked_shr(l.into()).unwrap_or(0).max(1) as usize;
        let want = level_bytes(format, dim(width), dim(height));
        if (l < levels && slot != want) || (l >= levels && slot > 16) {
            return false;
        }
        slot /= 4;
    }
    true
}

/// Whether another texture header (not just another reference to the same one) points into this
/// texture's pixel data; changing the layout would leave that header reading the wrong bytes.
fn shares_pixels(res: &Resource, found: &[Located], target: &Located) -> Result<bool> {
    let r = res.reader();
    let span = |info: &TextureInfo| -> Result<(Segment, u64, u64)> {
        let (seg, at) = r.resolve(info.data_ptr)?;
        Ok((seg, at, at + info.data_bytes.max(1)))
    };
    let (seg, start, end) = span(&target.info)?;
    for other in found.iter().filter(|o| o.tex_addr != target.tex_addr && o.info.data_ptr != 0) {
        let (s, a, b) = span(&other.info)?;
        if s == seg && a < end && start < b {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The size a texture can be rewritten at in place, as `(width, height, mips)`.
///
/// Usually its own size. A legacy texture whose mip layout doesn't quarter evenly (2056, 4000
/// or 6000 px templates: a level stops being a whole number of 4x4 blocks) can't be rewritten
/// at its own size, but a smaller texture whose every level is exact fits in the same pixel
/// data, so only the size, stride and mip-count fields change. This keeps both sides within 90%
/// of the original with as many mip levels as possible (at least 3); failing that, the largest
/// size with at least 8 levels (or the texture's own count, if lower). `None` when nothing fits.
pub fn writable_size(info: &TextureInfo) -> Option<(u32, u32, u8)> {
    let (w, h) = (info.width as u32, info.height as u32);
    if w == 0 || h == 0 || info.mips == 0 {
        return None;
    }
    if info.gen9_format.is_some() || legacy_layout_exact(info.format, w, h, info.stride as u32, info.mips) {
        return Some((w, h, info.mips));
    }
    let bpp = info.format.bits_per_pixel()? as u32;
    let block = if info.format.is_block_compressed() { 4 } else { 1 };
    let wanted = info.mips.min(max_mips(w, h, info.format));
    // (near the original size, rank, area, mips, width, height); the highest tuple wins.
    let mut best: Option<(bool, u8, u64, u8, u32, u32)> = None;
    for n in 1..=wanted {
        let g = block << (n - 1);
        let (nw, nh) = (w - w % g, h - h % g);
        if nw == 0 || nh == 0 || (nw * bpp) % 8 != 0 || nw * bpp / 8 > u16::MAX as u32 {
            continue;
        }
        let chain: u64 = (0..n).map(|l| level_bytes(info.format, (nw >> l) as usize, (nh >> l) as usize) as u64).sum();
        if chain > info.data_bytes || !legacy_layout_exact(info.format, nw, nh, nw * bpp / 8, n) {
            continue;
        }
        let area = nw as u64 * nh as u64;
        let near = nw * 10 >= w * 9 && nh * 10 >= h * 9 && n >= wanted.min(3);
        let key = if near {
            (true, n, area, n, nw, nh)
        } else if n >= wanted.min(8) {
            (false, 0, area, n, nw, nh)
        } else {
            continue;
        };
        if best.is_none_or(|b| (key.0, key.1, key.2, key.3) > (b.0, b.1, b.2, b.3)) {
            best = Some(key);
        }
    }
    best.map(|(_, _, _, n, nw, nh)| (nw, nh, n))
}

/// Replace one embedded texture's pixels inside a .yft (any drawable's embedded texture dictionary)
/// or a .ytd, and return the whole new file (RSC7, recompressed, same version and page flags).
/// `rgba` must be exactly the size [`writable_size`] gives (normally the texture's own width x
/// height); it is encoded in the texture's own format, so no byte outside the old pixel data moves.
///
/// `new_texture_name` / `new_fragment_name` rename the texture and the FragType name when `Some`.
/// A rename that cannot be done in place (string storage too small, ambiguous string sharing,
/// a dictionary that is not in hash order, a name clash) is an error and nothing is returned.
pub fn replace_texture(
    file: &[u8],
    texture_name: &str,
    rgba: &[u8],
    width: u32,
    height: u32,
    new_texture_name: Option<&str>,
    new_fragment_name: Option<&str>,
) -> Result<Vec<u8>> {
    if is_escrow(file) {
        return Err(FormatError::new("file is FiveM-escrow encrypted (FXAP); its textures cannot be replaced"));
    }
    let res = Resource::from_bytes(file, GraphicsMode::Load)?;
    let kind = kind_of(&res)?;
    let found = locate(&res)?;
    let target = found
        .iter()
        .find(|l| l.info.name_or_empty().eq_ignore_ascii_case(texture_name))
        .ok_or_else(|| FormatError::new(format!("the file has no embedded texture called {texture_name:?}")))?;
    let original = &target.info;
    let fail = |why: String| FormatError::new(format!("texture {texture_name:?}: {why}"));
    if original.depth > 1 {
        return Err(fail("volume textures are not supported".into()));
    }
    if original.mips == 0 || original.data_ptr == 0 {
        return Err(fail("it has no pixel data".into()));
    }
    // The layout written is the texture's own, or for an unusual legacy layout the one
    // `writable_size` picks: new width, height, stride and/or mip count in the same pixel data.
    let own = (original.width as u32, original.height as u32, original.mips);
    let resized_info;
    let info = match writable_size(original) {
        Some(plan @ (w, h, mips)) if plan != own => {
            if (w, h) != (width, height) {
                return Err(fail(format!("the new image is {width}x{height} but this texture can only be written at {w}x{h}")));
            }
            if shares_pixels(&res, &found, target)? {
                return Err(fail("its pixel data is shared with another texture, so its layout cannot change".into()));
            }
            let bpp = original.format.bits_per_pixel().unwrap_or(0) as u32;
            resized_info = TextureInfo { width: w as u16, height: h as u16, mips, stride: (w * bpp / 8) as u16, ..original.clone() };
            &resized_info
        }
        _ if (own.0, own.1) != (width, height) => {
            return Err(fail(format!(
                "the new image is {width}x{height} but the texture is {}x{}; this file's texture size cannot change",
                original.width, original.height
            )));
        }
        _ => original,
    };
    let resized = !std::ptr::eq(info, original);
    let full = full_chain(width, height);
    if info.mips > full {
        return Err(fail(format!("it claims {} mip levels but {width}x{height} has at most {full}", info.mips)));
    }
    // Encode every level the file stores. Gen9 packs each level at its own block size, down to 1x1.
    // Legacy quarters the top level's size per level, so it holds block formats down to 4x4 only;
    // each level must land exactly on its slot, and the legacy tiny (sub-block) levels past that
    // keep whatever bytes they have.
    let gen9 = info.gen9_format.is_some();
    let levels = if gen9 { info.mips } else { info.mips.min(max_mips(width, height, info.format)) };
    let mut legacy_slot = info.stride as usize * info.height as usize;
    for l in 0..info.mips {
        let dim = |v: u32| v.checked_shr(l.into()).unwrap_or(0).max(1) as usize;
        let (lw, lh) = (dim(width), dim(height));
        let want = level_bytes(info.format, lw, lh);
        let slot = if gen9 { want } else { legacy_slot };
        legacy_slot /= 4;
        if (l < levels && slot != want) || (l >= levels && slot > 16) {
            return Err(fail(format!(
                "mip level {l} ({lw}x{lh}) has a {slot}-byte slot but needs {want} bytes as {}; this file's mip layout is unusual, so it cannot be patched in place",
                info.format.friendly_name()
            )));
        }
    }
    let encoded = encode_texture(rgba, width, height, info.format, levels)?;

    let mut system = res.system.clone();
    let mut graphics = res.graphics.clone().unwrap_or_default();
    let (seg, base) = res.reader().resolve(info.data_ptr)?;
    let pixels = base as usize..base as usize + encoded.len();
    let data = if seg == Segment::System { &mut system } else { &mut graphics };
    data.get_mut(pixels.clone())
        .ok_or_else(|| fail("pixel data runs past the end of its segment".into()))?
        .copy_from_slice(&encoded);

    let mut touched: Vec<Range<usize>> = Vec::new();
    if resized {
        // Legacy Texture: width 0x50, height 0x52, (depth 0x54), stride 0x56, mip count 0x5D.
        let (tseg, t) = res.reader().resolve(target.tex_addr)?;
        let t = t as usize;
        if tseg != Segment::System || t + 0x5E > system.len() {
            return Err(fail("its header is not where a legacy texture's header should be".into()));
        }
        system[t + 0x50..t + 0x52].copy_from_slice(&info.width.to_le_bytes());
        system[t + 0x52..t + 0x54].copy_from_slice(&info.height.to_le_bytes());
        system[t + 0x56..t + 0x58].copy_from_slice(&info.stride.to_le_bytes());
        system[t + 0x5D] = info.mips;
        touched.push(t + 0x50..t + 0x58);
        touched.push(t + 0x5D..t + 0x5E);
    }
    if let Some(new) = new_texture_name.filter(|n| *n != info.name_or_empty()) {
        rename_texture(&res, &found, target, new, &mut system, &mut touched)?;
    }
    if let Some(new) = new_fragment_name {
        if kind != AssetKind::Yft {
            return Err(FormatError::new("only a .yft has a fragment name to rename"));
        }
        let ptr = res.reader().u64(SYSTEM_BASE + 0x58)?;
        rename_strings(&res, &[ptr], new, &mut system, &mut touched)?;
    }

    let mut enc = DeflateEncoder::new(file[..HEADER_LEN].to_vec(), Compression::default());
    let packed = enc.write_all(&system).and_then(|_| enc.write_all(&graphics)).and_then(|_| enc.finish());
    let out = packed.map_err(|e| FormatError::new(format!("compression failed: {e}")))?;

    let new_size = resized.then(|| (info.width, info.height, info.mips, encoded.len() as u64));
    let check = Check { original: file, before: &res, found: &found, old_name: info.name_or_empty(), new_name: new_texture_name, new_frag: new_fragment_name, levels, new_size };
    check
        .run(&out, rgba, (seg, pixels), &touched)
        .map_err(|e| FormatError::new(format!("self-check failed, nothing was written: {e}")))?;
    Ok(out)
}

/// System-segment offset a pointer refers to.
fn sys_off(res: &Resource, ptr: u64) -> Option<usize> {
    let off = ptr.checked_sub(SYSTEM_BASE)? as usize;
    (off < res.system.len()).then_some(off)
}

/// Every 8-aligned pointer in the system segment that targets the system segment, as `(slot, target offset)`.
fn pointers(res: &Resource) -> impl Iterator<Item = (usize, usize)> + '_ {
    res.system
        .chunks_exact(8)
        .enumerate()
        .filter_map(|(i, c)| Some((i * 8, sys_off(res, u64::from_le_bytes(c.try_into().unwrap()))?)))
}

/// A string starts after a NUL, or on a 16-byte block boundary; anything else is the tail of a longer string.
fn is_string_start(sys: &[u8], o: usize) -> bool {
    o % 16 == 0 || sys[o - 1] == 0
}

fn c_str(sys: &[u8], off: usize) -> &[u8] {
    let t = &sys[off..];
    &t[..t.iter().position(|&b| b == 0).unwrap_or(t.len())]
}

/// Rewrite the strings the given pointers refer to as `new`, in place.
fn rename_strings(res: &Resource, ptrs: &[u64], new: &str, system: &mut [u8], touched: &mut Vec<Range<usize>>) -> Result<()> {
    let mut offs: Vec<usize> = Vec::new();
    for &p in ptrs {
        if let Some(o) = sys_off(res, p).filter(|_| (p as i64) > 0) {
            if !offs.contains(&o) {
                offs.push(o);
            }
        }
    }
    if offs.is_empty() {
        return Err(FormatError::new("the name is not stored in the system segment, cannot rename it in place"));
    }
    let sys = &res.system;
    for &o in &offs {
        if !is_string_start(sys, o) {
            return Err(FormatError::new(format!("the name at 0x{o:X} is the tail of a longer shared string; not renaming")));
        }
        let len = c_str(sys, o).len();
        // Strings sharing the tail of this one (a pointer into its middle) read the new tail,
        // which only works while the new name is longer than that offset.
        if let Some((slot, t)) = pointers(res).find(|&(_, t)| t > o && t <= o + len && t - o >= new.len()) {
            return Err(FormatError::new(format!(
                "the name at 0x{o:X} is shared with a pointer at 0x{slot:X} into its middle (0x{t:X}) that the new name {new:?} is too short to keep valid"
            )));
        }
        // Legacy strings are 16-byte aligned blocks padded with zeros; packed (gen9) strings have no slack.
        let mut cap = len + 1;
        if o % 16 == 0 {
            let end = (o + cap).next_multiple_of(16).min(sys.len());
            if sys[o + cap..end].iter().all(|&b| b == 0) {
                cap = end - o;
            }
        }
        if new.len() + 1 > cap {
            return Err(FormatError::new(format!(
                "the new name {new:?} needs {} bytes but the stored name {:?} only leaves room for {cap}",
                new.len() + 1,
                String::from_utf8_lossy(&sys[o..o + len])
            )));
        }
        system[o..o + cap].fill(0);
        system[o..o + new.len()].copy_from_slice(new.as_bytes());
        touched.push(o..o + cap);
    }
    Ok(())
}

/// Rename a texture. Only known places change: the name strings of the dictionary textures called
/// that and of the shader-parameter texture references spelled like it (see [`texture_refs`]), and
/// the dictionaries' hash-sorted arrays (re-sorted in place). Texture blocks keep no hash of their
/// own, so no other word of the file is looked at.
fn rename_texture(
    res: &Resource,
    found: &[Located],
    target: &Located,
    new: &str,
    system: &mut [u8],
    touched: &mut Vec<Range<usize>>,
) -> Result<()> {
    let old = target.info.name_or_empty().to_string();
    let (old_hash, new_hash) = (joaat(&old), joaat(new));
    let r = res.reader();
    let mut ptrs: Vec<u64> = Vec::new();
    for l in found.iter().filter(|l| l.info.name_or_empty().eq_ignore_ascii_case(&old)) {
        ptrs.push(r.u64(l.tex_addr + 0x28)?);
    }
    for t in texture_refs(&r, kind_of(res)?, target.info.gen9_format.is_some())? {
        let name = r.u64(t + 0x28)?;
        if r.string_at(name)?.is_some_and(|s| s.eq_ignore_ascii_case(&old)) {
            ptrs.push(name);
        }
    }
    rename_strings(res, &ptrs, new, system, touched)?;

    // Re-sort each dictionary that holds a texture with the old name.
    let mut dicts: Vec<u64> =
        found.iter().filter(|l| l.info.name_or_empty().eq_ignore_ascii_case(&old)).map(|l| l.dict_addr).collect();
    dicts.dedup();
    for d in dicts {
        let b = r.block::<64>(d)?;
        let (hashes, count, list) = (b.u64(0x20), b.u16(0x28) as usize, b.u64(0x30));
        let off = |p: u64| {
            sys_off(res, p).ok_or_else(|| FormatError::new("texture dictionary arrays are not in the system segment"))
        };
        if count == 0 {
            continue; // no hash array to keep in step
        }
        let (ho, lo) = (off(hashes)?, off(list)?);
        let sys = &res.system;
        if ho + count * 4 > sys.len() || lo + count * 8 > sys.len() {
            return Err(FormatError::new("texture dictionary arrays run past the system segment"));
        }
        let h = |i: usize| u32::from_le_bytes(sys[ho + i * 4..][..4].try_into().unwrap());
        // Some tools write dictionaries out of hash order; those keep their positions.
        let sorted = (1..count).all(|i| h(i - 1) < h(i));
        let mut pairs: Vec<(u32, [u8; 8])> = (0..count)
            .map(|i| (if h(i) == old_hash { new_hash } else { h(i) }, sys[lo + i * 8..][..8].try_into().unwrap()))
            .collect();
        if sorted {
            pairs.sort_by_key(|p| p.0);
        }
        let mut hashes: Vec<u32> = pairs.iter().map(|p| p.0).collect();
        hashes.sort_unstable();
        if hashes.windows(2).any(|w| w[0] == w[1]) {
            return Err(FormatError::new(format!("the texture dictionary already has a texture called {new:?}")));
        }
        for (i, (hash, ptr)) in pairs.iter().enumerate() {
            system[ho + i * 4..][..4].copy_from_slice(&hash.to_le_bytes());
            system[lo + i * 8..][..8].copy_from_slice(ptr);
        }
        touched.push(ho..ho + count * 4);
        touched.push(lo..lo + count * 8);
    }
    Ok(())
}

/// The self-check: the new file must be the original with only the intended changes.
struct Check<'a> {
    original: &'a [u8],
    before: &'a Resource,
    found: &'a [Located],
    old_name: &'a str,
    new_name: Option<&'a str>,
    new_frag: Option<&'a str>,
    /// Mip levels that were written.
    levels: u8,
    /// `(width, height, mips, data bytes)` when the texture was shrunk to [`writable_size`].
    new_size: Option<(u16, u16, u8, u64)>,
}

/// First index where `a` and `b` differ outside `allowed` (0 if their lengths differ).
fn first_stray_diff(a: &[u8], b: &[u8], allowed: &[Range<usize>]) -> Option<usize> {
    if a.len() != b.len() {
        return Some(0);
    }
    (0..a.len()).find(|&i| a[i] != b[i] && !allowed.iter().any(|r| r.contains(&i)))
}

impl Check<'_> {
    fn run(&self, out: &[u8], rgba: &[u8], pixels: (Segment, Range<usize>), touched: &[Range<usize>]) -> std::result::Result<(), String> {
        let e = |e: FormatError| e.0;
        let after = Resource::from_bytes(out, GraphicsMode::Load).map_err(e)?;
        if out[..HEADER_LEN] != self.original[..HEADER_LEN] {
            return Err("the resource header changed".into());
        }
        let mut sys_allowed = touched.to_vec();
        let mut gfx_allowed = Vec::new();
        if pixels.0 == Segment::System { &mut sys_allowed } else { &mut gfx_allowed }.push(pixels.1.clone());
        if let Some(i) = first_stray_diff(&self.before.system, &after.system, &sys_allowed) {
            return Err(format!("the system segment changed at 0x{i:X}, outside the renamed names"));
        }
        let none: &[u8] = &[];
        let (g0, g1) = (self.before.graphics.as_deref().unwrap_or(none), after.graphics.as_deref().unwrap_or(none));
        if let Some(i) = first_stray_diff(g0, g1, &gfx_allowed) {
            return Err(format!("the graphics segment changed at 0x{i:X}, outside the replaced texture"));
        }

        let now = locate(&after).map_err(e)?;
        if now.len() != self.found.len() {
            return Err(format!("{} textures before, {} after", self.found.len(), now.len()));
        }
        let wanted = self.new_name.unwrap_or(self.old_name);
        let tex = now
            .iter()
            .find(|l| l.info.name_or_empty().eq_ignore_ascii_case(wanted))
            .ok_or_else(|| format!("the replaced texture {wanted:?} is missing from the result"))?;
        // Every level that was written must decode to the matching level of the new image.
        let (w0, h0) = (tex.info.width as u32, tex.info.height as u32);
        if w0 as usize * h0 as usize * 4 != rgba.len() {
            return Err("the replaced texture changed size".into());
        }
        for (level, (lw, lh, src)) in mip_chain(rgba, w0, h0, self.levels).into_iter().enumerate() {
            let (w, h, back) = decode_rgba(&after, &tex.info, level as u8).map_err(e)?;
            if (w as usize, h as usize) != (lw, lh) {
                return Err(format!("mip {level} decodes as {w}x{h}, expected {lw}x{lh}"));
            }
            // What the stored format can hold of the input: A8 keeps alpha only, L8 grey only, X8 no alpha.
            let want = src.chunks_exact(4).flat_map(|p| match tex.info.format {
                TextureFormat::A8 => [255, 255, 255, p[3]],
                TextureFormat::L8 => {
                    let l = ((p[0] as u32 * 77 + p[1] as u32 * 150 + p[2] as u32 * 29) >> 8) as u8;
                    [l, l, l, 255]
                }
                TextureFormat::X8R8G8B8 => [p[0], p[1], p[2], 255],
                _ => [p[0], p[1], p[2], p[3]],
            });
            // Colour weighted by the source alpha (hidden pixels may be refilled), alpha as is.
            let err = want.collect::<Vec<u8>>().chunks_exact(4).zip(back.chunks_exact(4)).fold(0.0f64, |acc, (p, q)| {
                let weight = p[3] as f64 / 255.0;
                acc + (0..3).map(|c| (p[c] as f64 - q[c] as f64).abs()).sum::<f64>() * weight + (p[3] as f64 - q[3] as f64).abs()
            }) / back.len() as f64;
            if err > 40.0 {
                return Err(format!("mip {level} of the new texture decodes {err:.1} levels away from the image on average"));
            }
        }
        // A rename leaves no shader parameter still naming the old texture.
        if let Some(n) = self.new_name.filter(|n| !n.eq_ignore_ascii_case(self.old_name)) {
            let (kind, r) = (kind_of(&after).map_err(e)?, after.reader());
            let gen9 = tex.info.gen9_format.is_some();
            for t in texture_refs(&r, kind, gen9).map_err(e)? {
                let name = r.string_at(r.u64(t + 0x28).map_err(e)?).map_err(e)?.unwrap_or_default();
                if name.eq_ignore_ascii_case(self.old_name) {
                    return Err(format!("a shader parameter still refers to {:?} after renaming it to {n:?}", self.old_name));
                }
            }
        }

        // Model, bone and texture statistics must be unchanged (names aside).
        let kind = kind_of(&after).map_err(e)?;
        let stats = |b: &[u8]| serde_json::to_value(stats_from_bytes(String::new(), kind, b)).unwrap_or(Value::Null);
        let (mut a, mut b) = (stats(self.original), stats(out));
        let old_frag = a.get("name").and_then(Value::as_str).map(str::to_owned);
        if let Some(n) = self.new_name {
            rename_in_json(&mut b, n, self.old_name);
        }
        if let (Some(n), Some(o)) = (self.new_frag, &old_frag) {
            rename_in_json(&mut b, n, o);
        }
        if let Some((w, h, mips, bytes)) = self.new_size {
            // The only expected stats change: the shrunk texture's size fields.
            for key in ["textures", "embedded_textures"] {
                if let Some(Value::Array(list)) = a.get_mut(key) {
                    for t in list.iter_mut().filter(|t| t["name"].as_str().is_some_and(|n| n.eq_ignore_ascii_case(self.old_name))) {
                        t["width"] = w.into();
                        t["height"] = h.into();
                        t["mips"] = mips.into();
                        t["data_bytes"] = bytes.into();
                    }
                }
            }
        }
        sort_textures(&mut a);
        sort_textures(&mut b);
        if a != b {
            return Err("the file's statistics changed".into());
        }
        Ok(())
    }
}

fn rename_in_json(v: &mut Value, from: &str, to: &str) {
    match v {
        Value::String(s) if s.eq_ignore_ascii_case(from) => *s = to.to_string(),
        Value::Array(a) => a.iter_mut().for_each(|x| rename_in_json(x, from, to)),
        Value::Object(o) => o.values_mut().for_each(|x| rename_in_json(x, from, to)),
        _ => {}
    }
}

/// The stats list textures sorted by name; re-sort so a rename doesn't look like a change.
fn sort_textures(v: &mut Value) {
    for key in ["textures", "embedded_textures"] {
        if let Some(Value::Array(a)) = v.get_mut(key) {
            a.sort_by_key(|t| t["name"].as_str().unwrap_or("").to_lowercase());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::encode::tests::{test_image, tiny_ytd};
    use super::super::encode::dds_file;
    use super::super::rsc::test_util::build_rsc7;
    use super::super::texture::TextureFormat;
    use super::*;

    fn ytd(fmt: TextureFormat, mips: u8) -> Vec<u8> {
        let data = encode_texture(&test_image(64, 64), 64, 64, fmt, mips).unwrap();
        tiny_ytd(64, 64, fmt, mips, &data)
    }

    #[test]
    fn replaces_pixels_in_place_and_renames() {
        for fmt in [TextureFormat::Dxt5, TextureFormat::Bc7, TextureFormat::A8R8G8B8] {
            let file = ytd(fmt, 4);
            // New picture: the old one, flipped.
            let mut img = test_image(64, 64);
            img.reverse();
            let out = replace_texture(&file, "TINY", &img, 64, 64, Some("renamed"), None).unwrap();
            let res = Resource::from_bytes(&out, GraphicsMode::Load).unwrap();
            let tex = &yft_textures(&res).unwrap()[0];
            assert_eq!(tex.name_or_empty(), "renamed");
            assert_eq!((tex.width, tex.mips, tex.format), (64, 4, fmt));
            assert_eq!(out[..16], file[..16]);
            decode_rgba(&res, tex, 0).unwrap();
        }
    }

    #[test]
    fn refuses_instead_of_corrupting() {
        let file = ytd(TextureFormat::Dxt5, 4);
        let img = test_image(64, 64);
        let err = |r: Result<Vec<u8>>| r.unwrap_err().0;
        assert!(err(replace_texture(&file, "nope", &img, 64, 64, None, None)).contains("no embedded texture"));
        assert!(err(replace_texture(&file, "tiny", &img[..64 * 63 * 4], 64, 63, None, None)).contains("cannot change"));
        assert!(err(replace_texture(&file, "tiny", &img, 64, 64, Some("a_name_far_too_long_to_fit"), None)).contains("room for"));
        assert!(err(replace_texture(&file, "tiny", &img, 64, 64, None, Some("pack:/x"))).contains("only a .yft"));
        assert!(err(replace_texture(b"FXAPxxxxxxxxxxxxxxxx", "tiny", &img, 64, 64, None, None)).contains("escrow"));
        assert!(replace_texture(&file[..file.len() / 2], "tiny", &img, 64, 64, None, None).is_err());
    }


    fn put(b: &mut [u8], o: usize, v: u64) {
        b[o..o + 8].copy_from_slice(&v.to_le_bytes());
    }

    /// A fragment with one dictionary texture "tiny" (8x8 BC3, 4 mips, solid red) and one shader whose
    /// parameter refers to it through a name-only stub. An unrelated pointer to a "tiny" string and an
    /// unrelated word equal to its hash sit elsewhere and must never change.
    fn mini_yft(gen9: bool) -> Vec<u8> {
        const S: u64 = 0x5000_0000;
        let mut s = vec![0u8; 0x2000];
        put(&mut s, 0x30, S + 0x400); // fragment -> drawable
        put(&mut s, 0x410, S + 0x600); // drawable -> shader group
        put(&mut s, 0x608, S + 0xC00); // shader group -> dictionary
        put(&mut s, 0x610, S + 0x700); // shader group -> shader array (1 of 1)
        s[0x618..0x61C].copy_from_slice(&[1, 0, 1, 0]);
        put(&mut s, 0x700, S + 0x800);
        if gen9 {
            put(&mut s, 0x810, S + 0x900); // texture pointers, 2 buffered copies
            put(&mut s, 0x820, S + 0x980); // parameter info: 1 texture, 2 copies
            s[0x981] = 1;
            s[0x987] = 2;
            put(&mut s, 0x900, S + 0xA00);
            put(&mut s, 0x908, S + 0xA00);
        } else {
            put(&mut s, 0x800, S + 0x900); // parameters
            s[0x810] = 1;
            put(&mut s, 0x908, S + 0xA00); // type 0 (texture) -> stub
        }
        put(&mut s, 0xA28, S + 0xB00);
        s[0xB00..0xB05].copy_from_slice(b"tiny\0");
        put(&mut s, 0xC20, S + 0xE00); // dictionary: hashes, texture list
        s[0xC28..0xC2A].copy_from_slice(&[1, 0]);
        put(&mut s, 0xC30, S + 0xD00);
        s[0xC38..0xC3C].copy_from_slice(&[1, 0, 1, 0]);
        put(&mut s, 0xD00, S + 0x1000);
        s[0xE00..0xE04].copy_from_slice(&joaat("tiny").to_le_bytes());
        let t = 0x1000;
        put(&mut s, t + 0x28, S + 0x1200);
        s[0x1200..0x1205].copy_from_slice(b"tiny\0");
        if gen9 {
            s[t + 0x18..t + 0x1E].copy_from_slice(&[8, 0, 8, 0, 1, 0]);
            s[t + 0x1F] = 0x4D; // BC3
            s[t + 0x22] = 4;
            put(&mut s, t + 0x38, 0x6000_0000);
        } else {
            s[t + 0x50..t + 0x58].copy_from_slice(&[8, 0, 8, 0, 1, 0, 8, 0]);
            s[t + 0x58..t + 0x5C].copy_from_slice(&TextureFormat::Dxt5.raw().to_le_bytes());
            s[t + 0x5D] = 4;
            put(&mut s, t + 0x70, 0x6000_0000);
        }
        put(&mut s, 0x1400, S + 0x1500);
        s[0x1500..0x1505].copy_from_slice(b"tiny\0");
        s[0x1600..0x1604].copy_from_slice(&joaat("tiny").to_le_bytes());
        let red = [255, 0, 0, 255].repeat(64);
        let mut g = encode_texture(&red, 8, 8, TextureFormat::Dxt5, if gen9 { 4 } else { 2 }).unwrap();
        if !gen9 {
            g.extend([0; 5]); // the legacy 2x2 and 1x1 slots (4 and 1 bytes) hold stale bytes
        }
        g.resize(0x2000, 0);
        build_rsc7(if gen9 { 171 } else { 162 }, &s, &g)
    }

    fn mip_colours(file: &[u8]) -> Vec<[u8; 4]> {
        let res = Resource::from_bytes(file, GraphicsMode::Load).unwrap();
        let tex = &yft_textures(&res).unwrap()[0];
        (0..tex.mips).map(|m| decode_rgba(&res, tex, m).unwrap().2[..4].try_into().unwrap()).collect()
    }

    #[test]
    fn gen9_writes_every_stored_mip_level() {
        let green = [0, 255, 0, 255].repeat(64);
        let file = mini_yft(true);
        assert_eq!(mip_colours(&file), [[255, 0, 0, 255]; 4]);
        let out = replace_texture(&file, "tiny", &green, 8, 8, None, None).unwrap();
        // 8x8, 4x4, 2x2 and 1x1 each own a full block: none may keep the old artwork.
        assert_eq!(mip_colours(&out), [[0, 255, 0, 255]; 4]);
        // The same mip count exports to a .dds.
        let data = encode_texture(&green, 8, 8, TextureFormat::Dxt5, 4).unwrap();
        assert_eq!(data.len(), 64 + 16 * 3);
        assert_eq!(dds_file(8, 8, TextureFormat::Dxt5, 4, &data).len(), 128 + data.len());
        // Legacy stores quartered slots: only the levels that fit are rewritten, the rest keep their bytes.
        let out = replace_texture(&mini_yft(false), "tiny", &green, 8, 8, None, None).unwrap();
        assert_eq!(&mip_colours(&out)[..2], [[0, 255, 0, 255]; 2]);
    }

    #[test]
    fn rename_only_touches_the_textures_own_references() {
        let green = [0, 255, 0, 255].repeat(64);
        for gen9 in [false, true] {
            let out = replace_texture(&mini_yft(gen9), "tiny", &green, 8, 8, Some("newt"), None).unwrap();
            let sys = Resource::from_bytes(&out, GraphicsMode::Load).unwrap().system;
            assert_eq!(&sys[0x1200..0x1205], b"newt\0", "dictionary texture name");
            assert_eq!(&sys[0xB00..0xB05], b"newt\0", "shader parameter reference");
            assert_eq!(sys[0xE00..0xE04], joaat("newt").to_le_bytes(), "dictionary hash");
            assert_eq!(&sys[0x1500..0x1505], b"tiny\0", "unrelated string");
            assert_eq!(sys[0x1600..0x1604], joaat("tiny").to_le_bytes(), "unrelated word equal to the old hash");
        }
    }

    #[test]
    fn rename_leaves_unrelated_hash_words_alone() {
        let file = ytd(TextureFormat::Dxt5, 4);
        let res = Resource::from_bytes(&file, GraphicsMode::Load).unwrap();
        let mut sys = res.system.clone();
        sys[0x700..0x704].copy_from_slice(&joaat("tiny").to_le_bytes());
        let file = build_rsc7(13, &sys, res.graphics.as_deref().unwrap());
        let out = replace_texture(&file, "tiny", &test_image(64, 64), 64, 64, Some("newt"), None).unwrap();
        let after = Resource::from_bytes(&out, GraphicsMode::Load).unwrap();
        assert_eq!(after.system[0x700..0x704], joaat("tiny").to_le_bytes());
        assert_eq!(yft_textures(&after).unwrap()[0].name_or_empty(), "newt");
    }

    /// Old pixel bytes of a legacy chain as the file would size it (stride*height quartered).
    fn legacy_region(w: usize, h: usize, mips: u8) -> Vec<u8> {
        let n: usize = (0..mips).map(|l| w * h >> (2 * l)).sum();
        (0..n).map(|i| (i * 7) as u8).collect()
    }

    #[test]
    fn unusual_legacy_layouts_are_written_at_the_planned_size() {
        // 24 px DXT5: level 2 would be 1.5 blocks wide, so it is written at 16 px.
        let file = tiny_ytd(24, 24, TextureFormat::Dxt5, 3, &legacy_region(24, 24, 3));
        let info = yft_textures(&Resource::from_bytes(&file, GraphicsMode::Load).unwrap()).unwrap()[0].clone();
        assert_eq!(writable_size(&info), Some((16, 16, 3)));
        let err = replace_texture(&file, "tiny", &test_image(24, 24), 24, 24, None, None).unwrap_err().0;
        assert!(err.contains("can only be written at 16x16"), "{err}");
        let out = replace_texture(&file, "tiny", &test_image(16, 16), 16, 16, None, None).unwrap();
        let res = Resource::from_bytes(&out, GraphicsMode::Load).unwrap();
        let t = &yft_textures(&res).unwrap()[0];
        assert_eq!((t.width, t.height, t.stride, t.mips), (16, 16, 16, 3));
        assert_eq!(decode_rgba(&res, t, 2).unwrap().0, 4);

        // 80x16 DXT5 with 5 mips: same size, but only 3 levels are exact, so the mip count drops.
        let file = tiny_ytd(80, 16, TextureFormat::Dxt5, 5, &legacy_region(80, 16, 5));
        let out = replace_texture(&file, "tiny", &test_image(80, 16), 80, 16, None, None).unwrap();
        let t = yft_textures(&Resource::from_bytes(&out, GraphicsMode::Load).unwrap()).unwrap()[0].clone();
        assert_eq!((t.width, t.height, t.stride, t.mips), (80, 16, 80, 3));
    }

    #[test]
    fn a_layout_change_is_refused_when_another_texture_shares_the_pixels() {
        let file = tiny_ytd(24, 24, TextureFormat::Dxt5, 3, &legacy_region(24, 24, 3));
        let mut res = Resource::from_bytes(&file, GraphicsMode::Load).unwrap();
        // A second texture header ("twin") pointing at the same pixel data.
        let sys = &mut res.system;
        sys[0x38..0x3C].copy_from_slice(&[2, 0, 2, 0]);
        sys[0x108..0x110].copy_from_slice(&0x5000_0300u64.to_le_bytes());
        let header: Vec<u8> = sys[0x200..0x290].to_vec();
        sys[0x300..0x390].copy_from_slice(&header);
        sys[0x328..0x330].copy_from_slice(&0x5000_0410u64.to_le_bytes());
        sys[0x410..0x415].copy_from_slice(b"twin\0");
        let file = build_rsc7(13, &res.system, res.graphics.as_deref().unwrap());
        let err = replace_texture(&file, "tiny", &test_image(16, 16), 16, 16, None, None).unwrap_err().0;
        assert!(err.contains("shared with another texture"), "{err}");
    }

    #[test]
    fn impossible_mip_counts_are_refused_not_a_panic() {
        let data = encode_texture(&test_image(64, 64), 64, 64, TextureFormat::Dxt5, 4).unwrap();
        for mips in [8, 33, 255] {
            let file = tiny_ytd(64, 64, TextureFormat::Dxt5, mips, &data);
            let err = replace_texture(&file, "tiny", &test_image(64, 64), 64, 64, None, None).unwrap_err().0;
            assert!(err.contains("at most 7"), "{mips} mips: {err}");
            let res = Resource::from_bytes(&file, GraphicsMode::Load).unwrap();
            let tex = &yft_textures(&res).unwrap()[0];
            for m in [0, 31, 32, mips - 1] {
                let _ = decode_rgba(&res, tex, m); // shifts by the mip number must not overflow
            }
        }
    }

    #[test]
    fn system_only_lists_the_same_textures_as_a_full_load() {
        use super::super::rsc::test_util::TempFile;
        let key = |t: &[TextureInfo]| t.iter().map(|t| (t.name.clone(), t.width, t.height, t.mips, t.format, t.data_bytes, t.data_ptr)).collect::<Vec<_>>();
        for (name, file) in [("legacy.ytd", ytd(TextureFormat::Dxt5, 4)), ("legacy.yft", mini_yft(false)), ("gen9.yft", mini_yft(true))] {
            let f = TempFile::new(name, &file);
            let full = yft_textures(&Resource::from_bytes(&file, GraphicsMode::Load).unwrap()).unwrap();
            let sys = yft_textures(&Resource::system_only_from_file(&f.0).unwrap()).unwrap();
            assert!(!full.is_empty(), "{name}");
            assert_eq!(key(&full), key(&sys), "{name}");
        }
    }

    #[test]
    fn hashes_match_the_game() {
        assert_eq!(joaat("Vehicle_Generic_SmallSpecMap"), 0x2F79_D1B3); // as stored in a real .yft dictionary
        assert_eq!(joaat("gstevmr2_sign_1"), 0x5E1B_6338);
    }
}
