//! ACT1: per-cell actor-instance geometry, separate from static VPAK chunks.
//!
//! ACT1 v2, little-endian:
//! - 40-byte header: magic/version/header size, actor/shape/vertex counts,
//!   then absolute offsets for actor, shape, vertex, and string-pool sections.
//! - 64-byte actor row: placed ACHR FormID, base NPC_ FormID, world position,
//!   source Euler rotation, shape span, and three (relative string offset, len)
//!   pairs for base EDID, display name, and skeleton path.
//! - 20-byte shape row: VPAK material index, first vertex, vertex count, and
//!   source NIF path (relative string-pool offset and byte length).
//! - 36-byte vertex row: local position (3*f32), local normal (3*f32), UV
//!   (2*f32), and baked initial-position RGBA (4*u8).
//! - Strings are UTF-8 bytes concatenated without terminators; offsets in actor
//!   rows are relative to the string pool. Shape vertices are expanded triangle
//!   lists, so each vertex count must be divisible by three.
//!
//! Material indices deliberately point into the same cell's VPAK material
//! table. The baker registers actor materials/textures there, but leaves actor
//! geometry out of VPAK chunks and collision generation.

const MAGIC: &[u8; 4] = b"ACT1";
const VERSION: u16 = 2;
const VERSION_V3: u16 = 3;
const HEADER_SIZE: usize = 40;
const ACTOR_SIZE: usize = 64;
const SHAPE_SIZE: usize = 20;
const VERTEX_SIZE: usize = 36;
const SKIN_MAGIC: &[u8; 4] = b"SKN3";
const SKIN_HEADER_SIZE: usize = 20;
const SKIN_SHAPE_SIZE: usize = 72;
const SKIN_BONE_SIZE: usize = 76;
const SKIN_INFLUENCE_SIZE: usize = 8;

#[derive(Clone, Debug)]
pub struct ActorVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
    pub color: [u8; 4],
}

#[derive(Clone, Debug)]
pub struct ActorShape {
    pub material_id: u32,
    pub source_path: String,
    pub vertices: Vec<ActorVertex>,
    pub skinning: Option<ActorSkinning>,
}

#[derive(Clone, Debug)]
pub struct ActorSkinning {
    pub root_parent_to_skin: [[f32; 4]; 4],
    pub bones: Vec<ActorSkinBone>,
    pub influences: Vec<ActorInfluence>,
}

