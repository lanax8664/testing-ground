//! VPAK v1 — Vita-ready pack format. Reader is zero-copy over &[u8].
//! Writer behind the implicit std environment of the bake tool.

pub mod assets; // c-135 (45-A) VAST v1: texture-only store (asset-bake)
pub mod store; // c-137 (45-A1) ASIX: shared mesh + texture store, 512 MiB shards (world format step 1)
pub mod placement; // c-327 R2 PLC1 per-cell asset placements

use std::fmt;

#[derive(Debug)]
pub enum PakError {
    Magic,
    Version(u32),
    Bounds(String),
    Align(String),
    Index(String),
    Other(String),
}

impl fmt::Display for PakError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PakError::Magic => write!(f, "bad magic"),
            PakError::Version(v) => write!(f, "bad version {v}"),
            PakError::Bounds(s) => write!(f, "bounds: {s}"),
            PakError::Align(s) => write!(f, "align: {s}"),
            PakError::Index(s) => write!(f, "index: {s}"),
            PakError::Other(s) => write!(f, "{s}"),
        }
    }
}
impl std::error::Error for PakError {}

pub fn f16_from_f32(v: f32) -> u16 {
    // IEEE 754 half-precision
    let bits = v.to_bits();
    let sign = (bits >> 16) & 0x8000;
    let exp = ((bits >> 23) & 0xff) as i32;
    let mant = bits & 0x7fffff;
    if exp == 255 {
        return (sign | 0x7c00 | (if mant != 0 { 0x200 } else { 0 })) as u16;
    }
    let exp16 = exp - 127 + 15;
    if exp16 >= 31 {
        return (sign | 0x7c00) as u16; // inf
    }
    if exp16 <= 0 {
        if exp16 < -10 {
            return sign as u16;
        }
        let m = (mant | 0x800000) >> (1 - exp16);
        return (sign | (m >> 13)) as u16;
    }
    (sign | ((exp16 as u32) << 10) | (mant >> 13)) as u16
}

pub fn f32_from_f16(h: u16) -> f32 {
    let sign = ((h & 0x8000) as u32) << 16;
    let exp = (h >> 10) & 0x1f;
    let mant = (h & 0x3ff) as u32;
    let bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            // subnormal
            let mut e = -14i32;
            let mut m = mant;
            while m & 0x400 == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x3ff;
            sign | (((e + 127) as u32) << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | 0x7f800000 | (mant << 13)
    } else {
        sign | (((exp as u32 + 127 - 15) << 23) | (mant << 13)) // +127 first: exp-15 underflowed in debug builds
    };
    f32::from_bits(bits)
}

#[derive(Debug, Clone, Copy)]
pub struct TextureEntry {
    pub fourcc: [u8; 4],
    pub width: u16,
    pub height: u16,
    pub mips: u16,
    pub data_off: u32,
    pub data_len: u32,
    pub name_hash: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct MaterialEntry {
    pub diffuse_tex: u32,
    pub glow_tex: u32,
    pub flags: u16,
    pub alpha_ref: u8,
}

#[derive(Debug, Clone, Copy)]
pub struct ChunkEntry {
    pub material: u32,
    pub first_index: u32,
    pub index_count: u32,
    pub first_vertex: u32,
    pub vertex_count: u32,
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
    pub quant_origin: [f32; 3],
    pub quant_scale: f32,
    // c-053 (format v2, round 18 design): index-only LOD + size class + far tier. v1 packs read with defaults.
    /// simplified range (LOD1) inside the pack index buffer; v1: = first_index / index_count
    pub lod1_first_index: u32,
    pub lod1_index_count: u32,
    /// 0 S, 1 M, 2 L, 3 XL, 255 = unclassed (always full detail)
    pub size_class: u8,
    /// bit 0 = far-tier geometry (the game's `_lod.nif`), bit 1 = XL near geometry with a far replacement
    pub flags: u8,
    /// building group shared by its near and far chunks; FAR_NONE = none
    pub far_group: u16,
    /// centre of the group (or the chunk) for atomic distance decisions
    pub group_center: [f32; 3],
}

pub const CLASS_NONE: u8 = 255;
pub const FAR_NONE: u16 = 0xFFFF;
pub const CHUNK_FAR: u8 = 1;
pub const CHUNK_XL_NEAR: u8 = 2;

#[derive(Debug, Clone, Copy)]
pub struct LightEntry {
    pub position: [f32; 3],
    pub radius: f32,
    pub color: [u8; 4],
    pub flags: u32,
    pub falloff: f32,
}

pub struct Pak<'a> {
    pub version: u32,
    pub flags: u32,
    pub textures: Vec<TextureEntry>,
    pub materials: Vec<MaterialEntry>,
    pub chunks: Vec<ChunkEntry>,
    pub lights: Vec<LightEntry>,
    pub vertices: &'a [u8],
    pub indices: &'a [u8],
    data: &'a [u8],
}

