//! Fragments (`rage::fragType`, the root of a .yft).

use serde::Serialize;

use super::drawable::{DrawableInfo, DrawableReader};
use super::rsc::{FormatError, Reader, Result};
use super::texture::read_pages_info;

/// One physics LOD (`FragPhysicsLOD`).
#[derive(Debug, Clone, Default, Serialize)]
pub struct PhysicsLodInfo {
    /// Physics children (breakable parts), 0 when the child array is absent.
    pub children: u32,
    /// Physics groups, 0 when the group array is absent.
    pub groups: u32,
    pub root_groups: u32,
}

/// What a GUI needs to know about a fragment.
#[derive(Debug, Clone, Default, Serialize)]
pub struct FragmentInfo {
    /// `FragType.Name`, as stored.
    pub name: Option<String>,
    /// The main drawable (`FragType.Drawable`).
    pub drawable: Option<DrawableInfo>,
    /// `FragType.DrawableArray` entry count.
    pub drawable_array: u32,
    /// Whether `FragType.DrawableCloth` is present.
    pub has_cloth_drawable: bool,
    /// Environment cloth count (`FragType.Cloths`).
    pub cloths: u32,
    /// `PhysicsLODGroup.PhysicsLOD1/2/3`, `None` where the pointer is null.
    pub physics_lods: [Option<PhysicsLodInfo>; 3],
    /// Classic glass windows (`FragType.GlassWindows`).
    pub glass_windows: u32,
    /// Vehicle glass windows (`FragType.VehicleGlassWindows`, "VGWH" block).
    pub vehicle_glass_windows: u32,
    /// Light attributes (headlights, indicators...).
    pub lights: u32,
    pub gravity_factor: f32,
    pub buoyancy_factor: f32,
}

impl FragmentInfo {
    pub fn physics_lod1(&self) -> Option<&PhysicsLodInfo> {
        self.physics_lods[0].as_ref()
    }

    pub fn physics_lod_count(&self) -> u32 {
        self.physics_lods.iter().filter(|l| l.is_some()).count() as u32
    }
}

/// Read a `FragType` block (304 bytes).
pub fn read_fragment(r: &Reader, addr: u64, gen9: bool) -> Result<FragmentInfo> {
    let b = r.block::<0x130>(addr)?;
    read_pages_info(r, b.u64(0x08))?;
    let drawable_ptr = b.u64(0x30);
    let drawable_array_ptr = b.u64(0x38);
    let drawable_array_names_ptr = b.u64(0x40);
    let drawable_array_count = b.u32(0x48);
    let name_ptr = b.u64(0x58);
    let cloths_ptr = b.u64(0x60);
    let cloths_count = b.u16(0x68);
    let cloths_cap = b.u16(0x6A);
    let glass_count = b.u8(0xD9);
    let glass_ptr = b.u64(0xE0);
    let physics_ptr = b.u64(0xF0);
    let cloth_drawable_ptr = b.u64(0xF8);
    let lights_ptr = b.u64(0x110);
    let lights_count = b.u16(0x118);
    let vgw_ptr = b.u64(0x120);

    let mut info = FragmentInfo {
        gravity_factor: b.f32(0xD0),
        buoyancy_factor: b.f32(0xD4),
        ..Default::default()
    };

    let cloth_ptrs = super::texture::pointer_list(r, cloths_ptr, cloths_count, cloths_cap, "cloth list")?;
    info.cloths = cloth_ptrs.len() as u32;

    // ResourceSimpleList64<LightAttributes>: items are read inline from the
    // entries pointer, so a non-empty list needs a resolvable pointer.
    if lights_count > 0 {
        r.resolve(lights_ptr).map_err(|e| FormatError::new(format!("light attributes: {e}")))?;
    }
    info.lights = lights_count as u32;

    let mut dr = DrawableReader::new(r, gen9);
    if let Some(d) = r.block_ptr(drawable_ptr)? {
        info.drawable = Some(dr.read_drawable(d)?);
    }

    if let Some(da) = r.block_ptr(drawable_array_ptr)? {
        if drawable_array_count > 0x0100_0000 {
            return Err(FormatError::new(format!(
                "drawable array count {drawable_array_count} is implausible"
            )));
        }
        let ptrs = r.ptr_array(da, drawable_array_count as u64)?.unwrap_or_default();
        for p in &ptrs {
            r.block_ptr(*p)?;
        }
        info.drawable_array = drawable_array_count;
    }
    if let Some(dn) = r.block_ptr(drawable_array_names_ptr)? {
        r.ptr_array(dn, drawable_array_count as u64)?;
    }

    info.name = r.string_at(name_ptr)?;

    if let Some(g) = r.block_ptr(glass_ptr)? {
        r.ptr_array(g, glass_count as u64)?;
        info.glass_windows = glass_count as u32;
    }

    if let Some(pg) = r.block_ptr(physics_ptr)? {
        let g = r.block::<48>(pg)?;
        for (i, off) in [0x10usize, 0x18, 0x20].into_iter().enumerate() {
            if let Some(lod) = r.block_ptr(g.u64(off))? {
                info.physics_lods[i] = Some(read_physics_lod(r, lod)?);
            }
        }
    }

    info.has_cloth_drawable = r.block_ptr(cloth_drawable_ptr)?.is_some();

    if let Some(v) = r.block_ptr(vgw_ptr)? {
        let h = r.block::<16>(v)?;
        info.vehicle_glass_windows = h.u16(6) as u32;
    }

    Ok(info)
}

fn read_physics_lod(r: &Reader, addr: u64) -> Result<PhysicsLodInfo> {
    let b = r.block::<0x130>(addr)?;
    let groups_ptr = b.u64(0xC8);
    let children_ptr = b.u64(0xD0);
    let groups_count = b.u8(0x11A);
    let root_groups = b.u8(0x11B);
    let children_count = b.u8(0x11D);
    let mut lod = PhysicsLodInfo { root_groups: root_groups as u32, ..Default::default() };
    if let Some(g) = r.block_ptr(groups_ptr)? {
        r.ptr_array(g, groups_count as u64)?;
        lod.groups = groups_count as u32;
    }
    if let Some(c) = r.block_ptr(children_ptr)? {
        r.ptr_array(c, children_count as u64)?;
        lod.children = children_count as u32;
    }
    Ok(lod)
}