#[derive(Clone, Debug)]
pub struct ActorSkinBone {
    pub skeleton_index: u32,
    pub name: String,
    pub inverse_bind: [[f32; 4]; 4],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActorInfluence {
    pub bone_indices: [u8; 4],
    pub weights: [u8; 4],
}

#[derive(Clone, Debug)]
pub struct ActorInstance {
    pub reference_form_id: u32,
    pub base_form_id: u32,
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub base_edid: String,
    pub name: String,
    pub skeleton_path: String,
    pub shapes: Vec<ActorShape>,
}

fn u32_len(value: usize, what: &str) -> Result<u32, String> {
    u32::try_from(value).map_err(|_| format!("ACT1 {what} exceeds u32"))
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_f32(out: &mut Vec<u8>, value: f32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn append_string(pool: &mut Vec<u8>, value: &str) -> Result<(u32, u32), String> {
    let offset = u32_len(pool.len(), "string offset")?;
    let len = u32_len(value.len(), "string length")?;
    pool.extend_from_slice(value.as_bytes());
    Ok((offset, len))
}

/// Keep the four strongest finite positive influences, then quantize their
/// normalized weights to 255 using largest-remainder allocation.
pub fn quantize_vertex_influences(raw: &[(usize, f32)]) -> Result<ActorInfluence, String> {
    let mut kept: Vec<(usize, f32)> = raw.iter().copied()
        .filter(|(_, weight)| weight.is_finite() && *weight > 0.0)
        .collect();
    kept.sort_by(|a, b| b.1.partial_cmp(&a.1)
        .unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.0.cmp(&b.0)));
    kept.truncate(4);
    let sum: f64 = kept.iter().map(|entry| f64::from(entry.1)).sum();
    if !sum.is_finite() || sum <= 0.0 { return Ok(ActorInfluence::default()); }
    let mut out = ActorInfluence::default();
    let mut fractions = Vec::with_capacity(kept.len());
    let mut assigned = 0u16;
    for (slot, (bone, weight)) in kept.iter().enumerate() {
        out.bone_indices[slot] = u8::try_from(*bone)
            .map_err(|_| "ACT1 skin bone index exceeds u8".to_string())?;
        let exact = (f64::from(*weight) / sum) * 255.0;
        let floor = exact.floor() as u16;
        out.weights[slot] = floor as u8;
        assigned += floor;
        fractions.push((slot, exact - floor as f64));
    }
    fractions.sort_by(|a, b| b.1.partial_cmp(&a.1)
        .unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.0.cmp(&b.0)));
    for (slot, _) in fractions.into_iter().take(255u16.saturating_sub(assigned) as usize) {
        out.weights[slot] = out.weights[slot].saturating_add(1);
    }
    Ok(out)
}

fn section_end(at: usize, count: usize, stride: usize) -> Option<usize> {
    at.checked_add(count.checked_mul(stride)?)
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn f32_at(bytes: &[u8], at: usize) -> Option<f32> {
    u32_at(bytes, at).map(f32::from_bits)
}

/// Encode one cell's actor instances. No game-specific data is synthesized:
/// every model vertex and transform originates in the ACHR/NPC_/NIF bake path.
fn encode_v2_legacy(actors: &[ActorInstance]) -> Result<Vec<u8>, String> {
    let mut shape_count = 0usize;
    let mut vertex_count = 0usize;
    for actor in actors {
        shape_count = shape_count
            .checked_add(actor.shapes.len())
            .ok_or_else(|| "ACT1 shape count overflow".to_string())?;
        for shape in &actor.shapes {
            if shape.vertices.len() % 3 != 0 {
                return Err(format!(
                    "ACT1 actor {:08X} has a non-triangle shape vertex count {}",
                    actor.reference_form_id,
                    shape.vertices.len()
                ));
            }
            vertex_count = vertex_count
                .checked_add(shape.vertices.len())
                .ok_or_else(|| "ACT1 vertex count overflow".to_string())?;
        }
    }

    let actor_count_u32 = u32_len(actors.len(), "actor count")?;
    let shape_count_u32 = u32_len(shape_count, "shape count")?;
    let vertex_count_u32 = u32_len(vertex_count, "vertex count")?;
    let actor_at = HEADER_SIZE;
    let shape_at = section_end(actor_at, actors.len(), ACTOR_SIZE)
        .ok_or_else(|| "ACT1 actor table size overflow".to_string())?;
    let vertex_at = section_end(shape_at, shape_count, SHAPE_SIZE)
        .ok_or_else(|| "ACT1 shape table size overflow".to_string())?;
    let strings_at = section_end(vertex_at, vertex_count, VERTEX_SIZE)
        .ok_or_else(|| "ACT1 vertex table size overflow".to_string())?;
    let actor_at_u32 = u32_len(actor_at, "actor offset")?;
    let shape_at_u32 = u32_len(shape_at, "shape offset")?;
    let vertex_at_u32 = u32_len(vertex_at, "vertex offset")?;
    let strings_at_u32 = u32_len(strings_at, "string offset")?;

    let mut actor_table = Vec::with_capacity(actors.len() * ACTOR_SIZE);
    let mut shape_table = Vec::with_capacity(shape_count * SHAPE_SIZE);
    let mut vertex_table = Vec::with_capacity(vertex_count * VERTEX_SIZE);
    let mut string_pool = Vec::new();
    let mut next_shape = 0u32;
    let mut next_vertex = 0u32;

    for actor in actors {
        let (edid_at, edid_len) = append_string(&mut string_pool, &actor.base_edid)?;
        let (name_at, name_len) = append_string(&mut string_pool, &actor.name)?;
        let (skeleton_at, skeleton_len) = append_string(&mut string_pool, &actor.skeleton_path)?;
        let actor_shape_count = u32_len(actor.shapes.len(), "actor shape count")?;

        push_u32(&mut actor_table, actor.reference_form_id);
        push_u32(&mut actor_table, actor.base_form_id);
        for value in actor.position { push_f32(&mut actor_table, value); }
        for value in actor.rotation { push_f32(&mut actor_table, value); }
        push_u32(&mut actor_table, next_shape);
        push_u32(&mut actor_table, actor_shape_count);
        push_u32(&mut actor_table, edid_at);
        push_u32(&mut actor_table, edid_len);
        push_u32(&mut actor_table, name_at);
        push_u32(&mut actor_table, name_len);
        push_u32(&mut actor_table, skeleton_at);
        push_u32(&mut actor_table, skeleton_len);
        for shape in &actor.shapes {
            let (source_at, source_len) = append_string(&mut string_pool, &shape.source_path)?;
            let shape_vertex_count = u32_len(shape.vertices.len(), "shape vertex count")?;
            push_u32(&mut shape_table, shape.material_id);
            push_u32(&mut shape_table, next_vertex);
            push_u32(&mut shape_table, shape_vertex_count);
            push_u32(&mut shape_table, source_at);
            push_u32(&mut shape_table, source_len);
            next_shape = next_shape
                .checked_add(1)
                .ok_or_else(|| "ACT1 shape index overflow".to_string())?;
            for vertex in &shape.vertices {
                for value in vertex.position { push_f32(&mut vertex_table, value); }
                for value in vertex.normal { push_f32(&mut vertex_table, value); }
                for value in vertex.uv { push_f32(&mut vertex_table, value); }
                vertex_table.extend_from_slice(&vertex.color);
            }
            next_vertex = next_vertex
                .checked_add(shape_vertex_count)
                .ok_or_else(|| "ACT1 vertex index overflow".to_string())?;
        }
    }

    let string_len_u32 = u32_len(string_pool.len(), "string pool length")?;
    let total_len = strings_at
        .checked_add(string_pool.len())
        .ok_or_else(|| "ACT1 total size overflow".to_string())?;
    u32_len(total_len, "file size")?;

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(MAGIC);
    push_u16(&mut out, VERSION);
    push_u16(&mut out, HEADER_SIZE as u16);
    push_u32(&mut out, actor_count_u32);
    push_u32(&mut out, shape_count_u32);
    push_u32(&mut out, vertex_count_u32);
    push_u32(&mut out, actor_at_u32);
    push_u32(&mut out, shape_at_u32);
    push_u32(&mut out, vertex_at_u32);
    push_u32(&mut out, strings_at_u32);
    push_u32(&mut out, string_len_u32);
    out.extend_from_slice(&actor_table);
    out.extend_from_slice(&shape_table);
    out.extend_from_slice(&vertex_table);
    out.extend_from_slice(&string_pool);
    if out.len() != total_len {
        return Err("ACT1 internal size mismatch".to_string());
    }
    Ok(out)
}

fn encode_skin_extension(actors: &[ActorInstance]) -> Result<Vec<u8>, String> {
    let shape_count: usize = actors.iter().map(|actor| actor.shapes.len()).sum();
    let vertex_count: usize = actors.iter().flat_map(|actor| &actor.shapes)
        .map(|shape| shape.vertices.len()).sum();
    let mut shape_rows = Vec::with_capacity(shape_count * SKIN_SHAPE_SIZE);
    let mut bone_rows = Vec::new();
    let mut influence_rows = Vec::with_capacity(vertex_count * SKIN_INFLUENCE_SIZE);
    let mut names = Vec::new();
    let identity = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
    let mut bone_count = 0usize;
    for actor in actors {
        for shape in &actor.shapes {
            let skin = shape.skinning.as_ref();
            let bones = skin.map(|value| value.bones.as_slice()).unwrap_or(&[]);
            let influences = skin.map(|value| value.influences.as_slice()).unwrap_or(&[]);
            if bones.len() > 256 {
                return Err("ACT1 skinned shape has more than 256 bones".to_string());
            }
            if skin.is_some() && influences.len() != shape.vertices.len() {
                return Err("ACT1 skin influence count differs from expanded vertex count".to_string());
            }
            let first_bone = u32_len(bone_count, "first skin bone")?;
            push_u32(&mut shape_rows, first_bone);
            push_u16(&mut shape_rows, u16::try_from(bones.len())
                .map_err(|_| "ACT1 shape bone count exceeds u16".to_string())?);
            push_u16(&mut shape_rows, 0);
            let root = skin.map(|value| value.root_parent_to_skin).unwrap_or(identity);
            for row in root {
                for value in row {
                    if !value.is_finite() { return Err("ACT1 non-finite root skin matrix".to_string()); }
                    push_f32(&mut shape_rows, value);
                }
            }
            for bone in bones {
                let (name_at, name_len) = append_string(&mut names, &bone.name)?;
                push_u32(&mut bone_rows, bone.skeleton_index);
                push_u32(&mut bone_rows, name_at);
                push_u32(&mut bone_rows, name_len);
                for row in bone.inverse_bind {
                    for value in row {
                        if !value.is_finite() { return Err("ACT1 non-finite inverse-bind matrix".to_string()); }
                        push_f32(&mut bone_rows, value);
                    }
                }
            }
            bone_count = bone_count.checked_add(bones.len())
                .ok_or_else(|| "ACT1 skin bone count overflow".to_string())?;
            for vertex_index in 0..shape.vertices.len() {
                let influence = influences.get(vertex_index).copied().unwrap_or_default();
                let sum: u16 = influence.weights.iter().map(|weight| *weight as u16).sum();
                if sum != 0 && sum != 255 {
                    return Err("ACT1 quantized skin weights must sum to 255".to_string());
                }
                for slot in 0..4 {
                    if influence.weights[slot] != 0 && influence.bone_indices[slot] as usize >= bones.len() {
                        return Err("ACT1 vertex influence references a missing local bone".to_string());
                    }
                }
                influence_rows.extend_from_slice(&influence.bone_indices);
                influence_rows.extend_from_slice(&influence.weights);
            }
        }
    }
    let mut out = Vec::with_capacity(SKIN_HEADER_SIZE + shape_rows.len() + bone_rows.len()
        + influence_rows.len() + names.len());
    out.extend_from_slice(SKIN_MAGIC);
    push_u32(&mut out, u32_len(shape_count, "skin shape count")?);
    push_u32(&mut out, u32_len(vertex_count, "skin vertex count")?);
    push_u32(&mut out, u32_len(bone_count, "skin bone count")?);
    push_u32(&mut out, u32_len(names.len(), "skin name pool length")?);
    out.extend_from_slice(&shape_rows);
    out.extend_from_slice(&bone_rows);
    out.extend_from_slice(&influence_rows);
    out.extend_from_slice(&names);
    u32_len(out.len(), "skin extension size")?;
    Ok(out)
}

/// ACT1 v3 keeps every v2 render row intact and appends the skinning extension.
pub fn encode(actors: &[ActorInstance]) -> Result<Vec<u8>, String> {
    let mut out = encode_v2_legacy(actors)?;
    out[4..6].copy_from_slice(&VERSION_V3.to_le_bytes());
    out.extend_from_slice(&encode_skin_extension(actors)?);
    u32_len(out.len(), "file size")?;
    Ok(out)
}

/// Borrowed validator/view. It performs no allocations and is also used by the
/// hand-built format tests; the Vita runtime can implement the same layout.
pub struct ActorFile<'a> {
    bytes: &'a [u8],
    version: u16,
    actor_count: usize,
    shape_count: usize,
    vertex_count: usize,
    actor_at: usize,
    shape_at: usize,
    vertex_at: usize,
    strings_at: usize,
    strings_len: usize,
    skin_shapes_at: usize,
    skin_bones_at: usize,
    skin_bone_count: usize,
    skin_influences_at: usize,
    skin_names_at: usize,
    skin_names_len: usize,
}

impl<'a> ActorFile<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        if bytes.len() < HEADER_SIZE { return Err("ACT1 header too short"); }
        if bytes.get(0..4) != Some(MAGIC.as_slice()) { return Err("bad ACT1 magic"); }
        let version = u16_at(bytes, 4).ok_or("ACT1 version missing")?;
        if version != VERSION && version != VERSION_V3 { return Err("unsupported ACT1 version"); }
        if u16_at(bytes, 6).map(usize::from) != Some(HEADER_SIZE) { return Err("bad ACT1 header size"); }
        let actor_count = u32_at(bytes, 8).ok_or("ACT1 missing actor count")? as usize;
        let shape_count = u32_at(bytes, 12).ok_or("ACT1 missing shape count")? as usize;
        let vertex_count = u32_at(bytes, 16).ok_or("ACT1 missing vertex count")? as usize;
        let actor_at = u32_at(bytes, 20).ok_or("ACT1 missing actor offset")? as usize;
        let shape_at = u32_at(bytes, 24).ok_or("ACT1 missing shape offset")? as usize;
        let vertex_at = u32_at(bytes, 28).ok_or("ACT1 missing vertex offset")? as usize;
        let strings_at = u32_at(bytes, 32).ok_or("ACT1 missing string offset")? as usize;
        let strings_len = u32_at(bytes, 36).ok_or("ACT1 missing string length")? as usize;

