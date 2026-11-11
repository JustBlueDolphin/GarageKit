//! Artwork loading, alpha-aware Catmull-Rom resizing and push-pull edge cleaning.
use crate::{Error, Result};
use image::RgbaImage;
use std::path::Path;

pub fn load(path: &Path) -> Result<RgbaImage> {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("dds"))
    {
        return load_dds(&std::fs::read(path)?);
    }
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("psd"))
    {
        let bytes = std::fs::read(path)?;
        let psd = psd::Psd::from_bytes(&bytes)
            .map_err(|e| Error(format!("Couldn't open the PSD artwork: {e}")))?;
        return RgbaImage::from_raw(psd.width(), psd.height(), psd.rgba())
            .ok_or_else(|| Error("The PSD image has invalid dimensions.".into()));
    }
    image::ImageReader::open(path)?
        .with_guessed_format()?
        .decode()
        .map(|i| i.into_rgba8())
        .map_err(|e| Error(format!("Couldn't open {}: {e}", path.display())))
}
/// Decode the top DDS image, including BC7/DX10 and legacy masked RGB(A).
fn load_dds(b: &[u8]) -> Result<RgbaImage> {
    let fail =
        || Error("Couldn't open the DDS artwork: unsupported or incomplete DDS image.".into());
    if b.len() < 128 || &b[..4] != b"DDS " {
        return Err(fail());
    }
    let u = |p: usize| u32::from_le_bytes(b[p..p + 4].try_into().unwrap());
    if u(4) != 124 || u(76) != 32 {
        return Err(fail());
    }
    let (w, h) = (u(16), u(12));
    if w == 0 || h == 0 || w > 16384 || h > 16384 {
        return Err(fail());
    }
    let mut offset = 128;
    let mut code = u(84);
    let mut masks = [u(92), u(96), u(100), u(104)];
    let mut bits = u(88);
    if code == u32::from_le_bytes(*b"DX10") {
        if b.len() < 148 {
            return Err(fail());
        }
        offset = 148;
        code = match u(128) {
            71 | 72 => u32::from_le_bytes(*b"DXT1"),
            74 | 75 => u32::from_le_bytes(*b"DXT3"),
            77 | 78 => u32::from_le_bytes(*b"DXT5"),
            98 | 99 => u32::from_le_bytes(*b"BC7 "),
            28 | 29 => {
                bits = 32;
                masks = [255, 65280, 16711680, 4278190080];
                0
            }
            87 | 91 => {
                bits = 32;
                masks = [16711680, 65280, 255, 4278190080];
                0
            }
            _ => return Err(fail()),
        };
        // A livery artwork must be one 2D surface, not a cube, array or volume.
        if u(132) != 3 || u(136) & 4 != 0 || u(140) != 1 {
            return Err(fail());
        }
    }
    let decode: Option<(usize, fn(&[u8], &mut [u8], usize))> = match code {
        0x31545844 => Some((8, bcdec_rs::bc1)),
        0x33545844 => Some((16, bcdec_rs::bc2)),
        0x35545844 => Some((16, bcdec_rs::bc3)),
        0x20374342 => Some((16, bcdec_rs::bc7)),
        _ => None,
    };
    if let Some((size, decode)) = decode {
        let (bw, bh) = (w.div_ceil(4), h.div_ceil(4));
        if b.len() - offset < (bw * bh) as usize * size {
            return Err(fail());
        }
        let mut out = RgbaImage::new(w, h);
        let mut block = [0u8; 64];
        for y in 0..bh {
            for x in 0..bw {
                let p = offset + (y * bw + x) as usize * size;
                decode(&b[p..p + size], &mut block, 16);
                for dy in 0..4 {
                    for dx in 0..4 {
                        if x * 4 + dx < w && y * 4 + dy < h {
                            let p = ((dy * 4 + dx) * 4) as usize;
                            out.put_pixel(
                                x * 4 + dx,
                                y * 4 + dy,
                                image::Rgba(block[p..p + 4].try_into().unwrap()),
                            );
                        }
                    }
                }
            }
        }
        return Ok(out);
    }
    if code != 0 || !matches!(bits, 24 | 32) || masks[..3].contains(&0) {
        return Err(fail());
    }
    let bytes = bits as usize / 8;
    let stride = if u(8) & 8 != 0 {
        u(20) as usize
    } else {
        w as usize * bytes
    };
    if stride < w as usize * bytes || b.len() - offset < stride * h as usize {
        return Err(fail());
    }
    Ok(RgbaImage::from_fn(w, h, |x, y| {
        let p = offset + y as usize * stride + x as usize * bytes;
        let mut raw = [0; 4];
        raw[..bytes].copy_from_slice(&b[p..p + bytes]);
        let v = u32::from_le_bytes(raw);
        image::Rgba(std::array::from_fn(|c| {
            let mask = masks[c];
            if mask == 0 {
                255
            } else {
                let shift = mask.trailing_zeros();
                let max = mask >> shift;
                (((v & mask) >> shift) as u64 * 255 / max as u64) as u8
            }
        }))
    }))
}
fn byte(v: f32) -> u8 {
    (v + 0.5).clamp(0., 255.) as u8
}
fn taps(src: u32, dst: u32) -> Vec<Vec<(usize, f32)>> {
    let scale = dst as f64 / src as f64;
    let fs = (1. / scale).max(1.);
    (0..dst)
        .map(|i| {
            let center = (i as f64 + 0.5) / scale - 0.5;
            let start = (center - 2. * fs).floor() as i64 + 1;
            let end = (center + 2. * fs).ceil() as i64 - 1;
            let mut weights: Vec<(usize, f32)> = (start..=end)
                .map(|j| {
                    let x = ((j as f64 - center) / fs).abs();
                    let w = if x < 1. {
                        1.5 * x * x * x - 2.5 * x * x + 1.
                    } else if x < 2. {
                        -0.5 * x * x * x + 2.5 * x * x - 4. * x + 2.
                    } else {
                        0.
                    };
                    (j.clamp(0, src as i64 - 1) as usize, w as f32)
                })
                .collect();
            let sum: f32 = weights.iter().map(|p| p.1).sum();
            for (_, w) in &mut weights {
                *w /= if sum == 0. { 1. } else { sum };
            }
            weights
        })
        .collect()
}
pub fn resize(src: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    assert!(w > 0 && h > 0 && src.width() > 0 && src.height() > 0);
    if src.dimensions() == (w, h) {
        return src.clone();
    }
    let hx = taps(src.width(), w);
    let hy = taps(src.height(), h);
    let mut tmp = vec![[0f32; 4]; w as usize * src.height() as usize];
    for y in 0..src.height() as usize {
        for x in 0..w as usize {
            let o = &mut tmp[y * w as usize + x];
            for &(sx, weight) in &hx[x] {
                let p = src.get_pixel(sx as u32, y as u32).0;
                let a = weight * p[3] as f32;
                for c in 0..3 {
                    o[c] += a * p[c] as f32;
                }
                o[3] += a;
            }
        }
    }
    RgbaImage::from_fn(w, h, |x, y| {
        let mut p = [0f32; 4];
        for &(sy, weight) in &hy[y as usize] {
            for c in 0..4 {
                p[c] += weight * tmp[sy * w as usize + x as usize][c];
            }
        }
        if p[3] <= 0.5 {
            image::Rgba([0; 4])
        } else {
            image::Rgba([
                byte(p[0] / p[3]),
                byte(p[1] / p[3]),
                byte(p[2] / p[3]),
                byte(p[3]),
            ])
        }
    })
}
/// Fill only fully transparent RGB; preserve alpha and every visible pixel exactly.
pub fn transparent_fill(img: &mut RgbaImage) {
    if !img.pixels().any(|p| p[3] == 0) || !img.pixels().any(|p| p[3] != 0) {
        return;
    }
    let (mut w, mut h) = (img.width().div_ceil(2), img.height().div_ceil(2));
    let mut d = vec![[0f32; 4]; (w * h) as usize];
    for (x, y, p) in img.enumerate_pixels() {
        let a = p[3] as f32 / 255.;
        let o = &mut d[((y / 2) * w + x / 2) as usize];
        for c in 0..3 {
            o[c] += p[c] as f32 * a;
        }
        o[3] += a;
    }
    let mut levels = vec![(w, h, d)];
    while w > 1 || h > 1 {
        let (nw, nh) = (w.div_ceil(2), h.div_ceil(2));
        let mut d = vec![[0.; 4]; (nw * nh) as usize];
        for y in 0..h {
            for x in 0..w {
                for c in 0..4 {
                    d[((y / 2) * nw + x / 2) as usize][c] +=
                        levels.last().unwrap().2[(y * w + x) as usize][c];
                }
            }
        }
        levels.push((nw, nh, d));
        w = nw;
        h = nh;
    }
    for i in (0..levels.len()).rev() {
        let (before, after) = levels.split_at_mut(i + 1);
        let (w, h, d) = &mut before[i];
        for y in 0..*h {
            for x in 0..*w {
                let o = &mut d[(y * *w + x) as usize];
                if o[3] > 1e-4 {
                    for c in 0..3 {
                        o[c] /= o[3];
                    }
                } else if let Some((pw, _, pd)) = after.first() {
                    o[..3].copy_from_slice(&pd[((y / 2) * pw + x / 2) as usize][..3]);
                }
            }
        }
    }
    for (x, y, p) in img.enumerate_pixels_mut() {
        if p[3] == 0 {
            let v = levels[0].2[((y / 2) * levels[0].0 + x / 2) as usize];
            for c in 0..3 {
                p[c] = byte(v[c]);
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn alpha_edges() {
        let mut i = RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 0]).unwrap();
        let r = resize(&i, 1, 1);
        assert_eq!(r.get_pixel(0, 0)[0], 255);
        assert_eq!(r.get_pixel(0, 0)[1], 0);
        transparent_fill(&mut i);
        assert_eq!(i.get_pixel(1, 0).0, [255, 0, 0, 0]);
    }
    #[test]
    fn empty_and_odd() {
        let mut i = RgbaImage::new(3, 5);
        transparent_fill(&mut i);
        assert!(i.as_raw().iter().all(|v| *v == 0));
        i.put_pixel(2, 4, image::Rgba([30, 60, 90, 128]));
        transparent_fill(&mut i);
        assert!(i.pixels().all(|p| p[0] == 30 && p[1] == 60 && p[2] == 90));
    }
}

#[cfg(test)]
mod loader_tests {
    use super::*;
    #[test]
    fn raster_formats() {
        let t = tempfile::tempdir().unwrap();
        for ext in ["png", "jpg", "bmp", "tga", "tiff"] {
            let p = t.path().join(format!("image.{ext}"));
            image::RgbImage::from_pixel(7, 5, image::Rgb([200, 40, 80]))
                .save(&p)
                .unwrap();
            let got = load(&p).unwrap();
            assert_eq!(got.dimensions(), (7, 5));
            assert_eq!(got.get_pixel(0, 0)[3], 255);
        }
    }
    #[test]
    fn dds_roundtrip() {
        use garagekit_core::formats::*;
        let t = tempfile::tempdir().unwrap();
        for format in [
            TextureFormat::Dxt1,
            TextureFormat::Dxt3,
            TextureFormat::Dxt5,
            TextureFormat::Bc7,
            TextureFormat::A8R8G8B8,
            TextureFormat::A8B8G8R8,
        ] {
            let rgba = [220, 40, 80, 255].repeat(64);
            let data = encode_texture(&rgba, 8, 8, format, 2).unwrap();
            let p = t.path().join("image.dds");
            std::fs::write(&p, dds_file(8, 8, format, 2, &data)).unwrap();
            let got = load(&p).unwrap();
            assert_eq!(got.dimensions(), (8, 8));
            for c in 0..4 {
                assert!(
                    (got.get_pixel(0, 0)[c] as i16 - rgba[c] as i16).abs() < 12,
                    "{format:?}"
                );
            }
        }
    }
    #[test]
    fn flat_psd() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("image.psd");
        let mut b = b"8BPS".to_vec();
        b.extend_from_slice(&1u16.to_be_bytes());
        b.extend_from_slice(&[0; 6]);
        b.extend_from_slice(&4u16.to_be_bytes());
        b.extend_from_slice(&1u32.to_be_bytes());
        b.extend_from_slice(&2u32.to_be_bytes());
        b.extend_from_slice(&8u16.to_be_bytes());
        b.extend_from_slice(&3u16.to_be_bytes());
        for _ in 0..3 {
            b.extend_from_slice(&0u32.to_be_bytes());
        }
        b.extend_from_slice(&0u16.to_be_bytes());
        b.extend_from_slice(&[220, 220, 40, 40, 80, 80, 255, 128]);
        std::fs::write(&p, b).unwrap();
        let got = load(&p).unwrap();
        assert_eq!(got.dimensions(), (2, 1));
        assert_eq!(got.get_pixel(1, 0).0, [220, 40, 80, 128]);
    }
    #[test]
    fn incomplete_dds() {
        for size in 0..150 {
            assert!(load_dds(&vec![0; size]).is_err());
        }
    }
}
