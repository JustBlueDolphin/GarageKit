//! Drawables (`rage::rmcDrawable`): shader group, skeleton, LOD model lists,
//! geometries and their vertex/index buffers.

use std::collections::HashMap;

use serde::Serialize;

use super::rsc::{FormatError, Reader, Result};
use super::texture::{TextureDictionaryInfo, read_pages_info, read_texture_dictionary};

/// Level of detail slot in a drawable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LodLevel {
    High,
    Med,
    Low,
    Vlow,
}

impl LodLevel {
    pub const ALL: [LodLevel; 4] = [LodLevel::High, LodLevel::Med, LodLevel::Low, LodLevel::Vlow];

    pub fn as_str(self) -> &'static str {
        match self {
            LodLevel::High => "high",
            LodLevel::Med => "med",
            LodLevel::Low => "low",
            LodLevel::Vlow => "vlow",
        }
    }
}

/// Per-geometry counts.
#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct GeometryInfo {
    /// `DrawableGeometry.VerticesCount` (falls back to the vertex buffer's
    /// count when zero, truncated to 16 bits as CodeWalker does).
    pub vertices: u32,
    /// `DrawableGeometry.IndicesCount`.
    pub indices: u32,
    /// Vertex buffer's own count (full 32 bits), 0 without a vertex buffer.
    pub buffer_vertices: u32,
    /// Index buffer's own count, 0 without an index buffer.
    pub buffer_indices: u32,
    pub vertex_stride: u16,
}

impl GeometryInfo {
    pub fn triangles(&self) -> u32 {
        self.indices / 3
    }
}

/// One `DrawableModel`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ModelInfo {
    pub geometries: Vec<GeometryInfo>,
    /// Count of null geometry pointers.
    pub null_geometries: u32,
    pub bone_index: u8,
    pub skinned: bool,
}

/// Summary of one LOD slot.
#[derive(Debug, Clone, Serialize)]
pub struct LodInfo {
    pub lod: LodLevel,
    /// Entries in the model pointer array (CodeWalker reads `Capacity` entries).
    pub models: u32,
    pub geometries: u32,
    pub vertices: u64,
    pub triangles: u64,
    #[serde(skip)]
    pub model_details: Vec<Option<ModelInfo>>,
}

/// What a GUI needs to know about a drawable.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DrawableInfo {
    /// Only LODs whose model array exists and is non-empty, in order high..vlow.
    pub lods: Vec<LodInfo>,
    /// Skeleton bone count (0 without a skeleton).
    pub bones: u32,
    pub has_skeleton: bool,
    /// Shader count in the shader group (0 without one).
    pub shaders: u32,
    /// Textures embedded in the shader group's texture dictionary.
    pub embedded_textures: Option<TextureDictionaryInfo>,
    pub lod_distances: [f32; 4],
    pub bounding_sphere_radius: f32,
    pub bounding_box_min: [f32; 3],
    pub bounding_box_max: [f32; 3],
}

impl DrawableInfo {
    pub fn lod(&self, level: LodLevel) -> Option<&LodInfo> {
        self.lods.iter().find(|l| l.lod == level)
    }
}

/// Drawable parser with a per-resource cache, so models/geometries shared by
/// pointer are read once (CodeWalker's block pool does the same).
pub struct DrawableReader<'r, 'a> {
    r: &'r Reader<'a>,
    gen9: bool,
    models: HashMap<u64, ModelInfo>,
    geoms: HashMap<u64, GeometryInfo>,
}

impl<'r, 'a> DrawableReader<'r, 'a> {
    pub fn new(r: &'r Reader<'a>, gen9: bool) -> Self {
        DrawableReader { r, gen9, models: HashMap::new(), geoms: HashMap::new() }
    }

    /// Read a `DrawableBase` (168 bytes; FragDrawable extends it to 336).
    pub fn read_drawable(&mut self, addr: u64) -> Result<DrawableInfo> {
        let r = self.r;
        let b = r.block::<0xA8>(addr)?;
        read_pages_info(r, b.u64(0x08))?;
        let shader_group_ptr = b.u64(0x10);
        let skeleton_ptr = b.u64(0x18);
        let lod_ptrs = [b.u64(0x50), b.u64(0x58), b.u64(0x60), b.u64(0x68)];
        let models_ptr = b.u64(0xA0);

        let mut info = DrawableInfo {
            bounding_sphere_radius: b.f32(0x2C),
            bounding_box_min: [b.f32(0x30), b.f32(0x34), b.f32(0x38)],
            bounding_box_max: [b.f32(0x40), b.f32(0x44), b.f32(0x48)],
            lod_distances: [b.f32(0x70), b.f32(0x74), b.f32(0x78), b.f32(0x7C)],
            ..Default::default()
        };

        if let Some(sg) = r.block_ptr(shader_group_ptr)? {
            let (shaders, tex) = self.read_shader_group(sg)?;
            info.shaders = shaders;
            info.embedded_textures = tex;
        }
        if let Some(sk) = r.block_ptr(skeleton_ptr)? {
            let s = r.block::<0x70>(sk)?;
            info.bones = s.u16(0x5E) as u32;
            info.has_skeleton = true;
        }
        r.block_ptr(b.u64(0x90))?; // joints

        // DrawableModelsBlock is read at DrawableModelsPointer, or the high
        // pointer when that is 0; with neither there are no models at all.
        let block_at = if models_ptr == 0 { lod_ptrs[0] } else { models_ptr };
        if r.block_ptr(block_at)?.is_some() {
            for (level, &lp) in LodLevel::ALL.iter().zip(&lod_ptrs) {
                if lp == 0 {
                    continue;
                }
                if let Some(lod) = self.read_lod(*level, lp)? {
                    info.lods.push(lod);
                }
            }
        }
        Ok(info)
    }

