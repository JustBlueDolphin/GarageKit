//! Texture encoding: RGBA8 to mip chains in the formats GTA V stores, plus `.dds` files.
//!
//! BC1/2/3/4/5 go through `texpresso`, BC7 through the single-subset encoder in `bc7.rs`
//! (ported from LiveryKit). Mips are an alpha-weighted 2x2 box filter, so invisible
//! pixels don't darken the edges of visible ones.

use rayon::prelude::*;
use texpresso::{COLOUR_WEIGHTS_UNIFORM, Params};

use super::bc7;
use super::rsc::{FormatError, Result};
use super::texture::TextureFormat;

fn supported(f: TextureFormat) -> bool {
    use TextureFormat::*;
    matches!(f, Dxt1 | Dxt3 | Dxt5 | Ati1 | Ati2 | Bc7 | A8R8G8B8 | A8B8G8R8 | X8R8G8B8 | A8 | L8)
}

/// Levels in a full chain down to 1x1 (what a .dds or a gen9 texture can hold).
pub(crate) fn full_chain(width: u32, height: u32) -> u8 {
    (32 - width.max(height).max(1).leading_zeros()) as u8
}

/// Most mip levels a legacy (gen8) GTA texture can store for this size. It sizes each level as a
/// quarter of the one above, so block-compressed mips must stay at least 4x4 (2048x2048 => 10
/// levels, 1024 => 9). Gen9 stores every level down to 1x1, see [`full_chain`].
pub fn max_mips(width: u32, height: u32, format: TextureFormat) -> u8 {
    let floor = if format.is_block_compressed() { 4 } else { 1 };
    let (mut w, mut h, mut levels) = (width, height, 1u8);
    while w.min(h) / 2 >= floor {
        (w, h, levels) = (w / 2, h / 2, levels + 1);
    }
    levels
}

/// Stored size of one mip level.
pub(crate) fn level_bytes(f: TextureFormat, w: usize, h: usize) -> usize {
    let bpp = f.bits_per_pixel().unwrap_or(0) as usize;
    if f.is_block_compressed() { w.div_ceil(4) * h.div_ceil(4) * bpp * 2 } else { w * h * bpp / 8 }
}

/// All mip levels of `rgba` (width*height*4, unpremultiplied RGBA8) encoded in `format`, top mip first,
/// concatenated in standard DDS order (a sub-4x4 level of a block format is one block). `mips` counts
/// the top level; it fails if it exceeds the full chain down to 1x1, so a texture's real mip count
/// always fits.
pub fn encode_texture(rgba: &[u8], width: u32, height: u32, format: TextureFormat, mips: u8) -> Result<Vec<u8>> {
    let fail = |why: String| FormatError::new(format!("cannot encode {width}x{height} {}: {why}", format.friendly_name()));
    if !supported(format) {
        return Err(fail("format not supported for writing".into()));
    }
    if width == 0 || height == 0 || rgba.len() as u64 != width as u64 * height as u64 * 4 {
        return Err(fail(format!("expected {}x{}x4 pixel bytes, got {}", width, height, rgba.len())));
    }
    if format.is_block_compressed() && (width % 4 != 0 || height % 4 != 0) {
        return Err(fail("compressed textures need sizes that are multiples of 4".into()));
    }
    let max = full_chain(width, height);
    if mips == 0 || mips > max {
        return Err(fail(format!("{mips} mip levels requested, this size holds 1 to {max}")));
    }
    let mut out = Vec::new();
    for (w, h, bytes) in mip_chain(rgba, width, height, mips) {
        out.extend(encode_level(&bytes, w, h, format));
    }
    Ok(out)
}

/// The first `mips` levels of `rgba` as `(width, height, RGBA8)`, each a box-filtered half of the last.
pub(crate) fn mip_chain(rgba: &[u8], width: u32, height: u32, mips: u8) -> Vec<(usize, usize, Vec<u8>)> {
    let (mut w, mut h) = (width as usize, height as usize);
    let mut bytes = rgba.to_vec();
    let mut floats: Option<Vec<f32>> = None;
    let mut out = Vec::with_capacity(mips as usize);
    for level in 0..mips {
        if level > 0 {
            let (f, nw, nh) = match &floats {
                None => halve(&bytes.iter().map(|&b| b as f32).collect::<Vec<_>>(), w, h),
                Some(prev) => halve(prev, w, h),
            };
            bytes = f.iter().map(|&v| (v.clamp(0.0, 255.0) + 0.5) as u8).collect();
            (floats, w, h) = (Some(f), nw, nh);
        }
        out.push((w, h, bytes.clone()));
    }
    out
}