        let expected_shape_at = section_end(actor_at, actor_count, ACTOR_SIZE).ok_or("ACT1 actor table overflow")?;
        let expected_vertex_at = section_end(shape_at, shape_count, SHAPE_SIZE).ok_or("ACT1 shape table overflow")?;
        let expected_strings_at = section_end(vertex_at, vertex_count, VERTEX_SIZE).ok_or("ACT1 vertex table overflow")?;
        let expected_end = strings_at.checked_add(strings_len).ok_or("ACT1 string pool overflow")?;
        if actor_at != HEADER_SIZE || shape_at != expected_shape_at || vertex_at != expected_vertex_at || strings_at != expected_strings_at || expected_end > bytes.len() {
            return Err("ACT1 section offsets or file size are inconsistent");
        }
        let skin = if version == VERSION_V3 {
            parse_skin_extension(bytes, expected_end, shape_count, vertex_count)?
        } else {
            if expected_end != bytes.len() { return Err("ACT1 v2 has trailing bytes"); }
            SkinExtensionLayout::default()
        };
        let file = Self { bytes, version, actor_count, shape_count, vertex_count,
            actor_at, shape_at, vertex_at, strings_at, strings_len,
            skin_shapes_at: skin.shapes_at, skin_bones_at: skin.bones_at,
            skin_bone_count: skin.bone_count, skin_influences_at: skin.influences_at,
            skin_names_at: skin.names_at, skin_names_len: skin.names_len };
        for i in 0..actor_count {
            let row = actor_at + i * ACTOR_SIZE;
            let first_shape = u32_at(bytes, row + 32).ok_or("ACT1 actor missing first shape")? as usize;
            let actor_shapes = u32_at(bytes, row + 36).ok_or("ACT1 actor missing shape count")? as usize;
            if first_shape.checked_add(actor_shapes).filter(|end| *end <= shape_count).is_none() {
                return Err("ACT1 actor shape span is out of bounds");
            }
            for (off_at, len_at) in [(row + 40, row + 44), (row + 48, row + 52), (row + 56, row + 60)] {
                let offset = u32_at(bytes, off_at).ok_or("ACT1 actor missing string offset")? as usize;
                let len = u32_at(bytes, len_at).ok_or("ACT1 actor missing string length")? as usize;
                let start = strings_at.checked_add(offset).ok_or("ACT1 string offset overflow")?;
                let end = start.checked_add(len).ok_or("ACT1 string span overflow")?;
                if offset.checked_add(len).filter(|v| *v <= strings_len).is_none() || std::str::from_utf8(bytes.get(start..end).ok_or("ACT1 string span out of bounds")?).is_err() {
                    return Err("ACT1 actor string is invalid");
                }
            }
        }
        for i in 0..shape_count {
            let row = shape_at + i * SHAPE_SIZE;
            let first_vertex = u32_at(bytes, row + 4).ok_or("ACT1 shape missing first vertex")? as usize;
            let shape_vertices = u32_at(bytes, row + 8).ok_or("ACT1 shape missing vertex count")? as usize;
            if shape_vertices % 3 != 0 || first_vertex.checked_add(shape_vertices).filter(|end| *end <= vertex_count).is_none() {
                return Err("ACT1 shape vertex span is invalid");
            }
            if file.shape_source_path(i).is_none() {
                return Err("ACT1 shape source path is invalid");
            }
        }
        Ok(file)
    }

    pub fn counts(&self) -> (usize, usize, usize) {
        (self.actor_count, self.shape_count, self.vertex_count)
    }

    pub fn actor_form_ids(&self, index: usize) -> Option<(u32, u32)> {
        if index >= self.actor_count { return None; }
        let row = self.actor_at + index * ACTOR_SIZE;
        Some((u32_at(self.bytes, row)?, u32_at(self.bytes, row + 4)?))
    }

    pub fn actor_strings(&self, index: usize) -> Option<(&'a str, &'a str, &'a str)> {
        if index >= self.actor_count { return None; }
        let row = self.actor_at + index * ACTOR_SIZE;
        let get = |off_at: usize, len_at: usize| -> Option<&'a str> {
            let offset = u32_at(self.bytes, off_at)? as usize;
            let len = u32_at(self.bytes, len_at)? as usize;
            let start = self.strings_at.checked_add(offset)?;
            std::str::from_utf8(self.bytes.get(start..start.checked_add(len)?)?).ok()
        };
        Some((get(row + 40, row + 44)?, get(row + 48, row + 52)?, get(row + 56, row + 60)?))
    }

    pub fn shape(&self, index: usize) -> Option<(u32, u32, u32)> {
        if index >= self.shape_count { return None; }
        let row = self.shape_at + index * SHAPE_SIZE;
        Some((u32_at(self.bytes, row)?, u32_at(self.bytes, row + 4)?, u32_at(self.bytes, row + 8)?))
    }
    pub fn shape_source_path(&self, index: usize) -> Option<&'a str> {
        if index >= self.shape_count { return None; }
        let row = self.shape_at + index * SHAPE_SIZE;
        let offset = u32_at(self.bytes, row + 12)? as usize;
        let len = u32_at(self.bytes, row + 16)? as usize;
        if offset.checked_add(len)? > self.strings_len { return None; }
        let start = self.strings_at.checked_add(offset)?;
        std::str::from_utf8(self.bytes.get(start..start.checked_add(len)?)?).ok()
    }
    pub fn version(&self) -> u16 { self.version }
    pub fn shape_skinning(&self, index: usize) -> Option<(usize, usize, [[f32; 4]; 4])> {
        if self.version != VERSION_V3 || index >= self.shape_count { return None; }
        let row = self.skin_shapes_at.checked_add(index.checked_mul(SKIN_SHAPE_SIZE)?)?;
        let first = u32_at(self.bytes, row)? as usize;
        let count = u16_at(self.bytes, row + 4)? as usize;
        let mut matrix = [[0.0f32; 4]; 4];
        for r in 0..4 { for c in 0..4 {
            matrix[r][c] = f32_at(self.bytes, row + 8 + (r * 4 + c) * 4)?;
        }}
        Some((first, count, matrix))
    }
    pub fn skin_bone(&self, index: usize) -> Option<(u32, &'a str, [[f32; 4]; 4])> {
        if self.version != VERSION_V3 || index >= self.skin_bone_count { return None; }
        let row = self.skin_bones_at.checked_add(index.checked_mul(SKIN_BONE_SIZE)?)?;
        let skeleton_index = u32_at(self.bytes, row)?;
        let offset = u32_at(self.bytes, row + 4)? as usize;
        let len = u32_at(self.bytes, row + 8)? as usize;
        if offset.checked_add(len)? > self.skin_names_len { return None; }
        let start = self.skin_names_at.checked_add(offset)?;
        let name = std::str::from_utf8(self.bytes.get(start..start.checked_add(len)?)?).ok()?;
        let mut matrix = [[0.0f32; 4]; 4];
        for r in 0..4 { for c in 0..4 {
            matrix[r][c] = f32_at(self.bytes, row + 12 + (r * 4 + c) * 4)?;
        }}
        Some((skeleton_index, name, matrix))
    }
    pub fn vertex_influence(&self, index: usize) -> Option<ActorInfluence> {
        if self.version != VERSION_V3 || index >= self.vertex_count { return None; }
        let row = self.skin_influences_at.checked_add(index.checked_mul(SKIN_INFLUENCE_SIZE)?)?;
        Some(ActorInfluence {
            bone_indices: self.bytes.get(row..row + 4)?.try_into().ok()?,
            weights: self.bytes.get(row + 4..row + 8)?.try_into().ok()?,
        })
    }
    pub fn vertex(&self, index: usize) -> Option<ActorVertex> {
        if index >= self.vertex_count { return None; }
        let row = self.vertex_at + index * VERTEX_SIZE;
        Some(ActorVertex {
            position: [f32_at(self.bytes, row)?, f32_at(self.bytes, row + 4)?, f32_at(self.bytes, row + 8)?],
            normal: [f32_at(self.bytes, row + 12)?, f32_at(self.bytes, row + 16)?, f32_at(self.bytes, row + 20)?],
            uv: [f32_at(self.bytes, row + 24)?, f32_at(self.bytes, row + 28)?],
            color: self.bytes.get(row + 32..row + 36)?.try_into().ok()?,
        })
    }
}