    fn read_shader_group(&mut self, addr: u64) -> Result<(u32, Option<TextureDictionaryInfo>)> {
        let r = self.r;
        let b = r.block::<64>(addr)?;
        let tex_ptr = b.u64(0x08);
        let shaders_ptr = b.u64(0x10);
        let shaders_count = b.u16(0x18);
        let tex = match r.block_ptr(tex_ptr)? {
            Some(t) => Some(read_texture_dictionary(r, t, self.gen9)?),
            None => None,
        };
        let shaders = match r.block_ptr(shaders_ptr)? {
            Some(sp) => {
                r.array_ptr(sp, shaders_count as u64)?;
                shaders_count as u32
            }
            None => 0,
        };
        Ok((shaders, tex))
    }

    /// One LOD slot: a `ResourcePointerListHeader` (ptr, count, capacity) at `lp`.
    fn read_lod(&mut self, level: LodLevel, lp: u64) -> Result<Option<LodInfo>> {
        let r = self.r;
        // ReadStructAt: a non-positive address reads as an all-zero header.
        let (list_ptr, capacity) = if (lp as i64) <= 0 {
            (0, 0)
        } else {
            let h = r.block::<16>(lp)?;
            (h.u64(0), h.u16(0x0A))
        };
        let Some(ptrs) = r.ptr_array(list_ptr, capacity as u64)? else {
            return Ok(None);
        };
        let mut lod = LodInfo {
            lod: level,
            models: ptrs.len() as u32,
            geometries: 0,
            vertices: 0,
            triangles: 0,
            model_details: Vec::with_capacity(ptrs.len()),
        };
        for p in ptrs {
            let Some(ma) = r.block_ptr(p)? else {
                lod.model_details.push(None);
                continue;
            };
            let m = self.read_model(ma)?;
            lod.geometries += m.geometries.len() as u32;
            for g in &m.geometries {
                lod.vertices += g.vertices as u64;
                lod.triangles += g.triangles() as u64;
            }
            lod.model_details.push(Some(m));
        }
        if lod.models == 0 {
            return Ok(None);
        }
        Ok(Some(lod))
    }

    fn read_model(&mut self, addr: u64) -> Result<ModelInfo> {
        if let Some(m) = self.models.get(&addr) {
            self.r.tick(1 + m.geometries.len() as u64)?;
            return Ok(m.clone());
        }
        let r = self.r;
        let b = r.block::<0x30>(addr)?;
        let geoms_ptr = b.u64(0x08);
        let count = b.u16(0x10);
        let binding = b.u32(0x28);
        r.array_ptr(b.u64(0x20), count as u64)?; // shader mapping
        let bounds_count = if count > 1 { count as u64 + 1 } else { count as u64 };
        r.array_ptr(b.u64(0x18), bounds_count)?;
        let mut m = ModelInfo {
            bone_index: (binding >> 24) as u8,
            skinned: (binding >> 8) & 0xFF != 0,
            ..Default::default()
        };
        if let Some(ptrs) = r.ptr_array(geoms_ptr, count as u64)? {
            for p in ptrs {
                match r.block_ptr(p)? {
                    Some(ga) => m.geometries.push(self.read_geometry(ga)?),
                    None => m.null_geometries += 1,
                }
            }
        }
        self.models.insert(addr, m.clone());
        Ok(m)
    }

    fn read_geometry(&mut self, addr: u64) -> Result<GeometryInfo> {
        if let Some(g) = self.geoms.get(&addr) {
            return Ok(*g);
        }
        let r = self.r;
        let b = r.block::<0x98>(addr)?;
        let vb_ptr = b.u64(0x18);
        let ib_ptr = b.u64(0x38);
        let mut g = GeometryInfo {
            indices: b.u32(0x58),
            vertices: b.u16(0x60) as u32,
            vertex_stride: b.u16(0x70),
            ..Default::default()
        };
        r.array_ptr(b.u64(0x68), b.u16(0x72) as u64)?; // bone ids

        if let Some(vb) = r.block_ptr(vb_ptr)? {
            let (count, has_data) = self.read_vertex_buffer(vb)?;
            g.buffer_vertices = count;
            if g.vertices == 0 && has_data {
                g.vertices = count & 0xFFFF;
            }
        }
        if let Some(ib) = r.block_ptr(ib_ptr)? {
            let ibb = r.block::<0x60>(ib)?;
            g.buffer_indices = ibb.u32(0x08);
        }
        self.geoms.insert(addr, g);
        Ok(g)
    }

    /// Returns (vertex count, whether CodeWalker would attach vertex data).
    fn read_vertex_buffer(&mut self, addr: u64) -> Result<(u32, bool)> {
        let r = self.r;
        let b = r.block::<0x80>(addr)?;
        if self.gen9 {
            let count = b.u32(0x08);
            let stride = b.u16(0x0C) as u64;
            let data1 = b.u64(0x18);
            let srv = b.u64(0x30);
            let info = b.u64(0x38);
            r.block_ptr(srv)?;
            let info_ok = r.block_ptr(info)?.is_some();
            let bytes = r.array_ptr(data1, count as u64 * stride)?;
            Ok((count, bytes.is_some() && info_ok))
        } else {
            let data1 = b.u64(0x10);
            let count = b.u32(0x18);
            let data2 = b.u64(0x20);
            let info = b.u64(0x30);
            let has_info = r.block_ptr(info)?.is_some();
            let d1 = r.block_ptr(data1)?.is_some();
            let d2 = r.block_ptr(data2)?.is_some();
            if (d1 || d2) && !has_info {
                return Err(FormatError::new(
                    "vertex buffer has vertex data but no vertex declaration",
                ));
            }
            Ok((count, d1 || d2))
        }
    }
}