impl<'a> Pak<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Pak<'a>, PakError> {
        if bytes.len() < 64 {
            return Err(PakError::Bounds("header".into()));
        }
        if &bytes[0..4] != b"VPAK" {
            return Err(PakError::Magic);
        }
        let r = |o: usize| u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
        let version = r(4);
        if version != 1 && version != 2 {
            return Err(PakError::Version(version));
        }
        let chunk_stride = if version >= 2 { 96 } else { 64 }; // c-053
        let flags = r(8);
        let num_tex = r(12) as usize;
        let num_mat = r(16) as usize;
        let num_chunk = r(20) as usize;
        let num_light = r(24) as usize;
        let tex_off = r(28) as usize;
        let mat_off = r(32) as usize;
        let chunk_off = r(36) as usize;
        let light_off = r(40) as usize;
        let vert_off = r(44) as usize;
        let vert_len = r(48) as usize;
        let idx_off = r(52) as usize;
        let idx_len = r(56) as usize;
        let total = r(60) as usize;
        if total != bytes.len() {
            return Err(PakError::Bounds(format!(
                "total_len {total} != file {}",
                bytes.len()
            )));
        }

        let check_align = |off: usize, name: &str| -> Result<(), PakError> {
            if off % 16 != 0 {
                return Err(PakError::Align(format!("{name} off {off}")));
            }
            Ok(())
        };
        check_align(tex_off, "textures")?;
        check_align(mat_off, "materials")?;
        check_align(chunk_off, "chunks")?;
        check_align(light_off, "lights")?;
        check_align(vert_off, "vertices")?;
        check_align(idx_off, "indices")?;