#[derive(Clone, Copy, Default)]
struct SkinExtensionLayout {
    shapes_at: usize,
    bones_at: usize,
    bone_count: usize,
    influences_at: usize,
    names_at: usize,
    names_len: usize,
}

fn parse_skin_extension(
    bytes: &[u8], at: usize, shape_count: usize, vertex_count: usize,
) -> Result<SkinExtensionLayout, &'static str> {
    let header_end = at.checked_add(SKIN_HEADER_SIZE).ok_or("ACT1 skin header overflow")?;
    if bytes.get(at..at + 4) != Some(SKIN_MAGIC.as_slice()) {
        return Err("ACT1 v3 skin extension magic is missing");
    }
    if u32_at(bytes, at + 4).map(|v| v as usize) != Some(shape_count)
        || u32_at(bytes, at + 8).map(|v| v as usize) != Some(vertex_count) {
        return Err("ACT1 skin extension counts differ from the base tables");
    }
    let bone_count = u32_at(bytes, at + 12).ok_or("ACT1 skin bone count missing")? as usize;
    let names_len = u32_at(bytes, at + 16).ok_or("ACT1 skin name length missing")? as usize;
    let shapes_at = header_end;
    let bones_at = section_end(shapes_at, shape_count, SKIN_SHAPE_SIZE)
        .ok_or("ACT1 skin shape table overflow")?;
    let influences_at = section_end(bones_at, bone_count, SKIN_BONE_SIZE)
        .ok_or("ACT1 skin bone table overflow")?;
    let names_at = section_end(influences_at, vertex_count, SKIN_INFLUENCE_SIZE)
        .ok_or("ACT1 skin influence table overflow")?;
    let end = names_at.checked_add(names_len).ok_or("ACT1 skin name pool overflow")?;
    if end != bytes.len() { return Err("ACT1 skin extension length is inconsistent"); }
    let layout = SkinExtensionLayout { shapes_at, bones_at, bone_count,
        influences_at, names_at, names_len };
    for shape_index in 0..shape_count {
        let row = shapes_at + shape_index * SKIN_SHAPE_SIZE;
        let first = u32_at(bytes, row).ok_or("ACT1 skin shape first bone missing")? as usize;
        let count = u16_at(bytes, row + 4).ok_or("ACT1 skin shape bone count missing")? as usize;
        if count > 256 || first.checked_add(count).filter(|end| *end <= bone_count).is_none() {
            return Err("ACT1 skin shape bone span is invalid");
        }
        for n in 0..16 {
            if !f32_at(bytes, row + 8 + n * 4).ok_or("ACT1 root skin matrix truncated")?.is_finite() {
                return Err("ACT1 root skin matrix is not finite");
            }
        }
    }
    for bone_index in 0..bone_count {
        let row = bones_at + bone_index * SKIN_BONE_SIZE;
        let offset = u32_at(bytes, row + 4).ok_or("ACT1 skin bone name offset missing")? as usize;
        let len = u32_at(bytes, row + 8).ok_or("ACT1 skin bone name length missing")? as usize;
        let start = names_at.checked_add(offset).ok_or("ACT1 skin bone name offset overflow")?;
        let end = start.checked_add(len).ok_or("ACT1 skin bone name span overflow")?;
        if offset.checked_add(len).filter(|v| *v <= names_len).is_none()
            || std::str::from_utf8(bytes.get(start..end).ok_or("ACT1 skin bone name out of bounds")?).is_err() {
            return Err("ACT1 skin bone name is invalid");
        }
        for n in 0..16 {
            if !f32_at(bytes, row + 12 + n * 4).ok_or("ACT1 inverse-bind matrix truncated")?.is_finite() {
                return Err("ACT1 inverse-bind matrix is not finite");
            }
        }
    }
    Ok(layout)
}
#[cfg(test)]
mod tests {
    use super::*;

