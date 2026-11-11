//! Texture pixel decoding: one mip of a [`TextureInfo`] to RGBA8.

use super::rsc::{FormatError, Resource, Result, Segment};
use super::texture::{TextureFormat, TextureInfo};

/// D3DFMT_R5G6B5: CodeWalker has no name for it, so it arrives as `Other(23)`.
const R5G6B5: u32 = 23;

/// `(width, height)` of a mip level (never 0).
fn mip_dims(tex: &TextureInfo, mip: u8) -> (u32, u32) {
    let d = |v: u16| u32::from(v).checked_shr(mip.into()).unwrap_or(0).max(1);
    (d(tex.width), d(tex.height))
}

/// Bytes per 4x4 block (block formats) or per pixel (the rest).
fn unit_bytes(f: TextureFormat) -> Option<usize> {
    use TextureFormat::*;
    match f {
        Dxt1 | Ati1 => Some(8),
        Dxt3 | Dxt5 | Ati2 | Bc7 => Some(16),
        A8R8G8B8 | X8R8G8B8 | A8B8G8R8 => Some(4),
        A1R5G5B5 => Some(2),
        A8 | L8 => Some(1),
        Other(R5G6B5) => Some(2),
        Other(_) => None,
    }
}

/// Stored size of one mip level.
fn mip_bytes(f: TextureFormat, unit: usize, w: u32, h: u32) -> usize {
    let (w, h) = (w as usize, h as usize);
    if f.is_block_compressed() {
        w.div_ceil(4) * h.div_ceil(4) * unit
    } else {
        w * h * unit
    }
}

/// Decode one mip of a texture to RGBA8, returning `(width, height, pixels)`.
///
/// Mip offsets follow how the readers size the data block: legacy textures
/// quarter `stride * height` per level, gen9 textures pack each level at its
/// own block-compressed size, one after the other.
pub fn decode_rgba(res: &Resource, tex: &TextureInfo, mip: u8) -> Result<(u32, u32, Vec<u8>)> {
    let name = tex.name_or_empty();
    let fail = |why: &str| FormatError::new(format!("texture {name:?}: {why}"));
    let fmt = tex.format;
    let unit = unit_bytes(fmt).ok_or_else(|| fail(&format!("cannot decode format {}", fmt.friendly_name())))?;
    if mip >= tex.mips {
        return Err(fail(&format!("mip {mip} out of range ({} mips)", tex.mips)));
    }
    if tex.depth > 1 {
        return Err(fail("volume textures are not supported"));
    }
    if tex.data_ptr == 0 {
        return Err(fail("no pixel data"));
    }
    let (seg, base) = res.reader().resolve(tex.data_ptr)?;
    let data: &[u8] = match seg {
        Segment::System => &res.system,
        Segment::Graphics => res.graphics.as_deref().ok_or_else(|| fail("graphics segment was not loaded"))?,
    };

    let mut off = base as usize;
    let mut legacy_len = tex.stride as usize * tex.height as usize;
    for i in 0..mip {
        off += if tex.gen9_format.is_some() {
            let (w, h) = mip_dims(tex, i);
            mip_bytes(fmt, unit, w, h)
        } else {
            let len = legacy_len;
            legacy_len /= 4;
            len
        };
    }
    let (w, h) = mip_dims(tex, mip);
    let need = mip_bytes(fmt, unit, w, h);
    let src = data
        .get(off..)
        .and_then(|d| d.get(..need))
        .ok_or_else(|| fail(&format!("mip {mip} ({w}x{h}) runs past the end of the data")))?;

    let mut out = vec![0u8; w as usize * h as usize * 4];
    if fmt.is_block_compressed() {
        decode_blocks(fmt, unit, src, w as usize, h as usize, &mut out);
    } else {
        for (p, o) in src.chunks_exact(unit).zip(out.chunks_exact_mut(4)) {
            o.copy_from_slice(&convert_pixel(fmt, p));
        }
    }
    Ok((w, h, out))
}

fn convert_pixel(f: TextureFormat, p: &[u8]) -> [u8; 4] {
    let x5 = |v: u16| ((v << 3) | (v >> 2)) as u8;
    match f {
        TextureFormat::A8R8G8B8 => [p[2], p[1], p[0], p[3]],
        TextureFormat::X8R8G8B8 => [p[2], p[1], p[0], 255],
        TextureFormat::A8B8G8R8 => [p[0], p[1], p[2], p[3]],
        TextureFormat::A8 => [255, 255, 255, p[0]],
        TextureFormat::L8 => [p[0], p[0], p[0], 255],
        TextureFormat::A1R5G5B5 => {
            let v = u16::from_le_bytes([p[0], p[1]]);
            [x5((v >> 10) & 31), x5((v >> 5) & 31), x5(v & 31), if v >> 15 == 1 { 255 } else { 0 }]
        }
        // R5G6B5 (the only other 2-byte format reaching here).
        _ => {
            let v = u16::from_le_bytes([p[0], p[1]]);
            let g = (v >> 5) & 63;
            [x5(v >> 11), ((g << 2) | (g >> 4)) as u8, x5(v & 31), 255]
        }
    }
}