        let mut textures = Vec::with_capacity(num_tex);
        for i in 0..num_tex {
            let o = tex_off + i * 32;
            if o + 32 > bytes.len() {
                return Err(PakError::Bounds("texture entry".into()));
            }
            let fourcc = [bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]];
            let width = u16::from_le_bytes([bytes[o + 4], bytes[o + 5]]);
            let height = u16::from_le_bytes([bytes[o + 6], bytes[o + 7]]);
            let mips = u16::from_le_bytes([bytes[o + 8], bytes[o + 9]]);
            let data_off = r(o + 12);
            let data_len = r(o + 16);
            let name_hash = u64::from_le_bytes([
                bytes[o + 20],
                bytes[o + 21],
                bytes[o + 22],
                bytes[o + 23],
                bytes[o + 24],
                bytes[o + 25],
                bytes[o + 26],
                bytes[o + 27],
            ]);
            if data_off as usize + data_len as usize > bytes.len() {
                return Err(PakError::Bounds(format!("tex {i} data")));
            }
            textures.push(TextureEntry {
                fourcc,
                width,
                height,
                mips,
                data_off,
                data_len,
                name_hash,
            });
        }

        let mut materials = Vec::with_capacity(num_mat);
        for i in 0..num_mat {
            let o = mat_off + i * 16;
            if o + 16 > bytes.len() {
                return Err(PakError::Bounds("material".into()));
            }
            let diffuse = r(o);
            let glow = r(o + 4);
            let flags = u16::from_le_bytes([bytes[o + 8], bytes[o + 9]]);
            let alpha_ref = bytes[o + 10];
            if diffuse != u32::MAX && diffuse as usize >= num_tex {
                return Err(PakError::Index(format!("mat {i} diffuse")));
            }
            if glow != u32::MAX && glow as usize >= num_tex {
                return Err(PakError::Index(format!("mat {i} glow")));
            }
            materials.push(MaterialEntry {
                diffuse_tex: diffuse,
                glow_tex: glow,
                flags,
                alpha_ref,
            });
        }

        let mut chunks = Vec::with_capacity(num_chunk);
        for i in 0..num_chunk {
            let o = chunk_off + i * chunk_stride;
            if o + chunk_stride > bytes.len() {
                return Err(PakError::Bounds("chunk".into()));
            }
            let material = r(o);
            let first_index = r(o + 4);
            let index_count = r(o + 8);
            let first_vertex = r(o + 12);
            let vertex_count = r(o + 16);
            let rf = |off: usize| {
                f32::from_bits(u32::from_le_bytes([
                    bytes[off],
                    bytes[off + 1],
                    bytes[off + 2],
                    bytes[off + 3],
                ]))
            };
            let aabb_min = [rf(o + 20), rf(o + 24), rf(o + 28)];
            let aabb_max = [rf(o + 32), rf(o + 36), rf(o + 40)];
            let quant_origin = [rf(o + 44), rf(o + 48), rf(o + 52)];
            let quant_scale = rf(o + 56);
            if material as usize >= num_mat {
                return Err(PakError::Index(format!("chunk {i} material")));
            }
            // index bounds
            let idx_end = (first_index as usize + index_count as usize) * 2;
            if idx_end > idx_len {
                return Err(PakError::Index(format!("chunk {i} indices")));
            }
            // verify each index < vertex_count
            let idx_base = idx_off + first_index as usize * 2;
            for j in 0..index_count as usize {
                let ii = u16::from_le_bytes([bytes[idx_base + j * 2], bytes[idx_base + j * 2 + 1]]);
                if ii as u32 >= vertex_count {
                    return Err(PakError::Index(format!(
                        "chunk {i} index {j} = {ii} >= {vertex_count}"
                    )));
                }
            }
            let vert_end = (first_vertex as usize + vertex_count as usize) * 16;
            if vert_end > vert_len {
                return Err(PakError::Index(format!("chunk {i} vertices")));
            }
            let (lod1_first_index, lod1_index_count, size_class, cflags, far_group, group_center) = if version >= 2 {
                (r(o + 60), r(o + 64), bytes[o + 68], bytes[o + 69], u16::from_le_bytes([bytes[o + 70], bytes[o + 71]]), [rf(o + 72), rf(o + 76), rf(o + 80)])
            } else {
                (first_index, index_count, CLASS_NONE, 0, FAR_NONE, [(aabb_min[0] + aabb_max[0]) * 0.5, (aabb_min[1] + aabb_max[1]) * 0.5, (aabb_min[2] + aabb_max[2]) * 0.5])
            };
            if (lod1_first_index as usize + lod1_index_count as usize) * 2 > idx_len {
                return Err(PakError::Index(format!("chunk {i} lod1 indices")));
            }
            chunks.push(ChunkEntry {
                material,
                first_index,
                index_count,
                first_vertex,
                vertex_count,
                aabb_min,
                aabb_max,
                quant_origin,
                quant_scale,
                lod1_first_index,
                lod1_index_count,
                size_class,
                flags: cflags,
                far_group,
                group_center,
            });
        }

        let mut lights = Vec::with_capacity(num_light);
        for i in 0..num_light {
            let o = light_off + i * 32;
            if o + 32 > bytes.len() {
                return Err(PakError::Bounds("light".into()));
            }
            let rf = |off: usize| {
                f32::from_bits(u32::from_le_bytes([
                    bytes[off],
                    bytes[off + 1],
                    bytes[off + 2],
                    bytes[off + 3],
                ]))
            };
            lights.push(LightEntry {
                position: [rf(o), rf(o + 4), rf(o + 8)],
                radius: rf(o + 12),
                color: [bytes[o + 16], bytes[o + 17], bytes[o + 18], bytes[o + 19]],
                flags: r(o + 20),
                falloff: rf(o + 24),
            });
        }

        if vert_off + vert_len > bytes.len() || idx_off + idx_len > bytes.len() {
            return Err(PakError::Bounds("vert/idx".into()));
        }

        Ok(Pak {
            version,
            flags,
            textures,
            materials,
            chunks,
            lights,
            vertices: &bytes[vert_off..vert_off + vert_len],
            indices: &bytes[idx_off..idx_off + idx_len],
            data: bytes,
        })
    }

    pub fn texture_data(&self, i: usize) -> Option<&'a [u8]> {
        let t = self.textures.get(i)?;
        let start = t.data_off as usize;
        let end = start + t.data_len as usize;
        self.data.get(start..end)
    }
}

