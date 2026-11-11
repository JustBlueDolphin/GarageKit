//! Hostile-input tests: files from random car packs must never panic the
//! reader or make it allocate without bound; they get a readable error.
use std::io::Write;

use flate2::Compression;
use flate2::write::DeflateEncoder;
use garagekit_core::formats::{GraphicsMode, LoadError, StatsStatus, load_asset};
use garagekit_core::{AssetKind, stats_from_bytes};

const SYS: u64 = 0x5000_0000;
const GFX: u64 = 0x6000_0000;

/// Page flags for `size` bytes as whole 8 KiB pages.
fn flags(size: usize) -> u32 {
    assert!(size % 0x2000 == 0 && size / 0x2000 < 128);
    ((size / 0x2000) as u32) << 17
}

fn rsc7(version: u32, system: &[u8], graphics: &[u8]) -> Vec<u8> {
    let mut out = b"RSC7".to_vec();
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&flags(system.len()).to_le_bytes());
    out.extend_from_slice(&flags(graphics.len()).to_le_bytes());
    let mut enc = DeflateEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(system).unwrap();
    enc.write_all(graphics).unwrap();
    out.extend_from_slice(&enc.finish().unwrap());
    out
}

fn put_u16(b: &mut [u8], o: usize, v: u16) {
    b[o..o + 2].copy_from_slice(&v.to_le_bytes());
}
fn put_u32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}
fn put_u64(b: &mut [u8], o: usize, v: u64) {
    b[o..o + 8].copy_from_slice(&v.to_le_bytes());
}

/// A legacy .ytd with one 64x64 DXT5 texture named "body_d".
fn sample_ytd() -> Vec<u8> {
    let mut s = vec![0u8; 0x2000];
    // TextureDictionary @0: textures list at 0x30 -> pointer array @0x100
    put_u64(&mut s, 0x30, SYS + 0x100);
    put_u16(&mut s, 0x38, 1);
    put_u16(&mut s, 0x3A, 1);
    put_u64(&mut s, 0x100, SYS + 0x200);
    // Texture @0x200 (legacy layout)
    put_u64(&mut s, 0x200 + 0x28, SYS + 0x400);
    put_u16(&mut s, 0x200 + 0x50, 64);
    put_u16(&mut s, 0x200 + 0x52, 64);
    put_u16(&mut s, 0x200 + 0x54, 1);
    put_u16(&mut s, 0x200 + 0x56, 64 * 4 / 4 * 4); // stride for DXT5 64 wide = 256
    put_u32(&mut s, 0x200 + 0x58, 0x3554_5844);
    s[0x200 + 0x5D] = 1;
    put_u64(&mut s, 0x200 + 0x70, GFX);
    s[0x400..0x407].copy_from_slice(b"body_d\0");
    rsc7(13, &s, &vec![0u8; 0x4000])
}

/// A legacy .yft: FragType with a drawable holding one high-LOD model with
/// one geometry (300 vertices, 900 indices) and a named fragment.
fn sample_yft() -> Vec<u8> {
    let mut s = vec![0u8; 0x4000];
    put_u64(&mut s, 0x30, SYS + 0x200); // drawable
    put_u64(&mut s, 0x58, SYS + 0x180); // name
    s[0x180..0x186].copy_from_slice(b"car01\0");
    let d = 0x200;
    put_u64(&mut s, d + 0x50, SYS + 0x400); // high LOD list header
    put_u64(&mut s, 0x400, SYS + 0x410);
    put_u16(&mut s, 0x408, 1);
    put_u16(&mut s, 0x40A, 1);
    put_u64(&mut s, 0x410, SYS + 0x500); // model
    put_u64(&mut s, 0x500 + 0x08, SYS + 0x540);
    put_u16(&mut s, 0x500 + 0x10, 1);
    put_u64(&mut s, 0x540, SYS + 0x600); // geometry
    put_u32(&mut s, 0x600 + 0x58, 900);
    put_u16(&mut s, 0x600 + 0x60, 300);
    rsc7(162, &s, &[])
}

fn check_no_panic(bytes: &[u8], kind: AssetKind) {
    let st = stats_from_bytes("t".into(), kind, bytes);
    if st.status == StatsStatus::Error {
        let msg = st.error.as_deref().unwrap_or("");
        assert!(!msg.is_empty(), "error status needs a message");
    }
    let _ = serde_json::to_string(&st).unwrap();
}