fn decode_blocks(f: TextureFormat, bb: usize, src: &[u8], w: usize, h: usize, out: &mut [u8]) {
    use TextureFormat::*;
    let nbw = w.div_ceil(4);
    for (i, block) in src.chunks_exact(bb).enumerate() {
        let (bx, by) = ((i % nbw) * 4, (i / nbw) * 4);
        let mut t = [0u8; 64];
        match f {
            Dxt1 => bcdec_rs::bc1(block, &mut t, 16),
            Dxt3 => bcdec_rs::bc2(block, &mut t, 16),
            Dxt5 => bcdec_rs::bc3(block, &mut t, 16),
            Bc7 => bcdec_rs::bc7(block, &mut t, 16),
            Ati1 => {
                let mut r = [0u8; 16];
                bcdec_rs::bc4(block, &mut r, 4, false);
                for (px, v) in t.chunks_exact_mut(4).zip(r) {
                    px.copy_from_slice(&[v, v, v, 255]);
                }
            }
            _ => {
                // Ati2: two channels, normally a normal map's X and Y; rebuild Z.
                let mut rg = [0u8; 32];
                bcdec_rs::bc5(block, &mut rg, 8, false);
                for (px, c) in t.chunks_exact_mut(4).zip(rg.chunks_exact(2)) {
                    let (x, y) = (c[0] as f32 / 127.5 - 1.0, c[1] as f32 / 127.5 - 1.0);
                    let z = (1.0 - x * x - y * y).max(0.0).sqrt();
                    px.copy_from_slice(&[c[0], c[1], ((z + 1.0) * 127.5) as u8, 255]);
                }
            }
        }
        for row in 0..4.min(h - by) {
            let n = 4.min(w - bx) * 4;
            let dst = (by + row) * w * 4 + bx * 4;
            out[dst..dst + n].copy_from_slice(&t[row * 16..row * 16 + n]);
        }
    }
}