// ---------- writer ----------

pub struct PakWriter {
    textures: Vec<(TextureEntry, Vec<u8>)>,
    materials: Vec<MaterialEntry>,
    chunks: Vec<ChunkEntry>,
    lights: Vec<LightEntry>,
    vertices: Vec<u8>,
    indices: Vec<u8>,
}

impl PakWriter {
    pub fn new() -> Self {
        Self {
            textures: Vec::new(),
            materials: Vec::new(),
            chunks: Vec::new(),
            lights: Vec::new(),
            vertices: Vec::new(),
            indices: Vec::new(),
        }
    }

    pub fn add_texture(
        &mut self,
        fourcc: [u8; 4],
        width: u16,
        height: u16,
        mips: u16,
        name_hash: u64,
        data: Vec<u8>,
    ) -> u32 {
        let id = self.textures.len() as u32;
        self.textures.push((
            TextureEntry {
                fourcc,
                width,
                height,
                mips,
                data_off: 0,
                data_len: data.len() as u32,
                name_hash,
            },
            data,
        ));
        id
    }

    pub fn add_material(&mut self, m: MaterialEntry) -> u32 {
        let id = self.materials.len() as u32;
        self.materials.push(m);
        id
    }

    pub fn add_chunk(&mut self, c: ChunkEntry) {
        self.chunks.push(c);
    }

    pub fn add_light(&mut self, l: LightEntry) {
        self.lights.push(l);
    }

    pub fn set_vertices(&mut self, v: Vec<u8>) {
        self.vertices = v;
    }
    pub fn set_indices(&mut self, i: Vec<u8>) {
        self.indices = i;
    }

    fn align16(buf: &mut Vec<u8>) {
        while buf.len() % 16 != 0 {
            buf.push(0);
        }
    }