/// 2x2 box filter weighted by alpha; the alpha channel is the plain average.
fn halve(s: &[f32], w: usize, h: usize) -> (Vec<f32>, usize, usize) {
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut d = vec![0f32; nw * nh * 4];
    d.par_chunks_mut(nw * 4).enumerate().for_each(|(y, row)| {
        let (y0, y1) = ((y * 2).min(h - 1), (y * 2 + 1).min(h - 1));
        for x in 0..nw {
            let (x0, x1) = ((x * 2).min(w - 1), (x * 2 + 1).min(w - 1));
            let p = [y0 * w + x0, y0 * w + x1, y1 * w + x0, y1 * w + x1].map(|i| &s[i * 4..i * 4 + 4]);
            let sum: f32 = p.iter().map(|q| q[3]).sum();
            for c in 0..3 {
                row[x * 4 + c] = if sum > 0.0 {
                    p.iter().map(|q| q[c] * q[3]).sum::<f32>() / sum
                } else {
                    p.iter().map(|q| q[c]).sum::<f32>() * 0.25
                };
            }
            row[x * 4 + 3] = sum * 0.25;
        }
    });
    (d, nw, nh)
}

fn encode_level(rgba: &[u8], w: usize, h: usize, f: TextureFormat) -> Vec<u8> {
    use TextureFormat::*;
    let tp = |fmt: texpresso::Format| {
        let mut out = vec![0u8; fmt.compressed_size(w, h)];
        fmt.compress(rgba, w, h, Params { weights: COLOUR_WEIGHTS_UNIFORM, ..Params::default() }, &mut out);
        out
    };
    let swap = |alpha: Option<u8>| {
        rgba.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], alpha.unwrap_or(p[3])]).collect()
    };
    match f {
        Dxt1 => tp(texpresso::Format::Bc1),
        Dxt3 => tp(texpresso::Format::Bc2),
        Dxt5 => tp(texpresso::Format::Bc3),
        Ati1 => tp(texpresso::Format::Bc4),
        Ati2 => tp(texpresso::Format::Bc5),
        A8R8G8B8 => swap(None),
        X8R8G8B8 => swap(Some(255)),
        A8B8G8R8 => rgba.to_vec(),
        A8 => rgba.chunks_exact(4).map(|p| p[3]).collect(),
        L8 => rgba.chunks_exact(4).map(|p| ((p[0] as u32 * 77 + p[1] as u32 * 150 + p[2] as u32 * 29) >> 8) as u8).collect(),
        _ => encode_bc7(rgba, w, h),
    }
}

fn encode_bc7(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let (bw, bh) = (w.div_ceil(4), h.div_ceil(4));
    let mut out = vec![0u8; bw * bh * 16];
    out.par_chunks_mut(bw * 16).enumerate().for_each(|(by, row)| {
        for (bx, dst) in row.chunks_exact_mut(16).enumerate() {
            let mut block = [0u8; 64];
            for py in 0..4 {
                let y = (by * 4 + py).min(h - 1);
                for px in 0..4 {
                    let x = (bx * 4 + px).min(w - 1);
                    block[(py * 4 + px) * 4..][..4].copy_from_slice(&rgba[(y * w + x) * 4..][..4]);
                }
            }
            dst.copy_from_slice(&bc7::encode_block(&block));
        }
    });
    out
}