/// The mip whose longest side is closest to `max_side` (the larger one on a tie).
pub fn pick_mip(tex: &TextureInfo, max_side: u32) -> u8 {
    (0..tex.mips.max(1))
        .min_by_key(|&m| {
            let (w, h) = mip_dims(tex, m);
            (w.max(h).abs_diff(max_side), m)
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::super::rsc::{GraphicsMode, test_util::build_rsc7};
    use super::super::ytd::parse_ytd;
    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];

    /// c0 = red, c1 = blue; first pixel row selects c0, c1, 2/3 c0 + 1/3 c1, 1/3 c0 + 2/3 c1.
    const BC1_MIXED: [u8; 8] = [0x00, 0xF8, 0x1F, 0x00, 0xE4, 0x00, 0x00, 0x00];

    fn px(img: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
        img[(y * w + x) * 4..][..4].try_into().unwrap()
    }

    #[test]
    fn bc1_known_block() {
        let mut out = [0u8; 64];
        decode_blocks(TextureFormat::Dxt1, 8, &BC1_MIXED, 4, 4, &mut out);
        assert_eq!(px(&out, 4, 0, 0), RED);
        assert_eq!(px(&out, 4, 1, 0), BLUE);
        assert_eq!(px(&out, 4, 2, 0), [170, 0, 85, 255]);
        assert_eq!(px(&out, 4, 3, 0), [85, 0, 170, 255]);
        assert_eq!(px(&out, 4, 0, 3), RED); // remaining indices are 0
    }

    #[test]
    fn bc3_alpha_and_color() {
        // alpha: a0 = 200, a1 = 100, every index 1 -> 100; color: all red
        let mut blk = vec![200, 100, 0x49, 0x92, 0x24, 0x49, 0x92, 0x24];
        blk.extend_from_slice(&[0x00, 0xF8, 0x1F, 0x00, 0, 0, 0, 0]);
        let mut out = [0u8; 64];
        decode_blocks(TextureFormat::Dxt5, 16, &blk, 4, 4, &mut out);
        assert_eq!(px(&out, 4, 2, 2), [255, 0, 0, 100]);
    }

    #[test]
    fn partial_blocks_are_clipped() {
        let mut out = [0u8; 2 * 2 * 4];
        decode_blocks(TextureFormat::Dxt1, 8, &BC1_MIXED, 2, 2, &mut out);
        assert_eq!(px(&out, 2, 1, 0), BLUE);
        assert_eq!(px(&out, 2, 0, 1), RED);
    }

    #[test]
    fn raw_pixel_formats() {
        let c = convert_pixel;
        assert_eq!(c(TextureFormat::A8R8G8B8, &[3, 2, 1, 9]), [1, 2, 3, 9]); // bytes are B,G,R,A
        assert_eq!(c(TextureFormat::A8B8G8R8, &[1, 2, 3, 9]), [1, 2, 3, 9]);
        assert_eq!(c(TextureFormat::L8, &[7]), [7, 7, 7, 255]);
        assert_eq!(c(TextureFormat::A1R5G5B5, &0xFC00u16.to_le_bytes()), RED);
        assert_eq!(c(TextureFormat::Other(R5G6B5), &0xF800u16.to_le_bytes()), RED);
        assert_eq!(c(TextureFormat::Other(R5G6B5), &0x07E0u16.to_le_bytes()), [0, 255, 0, 255]);
    }

    /// A one-texture .ytd: 8x8 DXT1 with 2 mips (level 0 solid red, level 1 = BC1_MIXED).
    fn tiny_ytd(gen9: bool) -> Vec<u8> {
        let mut sys = vec![0u8; 0x2000];
        let mut gfx = vec![0u8; 0x2000];
        let put64 = |b: &mut [u8], o: usize, v: u64| b[o..o + 8].copy_from_slice(&v.to_le_bytes());
        // dictionary: list pointer 0x30, count 1, capacity 1
        put64(&mut sys, 0x30, 0x5000_0100);
        sys[0x38..0x3C].copy_from_slice(&[1, 0, 1, 0]);
        put64(&mut sys, 0x100, 0x5000_0200);
        let t = 0x200;
        put64(&mut sys, t + 0x28, 0x5000_0400);
        sys[0x400..0x405].copy_from_slice(b"tiny\0");
        if gen9 {
            sys[t + 0x18..t + 0x1E].copy_from_slice(&[8, 0, 8, 0, 1, 0]); // w, h, depth
            sys[t + 0x1F] = 0x47; // BC1_UNORM
            sys[t + 0x22] = 2;
            put64(&mut sys, t + 0x38, 0x6000_0000);
        } else {
            sys[t + 0x50..t + 0x58].copy_from_slice(&[8, 0, 8, 0, 1, 0, 4, 0]); // w, h, depth, stride
            sys[t + 0x58..t + 0x5C].copy_from_slice(&0x3154_5844u32.to_le_bytes());
            sys[t + 0x5D] = 2;
            put64(&mut sys, t + 0x70, 0x6000_0000);
        }
        for b in 0..4 {
            gfx[b * 8..b * 8 + 8].copy_from_slice(&[0x00, 0xF8, 0x00, 0xF8, 0, 0, 0, 0]); // solid red
        }
        gfx[32..40].copy_from_slice(&BC1_MIXED);
        build_rsc7(if gen9 { 5 } else { 13 }, &sys, &gfx)
    }

    #[test]
    fn decodes_synthetic_ytd_both_layouts() {
        for gen9 in [false, true] {
            let res = Resource::from_bytes(&tiny_ytd(gen9), GraphicsMode::Load).unwrap();
            let ytd = parse_ytd(&res).unwrap();
            let tex = &ytd.dictionary.textures[0];
            assert_eq!(ytd.gen9, gen9);
            let (w, h, img) = decode_rgba(&res, tex, 0).unwrap();
            assert_eq!((w, h, img.len()), (8, 8, 8 * 8 * 4));
            assert_eq!(px(&img, 8, 7, 7), RED);
            let (w, h, img) = decode_rgba(&res, tex, 1).unwrap();
            assert_eq!((w, h), (4, 4));
            assert_eq!(px(&img, 4, 1, 0), BLUE);
            assert!(decode_rgba(&res, tex, 2).is_err());
            assert_eq!(pick_mip(tex, 8), 0);
            assert_eq!(pick_mip(tex, 4), 1);
            assert_eq!(pick_mip(tex, 1000), 0);
        }
    }

    #[test]
    fn bad_input_is_an_error() {
        let res = Resource::from_bytes(&tiny_ytd(false), GraphicsMode::Load).unwrap();
        let mut tex = parse_ytd(&res).unwrap().dictionary.textures.remove(0);
        tex.width = 8192; // data would run far past the segment
        tex.height = 8192;
        assert!(decode_rgba(&res, &tex, 0).is_err());
        tex.format = TextureFormat::Other(99);
        assert!(decode_rgba(&res, &tex, 0).is_err());
        tex.format = TextureFormat::Dxt1;
        tex.data_ptr = 0x1234; // no segment bits
        assert!(decode_rgba(&res, &tex, 0).is_err());
        tex.data_ptr = 0;
        assert!(decode_rgba(&res, &tex, 0).is_err());
    }
}