    pub fn build(mut self) -> Vec<u8> {
        // sort chunks: opaque, alpha_test, alpha_blend; within class by material then first_vertex
        self.chunks.sort_by(|a, b| {
            let class = |m: &MaterialEntry| {
                if m.flags & 2 != 0 {
                    2 // blend
                } else if m.flags & 1 != 0 {
                    1 // test
                } else {
                    0
                }
            };
            let ca = class(&self.materials[a.material as usize]);
            let cb = class(&self.materials[b.material as usize]);
            ca.cmp(&cb)
                .then(a.material.cmp(&b.material))
                .then(a.first_vertex.cmp(&b.first_vertex))
        });

        let mut out = Vec::new();
        // placeholder header
        out.resize(64, 0);
        out[0..4].copy_from_slice(b"VPAK");
        out[4..8].copy_from_slice(&2u32.to_le_bytes()); // c-053: format v2 (96-byte chunk entries)

        Self::align16(&mut out);
        let tex_off = out.len() as u32;
        for (te, _) in &self.textures {
            let mut e = [0u8; 32];
            e[0..4].copy_from_slice(&te.fourcc);
            e[4..6].copy_from_slice(&te.width.to_le_bytes());
            e[6..8].copy_from_slice(&te.height.to_le_bytes());
            e[8..10].copy_from_slice(&te.mips.to_le_bytes());
            // data_off/len filled later
            e[20..28].copy_from_slice(&te.name_hash.to_le_bytes());
            out.extend_from_slice(&e);
        }

        Self::align16(&mut out);
        let mat_off = out.len() as u32;
        for m in &self.materials {
            let mut e = [0u8; 16];
            e[0..4].copy_from_slice(&m.diffuse_tex.to_le_bytes());
            e[4..8].copy_from_slice(&m.glow_tex.to_le_bytes());
            e[8..10].copy_from_slice(&m.flags.to_le_bytes());
            e[10] = m.alpha_ref;
            out.extend_from_slice(&e);
        }

        Self::align16(&mut out);
        let chunk_off = out.len() as u32;
        for c in &self.chunks {
            let mut e = [0u8; 96]; // c-053 v2
            e[0..4].copy_from_slice(&c.material.to_le_bytes());
            e[4..8].copy_from_slice(&c.first_index.to_le_bytes());
            e[8..12].copy_from_slice(&c.index_count.to_le_bytes());
            e[12..16].copy_from_slice(&c.first_vertex.to_le_bytes());
            e[16..20].copy_from_slice(&c.vertex_count.to_le_bytes());
            let w = |dst: &mut [u8], v: f32| dst.copy_from_slice(&v.to_bits().to_le_bytes());
            w(&mut e[20..24], c.aabb_min[0]);
            w(&mut e[24..28], c.aabb_min[1]);
            w(&mut e[28..32], c.aabb_min[2]);
            w(&mut e[32..36], c.aabb_max[0]);
            w(&mut e[36..40], c.aabb_max[1]);
            w(&mut e[40..44], c.aabb_max[2]);
            w(&mut e[44..48], c.quant_origin[0]);
            w(&mut e[48..52], c.quant_origin[1]);
            w(&mut e[52..56], c.quant_origin[2]);
            w(&mut e[56..60], c.quant_scale);
            e[60..64].copy_from_slice(&c.lod1_first_index.to_le_bytes());
            e[64..68].copy_from_slice(&c.lod1_index_count.to_le_bytes());
            e[68] = c.size_class;
            e[69] = c.flags;
            e[70..72].copy_from_slice(&c.far_group.to_le_bytes());
            w(&mut e[72..76], c.group_center[0]);
            w(&mut e[76..80], c.group_center[1]);
            w(&mut e[80..84], c.group_center[2]);
            out.extend_from_slice(&e);
        }

        Self::align16(&mut out);
        let light_off = out.len() as u32;
        for l in &self.lights {
            let mut e = [0u8; 32];
            let w = |dst: &mut [u8], v: f32| dst.copy_from_slice(&v.to_bits().to_le_bytes());
            w(&mut e[0..4], l.position[0]);
            w(&mut e[4..8], l.position[1]);
            w(&mut e[8..12], l.position[2]);
            w(&mut e[12..16], l.radius);
            e[16..20].copy_from_slice(&l.color);
            e[20..24].copy_from_slice(&l.flags.to_le_bytes());
            w(&mut e[24..28], l.falloff);
            out.extend_from_slice(&e);
        }

        // texture blobs
        let mut tex_data_offs = Vec::new();
        for (_, data) in &self.textures {
            Self::align16(&mut out);
            tex_data_offs.push(out.len() as u32);
            out.extend_from_slice(data);
        }
        // patch texture entries
        for (i, (te, _)) in self.textures.iter().enumerate() {
            let o = tex_off as usize + i * 32;
            out[o + 12..o + 16].copy_from_slice(&tex_data_offs[i].to_le_bytes());
            out[o + 16..o + 20].copy_from_slice(&te.data_len.to_le_bytes());
        }

        Self::align16(&mut out);
        let vert_off = out.len() as u32;
        out.extend_from_slice(&self.vertices);
        let vert_len = self.vertices.len() as u32;

        Self::align16(&mut out);
        let idx_off = out.len() as u32;
        out.extend_from_slice(&self.indices);
        let idx_len = self.indices.len() as u32;

        let total = out.len() as u32;

        // write header fields
        out[8..12].copy_from_slice(&0u32.to_le_bytes()); // flags
        out[12..16].copy_from_slice(&(self.textures.len() as u32).to_le_bytes());
        out[16..20].copy_from_slice(&(self.materials.len() as u32).to_le_bytes());
        out[20..24].copy_from_slice(&(self.chunks.len() as u32).to_le_bytes());
        out[24..28].copy_from_slice(&(self.lights.len() as u32).to_le_bytes());
        out[28..32].copy_from_slice(&tex_off.to_le_bytes());
        out[32..36].copy_from_slice(&mat_off.to_le_bytes());
        out[36..40].copy_from_slice(&chunk_off.to_le_bytes());
        out[40..44].copy_from_slice(&light_off.to_le_bytes());
        out[44..48].copy_from_slice(&vert_off.to_le_bytes());
        out[48..52].copy_from_slice(&vert_len.to_le_bytes());
        out[52..56].copy_from_slice(&idx_off.to_le_bytes());
        out[56..60].copy_from_slice(&idx_len.to_le_bytes());
        out[60..64].copy_from_slice(&total.to_le_bytes());

        out
    }
}