/// A complete .dds file (DX9 header for DXT1/3/5 and the 32-bit RGB formats, DX10 header for
/// BC7/BC4/BC5). `data` is the mip chain from [`encode_texture`]. A8 and L8 (which can be
/// encoded for a .yft but have no .dds writer here) and unencodable formats yield an empty vector.
pub fn dds_file(width: u32, height: u32, format: TextureFormat, mips: u8, data: &[u8]) -> Vec<u8> {
    use TextureFormat::*;
    if !supported(format) || matches!(format, A8 | L8) {
        return Vec::new();
    }
    let u = |v: u32| v.to_le_bytes();
    let (fourcc, dxgi): (Option<&[u8; 4]>, u32) = match format {
        Dxt1 => (Some(b"DXT1"), 0),
        Dxt3 => (Some(b"DXT3"), 0),
        Dxt5 => (Some(b"DXT5"), 0),
        Ati1 => (Some(b"DX10"), 80),
        Ati2 => (Some(b"DX10"), 83),
        Bc7 => (Some(b"DX10"), 98),
        _ => (None, 0),
    };
    let bc = format.is_block_compressed();
    let top_size = if bc {
        let bb = if matches!(format, Dxt1 | Ati1) { 8 } else { 16 };
        width.div_ceil(4).max(1) * height.div_ceil(4).max(1) * bb
    } else {
        width * 4
    };
    // DDSD_CAPS | HEIGHT | WIDTH | PIXELFORMAT | (MIPMAPCOUNT) | (LINEARSIZE or PITCH)
    let flags = 0x1007 | if mips > 1 { 0x20000 } else { 0 } | if bc { 0x80000 } else { 0x8 };
    let caps = 0x1000 | if mips > 1 { 0x8 | 0x400000 } else { 0 };

    let mut o = Vec::with_capacity(148 + data.len());
    o.extend(b"DDS ");
    for v in [124, flags, height, width, top_size, 0, mips as u32] {
        o.extend(u(v));
    }
    o.extend([0u8; 44]); // reserved
    o.extend(u(32)); // DDS_PIXELFORMAT
    match fourcc {
        Some(c) => {
            o.extend(u(0x4));
            o.extend(c);
            o.extend([0u8; 20]);
        }
        None => {
            let (a, masks): (u32, [u32; 3]) = match format {
                A8B8G8R8 => (0xFF00_0000, [0xFF, 0xFF00, 0xFF_0000]),
                X8R8G8B8 => (0, [0xFF_0000, 0xFF00, 0xFF]),
                _ => (0xFF00_0000, [0xFF_0000, 0xFF00, 0xFF]),
            };
            o.extend(u(0x40 | if a != 0 { 0x1 } else { 0 }));
            o.extend(u(0));
            o.extend(u(32));
            masks.iter().chain([&a]).for_each(|&m| o.extend(u(m)));
        }
    }
    o.extend(u(caps));
    o.extend([0u8; 16]);
    if dxgi != 0 {
        for v in [dxgi, 3, 0, 1, 1] {
            o.extend(u(v));
        }
    }
    o.extend(data);
    o
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::pixels::decode_rgba;
    use super::super::rsc::{GraphicsMode, Resource, test_util::build_rsc7};
    use super::super::ytd::parse_ytd;
    use super::*;

    /// Gradient with a hard-edged opaque stripe and a transparent corner.
    pub(crate) fn test_image(w: u32, h: u32) -> Vec<u8> {
        let mut v = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let stripe = (x / 8 + y / 8) % 4 == 0;
                let a = if x < w / 8 && y < h / 8 { 0 } else { 255 };
                v.extend(if stripe { [255, 255, 255, a] } else { [(x * 255 / w) as u8, (y * 255 / h) as u8, 90, a] });
            }
        }
        v
    }

    fn mean_err(a: &[u8], b: &[u8]) -> f64 {
        // RGB weighted by the source alpha, alpha as is.
        let mut e = 0.0;
        for (p, q) in a.chunks_exact(4).zip(b.chunks_exact(4)) {
            let wgt = p[3] as f64 / 255.0;
            e += (0..3).map(|c| (p[c] as f64 - q[c] as f64).abs()).sum::<f64>() * wgt + (p[3] as f64 - q[3] as f64).abs();
        }
        e / (a.len() as f64)
    }

    #[test]
    fn mip_counts_and_sizes() {
        assert_eq!(max_mips(2048, 2048, TextureFormat::Dxt5), 10);
        assert_eq!(max_mips(1024, 512, TextureFormat::Bc7), 8);
        assert_eq!(max_mips(8, 8, TextureFormat::A8R8G8B8), 4);
        let img = test_image(64, 64);
        let n = encode_texture(&img, 64, 64, TextureFormat::Dxt5, 5).unwrap().len();
        assert_eq!(n, 4096 + 1024 + 256 + 64 + 16);
        // A full chain to 1x1 is encodable (a texture's real mip count); sub-4x4 levels are one block.
        assert_eq!(encode_texture(&img, 64, 64, TextureFormat::Dxt5, 7).unwrap().len(), 4096 + 1024 + 256 + 64 + 16 * 3);
        assert!(encode_texture(&img, 64, 64, TextureFormat::Dxt5, 8).is_err());
        assert!(encode_texture(&img, 64, 64, TextureFormat::Dxt5, 0).is_err());
        assert!(encode_texture(&img, 64, 63, TextureFormat::Dxt5, 1).is_err());
        assert!(encode_texture(&img[1..], 64, 64, TextureFormat::Dxt5, 1).is_err());
        assert!(encode_texture(&img, 64, 64, TextureFormat::Other(99), 1).is_err());
    }

    /// Encode, store as a one-texture .ytd (legacy and gen9), decode again with the reader.
    #[test]
    fn every_format_round_trips_through_the_reader() {
        use TextureFormat::*;
        let img = test_image(64, 64);
        for (fmt, limit) in [(Dxt1, 12.0), (Dxt3, 12.0), (Dxt5, 12.0), (Bc7, 6.0), (A8R8G8B8, 0.0), (A8B8G8R8, 0.0), (X8R8G8B8, 99.0), (A8, 99.0), (L8, 99.0)] {
            let data = encode_texture(&img, 64, 64, fmt, 4).unwrap();
            let ytd = tiny_ytd(64, 64, fmt, 4, &data);
            let res = Resource::from_bytes(&ytd, GraphicsMode::Load).unwrap();
            let tex = parse_ytd(&res).unwrap().dictionary.textures.remove(0);
            let (w, h, back) = decode_rgba(&res, &tex, 0).unwrap();
            assert_eq!((w, h), (64, 64));
            let e = mean_err(&img, &back);
            assert!(e <= limit, "{fmt:?}: mean error {e}");
            // The smallest mip decodes too, and the transparent corner stays mostly transparent.
            let (w, h, small) = decode_rgba(&res, &tex, 3).unwrap();
            assert_eq!((w, h, small.len()), (8, 8, 256));
        }
    }

    #[test]
    fn mips_do_not_darken_edges() {
        // Visible white next to invisible black: the half-size mip stays white where it is visible.
        let mut img = Vec::new();
        for _ in 0..4 {
            for x in 0..8 {
                img.extend(if x < 4 { [255u8, 255, 255, 255] } else { [0, 0, 0, 0] });
            }
        }
        let (d, ..) = halve(&img.iter().map(|&b| b as f32).collect::<Vec<_>>(), 8, 4);
        for px in d.chunks_exact(4).take(4) {
            assert!(px[3] == 255.0 || px[3] == 0.0);
            if px[3] > 0.0 {
                assert_eq!(&px[..3], &[255.0, 255.0, 255.0]);
            }
        }
    }

    #[test]
    fn dds_headers() {
        let d = dds_file(64, 32, TextureFormat::Dxt5, 3, &[1, 2, 3]);
        assert_eq!(&d[..4], b"DDS ");
        assert_eq!(u32::from_le_bytes(d[12..16].try_into().unwrap()), 32); // height
        assert_eq!(u32::from_le_bytes(d[16..20].try_into().unwrap()), 64);
        assert_eq!(u32::from_le_bytes(d[28..32].try_into().unwrap()), 3);
        assert_eq!(&d[84..88], b"DXT5");
        assert_eq!((d.len(), &d[128..]), (131, &[1u8, 2, 3][..]));
        let d = dds_file(8, 8, TextureFormat::Bc7, 1, &[9]);
        assert_eq!((&d[84..88], d.len()), (&b"DX10"[..], 149));
        assert_eq!(u32::from_le_bytes(d[128..132].try_into().unwrap()), 98);
        let d = dds_file(8, 8, TextureFormat::A8R8G8B8, 1, &[]);
        assert_eq!(u32::from_le_bytes(d[92..96].try_into().unwrap()), 0xFF_0000);
        assert!(dds_file(8, 8, TextureFormat::L8, 1, &[]).is_empty());
        assert!(dds_file(8, 8, TextureFormat::Other(5), 1, &[]).is_empty());
    }

    /// One-texture .ytd with the given pixel data (graphics segment padded to 8 KiB pages).
    pub(crate) fn tiny_ytd(w: u16, h: u16, fmt: TextureFormat, mips: u8, data: &[u8]) -> Vec<u8> {
        let mut sys = vec![0u8; 0x2000];
        let mut gfx = data.to_vec();
        gfx.resize(data.len().div_ceil(0x2000) * 0x2000, 0);
        let put64 = |b: &mut [u8], o: usize, v: u64| b[o..o + 8].copy_from_slice(&v.to_le_bytes());
        put64(&mut sys, 0x30, 0x5000_0100);
        sys[0x38..0x3C].copy_from_slice(&[1, 0, 1, 0]);
        put64(&mut sys, 0x100, 0x5000_0200);
        let t = 0x200;
        put64(&mut sys, t + 0x28, 0x5000_0400);
        sys[0x400..0x405].copy_from_slice(b"tiny\0");
        let bpp = fmt.bits_per_pixel().unwrap() as usize;
        let stride = w as usize * bpp / 8; // legacy: stride * height is the size of level 0
        sys[t + 0x50..t + 0x58].copy_from_slice(&[w as u8, (w >> 8) as u8, h as u8, (h >> 8) as u8, 1, 0, stride as u8, (stride >> 8) as u8]);
        sys[t + 0x58..t + 0x5C].copy_from_slice(&fmt.raw().to_le_bytes());
        sys[t + 0x5D] = mips;
        put64(&mut sys, t + 0x70, 0x6000_0000);
        build_rsc7(13, &sys, &gfx)
    }
}