#[test]
fn samples_parse() {
    let y = stats_from_bytes("a.ytd".into(), AssetKind::Ytd, &sample_ytd());
    let j = serde_json::to_string(&y).unwrap();
    assert_eq!(y.status, StatsStatus::Ok, "{j}");
    assert!(j.contains(r#""name":"body_d","width":64,"height":64,"format":"D3DFMT_DXT5","mips":1,"data_bytes":16384"#), "{j}");

    let f = stats_from_bytes("a.yft".into(), AssetKind::Yft, &sample_yft());
    let j = serde_json::to_string(&f).unwrap();
    assert_eq!(f.status, StatsStatus::Ok, "{j}");
    assert!(j.contains(r#""name":"car01""#), "{j}");
    assert!(j.contains(r#"{"lod":"high","models":1,"geometries":1,"vertices":300,"triangles":300}"#), "{j}");
}

#[test]
fn wrong_magic() {
    let mut f = sample_ytd();
    f[..4].copy_from_slice(b"RSC8");
    let st = stats_from_bytes("x.ytd".into(), AssetKind::Ytd, &f);
    assert_eq!(st.status, StatsStatus::Error);
    assert!(st.error.unwrap().contains("not an RSC7"));
    for junk in [&b"PK\x03\x04 zip file"[..], b"", b"R", b"\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0"] {
        check_no_panic(junk, AssetKind::Yft);
        assert_eq!(stats_from_bytes("x".into(), AssetKind::Yft, junk).status, StatsStatus::Error);
    }
}

#[test]
fn fxap_escrow_header() {
    let mut f = b"FXAP".to_vec();
    f.extend((0..4096u32).map(|i| (i.wrapping_mul(2654435761) >> 24) as u8));
    for kind in [AssetKind::Yft, AssetKind::Ytd] {
        let st = stats_from_bytes("x".into(), kind, &f);
        assert_eq!(st.status, StatsStatus::Escrow);
        assert!(st.error.is_none());
    }
    assert!(matches!(load_asset(&f, AssetKind::Yft, GraphicsMode::Skip), Err(LoadError::Escrow)));
}

#[test]
fn garbage_after_valid_header() {
    let good = sample_yft();
    let mut seed = 0x1234_5678u32;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    for len in [0usize, 1, 7, 100, 5000, 100_000] {
        let mut f = good[..16].to_vec();
        f.extend((0..len).map(|_| rnd() as u8));
        let st = stats_from_bytes("x.yft".into(), AssetKind::Yft, &f);
        assert_eq!(st.status, StatsStatus::Error, "len {len}");
    }
}

#[test]
fn truncated_files_error_cleanly() {
    for (kind, file) in [(AssetKind::Ytd, sample_ytd()), (AssetKind::Yft, sample_yft())] {
        for cut in (0..file.len() * 2 / 3).step_by(3) {
            let st = stats_from_bytes("x".into(), kind, &file[..cut]);
            assert_eq!(st.status, StatsStatus::Error, "cut {cut} of {}", file.len());
            assert!(st.error.unwrap().len() > 3);
        }
    }
}

/// Corrupt the decompressed structures (pointers, counts) and re-wrap them in
/// a valid container: every outcome must be ok-or-error, never a panic.
#[test]
fn mutated_structures_never_panic() {
    let mut seed = 0x9E37_79B9u32;
    let mut rnd = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed
    };
    let bases = [
        (AssetKind::Ytd, 13u32, 0x2000usize, 0x4000usize),
        (AssetKind::Yft, 162, 0x4000, 0),
        (AssetKind::Yft, 171, 0x4000, 0),
        (AssetKind::Ytd, 5, 0x2000, 0x4000),
    ];
    for (kind, version, sys_len, gfx_len) in bases {
        let src = if kind == AssetKind::Ytd { sample_ytd() } else { sample_yft() };
        let mut d = flate2::read::DeflateDecoder::new(&src[16..]);
        let mut plain = Vec::new();
        std::io::Read::read_to_end(&mut d, &mut plain).unwrap();
        let sys0 = plain[..sys_len].to_vec();
        for _ in 0..400 {
            let mut s = sys0.clone();
            for _ in 0..(1 + rnd() % 12) {
                let o = (rnd() as usize % (sys_len / 8)) * 8;
                let v: u64 = match rnd() % 6 {
                    0 => u64::MAX,
                    1 => SYS + (rnd() as u64 % (sys_len as u64 * 2)),
                    2 => GFX + rnd() as u64 % 0x8000,
                    3 => rnd() as u64 | ((rnd() as u64) << 32),
                    4 => 0xFFFF_FFFF,
                    _ => 0,
                };
                put_u64(&mut s, o, v);
            }
            let f = rsc7(version, &s, &vec![0u8; gfx_len]);
            check_no_panic(&f, kind);
        }
    }
}