    fn put_u16(bytes: &mut [u8], at: usize, value: u16) { bytes[at..at + 2].copy_from_slice(&value.to_le_bytes()); }
    fn put_u32(bytes: &mut [u8], at: usize, value: u32) { bytes[at..at + 4].copy_from_slice(&value.to_le_bytes()); }
    fn put_f32(bytes: &mut [u8], at: usize, value: f32) { put_u32(bytes, at, value.to_bits()); }
    fn hand_built_actor_file() -> Vec<u8> {
        let mut strings = b"DocMitchellDoc Mitchellcharacters\\_male\\skeleton.nif".to_vec();
        let actor_strings_len = strings.len();
        let source_path = b"characters\\head\\mouthhuman.nif";
        let source_path_at = strings.len() as u32;
        strings.extend_from_slice(source_path);
        let actor_at = HEADER_SIZE;
        let shape_at = actor_at + ACTOR_SIZE;
        let vertex_at = shape_at + SHAPE_SIZE;
        let strings_at = vertex_at + 3 * VERTEX_SIZE;
        let mut bytes = vec![0u8; strings_at + strings.len()];
        bytes[0..4].copy_from_slice(MAGIC);
        put_u16(&mut bytes, 4, VERSION);
        put_u16(&mut bytes, 6, HEADER_SIZE as u16);
        put_u32(&mut bytes, 8, 1);
        put_u32(&mut bytes, 12, 1);
        put_u32(&mut bytes, 16, 3);
        put_u32(&mut bytes, 20, actor_at as u32);
        put_u32(&mut bytes, 24, shape_at as u32);
        put_u32(&mut bytes, 28, vertex_at as u32);
        put_u32(&mut bytes, 32, strings_at as u32);
        put_u32(&mut bytes, 36, strings.len() as u32);

        put_u32(&mut bytes, actor_at, 0x000A_1234);
        put_u32(&mut bytes, actor_at + 4, 0x0001_2345);
        for (i, v) in [1.0, 2.0, 3.0, 0.1, 0.2, 0.3].iter().enumerate() {
            put_f32(&mut bytes, actor_at + 8 + i * 4, *v);
        }
        put_u32(&mut bytes, actor_at + 32, 0);
        put_u32(&mut bytes, actor_at + 36, 1);
        put_u32(&mut bytes, actor_at + 40, 0);
        put_u32(&mut bytes, actor_at + 44, 11);
        put_u32(&mut bytes, actor_at + 48, 11);
        put_u32(&mut bytes, actor_at + 52, 12);
        put_u32(&mut bytes, actor_at + 56, 23);
        put_u32(&mut bytes, actor_at + 60, (actor_strings_len - 23) as u32);
        put_u32(&mut bytes, shape_at, 7);
        put_u32(&mut bytes, shape_at + 4, 0);
        put_u32(&mut bytes, shape_at + 8, 3);
        put_u32(&mut bytes, shape_at + 12, source_path_at);
        put_u32(&mut bytes, shape_at + 16, source_path.len() as u32);
        for i in 0..3 {
            let row = vertex_at + i * VERTEX_SIZE;
            put_f32(&mut bytes, row, i as f32);
            put_f32(&mut bytes, row + 4, 1.0);
            put_f32(&mut bytes, row + 8, 2.0);
            put_f32(&mut bytes, row + 12, 0.0);
            put_f32(&mut bytes, row + 16, 0.0);
            put_f32(&mut bytes, row + 20, 1.0);
            put_f32(&mut bytes, row + 24, i as f32 * 0.5);
            put_f32(&mut bytes, row + 28, 1.0);
            bytes[row + 32..row + 36].copy_from_slice(&[200, 190, 180, 255]);
        }
        bytes[strings_at..].copy_from_slice(&strings);
        bytes
    }