impl Default for PakWriter {
    fn default() -> Self {
        Self::new()
    }
}

pub fn fnv1a_hash(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

// c-053: format v2 round trip (LOD fields survive write → parse; LOD1 range validated against the index buffer)
#[cfg(test)]
mod tests_v2 {
    use super::*;
    #[test]
    fn chunk_lod_fields_round_trip() {
        let mut w = PakWriter::new();
        w.add_material(MaterialEntry { diffuse_tex: u32::MAX, glow_tex: u32::MAX, flags: 0, alpha_ref: 0 });
        // 3 triangles' worth of vertices (16 B each) and 12 indices: LOD0 = 0..9, LOD1 = 3..12
        w.set_vertices(vec![0u8; 9 * 16]);
        let idx: Vec<u8> = [0u16, 1, 2, 3, 4, 5, 6, 7, 8, 0, 1, 2].iter().flat_map(|i| i.to_le_bytes()).collect();
        w.set_indices(idx);
        w.add_chunk(ChunkEntry {
            material: 0, first_index: 0, index_count: 9, first_vertex: 0, vertex_count: 9,
            aabb_min: [0.0; 3], aabb_max: [1.0; 3], quant_origin: [0.0; 3], quant_scale: 1.0,
            lod1_first_index: 3, lod1_index_count: 9, size_class: 2, flags: CHUNK_XL_NEAR, far_group: 7,
            group_center: [1.5, -2.0, 3.25],
        });
        let bytes = w.build();
        let p = Pak::parse(&bytes).expect("parse v2");
        assert_eq!(p.version, 2);
        let c = p.chunks[0];
        assert_eq!((c.lod1_first_index, c.lod1_index_count, c.size_class, c.flags, c.far_group), (3, 9, 2, CHUNK_XL_NEAR, 7));
        assert_eq!(c.group_center, [1.5, -2.0, 3.25]);
    }
}