    #[test]
    fn parses_hand_built_actor_instance_with_identity_and_mesh() {
        let bytes = hand_built_actor_file();
        let file = ActorFile::parse(&bytes).unwrap();
        assert_eq!(file.counts(), (1, 1, 3));
        assert_eq!(file.actor_form_ids(0), Some((0x000A_1234, 0x0001_2345)));
        assert_eq!(file.actor_strings(0), Some(("DocMitchell", "Doc Mitchell", "characters\\_male\\skeleton.nif")));
        assert_eq!(file.shape(0), Some((7, 0, 3)));
        assert_eq!(file.shape_source_path(0), Some("characters\\head\\mouthhuman.nif"));
        let first = file.vertex(0).unwrap();
        assert_eq!(first.position, [0.0, 1.0, 2.0]);
        assert_eq!(first.normal, [0.0, 0.0, 1.0]);
        assert_eq!(first.uv, [0.0, 1.0]);
        assert_eq!(first.color, [200, 190, 180, 255]);
    }

    #[test]
    fn act1_v3_round_trips_one_skinned_shape_and_keeps_v2_readable() {
        let identity = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
        let actor = ActorInstance {
            reference_form_id: 0x000A_1234, base_form_id: 0x0001_2345,
            position: [1.0, 2.0, 3.0], rotation: [0.1, 0.2, 0.3],
            base_edid: "TestNpc".to_string(), name: "Test NPC".to_string(),
            skeleton_path: "characters\\_male\\skeleton.nif".to_string(),
            shapes: vec![ActorShape {
                material_id: 7, source_path: "characters\\body\\test.nif".to_string(),
                vertices: vec![
                    ActorVertex { position: [0.0, 0.0, 0.0], normal: [0.0, 0.0, 1.0], uv: [0.0, 0.0], color: [255; 4] },
                    ActorVertex { position: [1.0, 0.0, 0.0], normal: [0.0, 0.0, 1.0], uv: [1.0, 0.0], color: [255; 4] },
                    ActorVertex { position: [0.0, 1.0, 0.0], normal: [0.0, 0.0, 1.0], uv: [0.0, 1.0], color: [255; 4] },
                ],
                skinning: Some(ActorSkinning {
                    root_parent_to_skin: identity,
                    bones: vec![ActorSkinBone { skeleton_index: 17, name: "Bip01 Spine".to_string(), inverse_bind: identity }],
                    influences: vec![ActorInfluence { bone_indices: [0; 4], weights: [255, 0, 0, 0] }; 3],
                }),
            }],
        };
        let bytes = encode(&[actor]).unwrap();
        assert_eq!(u16_at(&bytes, 4), Some(VERSION_V3));
        let file = ActorFile::parse(&bytes).unwrap();
        assert_eq!(file.version(), VERSION_V3);
        let (first_bone, bone_count, root) = file.shape_skinning(0).unwrap();
        assert_eq!((first_bone, bone_count), (0, 1));
        assert_eq!(root, identity);
        let (skeleton_index, name, inverse_bind) = file.skin_bone(0).unwrap();
        assert_eq!(skeleton_index, 17);
        assert_eq!(name, "Bip01 Spine");
        assert_eq!(inverse_bind, identity);
        assert_eq!(file.vertex_influence(2).unwrap().weights, [255, 0, 0, 0]);
        assert_eq!(file.vertex(2).unwrap().position, [0.0, 1.0, 0.0]);

        let legacy = hand_built_actor_file();
        assert_eq!(u16_at(&legacy, 4), Some(VERSION));
        assert_eq!(ActorFile::parse(&legacy).unwrap().version(), VERSION);
    }

    #[test]
    fn encodes_empty_actor_file_and_round_trips_one_triangle() {
        let empty = encode(&[]).unwrap();
        assert_eq!(ActorFile::parse(&empty).unwrap().counts(), (0, 0, 0));
        let actor = ActorInstance {
            reference_form_id: 1,
            base_form_id: 2,
            position: [1.0, 2.0, 3.0],
            rotation: [0.0, 0.0, 0.0],
            base_edid: "TestNpc".to_string(),
            name: "Test NPC".to_string(),
            skeleton_path: "characters\\_male\\skeleton.nif".to_string(),
            shapes: vec![ActorShape {
                material_id: 4,
                skinning: None,
                source_path: "characters\\head\\mouthhuman.nif".to_string(),
                vertices: (0..3).map(|i| ActorVertex {
                    position: [i as f32, 0.0, 0.0],
                    normal: [0.0, 0.0, 1.0],
                    uv: [0.0, 0.0],
                    color: [255; 4],
                }).collect(),
            }],
        };
        let bytes = encode(&[actor]).unwrap();
        let file = ActorFile::parse(&bytes).unwrap();
        assert_eq!(file.counts(), (1, 1, 3));
        assert_eq!(file.shape_source_path(0), Some("characters\\head\\mouthhuman.nif"));
    }
}
