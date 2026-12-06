//! ACT1 actor instances plus allocation-free package-driven movement.
//!
//! Requires the Part 1 `PackageTable::details` and
//! `PackageTable::active_package_for_ref` API and the Part 2 ACT1 v1 sidecar.
//! This step intentionally supports only reference-backed package selectors
//! and the Near Current / Near Editor Location PLDT selectors. Unresolved
//! linked-reference, object-type, and cell-marker selectors leave the actor
//! stationary instead of fabricating a destination.

use cells::{Cell, Gl, GpuChunk};
use game::conditions::World;
use game::host::{COMBAT_REASON_PLAYER_ASSAULT, OP_IS_IN_COMBAT};
use game::anm::AnimFile;
use game::nav::NavMesh;
use game::world::WorldCommandLedger;
use game::packages::{
    current_package, sandbox_idle_marker_target, GameTime, IdleMarkerTable, PackageActor,
    PackageDetails, PackageLocation, PackageRef, PackageTable, PACKAGE_REEVALUATION_SECONDS,
};
use crate::skinning::{self, Mat4, SkinBone};
use core::fmt::Write;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

const ACT1_MAGIC: &[u8; 4] = b"ACT1";
const ACT1_VERSION_V2: u16 = 2;
const ACT1_VERSION: u16 = 3;
const ACT1_VERSION_V4: u16 = 4;
const ACT1_HEADER: usize = 40;
const ACT1_ACTOR_STRIDE: usize = 64;
const ACT1_SHAPE_STRIDE: usize = 20;
const ACT1_VERTEX_STRIDE: usize = 36;
const ACT1_SKIN_MAGIC: &[u8; 4] = b"SKN3";
const ACT1_SKIN_HEADER: usize = 20;
const ACT1_SKIN_SHAPE_STRIDE: usize = 72;
const ACT1_SKIN_BONE_STRIDE: usize = 76;
const ACT1_SKIN_INFLUENCE_STRIDE: usize = 8;
const ACT1_SKELETON_MAGIC: &[u8; 4] = b"SKN4";
const ACT1_SKELETON_HEADER: usize = 20;
const ACT1_SKELETON_ACTOR_STRIDE: usize = 12;
const ACT1_SKELETON_BONE_STRIDE: usize = 68;
const ACT1_BIND_VERTEX_STRIDE: usize = 24;
const MAX_PATH: usize = crate::nav::MAX_PATH;
const PLAYER_REF_ID: u32 = 0x0000_0014;
const DIALOGUE_ACTIVATE_DISTANCE: f32 = 150.0;
const DIALOGUE_PACKAGE_TYPE: u8 = 15;
// FNV PACK enum: 0=Conversation, 1=Say To; verify against shipped records.
const PKDD_TYPE_CONVERSATION: u32 = 0;
const TALK_HEIGHT: f32 = 90.0;
const MAX_TALK_BIND_DISTANCE2: f32 = 160.0 * 160.0;
const PACKAGE_FLAG_NO_WANDERING: u16 = 0x0020;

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
fn checked_end(at: usize, count: usize, stride: usize) -> Option<usize> {
    at.checked_add(count.checked_mul(stride)?)
}
fn read_string<'a>(
    bytes: &'a [u8],
    strings_at: usize,
    strings_len: usize,
    offset: u32,
    len: u32,
) -> Option<&'a str> {
    let off = offset as usize;
    let len = len as usize;
    if off.checked_add(len)? > strings_len {
        return None;
    }
    let start = strings_at.checked_add(off)?;
    std::str::from_utf8(bytes.get(start..start.checked_add(len)?)?).ok()
}

struct ActorFile<'a> {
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
    skeleton_actors_at: usize,
    skeleton_bones_at: usize,
    skeleton_bone_count: usize,
    bind_vertices_at: usize,
    skeleton_names_at: usize,
    skeleton_names_len: usize,
}
#[derive(Clone, Copy)]
struct ActorRow<'a> {
    reference_form_id: u32,
    base_form_id: u32,
    position: [f32; 3],
    rotation: [f32; 3],
    first_shape: usize,
    shape_count: usize,
    base_edid: &'a str,
    name: &'a str,
    skeleton_path: &'a str,
}
#[derive(Clone, Copy)]
struct ShapeRow<'a> {
    material_id: u32,
    first_vertex: usize,
    vertex_count: usize,
    source_path: &'a str,
}
#[derive(Clone, Copy, Default)]
struct SkinLayout {
    shapes_at: usize, bones_at: usize, bone_count: usize,
    influences_at: usize, names_at: usize, names_len: usize, end: usize,
}
fn parse_act1_skin(bytes: &[u8], at: usize, shapes: usize, vertices: usize)
    -> Result<SkinLayout, &'static str> {
    let header_end = at.checked_add(ACT1_SKIN_HEADER).ok_or("ACT1 skin header overflow")?;
    if bytes.get(at..at + 4) != Some(ACT1_SKIN_MAGIC.as_slice()) { return Err("ACT1 v3 skin magic missing"); }
    if u32_at(bytes, at + 4).map(|v| v as usize) != Some(shapes)
        || u32_at(bytes, at + 8).map(|v| v as usize) != Some(vertices) {
        return Err("ACT1 v3 skin table counts differ");
    }
    let bone_count = u32_at(bytes, at + 12).ok_or("ACT1 skin bone count missing")? as usize;
    let names_len = u32_at(bytes, at + 16).ok_or("ACT1 skin names length missing")? as usize;
    let shapes_at = header_end;
    let bones_at = checked_end(shapes_at, shapes, ACT1_SKIN_SHAPE_STRIDE).ok_or("ACT1 skin shape table overflow")?;
    let influences_at = checked_end(bones_at, bone_count, ACT1_SKIN_BONE_STRIDE).ok_or("ACT1 skin bone table overflow")?;
    let names_at = checked_end(influences_at, vertices, ACT1_SKIN_INFLUENCE_STRIDE).ok_or("ACT1 skin influence table overflow")?;
    let end = names_at.checked_add(names_len).ok_or("ACT1 skin name pool overflow")?;
    if end > bytes.len() { return Err("ACT1 skin extension length mismatch"); }
    let layout = SkinLayout { shapes_at, bones_at, bone_count, influences_at, names_at, names_len, end };
    for si in 0..shapes {
        let row = shapes_at + si * ACT1_SKIN_SHAPE_STRIDE;
        let first = u32_at(bytes, row).ok_or("ACT1 skin first bone missing")? as usize;
        let count = u16_at(bytes, row + 4).ok_or("ACT1 skin bone count missing")? as usize;
        if count > 256 || first.checked_add(count).filter(|end| *end <= bone_count).is_none() {
            return Err("ACT1 skin shape bone span invalid");
        }
        for n in 0..16 {
            if !f32_at(bytes, row + 8 + n * 4).ok_or("ACT1 root skin matrix truncated")?.is_finite() {
                return Err("ACT1 root skin matrix non-finite");
            }
        }
    }
    for bi in 0..bone_count {
        let row = bones_at + bi * ACT1_SKIN_BONE_STRIDE;
        let offset = u32_at(bytes, row + 4).ok_or("ACT1 bone name offset missing")? as usize;
        let len = u32_at(bytes, row + 8).ok_or("ACT1 bone name length missing")? as usize;
        if offset.checked_add(len).filter(|end| *end <= names_len).is_none() {
            return Err("ACT1 bone name span invalid");
        }
        let start = names_at.checked_add(offset).ok_or("ACT1 bone name offset overflow")?;
        let end = start.checked_add(len).ok_or("ACT1 bone name end overflow")?;
        if std::str::from_utf8(bytes.get(start..end).ok_or("ACT1 bone name out of bounds")?).is_err() {
            return Err("ACT1 bone name invalid UTF-8");
        }
        for n in 0..16 {
            if !f32_at(bytes, row + 12 + n * 4).ok_or("ACT1 inverse-bind matrix truncated")?.is_finite() {
                return Err("ACT1 inverse-bind matrix non-finite");
            }
        }
    }
    Ok(layout)
}
#[derive(Clone, Copy, Default)]
struct SkeletonLayout {
    actors_at: usize, bones_at: usize, bone_count: usize,
    bind_vertices_at: usize, names_at: usize, names_len: usize,
}
fn parse_act1_skeleton(
    bytes: &[u8], at: usize, actors: usize, vertices: usize,
) -> Result<SkeletonLayout, &'static str> {
    let header_end = at.checked_add(ACT1_SKELETON_HEADER).ok_or("ACT1 v4 skeleton header overflow")?;
    if bytes.get(at..at + 4) != Some(ACT1_SKELETON_MAGIC.as_slice()) {
        return Err("ACT1 v4 skeleton magic missing");
    }
    if u32_at(bytes, at + 4).map(|value| value as usize) != Some(actors)
        || u32_at(bytes, at + 8).map(|value| value as usize) != Some(vertices) {
        return Err("ACT1 v4 skeleton counts differ from base tables");
    }
    let bone_count = u32_at(bytes, at + 12).ok_or("ACT1 v4 bone count missing")? as usize;
    let names_len = u32_at(bytes, at + 16).ok_or("ACT1 v4 name length missing")? as usize;
    let actors_at = header_end;
    let bones_at = checked_end(actors_at, actors, ACT1_SKELETON_ACTOR_STRIDE)
        .ok_or("ACT1 v4 actor table overflow")?;
    let bind_vertices_at = checked_end(bones_at, bone_count, ACT1_SKELETON_BONE_STRIDE)
        .ok_or("ACT1 v4 bone table overflow")?;
    let names_at = checked_end(bind_vertices_at, vertices, ACT1_BIND_VERTEX_STRIDE)
        .ok_or("ACT1 v4 bind vertex table overflow")?;
    let end = names_at.checked_add(names_len).ok_or("ACT1 v4 name pool overflow")?;
    if end != bytes.len() { return Err("ACT1 v4 skeleton extension length mismatch"); }
    let layout = SkeletonLayout { actors_at, bones_at, bone_count, bind_vertices_at, names_at, names_len };
    for actor in 0..actors {
        let row = actors_at + actor * ACT1_SKELETON_ACTOR_STRIDE;
        let first = u32_at(bytes, row).ok_or("ACT1 v4 first bone missing")? as usize;
        let count = u32_at(bytes, row + 4).ok_or("ACT1 v4 actor bone count missing")? as usize;
        let animation_count = u32_at(bytes, row + 8).ok_or("ACT1 v4 ANM1 bone count missing")? as usize;
        if animation_count > count || first.checked_add(count).filter(|value| *value <= bone_count).is_none() {
            return Err("ACT1 v4 actor bone span invalid");
        }
        for local in 0..count {
            let bone = bones_at + (first + local) * ACT1_SKELETON_BONE_STRIDE;
            let parent = u32_at(bytes, bone + 4).ok_or("ACT1 v4 parent index missing")?;
            if parent != u32::MAX && parent as usize >= count {
                return Err("ACT1 v4 parent index outside actor skeleton");
            }
            let name_offset = u32_at(bytes, bone + 8).ok_or("ACT1 v4 name offset missing")?;
            let name_len = u32_at(bytes, bone + 12).ok_or("ACT1 v4 name length missing")?;
            if read_string(bytes, names_at, names_len, name_offset, name_len).is_none() {
                return Err("ACT1 v4 bone name invalid");
            }
            for n in 0..13 {
                if !f32_at(bytes, bone + 16 + n * 4).ok_or("ACT1 v4 bind transform truncated")?.is_finite() {
                    return Err("ACT1 v4 bind transform non-finite");
                }
            }
        }
    }
    for vertex in 0..vertices {
        let row = bind_vertices_at + vertex * ACT1_BIND_VERTEX_STRIDE;
        for n in 0..6 {
            if !f32_at(bytes, row + n * 4).ok_or("ACT1 v4 bind vertex truncated")?.is_finite() {
                return Err("ACT1 v4 bind vertex non-finite");
            }
        }
    }
    Ok(layout)
}
impl<'a> ActorFile<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        if bytes.len() < ACT1_HEADER {
            return Err("ACT1 header truncated");
        }
        if bytes.get(0..4) != Some(ACT1_MAGIC.as_slice()) {
            return Err("bad ACT1 magic");
        }
        let version = u16_at(bytes, 4).ok_or("ACT1 version missing")?;
        if version != ACT1_VERSION_V2 && version != ACT1_VERSION && version != ACT1_VERSION_V4 {
            return Err("unsupported ACT1 version");
        }
        if u16_at(bytes, 6).map(usize::from) != Some(ACT1_HEADER) {
            return Err("bad ACT1 header size");
        }
        let actor_count = u32_at(bytes, 8).ok_or("ACT1 actor count missing")? as usize;
        let shape_count = u32_at(bytes, 12).ok_or("ACT1 shape count missing")? as usize;
        let vertex_count = u32_at(bytes, 16).ok_or("ACT1 vertex count missing")? as usize;
        let actor_at = u32_at(bytes, 20).ok_or("ACT1 actor offset missing")? as usize;
        let shape_at = u32_at(bytes, 24).ok_or("ACT1 shape offset missing")? as usize;
        let vertex_at = u32_at(bytes, 28).ok_or("ACT1 vertex offset missing")? as usize;
        let strings_at = u32_at(bytes, 32).ok_or("ACT1 string offset missing")? as usize;
        let strings_len = u32_at(bytes, 36).ok_or("ACT1 string length missing")? as usize;
        let actor_end = checked_end(actor_at, actor_count, ACT1_ACTOR_STRIDE)
            .ok_or("ACT1 actor table size overflow")?;
        let shape_end = checked_end(shape_at, shape_count, ACT1_SHAPE_STRIDE)
            .ok_or("ACT1 shape table size overflow")?;
        let vertex_end = checked_end(vertex_at, vertex_count, ACT1_VERTEX_STRIDE)
            .ok_or("ACT1 vertex table size overflow")?;
        let strings_end = strings_at.checked_add(strings_len).ok_or("ACT1 string pool overflow")?;
        if actor_at != ACT1_HEADER || shape_at != actor_end || vertex_at != shape_end
            || strings_at != vertex_end || strings_end > bytes.len()
        {
            return Err("ACT1 section offsets or file length are inconsistent");
        }
        let skin = if version >= ACT1_VERSION {
            parse_act1_skin(bytes, strings_end, shape_count, vertex_count)?
        } else {
            if strings_end != bytes.len() { return Err("ACT1 v2 has trailing bytes"); }
            SkinLayout::default()
        };
        if version == ACT1_VERSION && skin.end != bytes.len() {
            return Err("ACT1 v3 has trailing bytes");
        }
        let skeleton = if version == ACT1_VERSION_V4 {
            parse_act1_skeleton(bytes, skin.end, actor_count, vertex_count)?
        } else { SkeletonLayout::default() };
        let file = Self {
            bytes,
            version,
            actor_count,
            shape_count,
            vertex_count,
            actor_at,
            shape_at,
            vertex_at,
            strings_at,
            strings_len,
            skin_shapes_at: skin.shapes_at,
            skin_bones_at: skin.bones_at,
            skin_bone_count: skin.bone_count,
            skin_influences_at: skin.influences_at,
            skin_names_at: skin.names_at,
            skin_names_len: skin.names_len,
            skeleton_actors_at: skeleton.actors_at,
            skeleton_bones_at: skeleton.bones_at,
            skeleton_bone_count: skeleton.bone_count,
            bind_vertices_at: skeleton.bind_vertices_at,
            skeleton_names_at: skeleton.names_at,
            skeleton_names_len: skeleton.names_len,
        };
        for i in 0..actor_count {
            let row = file.actor(i).ok_or("ACT1 actor row or string span invalid")?;
            if row.first_shape.checked_add(row.shape_count).filter(|&n| n <= shape_count).is_none() {
                return Err("ACT1 actor shape span out of bounds");
            }
            if row.position.iter().chain(row.rotation.iter()).any(|v| !v.is_finite()) {
                return Err("ACT1 actor has non-finite transform");
            }
        }
        for i in 0..shape_count {
            let shape = file.shape(i).ok_or("ACT1 shape row truncated")?;
            if shape.first_vertex.checked_add(shape.vertex_count).filter(|&n| n <= vertex_count).is_none() {
                return Err("ACT1 shape vertex span out of bounds");
            }
            if shape.vertex_count % 3 != 0 {
                return Err("ACT1 shape vertex count is not triangular");
            }
            if shape.source_path.is_empty() {
                return Err("ACT1 shape source path is empty");
            }
        }
        Ok(file)
    }
    fn actor(&self, index: usize) -> Option<ActorRow<'a>> {
        if index >= self.actor_count { return None; }
        let at = self.actor_at.checked_add(index.checked_mul(ACT1_ACTOR_STRIDE)?)?;
        let position = [f32_at(self.bytes, at + 8)?, f32_at(self.bytes, at + 12)?, f32_at(self.bytes, at + 16)?];
        let rotation = [f32_at(self.bytes, at + 20)?, f32_at(self.bytes, at + 24)?, f32_at(self.bytes, at + 28)?];
        Some(ActorRow {
            reference_form_id: u32_at(self.bytes, at)?,
            base_form_id: u32_at(self.bytes, at + 4)?,
            position,
            rotation,
            first_shape: u32_at(self.bytes, at + 32)? as usize,
            shape_count: u32_at(self.bytes, at + 36)? as usize,
            base_edid: read_string(self.bytes, self.strings_at, self.strings_len, u32_at(self.bytes, at + 40)?, u32_at(self.bytes, at + 44)?)?,
            name: read_string(self.bytes, self.strings_at, self.strings_len, u32_at(self.bytes, at + 48)?, u32_at(self.bytes, at + 52)?)?,
            skeleton_path: read_string(self.bytes, self.strings_at, self.strings_len, u32_at(self.bytes, at + 56)?, u32_at(self.bytes, at + 60)?)?,
        })
    }
    fn shape(&self, index: usize) -> Option<ShapeRow<'a>> {
        if index >= self.shape_count { return None; }
        let at = self.shape_at.checked_add(index.checked_mul(ACT1_SHAPE_STRIDE)?)?;
        Some(ShapeRow {
            material_id: u32_at(self.bytes, at)?,
            first_vertex: u32_at(self.bytes, at + 4)? as usize,
            vertex_count: u32_at(self.bytes, at + 8)? as usize,
            source_path: read_string(self.bytes, self.strings_at, self.strings_len, u32_at(self.bytes, at + 12)?, u32_at(self.bytes, at + 16)?)?,
        })
    }
    fn skin_shape(&self, index: usize) -> Option<(usize, usize, Option<usize>, [[f32; 4]; 4])> {
        if self.version < ACT1_VERSION || index >= self.shape_count { return None; }
        let row = self.skin_shapes_at.checked_add(index.checked_mul(ACT1_SKIN_SHAPE_STRIDE)?)?;
        let first = u32_at(self.bytes, row)? as usize;
        let count = u16_at(self.bytes, row + 4)? as usize;
        let root_parent_pose_index = u16_at(self.bytes, row + 6)?.checked_sub(1).map(usize::from);
        let mut matrix = [[0.0f32; 4]; 4];
        for r in 0..4 { for c in 0..4 { matrix[r][c] = f32_at(self.bytes, row + 8 + (r * 4 + c) * 4)?; }}
        Some((first, count, root_parent_pose_index, matrix))
    }
    fn skin_bone(&self, index: usize) -> Option<(u32, &'a str, [[f32; 4]; 4])> {
        if self.version < ACT1_VERSION || index >= self.skin_bone_count { return None; }
        let row = self.skin_bones_at.checked_add(index.checked_mul(ACT1_SKIN_BONE_STRIDE)?)?;
        let skeleton_index = u32_at(self.bytes, row)?;
        let offset = u32_at(self.bytes, row + 4)? as usize;
        let len = u32_at(self.bytes, row + 8)? as usize;
        let name = read_string(self.bytes, self.skin_names_at, self.skin_names_len, offset as u32, len as u32)?;
        let mut matrix = [[0.0f32; 4]; 4];
        for r in 0..4 { for c in 0..4 { matrix[r][c] = f32_at(self.bytes, row + 12 + (r * 4 + c) * 4)?; }}
        Some((skeleton_index, name, matrix))
    }
    fn vertex_influence(&self, index: usize) -> Option<([u8; 4], [u8; 4])> {
        if self.version < ACT1_VERSION || index >= self.vertex_count { return None; }
        let row = self.skin_influences_at.checked_add(index.checked_mul(ACT1_SKIN_INFLUENCE_STRIDE)?)?;
        Some((self.bytes.get(row..row + 4)?.try_into().ok()?, self.bytes.get(row + 4..row + 8)?.try_into().ok()?))
    }
    fn vertex_bytes(&self, first: usize, count: usize) -> Option<&'a [u8]> {
        if first.checked_add(count)? > self.vertex_count { return None; }
        let start = self.vertex_at.checked_add(first.checked_mul(ACT1_VERTEX_STRIDE)?)?;
        let end = start.checked_add(count.checked_mul(ACT1_VERTEX_STRIDE)?)?;
        self.bytes.get(start..end)
    }
    fn skeleton_actor(&self, index: usize) -> Option<(usize, usize, usize)> {
        if self.version != ACT1_VERSION_V4 || index >= self.actor_count { return None; }
        let row = self.skeleton_actors_at.checked_add(index.checked_mul(ACT1_SKELETON_ACTOR_STRIDE)?)?;
        Some((u32_at(self.bytes, row)? as usize,
            u32_at(self.bytes, row + 4)? as usize,
            u32_at(self.bytes, row + 8)? as usize))
    }
    fn skeleton_bone(&self, index: usize) -> Option<(u32, Option<usize>, &'a str, [f32; 3], [[f32; 3]; 3], f32)> {
        if self.version != ACT1_VERSION_V4 || index >= self.skeleton_bone_count { return None; }
        let row = self.skeleton_bones_at.checked_add(index.checked_mul(ACT1_SKELETON_BONE_STRIDE)?)?;
        let skeleton_index = u32_at(self.bytes, row)?;
        let parent = u32_at(self.bytes, row + 4)?;
        let name = read_string(self.bytes, self.skeleton_names_at, self.skeleton_names_len,
            u32_at(self.bytes, row + 8)?, u32_at(self.bytes, row + 12)?)?;
        let mut translation = [0.0; 3];
        for i in 0..3 { translation[i] = f32_at(self.bytes, row + 16 + i * 4)?; }
        let mut rotation = [[0.0; 3]; 3];
        for r in 0..3 { for c in 0..3 {
            rotation[r][c] = f32_at(self.bytes, row + 28 + (r * 3 + c) * 4)?;
        }}
        let scale = f32_at(self.bytes, row + 64)?;
        Some((skeleton_index, if parent == u32::MAX { None } else { Some(parent as usize) }, name,
            translation, rotation, scale))
    }
    fn actor_skeleton(&self, actor: usize) -> Vec<ActorSkeletonBone> {
        let Some((first, count, _)) = self.skeleton_actor(actor) else { return Vec::new() };
        let mut out = Vec::with_capacity(count);
        for index in first..first + count {
            let Some((skeleton_index, parent_index, name, translation, rotation, scale)) = self.skeleton_bone(index) else {
                return Vec::new();
            };
            out.push(ActorSkeletonBone { skeleton_index, parent_index, name: name.to_string(),
                translation, rotation, scale });
        }
        out
    }
    fn animation_bone_count(&self, actor: usize) -> usize {
        self.skeleton_actor(actor).map(|span| span.2).unwrap_or(0)
    }
    fn bind_pose_vertices(&self, first: usize, count: usize) -> Option<Vec<ActorBindVertex>> {
        if first.checked_add(count)? > self.vertex_count { return None; }
        if self.version != ACT1_VERSION_V4 { return Some(Vec::new()); }
        let mut out = Vec::with_capacity(count);
        for index in first..first + count {
            let row = self.bind_vertices_at.checked_add(index.checked_mul(ACT1_BIND_VERTEX_STRIDE)?)?;
            let mut position = [0.0; 3];
            let mut normal = [0.0; 3];
            for i in 0..3 { position[i] = f32_at(self.bytes, row + i * 4)?; }
            for i in 0..3 { normal[i] = f32_at(self.bytes, row + 12 + i * 4)?; }
            out.push(ActorBindVertex { position, normal });
        }
        Some(out)
    }
    fn layout(&self) -> ActorFileLayout {
        ActorFileLayout {
            actor_count: self.actor_count, shape_count: self.shape_count,
            vertex_count: self.vertex_count, actor_at: self.actor_at,
            shape_at: self.shape_at, vertex_at: self.vertex_at,
            strings_at: self.strings_at, strings_len: self.strings_len,
            version: self.version, skin_shapes_at: self.skin_shapes_at,
            skin_bones_at: self.skin_bones_at, skin_bone_count: self.skin_bone_count,
            skin_influences_at: self.skin_influences_at,
            skin_names_at: self.skin_names_at, skin_names_len: self.skin_names_len,
            skeleton_actors_at: self.skeleton_actors_at,
            skeleton_bones_at: self.skeleton_bones_at, skeleton_bone_count: self.skeleton_bone_count,
            bind_vertices_at: self.bind_vertices_at,
            skeleton_names_at: self.skeleton_names_at, skeleton_names_len: self.skeleton_names_len,
        }
    }
}
#[derive(Clone, Copy)]
struct ActorFileLayout {
    actor_count: usize, shape_count: usize, vertex_count: usize,
    actor_at: usize, shape_at: usize, vertex_at: usize,
    strings_at: usize, strings_len: usize,
    version: u16, skin_shapes_at: usize, skin_bones_at: usize,
    skin_bone_count: usize, skin_influences_at: usize,
    skin_names_at: usize, skin_names_len: usize,
    skeleton_actors_at: usize, skeleton_bones_at: usize, skeleton_bone_count: usize,
    bind_vertices_at: usize, skeleton_names_at: usize, skeleton_names_len: usize,
}
impl ActorFileLayout {
    fn view<'a>(self, bytes: &'a [u8]) -> ActorFile<'a> {
        ActorFile {
            bytes, actor_count: self.actor_count, shape_count: self.shape_count,
            vertex_count: self.vertex_count, actor_at: self.actor_at,
            shape_at: self.shape_at, vertex_at: self.vertex_at,
            strings_at: self.strings_at, strings_len: self.strings_len,
            version: self.version, skin_shapes_at: self.skin_shapes_at,
            skin_bones_at: self.skin_bones_at, skin_bone_count: self.skin_bone_count,
            skin_influences_at: self.skin_influences_at,
            skin_names_at: self.skin_names_at, skin_names_len: self.skin_names_len,
            skeleton_actors_at: self.skeleton_actors_at,
            skeleton_bones_at: self.skeleton_bones_at, skeleton_bone_count: self.skeleton_bone_count,
            bind_vertices_at: self.bind_vertices_at,
            skeleton_names_at: self.skeleton_names_at, skeleton_names_len: self.skeleton_names_len,
        }
    }
}
/// c-269 (I4): set once by main after the skinned shader program linked.
static GPU_SKIN_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn set_gpu_skin_enabled(enabled: bool) {
    GPU_SKIN_ENABLED.store(enabled, std::sync::atomic::Ordering::Relaxed);
}
/// One palette-limited draw of a GPU-skinned mesh (contiguous vertices).
pub struct GpuSkinPartition {
    pub first_vertex: i32,
    pub vertex_count: i32,
    pub palette: Vec<crate::npc_gpu_skin::PaletteEntry>,
}
/// GPU skinning buffers: `chunk` draws the bind-pose VBO (24-byte layout) with
/// the mesh's sequential IBO; `bone_vbo` carries 4 palette indices + 4 weights.
pub struct GpuSkinMesh {
    pub chunk: GpuChunk,
    pub bone_vbo: u32,
    pub partitions: Vec<GpuSkinPartition>,
    pub palette_bones: usize,
}
fn chunk_with_vbo(base: &GpuChunk, vbo: u32) -> GpuChunk {
    GpuChunk {
        vbo,
        ibo: base.ibo,
        index_count: base.index_count,
        material: base.material,
        aabb_min: base.aabb_min,
        aabb_max: base.aabb_max,
        lod1_offset: base.lod1_offset,
        lod1_count: base.lod1_count,
        size_class: base.size_class,
        flags: base.flags,
        far_group: base.far_group,
        group_center: base.group_center,
        lod_state: std::cell::Cell::new(base.lod_state.get()),
    }
}
/// Build the GPU skin buffers for one skinned mesh, or `None` (CPU path) when
/// the shader is unavailable or a triangle needs more than the palette holds.
fn build_gpu_skin(
    gl: &mut dyn Gl,
    skin: &ActorMeshSkin,
    bind_pose_vertices: &[ActorBindVertex],
    raw_vertices: &[u8],
    base: &GpuChunk,
) -> Option<GpuSkinMesh> {
    use crate::npc_gpu_skin as g;
    if !GPU_SKIN_ENABLED.load(std::sync::atomic::Ordering::Relaxed) { return None; }
    let influences: Vec<g::SkinInfluence> = skin.influences.iter()
        .map(|influence| g::SkinInfluence { bone_indices: influence.bone_indices, weights: influence.weights })
        .collect();
    let partitions = g::partition_palettes(&influences, g::MAX_PALETTE_BONES);
    if partitions.is_empty() { return None; }
    let positions: Vec<[f32; 3]> = bind_pose_vertices.iter().map(|vertex| vertex.position).collect();
    let bind = g::pack_bind_vertices(&positions, raw_vertices)?;
    let bones = g::pack_bone_vertices(&influences, &partitions)?;
    let vbo = gl.gen_buffer();
    gl.buffer_data(false, vbo, &bind);
    let bone_vbo = gl.gen_buffer();
    gl.buffer_data(false, bone_vbo, &bones);
    let palette_bones = partitions.iter().map(|partition| partition.palette.len()).max().unwrap_or(0);
    Some(GpuSkinMesh {
        chunk: chunk_with_vbo(base, vbo),
        bone_vbo,
        partitions: partitions.into_iter().map(|partition| GpuSkinPartition {
            first_vertex: (partition.first_triangle * 3) as i32,
            vertex_count: (partition.triangle_count * 3) as i32,
            palette: partition.palette,
        }).collect(),
        palette_bones,
    })
}
fn delete_mesh_buffers(gl: &mut dyn Gl, mesh: &ActorMesh) {
    gl.delete_buffer(mesh.gpu.vbo);
    gl.delete_buffer(mesh.gpu.ibo);
    if let Some(gpu) = mesh.skin.as_ref().and_then(|skin| skin.gpu.as_ref()) {
        gl.delete_buffer(gpu.chunk.vbo);
        gl.delete_buffer(gpu.bone_vbo);
    }
}
pub struct ActorMesh {
    pub gpu: GpuChunk,
    pub source_path: String,
    pub bind_pose_vertices: Vec<ActorBindVertex>,
    skin: Option<ActorMeshSkin>,
    pub(super) bounds_logged: std::cell::Cell<bool>,
}
#[derive(Clone, Copy)]
struct SkinInfluence {
    bone_indices: [u8; 4],
    weights: [u8; 4],
}
struct ActorMeshSkin {
    bones: Vec<SkinBone>,
    matrices: Vec<Mat4>,
    influences: Vec<SkinInfluence>,
    root_parent_pose_index: Option<usize>,
    root_parent_to_skin: Mat4,
    // 24-byte render vertices followed by one 12-byte normal per vertex.
    // The existing renderer keeps its 24-byte stride; the tail is reserved
    // for the skinned normals and uploaded with the same VBO update.
    buffer: Vec<u8>,
    baked_buffer: Vec<u8>,
    ready: bool,
    dirty: std::cell::Cell<bool>,
    last_pose_hash: u64,
    pose_hash_valid: bool,
    last_update_seconds: f32,
    skinned: bool,
    // c-269 (I4): GPU skinning buffers; `gpu_ready` once `matrices` hold a pose.
    gpu: Option<GpuSkinMesh>,
    gpu_ready: bool,
}
impl ActorMesh {
    /// c-269 (I4): GPU-skinned draw data (buffers + the posed skin matrices),
    /// or `None` to draw the CPU/baked VBO.
    pub fn gpu_skin(&self) -> Option<(&GpuSkinMesh, &[Mat4])> {
        let skin = self.skin.as_ref()?;
        let gpu = skin.gpu.as_ref()?;
        skin.gpu_ready.then_some((gpu, skin.matrices.as_slice()))
    }
    pub fn skin_upload_bytes(&self) -> Option<&[u8]> {
        let skin = self.skin.as_ref()?;
        if skin.ready && skin.dirty.replace(false) {
            Some(skin.buffer.as_slice())
        } else {
            None
        }
    }
}
#[derive(Clone, Debug)]
pub struct ActorBindVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
}
pub use crate::skinning::ActorSkeletonBone;
pub struct ActorState {
    pub reference_form_id: u32,
    pub base_form_id: u32,
    pub owner_cell: String,
    pub base_edid: String,
    pub display_name: String,
    pub skeleton_path: String,
    pub position: [f32; 3],
    pub initial_position: [f32; 3],
    pub initial_rotation: [f32; 3],
    /// Current Euler angles; only Z is changed while walking.
    pub rotation: [f32; 3],
    pub meshes: Vec<ActorMesh>,
    pub skeleton_bones: Vec<ActorSkeletonBone>,
    pub animation_bone_count: usize,
    pub dead: bool,
    animation_row: Option<usize>,
    pose_matrices: Vec<Mat4>,
    path: [[f32; 3]; MAX_PATH],
    path_len: usize,
    path_at: usize,
    walk_speed: f32,
    turn_rate_degrees: f32,
    active_package: u32,
    package_type: u8,
    repath_timer: f32,
    pause_timer: f32,
    sandbox_start_done: bool,
    path_to_sandbox_start: bool,
    path_to_sandbox_marker: bool,
    sandbox_marker_ref: Option<u32>,
    sandbox_marker_yaw: f32,
    rng: u32,
    talk_bound: bool,
    logged_choice: bool,
    logged_default: bool,
    forced_dialogue_topic: Option<u32>,
    dialogue_request: Option<DialogueStartRequest>,
    dialogue_started: bool,
    skin_check_reported: bool,
    skin_frame_us: u64,
    /// c-361: furniture ref this actor sits/lies on (0 = none).
    seated_on: u32,
    /// c-367: ANM1 clip kind playing (0 idle, 1 sit, 2 walk, 4 sleep).
    clip_kind: u8,
    /// c-368: time base of the playing clip (NaN = starts at the next pose), getting-on clip time left, loop after it.
    clip_start: f32,
    enter_left: f32,
    loop_after: u8,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DialogueStartRequest {
    pub speaker_ref: u32,
    pub package_form_id: u32,
    pub topic_form_id: u32,
}
impl ActorState {
    pub fn model_matrix(&self) -> [f32; 16] {
        // Match fnv-bake's default --euler xyz: Rx(-x) * Ry(-y) * Rz(-z).
        let (x, y, z) = (-self.rotation[0], -self.rotation[1], -self.rotation[2]);
        let (cx, sx) = (x.cos(), x.sin());
        let (cy, sy) = (y.cos(), y.sin());
        let (cz, sz) = (z.cos(), z.sin());
        let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
        let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
        let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
        let mul = |a: [[f32; 3]; 3], b: [[f32; 3]; 3]| {
            let mut out = [[0.0f32; 3]; 3];
            for r in 0..3 { for c in 0..3 {
                out[r][c] = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
            }}
            out
        };
        let r = mul(mul(rx, ry), rz);
        let mut m = [0.0f32; 16];
        for row in 0..3 { for col in 0..3 { m[col * 4 + row] = r[row][col]; }}
        m[15] = 1.0;
        m[12] = self.position[0];
        m[13] = self.position[1];
        m[14] = self.position[2];
        m
    }
}
fn transform_bounds(model: &[f32; 16], min: [f32; 3], max: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let mut out_min = [f32::INFINITY; 3];
    let mut out_max = [f32::NEG_INFINITY; 3];
    for mask in 0..8 {
        let p = [
            if mask & 1 == 0 { min[0] } else { max[0] },
            if mask & 2 == 0 { min[1] } else { max[1] },
            if mask & 4 == 0 { min[2] } else { max[2] },
        ];
        let q = [
            model[0] * p[0] + model[4] * p[1] + model[8] * p[2] + model[12],
            model[1] * p[0] + model[5] * p[1] + model[9] * p[2] + model[13],
            model[2] * p[0] + model[6] * p[1] + model[10] * p[2] + model[14],
        ];
        for axis in 0..3 {
            out_min[axis] = out_min[axis].min(q[axis]);
            out_max[axis] = out_max[axis].max(q[axis]);
        }
    }
    (out_min, out_max)
}
// CPU skinning core (W5 part 1). Matrices are row-major and multiply column
// vectors, matching the ACT1 v3 matrix rows read by ActorFile::skin_shape.
type SkinMatrix = [[f32; 4]; 4];
const ACT1_MAX_SKIN_BONES: usize = 256;

#[derive(Clone, Copy, Debug)]
struct SkinLocalPose {
    translation: [f32; 3],
    // ANM1 stores the quaternion in w, x, y, z order.
    rotation: [f32; 4],
    scale: f32,
}

impl SkinLocalPose {
    const fn identity() -> Self {
        Self {
            translation: [0.0; 3],
            rotation: [1.0, 0.0, 0.0, 0.0],
            scale: 1.0,
        }
    }
}

fn skin_pose_from_quantized(value: game::anm::QuantizedTransform) -> SkinLocalPose {
    SkinLocalPose {
        translation: [
            value.translation[0] as f32 * 0.01,
            value.translation[1] as f32 * 0.01,
            value.translation[2] as f32 * 0.01,
        ],
        rotation: [
            value.rotation[0] as f32 / 32767.0,
            value.rotation[1] as f32 / 32767.0,
            value.rotation[2] as f32 / 32767.0,
            value.rotation[3] as f32 / 32767.0,
        ],
        scale: value.scale as f32 / 4096.0,
    }
}

fn skin_matrix_identity() -> SkinMatrix {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn skin_matrix_mul(a: &SkinMatrix, b: &SkinMatrix) -> SkinMatrix {
    let mut out = [[0.0f32; 4]; 4];
    for row in 0..4 {
        for col in 0..4 {
            out[row][col] = a[row][0] * b[0][col]
                + a[row][1] * b[1][col]
                + a[row][2] * b[2][col]
                + a[row][3] * b[3][col];
        }
    }
    out
}

fn skin_local_matrix(pose: SkinLocalPose) -> SkinMatrix {
    let mut q = pose.rotation;
    let q_len_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if q_len_sq.is_finite() && q_len_sq > 1.0e-12 {
        let inv_len = 1.0 / q_len_sq.sqrt();
        for component in &mut q { *component *= inv_len; }
    } else {
        q = [1.0, 0.0, 0.0, 0.0];
    }
    let (w, x, y, z) = (q[0], q[1], q[2], q[3]);
    let s = pose.scale;
    let mut out = skin_matrix_identity();
    out[0][0] = (1.0 - 2.0 * (y * y + z * z)) * s;
    out[0][1] = (2.0 * (x * y - z * w)) * s;
    out[0][2] = (2.0 * (x * z + y * w)) * s;
    out[1][0] = (2.0 * (x * y + z * w)) * s;
    out[1][1] = (1.0 - 2.0 * (x * x + z * z)) * s;
    out[1][2] = (2.0 * (y * z - x * w)) * s;
    out[2][0] = (2.0 * (x * z - y * w)) * s;
    out[2][1] = (2.0 * (y * z + x * w)) * s;
    out[2][2] = (1.0 - 2.0 * (x * x + y * y)) * s;
    out[0][3] = pose.translation[0];
    out[1][3] = pose.translation[1];
    out[2][3] = pose.translation[2];
    out
}

// `parents[i]` is -1 for a root, otherwise a local bone index. This mapping
// must come from the source NIF hierarchy; ACT1 v3 does not encode it yet.
// CPU budget per NPC/frame: O(B + 4V), with three 4x4 multiplies per bone and
// at most four weighted point/normal transforms per vertex; no heap allocation.
fn build_bone_skin_matrices(
    poses: &[SkinLocalPose],
    parents: &[i16],
    inverse_bind: &[SkinMatrix],
    root_parent_to_skin: &SkinMatrix,
    out: &mut [SkinMatrix],
) -> bool {
    let count = poses.len();
    if count > ACT1_MAX_SKIN_BONES
        || parents.len() != count
        || inverse_bind.len() != count
        || out.len() != count
    {
        return false;
    }

    // Resolve parent chains iteratively: bounded stack use, cycle detection,
    // and each local-to-world matrix is computed once per update.
    let mut state = [0u8; ACT1_MAX_SKIN_BONES]; // 0=unseen, 1=visiting, 2=done
    let mut chain = [0usize; ACT1_MAX_SKIN_BONES];
    for start in 0..count {
        let mut current = start;
        let mut depth = 0usize;
        loop {
            if state[current] == 2 { break; }
            if state[current] == 1 { return false; }
            state[current] = 1;
            chain[depth] = current;
            depth += 1;

            let parent = parents[current];
            if parent == -1 { break; }
            if parent < 0 || parent as usize >= count { return false; }
            current = parent as usize;
        }

        while depth != 0 {
            depth -= 1;
            let bone = chain[depth];
            let local = skin_local_matrix(poses[bone]);
            let parent = parents[bone];
            out[bone] = if parent == -1 {
                local
            } else {
                skin_matrix_mul(&out[parent as usize], &local)
            };
            state[bone] = 2;
        }
    }

    // Gamebryo skin transform: root-parent-to-skin * bone-to-root-parent
    // * skin-to-bone (the ACT1 inverse-bind matrix).
    for bone in 0..count {
        let world_then_bind = skin_matrix_mul(&out[bone], &inverse_bind[bone]);
        out[bone] = skin_matrix_mul(root_parent_to_skin, &world_then_bind);
    }
    true
}

fn skin_matrix_point(matrix: &SkinMatrix, point: [f32; 3]) -> [f32; 3] {
    [
        matrix[0][0] * point[0] + matrix[0][1] * point[1]
            + matrix[0][2] * point[2] + matrix[0][3],
        matrix[1][0] * point[0] + matrix[1][1] * point[1]
            + matrix[1][2] * point[2] + matrix[1][3],
        matrix[2][0] * point[0] + matrix[2][1] * point[1]
            + matrix[2][2] * point[2] + matrix[2][3],
    ]
}

// Normals use the inverse transpose of the matrix's 3x3 linear part.
fn skin_matrix_normal(matrix: &SkinMatrix, normal: [f32; 3]) -> Option<[f32; 3]> {
    let (a, b, c) = (matrix[0][0], matrix[0][1], matrix[0][2]);
    let (d, e, f) = (matrix[1][0], matrix[1][1], matrix[1][2]);
    let (g, h, i) = (matrix[2][0], matrix[2][1], matrix[2][2]);
    let c00 = e * i - f * h;
    let c01 = f * g - d * i;
    let c02 = d * h - e * g;
    let c10 = c * h - b * i;
    let c11 = a * i - c * g;
    let c12 = b * g - a * h;
    let c20 = b * f - c * e;
    let c21 = c * d - a * f;
    let c22 = a * e - b * d;
    let determinant = a * c00 + b * c01 + c * c02;
    if !determinant.is_finite() || determinant.abs() < 1.0e-12 { return None; }
    let inv_det = 1.0 / determinant;
    Some([
        (c00 * normal[0] + c01 * normal[1] + c02 * normal[2]) * inv_det,
        (c10 * normal[0] + c11 * normal[1] + c12 * normal[2]) * inv_det,
        (c20 * normal[0] + c21 * normal[1] + c22 * normal[2]) * inv_det,
    ])
}

fn skin_normalize(normal: [f32; 3]) -> [f32; 3] {
    let length_sq = normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2];
    if length_sq.is_finite() && length_sq > 1.0e-20 {
        let inv_len = 1.0 / length_sq.sqrt();
        [normal[0] * inv_len, normal[1] * inv_len, normal[2] * inv_len]
    } else {
        normal
    }
}

fn skin_vertex(
    position: [f32; 3],
    normal: [f32; 3],
    bone_indices: [u8; 4],
    weights: [u8; 4],
    matrices: &[SkinMatrix],
) -> Option<([f32; 3], [f32; 3])> {
    let mut total_weight = 0u32;
    let mut out_position = [0.0f32; 3];
    let mut out_normal = [0.0f32; 3];
    for slot in 0..4 {
        let weight = weights[slot];
        if weight == 0 { continue; }
        let matrix = matrices.get(bone_indices[slot] as usize)?;
        let point = skin_matrix_point(matrix, position);
        let transformed_normal = skin_matrix_normal(matrix, normal)?;
        let weight_f = weight as f32;
        for axis in 0..3 {
            out_position[axis] += point[axis] * weight_f;
            out_normal[axis] += transformed_normal[axis] * weight_f;
        }
        total_weight += weight as u32;
    }
    if total_weight == 0 {
        return Some((position, skin_normalize(normal)));
    }
    let inv_weight = 1.0 / total_weight as f32;
    for axis in 0..3 { out_position[axis] *= inv_weight; }
    for axis in 0..3 { out_normal[axis] *= inv_weight; }
    Some((out_position, skin_normalize(out_normal)))
}

pub(super) fn log_act1_mesh_draw(actor: &ActorState, mesh_index: usize, mesh: &ActorMesh, model: &[f32; 16]) {
    let (draw_min, draw_max) = transform_bounds(model, mesh.gpu.aabb_min, mesh.gpu.aabb_max);
    super::log_line(&format!(
        "ACT1-DRAW ref={:08X} base={:08X} mesh={mesh_index} source={} per_mesh=identity actor_model={model:?} stored_bounds={:?}..{:?} drawn_actor_world_bounds={draw_min:?}..{draw_max:?}",
        actor.reference_form_id, actor.base_form_id, mesh.source_path, mesh.gpu.aabb_min, mesh.gpu.aabb_max,
    ));
}
struct StackLog {
    bytes: [u8; 256],
    len: usize,
}
impl StackLog {
    fn new() -> Self { Self { bytes: [0; 256], len: 0 } }
    fn as_str(&self) -> &str { std::str::from_utf8(&self.bytes[..self.len]).unwrap_or("") }
}
impl core::fmt::Write for StackLog {
    fn write_str(&mut self, value: &str) -> core::fmt::Result {
        let room = self.bytes.len().saturating_sub(self.len);
        let mut count = room.min(value.len());
        while !value.is_char_boundary(count) { count -= 1; }
        self.bytes[self.len..self.len + count].copy_from_slice(&value.as_bytes()[..count]);
        self.len += count;
        Ok(())
    }
}
fn log_default_choice(ref_id: u32, edid: &str) {
    let mut line = StackLog::new();
    let _ = write!(&mut line, "npc {ref_id:08X} {edid}: default/no active package, path=0");
    super::log_line(line.as_str());
}
fn log_package_choice(ref_id: u32, edid: &str, package_id: u32, package_type: u8, path_len: usize) {
    let mut line = StackLog::new();
    let _ = write!(&mut line, "npc {ref_id:08X} {edid}: package {package_id:08X} type={package_type} path={path_len} waypoints");
    super::log_line(line.as_str());
}
fn log_dialogue_trigger(ref_id: u32, edid: &str, package_id: u32, topic_id: u32, path_len: usize) {
    let mut line = StackLog::new();
    let _ = write!(&mut line,
        "npc {ref_id:08X} {edid}: dialogue package={package_id:08X} topic={topic_id:08X} path={path_len} waypoints");
    super::log_line(line.as_str());
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ActorCombatState {
    reference_form_id: u32,
    target_ref_id: u32,
    player_assault: bool,
}
const MAX_ACTOR_COMBAT_STATES: usize = 128;
pub struct ActorSet {
    pub(super) actors: Vec<ActorState>,
    combat_states: Vec<ActorCombatState>,
    loaded_cells: Vec<String>,
    pending: Vec<PendingActorCell>,
    animation_sidecars: Vec<AnimCellSidecar>,
    idle_marker_sidecars: Vec<IdleMarkerCellSidecar>,
    package_eval_timer: f32,
    sandbox_duration_base: f32,
    sandbox_idle_marker_multiplier: f32,
    sandbox_duration_range: f32,
    last_nav_us: u64,
    last_package_us: u64,
    skin_budget_fallback: bool,
    /// c-276: ACT1 bytes per loaded cell (memory guard, ACTOR_BYTES_BUDGET).
    cell_actor_bytes: Vec<(String, usize)>,
    /// c-361: furniture of the loaded cells (pick `.furn` rows) and furniture-state changes for scripts.
    furniture: Vec<crate::pick::Activator>,
    pub furniture_events: Vec<(u32, game::host::FurnitureState)>,
    furniture_key: (usize, u32, u32),
}
/// c-276: until ACT1 shares body/outfit meshes between actors (each actor carries
/// its own, ~2 MB), cap resident actor data so dense cities (Freeside 0,0 = 21 NPCs,
/// 41 MB) cannot exhaust the 160 MiB heap. Cells over the cap load without actors.
const ACTOR_BYTES_BUDGET: usize = 48 << 20;
struct PendingActorCell {
    cell_name: String,
    bytes: Vec<u8>,
    layout: ActorFileLayout,
    actor_at: usize,
    shape_at: usize,
    vertex_at: usize,
    material_count: usize,
    skin_baked_bytes: usize,
}
const MAX_ACTOR_UPLOAD_VERTICES: usize = 65_532;
struct AnimCellSidecar {
    cell_name: String,
    bytes: Vec<u8>,
}
struct IdleMarkerCellSidecar {
    cell_name: String,
    bytes: Vec<u8>,
}
fn load_animation_sidecar(data_dir: &str, cell_name: &str) -> Option<Vec<u8>> {
    let path = cells::cell_dir(data_dir, &cell_name).join(format!("{cell_name}.anm1"));
    let bytes = match cells::read_file(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            super::log_line(&format!("animation {} unavailable: {error}", path.display()));
            return None;
        }
    };
    if let Err(error) = AnimFile::parse(&bytes) {
        super::log_line(&format!("animation {} invalid: {error}", path.display()));
        return None;
    }
    Some(bytes)
}
fn load_idle_marker_sidecar(data_dir: &str, cell_name: &str) -> Option<Vec<u8>> {
    let path = cells::cell_dir(data_dir, &cell_name).join(format!("{cell_name}.idm1"));
    let bytes = match cells::read_file(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            super::log_line(&format!("idle markers {} unavailable: {error}", path.display()));
            return None;
        }
    };
    match IdleMarkerTable::parse(&bytes) {
        Ok(table) => {
            super::log_line(&format!("idle markers: loaded {} IDM1 rows for {cell_name}", table.len()));
            Some(bytes)
        }
        Err(error) => {
            super::log_line(&format!("idle markers {} invalid: {error}", path.display()));
            None
        }
    }
}
/// c-365: the row of `kind` for the actor (0 = its standing idle).
fn find_animation_row_kind(file: &AnimFile<'_>, reference_form_id: u32, base_form_id: u32, kind: u8) -> Option<usize> {
    (0..file.actor_count()).find(|&index| file.actor(index).is_some_and(|clip| clip.reference_form_id() == reference_form_id
        && clip.base_form_id() == base_form_id && clip.clip_kind() == kind && clip.frame_count() != 0 && clip.bone_count() != 0))
}
fn find_animation_row(
    file: Option<&AnimFile<'_>>,
    reference_form_id: u32,
    base_form_id: u32,
) -> Option<usize> {
    let file = file?;
    (0..file.actor_count()).find(|&index| {
        file.actor(index).is_some_and(|clip| {
            clip.reference_form_id() == reference_form_id
                && clip.base_form_id() == base_form_id
                && clip.frame_count() != 0
                && clip.bone_count() != 0
        })
    })
}

fn build_mesh_skin(
    file: &ActorFile<'_>,
    shape_index: usize,
    first_vertex: usize,
    vertex_count: usize,
    skeleton: &[ActorSkeletonBone],
    bind_pose_vertices: &[ActorBindVertex],
) -> Option<ActorMeshSkin> {
    if file.version != ACT1_VERSION_V4
        || bind_pose_vertices.len() != vertex_count
        || skeleton.is_empty()
    {
        return None;
    }
    let (first_bone, bone_count, root_parent_pose_index, root_parent_to_skin) =
        file.skin_shape(shape_index)?;
    if bone_count == 0 { return None; }
    if root_parent_pose_index.is_some_and(|index| index >= skeleton.len()) {
        return None;
    }
    let mut bones = Vec::with_capacity(bone_count);
    for local_bone in 0..bone_count {
        let (skeleton_index, _, inverse_bind) = file.skin_bone(first_bone.checked_add(local_bone)?)?;
        let pose_index = skeleton.iter().position(|bone| bone.skeleton_index == skeleton_index)?;
        bones.push(SkinBone { pose_index, inverse_bind: Mat4 { rows: inverse_bind } });
    }
    let end_vertex = first_vertex.checked_add(vertex_count)?;
    let mut influences = Vec::with_capacity(vertex_count);
    for vertex in first_vertex..end_vertex {
        let (bone_indices, weights) = file.vertex_influence(vertex)?;
        for slot in 0..4 {
            if weights[slot] != 0 && bone_indices[slot] as usize >= bone_count {
                return None;
            }
        }
        influences.push(SkinInfluence { bone_indices, weights });
    }
    Some(ActorMeshSkin {
        bones,
        matrices: vec![Mat4::identity(); bone_count],
        influences,
        root_parent_pose_index,
        root_parent_to_skin: Mat4 { rows: root_parent_to_skin },
        buffer: Vec::new(),
        baked_buffer: Vec::new(),
        ready: false,
        dirty: std::cell::Cell::new(false),
        last_pose_hash: 0,
        pose_hash_valid: false,
        last_update_seconds: f32::NEG_INFINITY,
        skinned: false,
        gpu: None,
        gpu_ready: false,
    })
}

const NPC_SKIN_RENDER_FAR_DISTANCE: f32 = 6000.0;
const NPC_SKIN_BUDGET_US: u128 = 2_000;
const NPC_SKIN_FAR_UPDATE_SECONDS: f32 = 1.0 / 30.0;

fn skin_update_interval(distance: f32, lod_distance: f32) -> f32 {
    if distance > lod_distance.max(0.0) {
        NPC_SKIN_FAR_UPDATE_SECONDS
    } else {
        0.0
    }
}

fn skin_pose_hash(pose: &[Mat4]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for matrix in pose {
        for row in &matrix.rows {
            for value in row {
                hash ^= value.to_bits() as u64;
                hash = hash.wrapping_mul(0x0000_0100_0000_01B3);
            }
        }
    }
    hash
}
fn restore_baked_pose(baked_upload: &[u8], upload: &mut [u8]) -> bool {
    if baked_upload.len() != upload.len() { return false; }
    upload.copy_from_slice(baked_upload);
    true
}
pub(crate) fn skin_bounds_in_view(
    model: &[f32; 16],
    bounds_min: [f32; 3],
    bounds_max: [f32; 3],
    camera_position: [f32; 3],
    camera_forward: [f32; 3],
    camera_right: [f32; 3],
    fov_degrees: f32,
    aspect: f32,
) -> bool {
    let local_center = [
        (bounds_min[0] + bounds_max[0]) * 0.5,
        (bounds_min[1] + bounds_max[1]) * 0.5,
        (bounds_min[2] + bounds_max[2]) * 0.5,
    ];
    let half = [
        (bounds_max[0] - bounds_min[0]).abs() * 0.5,
        (bounds_max[1] - bounds_min[1]).abs() * 0.5,
        (bounds_max[2] - bounds_min[2]).abs() * 0.5,
    ];
    let radius = (half[0] * half[0] + half[1] * half[1] + half[2] * half[2]).sqrt();
    let center = [
        model[0] * local_center[0] + model[4] * local_center[1]
            + model[8] * local_center[2] + model[12],
        model[1] * local_center[0] + model[5] * local_center[1]
            + model[9] * local_center[2] + model[13],
        model[2] * local_center[0] + model[6] * local_center[1]
            + model[10] * local_center[2] + model[14],
    ];
    let delta = [
        center[0] - camera_position[0],
        center[1] - camera_position[1],
        center[2] - camera_position[2],
    ];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let depth = dot(delta, camera_forward);
    if depth + radius < 5.0 || depth - radius > NPC_SKIN_RENDER_FAR_DISTANCE {
        return false;
    }
    if !aspect.is_finite() || aspect <= 0.0 { return false; }
    let fov = if fov_degrees.is_finite() {
        fov_degrees.clamp(1.0, 179.0)
    } else {
        70.0
    };
    let half_height = depth.max(0.0) * (fov.to_radians() * 0.5).tan() + radius;
    let half_width = half_height * aspect;
    let camera_up = [
        camera_right[1] * camera_forward[2] - camera_right[2] * camera_forward[1],
        camera_right[2] * camera_forward[0] - camera_right[0] * camera_forward[2],
        camera_right[0] * camera_forward[1] - camera_right[1] * camera_forward[0],
    ];
    dot(delta, camera_right).abs() <= half_width
        && dot(delta, camera_up).abs() <= half_height
}

fn skin_mesh_cpu(
    bind_vertices: &[ActorBindVertex],
    influences: &[SkinInfluence],
    matrices: &[Mat4],
    upload: &mut [u8],
    budget_started: &Instant,
    prior_skin_us: u128,
    budget_exceeded: &mut bool,
) -> bool {
    if bind_vertices.len() != influences.len() { return false; }
    let Some(render_bytes) = bind_vertices.len().checked_mul(24) else { return false; };
    let Some(normal_bytes) = bind_vertices.len().checked_mul(12) else { return false; };
    if render_bytes.checked_add(normal_bytes) != Some(upload.len()) { return false; }
    for (index, (vertex, influence)) in bind_vertices.iter().zip(influences).enumerate() {
        if index & 0xFF == 0
            && prior_skin_us.saturating_add(budget_started.elapsed().as_micros()) >= NPC_SKIN_BUDGET_US
        {
            *budget_exceeded = true;
            return false;
        }
        let mut total_weight = 0u32;
        let mut position = [0.0f32; 3];
        let mut normal = [0.0f32; 3];
        for slot in 0..4 {
            let weight = influence.weights[slot];
            if weight == 0 { continue; }
            let Some(matrix) = matrices.get(influence.bone_indices[slot] as usize) else {
                return false;
            };
            let point = skin_matrix_point(&matrix.rows, vertex.position);
            let Some(transformed_normal) = skin_matrix_normal(&matrix.rows, vertex.normal) else {
                return false;
            };
            for axis in 0..3 {
                position[axis] += point[axis] * weight as f32;
                normal[axis] += transformed_normal[axis] * weight as f32;
            }
            total_weight += weight as u32;
        }
        if total_weight == 0 {
            position = vertex.position;
            normal = skin_normalize(vertex.normal);
        } else {
            let inverse_weight = 1.0 / total_weight as f32;
            for axis in 0..3 {
                position[axis] *= inverse_weight;
                normal[axis] *= inverse_weight;
            }
            normal = skin_normalize(normal);
        }
        let vertex_at = index * 24;
        let normal_at = render_bytes + index * 12;
        for axis in 0..3 {
            upload[vertex_at + axis * 4..vertex_at + axis * 4 + 4]
                .copy_from_slice(&position[axis].to_le_bytes());
            upload[normal_at + axis * 4..normal_at + axis * 4 + 4]
                .copy_from_slice(&normal[axis].to_le_bytes());
        }
    }
    true
}
impl ActorSet {
    pub(crate) fn write_debug_snapshot(&self, out: &mut String, time_seconds: f32) {
        for actor in &self.actors {
            let _ = writeln!(
                out,
                "npc ref={:08X} base={:08X} edid={:?} name={:?} cell={:?} pos={:?} yaw={} package={:08X} package_type={} dead={}",
                actor.reference_form_id, actor.base_form_id, actor.base_edid, actor.display_name,
                actor.owner_cell, actor.position, actor.rotation[2], actor.active_package,
                actor.package_type, actor.dead,
            );
            let mut found_clip = false;
            if let Some(row) = actor.animation_row {
                for sidecar in self.animation_sidecars.iter()
                    .filter(|sidecar| sidecar.cell_name == actor.owner_cell)
                {
                    let Ok(animation) = AnimFile::view(&sidecar.bytes) else { continue };
                    let Some(clip) = animation.actor(row) else { continue };
                    let duration_ms = clip.duration_ms();
                    let _ = writeln!(
                        out,
                        "  animation=ANM1-row:{} time_seconds={} duration_ms={} cycle={} frames={} bones={}",
                        row, time_seconds, duration_ms, clip.cycle(), clip.frame_count(), clip.bone_count(),
                    );
                    found_clip = true;
                    break;
                }
            }
            if !found_clip {
                let _ = writeln!(out, "  animation=bind-pose/fallback time_seconds={}", time_seconds);
            }
            for (mesh_index, mesh) in actor.meshes.iter().enumerate() {
                let status = match mesh.skin.as_ref() {
                    Some(skin) if skin.skinned => "skinned",
                    Some(skin) if skin.ready => "baked-pose-fallback",
                    Some(_) => "skin-pending",
                    None => "unskinned",
                };
                let _ = writeln!(
                    out,
                    "  mesh={} status={} source={:?}", mesh_index, status, mesh.source_path,
                );
            }
            for (bone_index, bone) in actor.skeleton_bones.iter().enumerate() {
                if bone.name.to_ascii_lowercase().contains("head") {
                    if let Some(matrix) = actor.pose_matrices.get(bone_index) {
                        let _ = writeln!(out, "  head_bone={} index={} pose={:?}", bone.name, bone_index, matrix.rows);
                    }
                }
            }
        }
    }
    pub fn empty() -> Self {
        Self {
            actors: Vec::new(), combat_states: Vec::with_capacity(MAX_ACTOR_COMBAT_STATES),
            loaded_cells: Vec::with_capacity(6),
            pending: Vec::with_capacity(6), animation_sidecars: Vec::with_capacity(6),
            idle_marker_sidecars: Vec::with_capacity(6),
            package_eval_timer: 0.0,
            sandbox_duration_base: 10.0,
            sandbox_idle_marker_multiplier: 1.5,
            sandbox_duration_range: 0.25,
            last_nav_us: 0,
            last_package_us: 0,
            skin_budget_fallback: false,
            cell_actor_bytes: Vec::new(),
            furniture: Vec::new(),
            furniture_events: Vec::new(),
            furniture_key: (0, 0, 0),
        }
    }
    /// Stop the actor's AI and locomotion without removing its renderable body.
    /// Animation state and the last pose matrices are deliberately retained.
    pub fn mark_dead(&mut self, reference_form_id: u32) -> bool {
        let Some(actor) = self.actors.iter_mut()
            .find(|actor| actor.reference_form_id == reference_form_id) else {
            return false;
        };
        if actor.dead { return false; }
        actor.dead = true;
        actor.active_package = 0;
        actor.package_type = 0xFF;
        actor.walk_speed = 0.0;
        actor.path_len = 0;
        actor.path_at = 0;
        actor.repath_timer = 0.0;
        actor.pause_timer = 0.0;
        actor.sandbox_start_done = false;
        actor.path_to_sandbox_start = false;
        actor.path_to_sandbox_marker = false;
        actor.sandbox_marker_ref = None;
        actor.talk_bound = false;
        actor.forced_dialogue_topic = None;
        actor.dialogue_request = None;
        actor.dialogue_started = false;
        true
    }
    pub fn is_dead(&self, reference_form_id: u32) -> Option<bool> {
        self.actors.iter()
            .find(|actor| actor.reference_form_id == reference_form_id)
            .map(|actor| actor.dead)
    }
    fn for_cell(cell: &Cell, actors: Vec<ActorState>) -> Self {
        let mut set = Self::empty();
        set.actors = actors;
        set.loaded_cells.push(cell.name.clone());
        set
    }
    pub fn load(gl: &mut dyn Gl, cell: &Cell, data_dir: &str) -> Result<Self, String> {
        let idle_marker_bytes = load_idle_marker_sidecar(data_dir, &cell.name);
        let path = cells::cell_dir(data_dir, &cell.name).join(format!("{}.act1", cell.name));
        let bytes = match cells::read_file(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                super::log_line(&format!("actors: loaded 0 ACT1 actors for {}", cell.name));
                let mut set = Self::for_cell(cell, Vec::new());
                if let Some(bytes) = idle_marker_bytes {
                    set.idle_marker_sidecars.push(IdleMarkerCellSidecar {
                        cell_name: cell.name.clone(), bytes,
                    });
                }
                return Ok(set);
            }
            Err(error) => return Err(format!("{}: {error}", path.display())),
        };
        let file = ActorFile::parse(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        let animation_bytes = load_animation_sidecar(data_dir, &cell.name);
        let animation_file = animation_bytes.as_ref().and_then(|bytes| AnimFile::view(bytes).ok());
        let mut actors = Vec::with_capacity(file.actor_count);
        let mut skin_baked_bytes = 0usize;
        for ai in 0..file.actor_count {
            let row = file.actor(ai).ok_or_else(|| format!("{}: actor {ai} truncated", path.display()))?;
            let skeleton_bones = file.actor_skeleton(ai);
            let animation_bone_count = file.animation_bone_count(ai);
            let animation_row = find_animation_row(animation_file.as_ref(), row.reference_form_id, row.base_form_id);
            let pose_matrices = vec![Mat4::identity(); skeleton_bones.len()];
            let mut meshes = Vec::new();
            for si in row.first_shape..row.first_shape + row.shape_count {
                let shape = file.shape(si).ok_or_else(|| format!("{}: shape {si} truncated", path.display()))?;
                if shape.vertex_count == 0 || shape.material_id as usize >= cell.materials.len() { continue; }
                let mut first = 0usize;
                while first < shape.vertex_count {
                    // GLES2 indices are u16. Keep triangle boundaries and split only at load time.
                    let mut count = (shape.vertex_count - first).min(65_532);
                    count -= count % 3;
                    if count == 0 { break; }
                    let raw = file.vertex_bytes(shape.first_vertex + first, count)
                        .ok_or_else(|| format!("{}: vertex span for shape {si} invalid", path.display()))?;
                    let bind_pose_vertices = file.bind_pose_vertices(shape.first_vertex + first, count)
                        .ok_or_else(|| format!("{}: bind-pose vertex span for shape {si} invalid", path.display()))?;
                    let mut skin = if animation_row.is_some() {
                        build_mesh_skin(&file, si, shape.first_vertex + first, count, &skeleton_bones, &bind_pose_vertices)
                    } else { None };
                    let (gpu, skin_buffers) = upload_mesh(gl, shape.material_id, raw, count, skin.is_some())?;
                    if let Some(skin) = skin.as_mut() {
                        let (buffer, baked_buffer) = skin_buffers.ok_or("ACT1 skinned VBO buffer missing")?;
                        skin_baked_bytes = skin_baked_bytes.saturating_add(baked_buffer.capacity());
                        skin.buffer = buffer;
                        skin.baked_buffer = baked_buffer;
                        skin.gpu = build_gpu_skin(gl, skin, &bind_pose_vertices, raw, &gpu);
                        if skin.gpu.is_some() {
                            // c-275: the GPU path never CPU-skins this mesh; free its CPU buffers.
                            skin.buffer = Vec::new();
                            skin.baked_buffer = Vec::new();
                        }
                    }
                    meshes.push(ActorMesh {
                        gpu,
                        source_path: shape.source_path.to_string(),
                        bind_pose_vertices,
                        skin,
                        bounds_logged: std::cell::Cell::new(false),
                    });
                    first += count;
                }
            }
            let seed = row.reference_form_id ^ 0x9E37_79B9;
            actors.push(ActorState {
                reference_form_id: row.reference_form_id,
                base_form_id: row.base_form_id,
                owner_cell: cell.name.clone(),
                base_edid: row.base_edid.to_string(),
                display_name: row.name.to_string(),
                skeleton_path: row.skeleton_path.to_string(),
                position: row.position,
                initial_position: row.position,
                initial_rotation: row.rotation,
                rotation: row.rotation,
                meshes,
                skeleton_bones,
                animation_bone_count,
                dead: false,
                animation_row,
                pose_matrices,
                path: [[0.0; 3]; MAX_PATH],
                path_len: 0,
                path_at: 0,
                walk_speed: 77.0, // B4 default until race/AV speed lands
                turn_rate_degrees: 90.0,
                path_to_sandbox_marker: false,
                sandbox_marker_ref: None,
                sandbox_marker_yaw: 0.0,
                active_package: 0,
                package_type: 0xFF,
                repath_timer: 0.0,
                pause_timer: 0.0,
                sandbox_start_done: false,
                path_to_sandbox_start: false,
                rng: if seed == 0 { 1 } else { seed },
                talk_bound: false,
                logged_choice: false,
                logged_default: false,
                forced_dialogue_topic: None,
                dialogue_request: None,
                dialogue_started: false,
                skin_check_reported: false,
                skin_frame_us: 0,
                seated_on: 0, clip_kind: 0, clip_start: 0.0, enter_left: 0.0, loop_after: 0,
            });
        }
        if skin_baked_bytes != 0 {
            super::log_line(&format!(
                "npc skin: baked idle-pose backups +{skin_baked_bytes} bytes for {}",
                cell.name,
            ));
        }
        super::log_line(&format!("actors: loaded {} ACT1 actors for {}", actors.len(), cell.name));
        let mut set = Self::for_cell(cell, actors);
        if let Some(bytes) = animation_bytes {
            set.animation_sidecars.push(AnimCellSidecar { cell_name: cell.name.clone(), bytes });
        }
        if let Some(bytes) = idle_marker_bytes {
            set.idle_marker_sidecars.push(IdleMarkerCellSidecar {
                cell_name: cell.name.clone(), bytes,
            });
        }
        Ok(set)
    }
    pub fn unload(&mut self, gl: &mut dyn Gl) {
        self.cell_actor_bytes.clear();
        while let Some(cell_name) = self.loaded_cells.pop() {
            self.unload_cell_payload(gl, &cell_name);
        }
        for actor in self.actors.drain(..) {
            for mesh in actor.meshes {
                delete_mesh_buffers(gl, &mesh);
            }
        }
        // Release the backing allocations too: this ActorSet remains alive
        // while the destination cell and its actors are loaded.
        self.actors = Vec::new();
        self.combat_states = Vec::new();
        self.loaded_cells = Vec::new();
        self.pending = Vec::new();
        self.animation_sidecars = Vec::new();
        self.idle_marker_sidecars = Vec::new();
    }
    fn queue_actor_bytes(
        &mut self,
        cell_name: &str,
        material_count: usize,
        bytes: Vec<u8>,
    ) -> Result<usize, String> {
        let resident: usize = self.cell_actor_bytes.iter().map(|(_, size)| *size).sum();
        if resident.saturating_add(bytes.len()) > ACTOR_BYTES_BUDGET {
            super::log_line(&format!(
                "actors: {cell_name} skipped ({} bytes; resident {resident} + it > budget {ACTOR_BYTES_BUDGET})",
                bytes.len(),
            ));
            return Ok(0);
        }
        self.cell_actor_bytes.push((cell_name.to_owned(), bytes.len()));
        let file = ActorFile::parse(&bytes).map_err(|e| format!("{cell_name}.act1: {e}"))?;
        let actor_count = file.actor_count;
        let animation_file = self.animation_sidecars.iter()
            .find(|sidecar| sidecar.cell_name == cell_name)
            .and_then(|sidecar| AnimFile::view(&sidecar.bytes).ok());
        self.actors.reserve(actor_count);
        for ai in 0..actor_count {
            let row = file.actor(ai).ok_or_else(|| format!("{cell_name}.act1: actor {ai} truncated"))?;
            let skeleton_bones = file.actor_skeleton(ai);
            let animation_bone_count = file.animation_bone_count(ai);
            let animation_row = find_animation_row(animation_file.as_ref(), row.reference_form_id, row.base_form_id);
            let pose_matrices = vec![Mat4::identity(); skeleton_bones.len()];
            let mesh_capacity: usize = (row.first_shape..row.first_shape + row.shape_count)
                .filter_map(|shape_index| file.shape(shape_index))
                .filter(|shape| shape.vertex_count != 0 && (shape.material_id as usize) < material_count)
                .map(|shape| (shape.vertex_count - 1) / MAX_ACTOR_UPLOAD_VERTICES + 1)
                .sum();
            let seed = row.reference_form_id ^ 0x9E37_79B9;
            self.actors.push(ActorState {
                reference_form_id: row.reference_form_id,
                base_form_id: row.base_form_id,
                owner_cell: cell_name.to_string(),
                base_edid: row.base_edid.to_string(),
                display_name: row.name.to_string(),
                skeleton_path: row.skeleton_path.to_string(),
                position: row.position,
                initial_position: row.position,
                initial_rotation: row.rotation,
                rotation: row.rotation,
                meshes: Vec::with_capacity(mesh_capacity),
                skeleton_bones,
                animation_bone_count,
                dead: false,
                animation_row,
                pose_matrices,
                path: [[0.0; 3]; MAX_PATH],
                path_len: 0,
                path_at: 0,
                walk_speed: 77.0, // B4 default until race/AV speed lands
                turn_rate_degrees: 90.0,
                path_to_sandbox_marker: false,
                sandbox_marker_ref: None,
                sandbox_marker_yaw: 0.0,
                active_package: 0,
                package_type: 0xFF,
                repath_timer: 0.0,
                pause_timer: 0.0,
                sandbox_start_done: false,
                path_to_sandbox_start: false,
                rng: if seed == 0 { 1 } else { seed },
                talk_bound: false,
                logged_choice: false,
                logged_default: false,
                forced_dialogue_topic: None,
                dialogue_request: None,
                dialogue_started: false,
                skin_check_reported: false,
                skin_frame_us: 0,
                seated_on: 0, clip_kind: 0, clip_start: 0.0, enter_left: 0.0, loop_after: 0,
            });
        }
        let first_shape = if actor_count == 0 { 0 } else { file.actor(0).map_or(0, |row| row.first_shape) };
        let layout = file.layout();
        drop(file);
        if actor_count != 0 {
            self.pending.push(PendingActorCell {
                cell_name: cell_name.to_string(), bytes, layout,
                actor_at: 0, shape_at: first_shape, vertex_at: 0,
                material_count, skin_baked_bytes: 0,
            });
        }
        super::log_line(&format!("actors: loaded {actor_count} ACT1 actors for {cell_name}"));
        Ok(actor_count)
    }
    /// Add streamed actors while preserving one global index for dialogue/talk targets.
    pub fn sync_cells(
        &mut self,
        gl: &mut dyn Gl,
        main_cell: &Cell,
        stream: Option<&mut cells::stream::ExteriorStreamer>,
        data_dir: &str,
    ) -> bool {
        let mut keep: [Option<&str>; 6] = [None; 6];
        keep[0] = Some(main_cell.name.as_str());
        let mut keep_count = 1usize;
        let mut changed = false;
        if let Some(stream) = stream {
            for cell in stream.resident_cells_mut() {
                if keep_count == keep.len()
                    || keep[..keep_count].iter().flatten().any(|name| *name == cell.name.as_str())
                {
                    continue;
                }
                keep[keep_count] = Some(cell.name.as_str());
                keep_count += 1;
                if self.loaded_cells.iter().any(|name| name == &cell.name) { continue; }
                self.loaded_cells.push(cell.name.clone());
                if let Some(bytes) = load_idle_marker_sidecar(data_dir, &cell.name) {
                    self.idle_marker_sidecars.push(IdleMarkerCellSidecar {
                        cell_name: cell.name.clone(), bytes,
                    });
                }
                let actor_data = std::mem::take(&mut cell.actor_data);
                if actor_data.is_empty() {
                    super::log_line(&format!("actors: loaded 0 ACT1 actors for {}", cell.name));
                } else {
                    if let Some(bytes) = load_animation_sidecar(data_dir, &cell.name) {
                        self.animation_sidecars.push(AnimCellSidecar { cell_name: cell.name.clone(), bytes });
                    }
                    if let Err(error) = self.queue_actor_bytes(&cell.name, cell.materials.len(), actor_data) {
                        super::log_line(&format!("actor runtime {}: {error}", cell.name));
                    }
                }
                changed = true;
            }
        }
        let mut i = 0usize;
        while i < self.loaded_cells.len() {
            if keep[..keep_count].iter().flatten()
                .any(|name| *name == self.loaded_cells[i].as_str())
            {
                i += 1;
            } else {
                let cell_name = self.loaded_cells.remove(i);
                self.unload_cell_payload(gl, &cell_name);
                changed = true;
            }
        }
        changed
    }
    /// Pose and skin only visible ACT1 meshes. CPU skinning is bounded to 2 ms.
    /// All pose, skin, influence, and VBO scratch storage was allocated at load.
    pub fn skin_frame(
        &mut self,
        time_seconds: f32,
        camera_position: [f32; 3],
        camera_forward: [f32; 3],
        camera_right: [f32; 3],
        fov_degrees: f32,
        aspect: f32,
        lod_distance: f32,
    ) {
        // c-269 (I4): after a CPU budget fallback, GPU-skinned meshes keep animating.
        let cpu_allowed = !self.skin_budget_fallback;
        let mut skin_work_us = 0u128;
        let mut budget_exceeded = false;
        for sidecar in &self.animation_sidecars {
            let Ok(animation) = AnimFile::view(&sidecar.bytes) else { continue };
            for actor in self.actors.iter_mut().filter(|actor| actor.owner_cell == sidecar.cell_name && !actor.dead) {
                let Some(animation_row) = actor.animation_row else { continue };
                let Some(clip) = animation.actor(animation_row) else { continue };
                if skin_work_us >= NPC_SKIN_BUDGET_US {
                    budget_exceeded = true;
                    break;
                }
                let actor_skin_started = Instant::now();
                let model = actor.model_matrix();
                let visible = actor.meshes.iter().any(|mesh| {
                    mesh.skin.is_some() && skin_bounds_in_view(
                        &model, mesh.gpu.aabb_min, mesh.gpu.aabb_max,
                        camera_position, camera_forward, camera_right,
                        fov_degrees, aspect,
                    )
                });
                if !visible { continue; }
                let interval = skin_update_interval(
                    distance3(actor.position, camera_position), lod_distance,
                );
                let update_due = actor.meshes.iter().any(|mesh| {
                    mesh.skin.as_ref().is_some_and(|skin| {
                        skin_bounds_in_view(
                            &model, mesh.gpu.aabb_min, mesh.gpu.aabb_max,
                            camera_position, camera_forward, camera_right,
                            fov_degrees, aspect,
                        ) && time_seconds - skin.last_update_seconds >= interval
                    })
                });
                if !update_due { continue; }
                if actor.clip_start.is_nan() { actor.clip_start = time_seconds; }
                if skinning::pose_bones(
                    &actor.skeleton_bones, Some(&clip), time_seconds - actor.clip_start, &mut actor.pose_matrices,
                ).is_err() {
                    continue;
                }
                let pose_hash = skin_pose_hash(&actor.pose_matrices);
                for mesh in &mut actor.meshes {
                    if !skin_bounds_in_view(
                        &model, mesh.gpu.aabb_min, mesh.gpu.aabb_max,
                        camera_position, camera_forward, camera_right,
                        fov_degrees, aspect,
                    ) { continue; }
                    let Some(skin) = mesh.skin.as_mut() else { continue };
                    if time_seconds - skin.last_update_seconds < interval { continue; }
                    skin.last_update_seconds = time_seconds;
                    if skin.pose_hash_valid && skin.last_pose_hash == pose_hash { continue; }
                    let mesh_skin_started = Instant::now();
                    if skinning::skin_matrices_with_root_parent(
                        &actor.pose_matrices, &skin.bones, skin.root_parent_pose_index,
                        skin.root_parent_to_skin, &mut skin.matrices,
                    ).is_err() {
                        continue;
                    }
                    if skin.gpu.is_some() {
                        // GPU path: the palette matrices are the whole per-frame CPU cost.
                        skin.gpu_ready = true;
                        skin.skinned = true;
                        skin.last_pose_hash = pose_hash;
                        skin.pose_hash_valid = true;
                        continue;
                    }
                    if !cpu_allowed { continue; }
                    let completed = skin_mesh_cpu(
                        &mesh.bind_pose_vertices, &skin.influences, &skin.matrices,
                        &mut skin.buffer, &mesh_skin_started, skin_work_us, &mut budget_exceeded,
                    );
                    skin_work_us = skin_work_us.saturating_add(mesh_skin_started.elapsed().as_micros());
                    if skin_work_us >= NPC_SKIN_BUDGET_US { budget_exceeded = true; }
                    if budget_exceeded {
                        skin.skinned = true;
                        break;
                    }
                    if completed {
                        skin.ready = true;
                        skin.dirty.set(true);
                        skin.skinned = true;
                        skin.last_pose_hash = pose_hash;
                        skin.pose_hash_valid = true;
                    }
                }
                actor.skin_frame_us = actor_skin_started.elapsed().as_micros() as u64;
                if budget_exceeded { break; }
            }
            if budget_exceeded { break; }
        }
        if budget_exceeded {
            let first_fallback = !self.skin_budget_fallback;
            self.skin_budget_fallback = true;
            if first_fallback {
                crate::debug_snapshot::record(
                    crate::debug_snapshot::Category::Animation,
                    crate::debug_snapshot::Code::SkinBudgetFallback,
                    skin_work_us.min(u32::MAX as u128) as u32,
                    NPC_SKIN_BUDGET_US.min(u32::MAX as u128) as u32,
                );
            }
            for actor in &mut self.actors {
                for mesh in &mut actor.meshes {
                    let Some(skin) = mesh.skin.as_mut() else { continue };
                    if skin.gpu.is_some() { continue; }
                    if skin.skinned {
                        if restore_baked_pose(&skin.baked_buffer, &mut skin.buffer) {
                            skin.ready = true;
                            skin.dirty.set(true);
                        }
                        skin.skinned = false;
                    }
                }
            }
            super::log_line(&format!(
                "npc skin-budget fallback: {}us >= {}us; using ACT1 baked poses until ActorSet reload",
                skin_work_us, NPC_SKIN_BUDGET_US,
            ));
        }
        let animation_sidecars = &self.animation_sidecars;
        for actor in &mut self.actors {
            if actor.skin_check_reported { continue; }
            let clip = actor.animation_row.and_then(|row| {
                animation_sidecars.iter()
                    .find(|sidecar| sidecar.cell_name == actor.owner_cell)
                    .and_then(|sidecar| AnimFile::view(&sidecar.bytes).ok()?.actor(row))
            });
            if let Some(clip) = clip {
                crate::debug_snapshot::record(
                    crate::debug_snapshot::Category::Animation,
                    crate::debug_snapshot::Code::AnimationClipStart,
                    actor.reference_form_id,
                    u32::from(clip.duration_ms()),
                );
            } else {
                crate::debug_snapshot::record(
                    crate::debug_snapshot::Category::Animation,
                    crate::debug_snapshot::Code::AnimationFallback,
                    actor.reference_form_id,
                    actor.animation_row.unwrap_or(usize::MAX).min(u32::MAX as usize) as u32,
                );
            }
            let skinned = actor.meshes.iter().any(|mesh| {
                mesh.skin.as_ref().is_some_and(|skin| skin.skinned)
            });
            let gpu_meshes = actor.meshes.iter().filter_map(|mesh| mesh.skin.as_ref()?.gpu.as_ref()).collect::<Vec<_>>();
            super::log_line(&format!(
                "check npc-anim {} skinned={} us={} gpu={} palette_bones={} partitions={}",
                actor.base_edid, if skinned { "yes" } else { "no" }, actor.skin_frame_us,
                if gpu_meshes.is_empty() { "no" } else { "yes" },
                gpu_meshes.iter().map(|gpu| gpu.palette_bones).max().unwrap_or(0),
                gpu_meshes.iter().map(|gpu| gpu.partitions.len()).sum::<usize>(),
            ));
            actor.skin_check_reported = true;
        }
    }
    /// Upload actor meshes from the same per-frame budget as the streamed cell pack.
    pub fn upload_pending(&mut self, gl: &mut dyn Gl, budget: Duration) -> Result<(), String> {
        let started = Instant::now();
        let mut i = 0usize;
        while i < self.pending.len() {
            if started.elapsed() >= budget { break; }
            let mut complete = false;
            {
                let job = &mut self.pending[i];
                let file = job.layout.view(&job.bytes);
                while job.actor_at < file.actor_count && started.elapsed() < budget {
                    let row = file.actor(job.actor_at)
                        .ok_or_else(|| format!("{}: actor {} truncated", job.cell_name, job.actor_at))?;
                    let shape_end = row.first_shape + row.shape_count;
                    if job.shape_at < row.first_shape {
                        job.shape_at = row.first_shape;
                        job.vertex_at = 0;
                    }
                    if job.shape_at >= shape_end {
                        job.actor_at += 1;
                        job.vertex_at = 0;
                        if job.actor_at < file.actor_count {
                            job.shape_at = file.actor(job.actor_at)
                                .ok_or_else(|| format!("{}: actor {} truncated", job.cell_name, job.actor_at))?
                                .first_shape;
                        }
                        continue;
                    }
                    let shape = file.shape(job.shape_at)
                        .ok_or_else(|| format!("{}: shape {} truncated", job.cell_name, job.shape_at))?;
                    if shape.vertex_count == 0
                        || shape.material_id as usize >= job.material_count
                        || job.vertex_at >= shape.vertex_count
                    {
                        job.shape_at += 1;
                        job.vertex_at = 0;
                        continue;
                    }
                    let mut count = (shape.vertex_count - job.vertex_at).min(MAX_ACTOR_UPLOAD_VERTICES);
                    count -= count % 3;
                    if count == 0 {
                        job.shape_at += 1;
                        job.vertex_at = 0;
                        continue;
                    }
                    let raw = file.vertex_bytes(shape.first_vertex + job.vertex_at, count)
                        .ok_or_else(|| format!("{}: vertex span for shape {} invalid", job.cell_name, job.shape_at))?;
                    let bind_pose_vertices = file.bind_pose_vertices(shape.first_vertex + job.vertex_at, count)
                        .ok_or_else(|| format!("{}: bind-pose span for shape {} invalid", job.cell_name, job.shape_at))?;
                    let actor_ref = row.reference_form_id;
                    let Some(actor) = self.actors.iter_mut().find(|actor| {
                        actor.owner_cell == job.cell_name && actor.reference_form_id == actor_ref
                    }) else {
                        return Err(format!("{}: actor {actor_ref:08X} disappeared during upload", job.cell_name));
                    };
                    let mut skin = if actor.animation_row.is_some() {
                        build_mesh_skin(&file, job.shape_at, shape.first_vertex + job.vertex_at, count,
                            &actor.skeleton_bones, &bind_pose_vertices)
                    } else { None };
                    let (gpu, skin_buffers) = upload_mesh(gl, shape.material_id, raw, count, skin.is_some())?;
                    if let Some(skin) = skin.as_mut() {
                        let (buffer, baked_buffer) = skin_buffers.ok_or("ACT1 streamed skinned VBO buffer missing")?;
                        job.skin_baked_bytes = job.skin_baked_bytes.saturating_add(baked_buffer.capacity());
                        skin.buffer = buffer;
                        skin.baked_buffer = baked_buffer;
                        skin.gpu = build_gpu_skin(gl, skin, &bind_pose_vertices, raw, &gpu);
                        if skin.gpu.is_some() {
                            // c-275: the GPU path never CPU-skins this mesh; free its CPU buffers.
                            skin.buffer = Vec::new();
                            skin.baked_buffer = Vec::new();
                        }
                    }
                    actor.meshes.push(ActorMesh {
                        gpu, source_path: shape.source_path.to_string(), bind_pose_vertices,
                        skin, bounds_logged: std::cell::Cell::new(false),
                    }); // c-213: 62A fields + 61B2 deferred upload
                    job.vertex_at += count;
                    if job.vertex_at >= shape.vertex_count {
                        job.shape_at += 1;
                        job.vertex_at = 0;
                    }
                }
                complete = job.actor_at >= file.actor_count;
            }
            if complete {
                let finished = self.pending.remove(i);
                if finished.skin_baked_bytes != 0 {
                    super::log_line(&format!(
                        "npc skin: baked idle-pose backups +{} bytes for {}",
                        finished.skin_baked_bytes, finished.cell_name,
                    ));
                }
                super::log_line(&format!("actors: GPU-ready for {}", finished.cell_name));
            } else {
                i += 1;
            }
        }
        Ok(())
    }
    fn unload_cell_payload(&mut self, gl: &mut dyn Gl, cell_name: &str) {
        self.cell_actor_bytes.retain(|(name, _)| name != cell_name);
        let mut removed = 0usize;
        let mut i = 0usize;
        while i < self.actors.len() {
            if self.actors[i].owner_cell == cell_name {
                let reference_form_id = self.actors[i].reference_form_id;
                self.combat_states.retain(|state| state.reference_form_id != reference_form_id);
                let actor = self.actors.remove(i);
                for mesh in actor.meshes {
                    delete_mesh_buffers(gl, &mesh);
                }
                removed += 1;
            } else {
                i += 1;
            }
        }
        self.pending.retain(|job| job.cell_name != cell_name);
        self.animation_sidecars.retain(|sidecar| sidecar.cell_name != cell_name);
        self.idle_marker_sidecars.retain(|sidecar| sidecar.cell_name != cell_name);
        super::log_line(&format!("actors: unloaded {removed} ACT1 actors for {cell_name}"));
    }
    pub(super) fn request_conversation(
        &mut self,
        speaker_ref: u32,
        target_ref: u32,
        topic_form_id: u32,
    ) -> bool {
        if target_ref != PLAYER_REF_ID { return false; }
        let Some(actor) = self.actors.iter_mut().find(|actor| actor.reference_form_id == speaker_ref) else {
            return false;
        };
        // Do not replace a script request while this actor is already walking
        // to start one, or while its completed request awaits app consumption.
        if actor.dead || actor.forced_dialogue_topic.is_some() || actor.dialogue_request.is_some() { return false; }
        actor.forced_dialogue_topic = Some(topic_form_id);
        actor.dialogue_request = None;
        actor.dialogue_started = false;
        actor.path_len = 0;
        actor.path_at = 0;
        actor.repath_timer = 0.0;
        true
    }
    pub(super) fn pop_dialogue_request(&mut self) -> Option<DialogueStartRequest> {
        self.actors.iter_mut().find_map(|actor| actor.dialogue_request.take())
    }
    pub(super) fn dialogue_actor_edid(&self, speaker_ref: u32) -> Option<&str> {
        self.actors.iter()
            .find(|actor| actor.reference_form_id == speaker_ref && !actor.dead)
            .map(|actor| actor.base_edid.as_str())
    }
    pub(super) fn bind_talk_targets(&mut self, targets: &mut [super::NpcTarget]) {
        for actor in &mut self.actors { actor.talk_bound = false; }
        for target in targets {
            target.actor_index = None;
            target.form_id = 0;
            target.pick_transform_valid = false;
            let feet = [target.pos[0], target.pos[1], target.pos[2] - TALK_HEIGHT];
            let mut best: Option<(usize, f32)> = None;
            for (index, actor) in self.actors.iter().enumerate() {
                if actor.talk_bound || !actor.base_edid.eq_ignore_ascii_case(&target.edid) /* c-242: N4 made `name` the display name; bind by EditorID */ { continue; }
                let dx = actor.position[0] - feet[0];
                let dy = actor.position[1] - feet[1];
                let dz = actor.position[2] - feet[2];
                let d2 = dx * dx + dy * dy + dz * dz;
                if d2 <= MAX_TALK_BIND_DISTANCE2 && best.map_or(true, |(_, old)| d2 < old) {
                    best = Some((index, d2));
                }
            }
            if let Some((index, _)) = best {
                self.actors[index].talk_bound = true;
                target.actor_index = Some(index);
                target.form_id = self.actors[index].reference_form_id;
                target.pick_initial_position = self.actors[index].initial_position;
                target.pick_current_position = self.actors[index].position;
                target.pick_initial_rotation = self.actors[index].initial_rotation;
                target.pick_current_rotation = self.actors[index].rotation;
                target.pick_transform_valid = true;
            }
        }
    }
    /// c-296: (reference, feet position) of every living loaded actor, for trigger volumes.
    pub(super) fn trigger_actors(&self, out: &mut Vec<(u32, [f32; 3], f32)>) {
        for actor in self.actors.iter().filter(|a| !a.dead) { out.push((actor.reference_form_id, actor.position, 128.0)); }
    }
    pub(super) fn update_talk_targets(&self, targets: &mut [super::NpcTarget]) {
        for target in targets {
            if let Some(actor) = target.actor_index.and_then(|i| self.actors.get(i)) {
                target.pos = [actor.position[0], actor.position[1], actor.position[2] + TALK_HEIGHT];
                target.pick_current_position = actor.position;
                target.pick_current_rotation = actor.rotation;
            }
        }
    }
    /// Apply the cell's GMST movement baseline and each actor's runtime SpeedMult.
    /// The caller supplies 100.0 when an actor value has not been installed.
    pub fn set_walking_tuning(
        &mut self,
        walk_base_speed: f32,
        turn_rate_degrees: f32,
        speed_mult_for: &mut dyn FnMut(u32) -> f32,
    ) {
        let base = if walk_base_speed.is_finite() { walk_base_speed.max(0.0) } else { 77.0 };
        let turn = if turn_rate_degrees.is_finite() { turn_rate_degrees.max(0.0) } else { 90.0 };
        for actor in &mut self.actors {
            if actor.dead {
                actor.walk_speed = 0.0;
                continue;
            }
            let multiplier = speed_mult_for(actor.reference_form_id);
            let multiplier = if multiplier.is_finite() { multiplier.max(0.0) } else { 100.0 };
            actor.walk_speed = base * multiplier * 0.01;
            actor.turn_rate_degrees = turn;
        }
    }
    /// Apply the FNV Sandbox idle-marker duration GMSTs. Missing actor-energy
    /// state is treated as neutral; the duration range is still randomized.
    pub fn set_sandbox_idle_timing(
        &mut self,
        duration_base: f32,
        idle_marker_multiplier: f32,
        duration_range: f32,
    ) {
        self.sandbox_duration_base = if duration_base.is_finite() { duration_base.max(0.0) } else { 10.0 };
        self.sandbox_idle_marker_multiplier = if idle_marker_multiplier.is_finite() {
            idle_marker_multiplier.max(0.0)
        } else { 1.5 };
        self.sandbox_duration_range = if duration_range.is_finite() {
            duration_range.clamp(0.0, 1.0)
        } else { 0.25 };
    }
    fn interrupt_actor_for_combat(actor: &mut ActorState) {
        actor.path_len = 0;
        actor.path_at = 0;
        actor.active_package = 0;
        actor.package_type = 0xFF;
        actor.repath_timer = 0.0;
        actor.pause_timer = 0.0;
        actor.sandbox_start_done = false;
        actor.path_to_sandbox_start = false;
        actor.path_to_sandbox_marker = false;
        actor.sandbox_marker_ref = None;
        actor.forced_dialogue_topic = None;
        actor.dialogue_request = None;
        actor.dialogue_started = false;
        actor.logged_choice = false;
        actor.logged_default = false;
    }
    /// Apply the native Combat package override. Attack AI is not implemented:
    /// actors stop their sandbox route and only turn toward the player.
    fn apply_combat_override(
        actor: &mut ActorState,
        target_ref_id: u32,
        player_position: [f32; 3],
        dt: f32,
    ) {
        actor.active_package = 0;
        actor.package_type = 0xFF;
        actor.path_len = 0;
        actor.path_at = 0;
        actor.repath_timer = 0.0;
        actor.pause_timer = 0.0;
        actor.sandbox_start_done = false;
        actor.path_to_sandbox_start = false;
        actor.path_to_sandbox_marker = false;
        actor.sandbox_marker_ref = None;
        if target_ref_id == PLAYER_REF_ID {
            actor.path[0] = player_position;
            let mut path_at = 0usize;
            crate::nav::advance_path(
                &mut actor.position,
                &mut actor.rotation,
                &actor.path,
                1,
                &mut path_at,
                dt,
                0.0,
                actor.turn_rate_degrees,
            );
        }
    }
    /// Pull script-host combat effects into the loaded NPC set. The Combat
    /// override halts package movement/selection here; no attack AI is run yet.
    pub fn sync_combat_state(&mut self, effects: Option<&WorldCommandLedger>) {
        let Some(effects) = effects else { return; };
        for actor_index in 0..self.actors.len() {
            let reference_form_id = self.actors[actor_index].reference_form_id;
            let current = effects.get(OP_IS_IN_COMBAT, reference_form_id)
                .filter(|state| state.value != 0);
            let existing = self.combat_states.iter()
                .position(|state| state.reference_form_id == reference_form_id);
            match current {
                Some(effect) => {
                    let desired = ActorCombatState {
                        reference_form_id,
                        target_ref_id: effect.aux1 as u32,
                        player_assault: effect.aux2 == COMBAT_REASON_PLAYER_ASSAULT
                            && effect.aux1 as u32 == PLAYER_REF_ID,
                    };
                    let changed = if let Some(index) = existing {
                        let changed = self.combat_states[index] != desired;
                        self.combat_states[index] = desired;
                        changed
                    } else if self.combat_states.len() < MAX_ACTOR_COMBAT_STATES {
                        self.combat_states.push(desired);
                        true
                    } else {
                        false
                    };
                    if changed {
                        Self::interrupt_actor_for_combat(&mut self.actors[actor_index]);
                        self.package_eval_timer = 0.0;
                        if desired.player_assault {
                            let actor = &self.actors[actor_index];
                            let mut line = StackLog::new();
                            if !actor.display_name.is_empty() {
                                let _ = write!(&mut line,
                                    "combat: {} hostile to player (assault)", actor.display_name);
                            } else if !actor.base_edid.is_empty() {
                                let _ = write!(&mut line,
                                    "combat: {} hostile to player (assault)", actor.base_edid);
                            } else {
                                let _ = write!(&mut line,
                                    "combat: {:08X} hostile to player (assault)", reference_form_id);
                            }
                            super::log_line(line.as_str());
                        }
                    }
                }
                None => {
                    if let Some(index) = existing {
                        self.combat_states.swap_remove(index);
                        Self::interrupt_actor_for_combat(&mut self.actors[actor_index]);
                        self.package_eval_timer = 0.0;
                    }
                }
            }
        }
    }
    pub fn is_in_combat(&self, reference_form_id: u32) -> bool {
        self.combat_states.iter().any(|state| state.reference_form_id == reference_form_id)
    }
    pub fn is_hostile_to_player(&self, reference_form_id: u32) -> bool {
        self.combat_states.iter().any(|state| {
            state.reference_form_id == reference_form_id && state.target_ref_id == PLAYER_REF_ID
        })
    }
    pub fn combat_target(&self, reference_form_id: u32) -> Option<u32> {
        self.combat_states.iter()
            .find(|state| state.reference_form_id == reference_form_id)
            .and_then(|state| (state.target_ref_id != 0).then_some(state.target_ref_id))
    }
    pub fn update(
        &mut self,
        nav: Option<&NavMesh>,
        packages: Option<&PackageTable<'_>>,
        world: &dyn World,
        items: &[super::PlacedItem],
        player_position: [f32; 3],
        dt: f32,
        game_time: GameTime,
        on_package_selected: &mut dyn FnMut(u32, &str, Option<PackageRef>),
    ) {
        let update_started = Instant::now();
        let mut nav_us = 0u64;
        let Some(packages) = packages else {
            self.last_nav_us = 0;
            self.last_package_us = 0;
            return;
        };
        self.package_eval_timer = (self.package_eval_timer - dt.max(0.0)).max(0.0);
        let evaluate_packages = self.package_eval_timer <= 0.0;
        if evaluate_packages {
            self.package_eval_timer = PACKAGE_REEVALUATION_SECONDS;
        }
        let idle_duration_base = self.sandbox_duration_base;
        let idle_marker_multiplier = self.sandbox_idle_marker_multiplier;
        let idle_duration_range = self.sandbox_duration_range;
        for i in 0..self.actors.len() {
            if self.actors[i].dead { continue; }
            let reference_form_id = self.actors[i].reference_form_id;
            if let Some(combat) = self.combat_states.iter()
                .find(|state| state.reference_form_id == reference_form_id)
                .copied()
            {
                Self::apply_combat_override(
                    &mut self.actors[i], combat.target_ref_id, player_position, dt,
                );
                continue;
            }
            let (base_form_id, ref_id) = (self.actors[i].base_form_id, self.actors[i].reference_form_id);
            let evaluate_actor = evaluate_packages
                || (!self.actors[i].logged_choice && !self.actors[i].logged_default);
            let selected = if evaluate_actor {
                current_package(
                    PackageActor { base_form_id, reference_form_id: ref_id },
                    packages,
                    game_time,
                    world,
                ).and_then(|package_id| packages.package_by_id(package_id))
            } else if self.actors[i].active_package != 0 {
                packages.package_by_id(self.actors[i].active_package)
            } else {
                None
            };
            let package_id = selected.map_or(0, |p| p.form_id);
            let package_type = selected.map_or(0xFF, |p| p.package_type);
            let type_flags = selected.map_or(0, |p| p.type_flags);
            let changed = self.actors[i].active_package != package_id;
            if changed {
                crate::debug_snapshot::record(
                    crate::debug_snapshot::Category::Ai,
                    crate::debug_snapshot::Code::PackageChange,
                    self.actors[i].reference_form_id,
                    package_id,
                );
                if self.actors[i].seated_on != 0 {
                    // c-361: a new package gets the actor up first (FNV: furniture use ends with the package).
                    super::log_line(&format!("furniture: {:08X} gets up from {:08X}", self.actors[i].reference_form_id, self.actors[i].seated_on));
                    self.actors[i].seated_on = 0;
                    self.set_clip_kind(i, 0);
                    self.furniture_events.push((self.actors[i].reference_form_id, game::host::FurnitureState { sitting_state: 0, marker_id: 0, furniture_ref_id: 0, furniture_obj_id: 0 }));
                }
                let actor = &mut self.actors[i];
                actor.active_package = package_id;
                actor.package_type = package_type;
                actor.path_len = 0;
                actor.path_at = 0;
                actor.pause_timer = 0.0;
                actor.repath_timer = 0.0;
                actor.sandbox_start_done = package_type != 12;
                actor.path_to_sandbox_start = false;
                actor.path_to_sandbox_marker = false;
                actor.sandbox_marker_ref = None;
                actor.sandbox_marker_yaw = 0.0;
                actor.dialogue_started = false;
                actor.dialogue_request = None;
                actor.logged_choice = false;
                actor.logged_default = false;
            }
            if evaluate_actor
                && (changed || (!self.actors[i].logged_choice && !self.actors[i].logged_default))
            {
                on_package_selected(ref_id, self.actors[i].base_edid.as_str(), selected);
                self.actors[i].logged_choice = selected.is_some();
                self.actors[i].logged_default = selected.is_none();
            }
            // Package selection does not need a navmesh. Keep the chosen package
            // on the actor even when this cell cannot currently plan movement.
            let Some(nav) = nav else { continue; };
            let details = if package_id == 0 { None } else { packages.details(package_id) };
            let dialogue_package = details.filter(|d| d.package_type == DIALOGUE_PACKAGE_TYPE);
            let package_topic = dialogue_package.and_then(|details| {
                let data = packages.dialogue_details(package_id)?;
                let targets_player = (details.target1.kind == 0 && details.target1.value == PLAYER_REF_ID)
                    || (details.target2.kind == 0 && details.target2.value == PLAYER_REF_ID);
                if targets_player && data.dialog_type == PKDD_TYPE_CONVERSATION {
                    Some(data.topic_form_id)
                } else {
                    None
                }
            });
            let forced_topic = self.actors[i].forced_dialogue_topic;
            if let Some(topic_form_id) = forced_topic.or(package_topic) {
                if self.actors[i].dialogue_started { continue; }
                let dx = self.actors[i].position[0] - player_position[0];
                let dy = self.actors[i].position[1] - player_position[1];
                let dz = self.actors[i].position[2] - player_position[2];
                let activation_distance2 = DIALOGUE_ACTIVATE_DISTANCE * DIALOGUE_ACTIVATE_DISTANCE;
                if dx * dx + dy * dy + dz * dz <= activation_distance2 {
                    let actor = &mut self.actors[i];
                    let path_remaining = actor.path_len.saturating_sub(actor.path_at);
                    actor.dialogue_request = Some(DialogueStartRequest {
                        speaker_ref: actor.reference_form_id,
                        package_form_id: package_id,
                        topic_form_id,
                    });
                    actor.dialogue_started = true;
                    actor.forced_dialogue_topic = None;
                    actor.path_len = 0;
                    actor.path_at = 0;
                    actor.repath_timer = 0.0;
                    log_dialogue_trigger(actor.reference_form_id, &actor.base_edid, package_id, topic_form_id, path_remaining);
                    continue;
                }
                let actor = &mut self.actors[i];
                actor.repath_timer = (actor.repath_timer - dt).max(0.0);
                if actor.path_at < actor.path_len {
                    let _ = step_to_timed(actor, player_position, dt, nav, &mut nav_us);
                    if actor.path_at >= actor.path_len {
                        actor.path_len = 0;
                        actor.path_at = 0;
                        actor.repath_timer = 0.1;
                    }
                    continue;
                }
                if actor.repath_timer > 0.0 { continue; }
                let planned = step_to_timed(actor, player_position, 0.0, nav, &mut nav_us);
                actor.repath_timer = if planned == 0 { 1.0 } else { 0.0 };
                if !actor.logged_choice {
                    log_package_choice(ref_id, &actor.base_edid, package_id, package_type, planned);
                    actor.logged_choice = true;
                }
                continue;
            }
            // Dialogue packages that do not target the player or whose PKDD
            // is Say To are not ordinary travel packages. Do not send them
            // through package_goal and accidentally walk to the wrong target.
            if dialogue_package.is_some() { continue; }
            if package_id == 0 {
                if !self.actors[i].logged_default {
                    log_default_choice(ref_id, &self.actors[i].base_edid);
                    self.actors[i].logged_default = true;
                }
                continue;
            }
            let Some(details) = details else { continue };
            let sandbox = details.package_type == 12 || details.package_type == 5;
            {
                let actor = &mut self.actors[i];
                actor.repath_timer = (actor.repath_timer - dt).max(0.0);
                if actor.pause_timer > 0.0 {
                    actor.pause_timer = (actor.pause_timer - dt).max(0.0);
                    continue;
                }
                if actor.path_at < actor.path_len {
                    let target = actor.path[actor.path_len - 1];
                    let _ = step_to_timed(actor, target, dt, nav, &mut nav_us);
                    if actor.path_at >= actor.path_len {
                        let was_sandbox_start = actor.path_to_sandbox_start;
                        let was_sandbox_marker = actor.path_to_sandbox_marker;
                        actor.path_to_sandbox_start = false;
                        actor.path_to_sandbox_marker = false;
                        actor.path_len = 0;
                        actor.path_at = 0;
                        if sandbox && was_sandbox_start {
                            actor.sandbox_start_done = true;
                        } else if sandbox && was_sandbox_marker {
                            actor.rotation[2] = actor.sandbox_marker_yaw;
                            actor.pause_timer = sandbox_marker_duration(
                                &mut actor.rng,
                                idle_duration_base,
                                idle_marker_multiplier,
                                idle_duration_range,
                            );
                        } else if sandbox {
                            let pause = 0.8 + random_unit(&mut actor.rng) * 2.7;
                            actor.pause_timer = pause;
                        } else {
                            actor.repath_timer = 1.5;
                        }
                    }
                    continue;
                }
            }
            if self.actors[i].repath_timer > 0.0 { continue; }
            if self.actors[i].seated_on != 0 { continue; }
            let mut planned = 0usize;
            if details.package_type == 12 && !self.actors[i].sandbox_start_done {
                if let Some(start) = location_center(details.location1, i, &self.actors, items, player_position) {
                    let radius = details.location1.radius.max(1) as f32;
                    let actor = &mut self.actors[i];
                    if distance3(actor.position, start) <= radius {
                        actor.sandbox_start_done = true;
                    } else {
                        let n = step_to_timed(actor, start, 0.0, nav, &mut nav_us);
                        actor.path_to_sandbox_start = n > 0;
                        planned = n;
                    }
                } else {
                    self.actors[i].sandbox_start_done = true;
                }
            }
            if planned == 0 && details.package_type == 12 && self.actors[i].sandbox_start_done {
                if let Some((center, radius)) = wander_origin(
                    details.location1, details.location2, details.package_type,
                    i, &self.actors, items, player_position,
                ) {
                    let marker = self.idle_marker_sidecars.iter()
                        .find(|sidecar| sidecar.cell_name == self.actors[i].owner_cell)
                        .and_then(|sidecar| {
                            let table = IdleMarkerTable::parse(&sidecar.bytes).ok()?;
                            sandbox_idle_marker_target(
                                details,
                                self.actors[i].position,
                                center,
                                radius,
                                &table,
                                self.actors[i].sandbox_marker_ref,
                            )
                        });
                    if let Some(marker) = marker {
                        let actor = &mut self.actors[i];
                        let remaining = step_to_timed(actor, marker.position, 0.0, nav, &mut nav_us);
                        if remaining != 0 {
                            actor.path_to_sandbox_marker = true;
                            actor.sandbox_marker_ref = Some(marker.reference_form_id);
                            actor.sandbox_marker_yaw = marker.yaw;
                            planned = remaining;
                            log_sandbox_marker_target(
                                ref_id, &actor.base_edid, marker.reference_form_id,
                                marker.position, marker.yaw, remaining,
                            );
                        } else if distance3(actor.position, marker.position) <= 1.0 {
                            actor.sandbox_marker_ref = Some(marker.reference_form_id);
                            actor.rotation[2] = marker.yaw;
                            actor.pause_timer = sandbox_marker_duration(
                                &mut actor.rng, idle_duration_base,
                                idle_marker_multiplier, idle_duration_range,
                            );
                            log_sandbox_marker_target(
                                ref_id, &actor.base_edid, marker.reference_form_id,
                                marker.position, marker.yaw, 0,
                            );
                        }
                    }
                }
            }
            if planned == 0 && sandbox && self.actors[i].sandbox_start_done
                && package_wander_enabled(type_flags)
            {
                let center_and_radius = wander_origin(details.location1, details.location2, details.package_type, i, &self.actors, items, player_position);
                if let Some((center, radius)) = center_and_radius {
                    let actor = &mut self.actors[i];
                    for _ in 0..10 {
                        let angle = random_unit(&mut actor.rng) * core::f32::consts::TAU;
                        let distance = random_unit(&mut actor.rng).sqrt() * radius;
                        let goal = [center[0] + angle.cos() * distance, center[1] + angle.sin() * distance, center[2]];
                        planned = step_to_timed(actor, goal, 0.0, nav, &mut nav_us);
                        if planned > 0 { break; }
                    }
                }
            } else if planned == 0 {
                // c-361: a Travel package to a furniture ref walks to its nearest enabled marker and uses it on arrival
                // (GECK Travel: a furniture location is sat/slept in; Doc's VCG01 chair script waits for IsCurrentFurnitureRef).
                let seat = (details.package_type == 6 && details.location1.kind == 0).then(|| self.furniture.iter().find(|f| f.reference == details.location1.value)).flatten()
                    .and_then(|f| f.seat.as_deref().and_then(|s| s.nearest_marker(self.actors[i].position)).map(|m| (f.reference, f.base_id, m)));
                if let Some((furniture, base, (marker, heading, marker_id, _seat_point, _seat_dz))) = seat {
                // c-367: an entry point off the navmesh is approached at its nearest mesh point (as close as the mesh allows).
                let snapped = nav.nearest_point(marker).filter(|p| (p[0] - marker[0]).hypot(p[1] - marker[1]) <= 96.0);
                    let actor = &mut self.actors[i];
                    let dx = (actor.position[0] - marker[0], actor.position[1] - marker[1]);
                    let at_snapped = snapped.is_some_and(|p| (actor.position[0] - p[0]).hypot(actor.position[1] - p[1]) <= 16.0);
                    if dx.0 * dx.0 + dx.1 * dx.1 <= 48.0 * 48.0 || at_snapped {
                        actor.position = marker;
                        actor.rotation[2] = heading;
                        actor.seated_on = furniture;
                        actor.path_len = 0;
                        actor.path_at = 0;
                        self.furniture_events.push((actor.reference_form_id, game::host::FurnitureState { sitting_state: 3, marker_id, furniture_ref_id: furniture, furniture_obj_id: base }));
                        super::log_line(&format!("furniture: {:08X} uses {furniture:08X} marker {marker_id}", actor.reference_form_id));
                        // c-368: the getting-on clip once (kind 3 seat, 6 bed), then the loop (1 / 4).
                        let looped = if marker_id >= 11 { 1 } else { 4 };
                        match self.set_clip_kind(i, looped + 2) {
                            Some(seconds) if seconds > 0.0 => { self.actors[i].enter_left = seconds; self.actors[i].loop_after = looped; }
                            _ => { self.set_clip_kind(i, looped); }
                        }
                        continue;
                    }
                    planned = step_to_timed(actor, marker, 0.0, nav, &mut nav_us);
                    if planned == 0 { if let Some(p) = snapped { planned = step_to_timed(actor, p, 0.0, nav, &mut nav_us); } }
                } else {
                let goal = package_goal(details, i, &self.actors, items, player_position);
                if let Some(goal) = goal {
                    let actor = &mut self.actors[i];
                    planned = step_to_timed(actor, goal, 0.0, nav, &mut nav_us);
                }
                }
            }
            self.actors[i].repath_timer = if planned == 0 { 2.0 } else { 0.0 };
            if !self.actors[i].logged_choice {
                log_package_choice(ref_id, &self.actors[i].base_edid, package_id, details.package_type, planned);
                self.actors[i].logged_choice = true;
            }
        }
        // c-368: getting-on clip finished → its loop.
        for i in 0..self.actors.len() {
            if self.actors[i].enter_left > 0.0 {
                self.actors[i].enter_left -= dt;
                if self.actors[i].enter_left <= 0.0 { let k = self.actors[i].loop_after; self.set_clip_kind(i, k); }
            }
        }
        // c-367: walking actors play the walk loop, standing ones the idle (seated ones keep their furniture loop).
        for i in 0..self.actors.len() {
            let actor = &self.actors[i];
            if actor.seated_on != 0 || actor.dead { continue; }
            let want = if actor.path_at < actor.path_len && actor.pause_timer <= 0.0 { 2 } else { 0 };
            if want != actor.clip_kind { self.set_clip_kind(i, want); }
        }
        self.last_nav_us = nav_us;
        self.last_package_us = (update_started.elapsed().as_micros() as u64).saturating_sub(nav_us);
    }
    /// c-361: furniture rows of the loaded cells (the pick cache's `.furn` rows).
    /// c-367: reference positions for package locations (copied only when the loaded set changes).
    pub fn set_ref_positions(&mut self, positions: &std::collections::HashMap<u32, [f32; 4]>) {
        REF_POSITIONS.with(|m| { let mut m = m.borrow_mut(); if m.len() != positions.len() || positions.keys().next().is_some_and(|k| !m.contains_key(k)) { *m = positions.clone(); } });
    }
    pub fn set_furniture(&mut self, rows: &[crate::pick::Activator]) {
        let key = (rows.len(), rows.first().map_or(0, |r| r.reference), rows.last().map_or(0, |r| r.reference));
        if key == self.furniture_key { return; }
        self.furniture_key = key;
        self.furniture.clear();
        self.furniture.extend(rows.iter().filter(|r| r.seat.is_some()).cloned());
    }
    /// c-365: play the actor's clip of `kind` (1 sit loop, 4 sleep loop, 0 standing idle) when its cell's ANM1 has one.
    /// Returns the new clip's duration in seconds when the cell has a row of that kind.
    fn set_clip_kind(&mut self, i: usize, kind: u8) -> Option<f32> {
        let actor = &self.actors[i];
        let row = self.animation_sidecars.iter().find(|s| s.cell_name == actor.owner_cell)
            .and_then(|s| AnimFile::view(&s.bytes).ok().and_then(|f| find_animation_row_kind(&f, actor.reference_form_id, actor.base_form_id, kind).map(|r| (r, f.actor(r).map_or(0, |c| c.duration_ms())))));
        let mut seconds = None;
        if let Some((row, ms)) = row { self.actors[i].animation_row = Some(row); self.actors[i].clip_start = f32::NAN; seconds = Some(ms as f32 / 1000.0); }
        self.actors[i].clip_kind = kind;
        self.actors[i].enter_left = 0.0;
        seconds
    }
    pub fn update_times_us(&self) -> (u64, u64) {
        (self.last_nav_us, self.last_package_us)
    }
}

fn upload_mesh(
    gl: &mut dyn Gl,
    material_id: u32,
    raw_vertices: &[u8],
    vertex_count: usize,
    with_skin_normals: bool,
) -> Result<(GpuChunk, Option<(Vec<u8>, Vec<u8>)>), String> {
    if raw_vertices.len() != vertex_count * ACT1_VERTEX_STRIDE || vertex_count > 65_532 {
        return Err("ACT1 mesh upload span is invalid".into());
    }
    let mut vertices = Vec::with_capacity(vertex_count * if with_skin_normals { 36 } else { 24 });
    let mut indices = Vec::with_capacity(vertex_count * 2);
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for i in 0..vertex_count {
        let at = i * ACT1_VERTEX_STRIDE;
        for axis in 0..3 {
            let p = f32_at(raw_vertices, at + axis * 4).ok_or("ACT1 vertex position truncated")?;
            if !p.is_finite() { return Err("ACT1 vertex contains non-finite position".into()); }
            min[axis] = min[axis].min(p);
            max[axis] = max[axis].max(p);
            vertices.extend_from_slice(&p.to_le_bytes());
        }
        // ACT1 vertex layout: position[3], normal[3], UV[2], RGBA[4].
        vertices.extend_from_slice(&raw_vertices[at + 24..at + 32]);
        vertices.extend_from_slice(&raw_vertices[at + 32..at + 36]);
        indices.extend_from_slice(&(i as u16).to_le_bytes());
    }
    if with_skin_normals {
        for i in 0..vertex_count {
            let at = i * ACT1_VERTEX_STRIDE;
            vertices.extend_from_slice(&raw_vertices[at + 12..at + 24]);
        }
    }
    let vbo = gl.gen_buffer();
    let ibo = gl.gen_buffer();
    gl.buffer_data(false, vbo, &vertices);
    gl.buffer_data(true, ibo, &indices);
    let skin_buffers = if with_skin_normals {
        let baked_buffer = vertices.clone();
        Some((vertices, baked_buffer))
    } else { None };
    Ok((GpuChunk {
        vbo,
        ibo,
        index_count: vertex_count as i32,
        material: material_id,
        aabb_min: min,
        aabb_max: max,
        lod1_offset: 0,
        lod1_count: 0,
        size_class: vpak::CLASS_NONE,
        flags: 0,
        far_group: vpak::FAR_NONE,
        group_center: [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5, (min[2] + max[2]) * 0.5],
        lod_state: std::cell::Cell::new(0),
    }, skin_buffers))
}
fn resolve_reference(
    form_id: u32,
    actors: &[ActorState],
    items: &[super::PlacedItem],
    player_position: [f32; 3],
) -> Option<[f32; 3]> {
    if form_id == PLAYER_REF_ID { return Some(player_position); }
    if let Some(actor) = actors.iter().find(|a| a.reference_form_id == form_id) {
        return Some(actor.position);
    }
    items.iter().find(|item| item.form_id == form_id).map(|item| item.pos)
        .or_else(|| REF_POSITIONS.with(|m| m.borrow().get(&form_id).map(|p| [p[0], p[1], p[2]])))
}
thread_local! {
    /// c-367: placed reference positions of the loaded cells (pick cache `.refs`), for package locations naming any ref.
    static REF_POSITIONS: std::cell::RefCell<std::collections::HashMap<u32, [f32; 4]>> = std::cell::RefCell::new(std::collections::HashMap::new());
}
fn location_center(
    location: PackageLocation,
    actor_index: usize,
    actors: &[ActorState],
    items: &[super::PlacedItem],
    player_position: [f32; 3],
) -> Option<[f32; 3]> {
    let actor = actors.get(actor_index)?;
    match location.kind {
        0 => resolve_reference(location.value, actors, items, player_position),
        2 => Some(actor.position),
        3 => Some(actor.initial_position),
        _ => None,
    }
}
fn wander_origin(
    first: PackageLocation,
    second: PackageLocation,
    package_type: u8,
    actor_index: usize,
    actors: &[ActorState],
    items: &[super::PlacedItem],
    player_position: [f32; 3],
) -> Option<([f32; 3], f32)> {
    // Sandbox PLDT is its starting location; PLD2 is its Wander Location.
    // A regular Wander package uses PLDT as its primary location.
    let locations = if package_type == 12 { [second, first] } else { [first, second] };
    for location in locations {
        let radius = location.radius.max(0) as f32;
        if radius > 0.0 {
            if let Some(center) = location_center(location, actor_index, actors, items, player_position) {
                return Some((center, radius));
            }
        }
    }
    None
}
fn package_goal(
    details: PackageDetails,
    actor_index: usize,
    actors: &[ActorState],
    items: &[super::PlacedItem],
    player_position: [f32; 3],
) -> Option<[f32; 3]> {
    for target in [details.target1, details.target2] {
        // PTDT type 0 is a specific reference. Other PTDT selectors need
        // linked-reference / object-type data not present in the Vita sidecars.
        if target.kind == 0 && target.value != 0 {
            if let Some(position) = resolve_reference(target.value, actors, items, player_position) {
                return Some(position);
            }
        }
    }
    location_center(details.location1, actor_index, actors, items, player_position)
        .or_else(|| location_center(details.location2, actor_index, actors, items, player_position))
}
fn distance3(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}
fn package_wander_enabled(type_flags: u16) -> bool {
    type_flags & PACKAGE_FLAG_NO_WANDERING == 0
}
fn random_unit(state: &mut u32) -> f32 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = if x == 0 { 0xA341_316C } else { x };
    (*state as f64 / u32::MAX as f64) as f32
}
fn sandbox_marker_duration(
    rng: &mut u32,
    duration_base: f32,
    idle_marker_multiplier: f32,
    duration_range: f32,
) -> f32 {
    let nominal = duration_base.max(0.0) * idle_marker_multiplier.max(0.0);
    if !nominal.is_finite() { return 0.0; }
    let range = if duration_range.is_finite() { duration_range.clamp(0.0, 1.0) } else { 0.0 };
    let spread = nominal * range;
    nominal - spread + random_unit(rng) * spread * 2.0
}
fn log_sandbox_marker_target(
    ref_id: u32,
    edid: &str,
    marker_ref: u32,
    position: [f32; 3],
    yaw: f32,
    path_len: usize,
) {
    let mut line = StackLog::new();
    let _ = write!(
        &mut line,
        "npc {ref_id:08X} {edid}: sandbox marker {marker_ref:08X} target=({:.1},{:.1},{:.1}) yaw={:.3} path={path_len}",
        position[0], position[1], position[2], yaw,
    );
    super::log_line(line.as_str());
}
/// Plan across NAV1 triangles and advance this actor without allocating.
pub fn step_to(actor: &mut ActorState, target: [f32; 3], dt: f32, navmesh: &NavMesh) -> usize {
    if actor.dead { return 0; }
    let walk_speed = actor.walk_speed;
    let turn_rate = actor.turn_rate_degrees;
    crate::nav::step_to(
        &mut actor.position,
        &mut actor.rotation,
        &mut actor.path,
        &mut actor.path_len,
        &mut actor.path_at,
        target,
        dt,
        navmesh,
        walk_speed,
        turn_rate,
    )
}
fn step_to_timed(
    actor: &mut ActorState,
    target: [f32; 3],
    dt: f32,
    navmesh: &NavMesh,
    nav_us: &mut u64,
) -> usize {
    let started = Instant::now();
    let result = step_to(actor, target, dt, navmesh);
    *nav_us = (*nav_us).saturating_add(started.elapsed().as_micros() as u64);
    result
}
fn move_actor(actor: &mut ActorState, dt: f32) {
    if actor.dead { return; }
    crate::nav::advance_path(
        &mut actor.position,
        &mut actor.rotation,
        &actor.path,
        actor.path_len,
        &mut actor.path_at,
        dt,
        actor.walk_speed,
        actor.turn_rate_degrees,
    );
}

pub fn load_navmesh(data_dir: &str, cell_name: &str) -> Option<NavMesh> {
    let path = cells::cell_dir(data_dir, &cell_name).join(format!("{cell_name}.nav"));
    let bytes = match cells::read_file(&path) {
        Ok(bytes) => bytes,
        Err(error) => {
            super::log_line(&format!("nav {} unavailable: {error}", path.display()));
            return None;
        }
    };
    match NavMesh::parse(&bytes) {
        Ok(nav) => {
            super::log_line(&format!("nav {}: {} triangles", cell_name, nav.triangle_count()));
            Some(nav)
        }
        Err(error) => {
            super::log_line(&format!("nav {} invalid: {error}", cell_name));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u16(out: &mut Vec<u8>, value: u16) { out.extend_from_slice(&value.to_le_bytes()); }
    fn put_u32(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_le_bytes()); }
    fn put_f32(out: &mut Vec<u8>, value: f32) { out.extend_from_slice(&value.to_le_bytes()); }

    fn location_test_actor() -> ActorState {
        ActorState {
            reference_form_id: 1,
            base_form_id: 2,
            owner_cell: String::new(),
            base_edid: String::new(),
            display_name: String::new(),
            skeleton_path: String::new(),
            position: [10.0, 20.0, 30.0],
            initial_position: [1.0, 2.0, 3.0],
            initial_rotation: [0.0; 3],
            rotation: [0.0; 3],
            meshes: Vec::new(),
            skeleton_bones: Vec::new(),
            animation_bone_count: 0,
            dead: false,
            animation_row: None,
            pose_matrices: Vec::new(),
            path: [[0.0; 3]; MAX_PATH],
            path_len: 0,
            path_at: 0,
            walk_speed: 77.0,
            turn_rate_degrees: 90.0,
            active_package: 0,
            package_type: 0xFF,
            repath_timer: 0.0,
            pause_timer: 0.0,
            sandbox_start_done: false,
            path_to_sandbox_start: false,
            path_to_sandbox_marker: false,
            sandbox_marker_ref: None,
            sandbox_marker_yaw: 0.0,
            rng: 1,
            talk_bound: false,
            logged_choice: false,
            logged_default: false,
            forced_dialogue_topic: None,
            dialogue_request: None,
            dialogue_started: false,
            skin_check_reported: false,
            skin_frame_us: 0,
            seated_on: 0, clip_kind: 0, clip_start: 0.0, enter_left: 0.0, loop_after: 0,
        }
    }
    struct DeadTestWorld;
    impl World for DeadTestWorld {
        fn quest_stage(&self, _quest_id: u32) -> u8 { 0 }
        fn quest_var(&self, _quest_id: u32, _var_index: u32) -> f32 { 0.0 }
        fn actor_value(&self, _who: u32, _av_code: u32) -> f32 { 0.0 }
        fn item_count(&self, _who: u32, _item_id: u32) -> i32 { 0 }
        fn is_sex(&self, _who: u32) -> u8 { 0 }
        fn in_cell(&self, _who: u32, _cell_id: u32) -> bool { false }
        fn is_dead(&self, _who: u32) -> bool { false }
        fn is_in_faction(&self, _who: u32, _faction_id: u32) -> bool { false }
        fn random_percent(&self) -> f32 { 0.0 }
    }
    fn empty_pkg1() -> Vec<u8> {
        let mut out = b"PKG1".to_vec();
        put_u16(&mut out, 1);
        put_u16(&mut out, 44);
        for _ in 0..4 { put_u32(&mut out, 0); }
        for _ in 0..5 { put_u32(&mut out, 44); }
        out
    }
    #[test]
    fn death_stops_actor_ai_and_walking_but_keeps_body_and_pose() {
        let mut actor = location_test_actor();
        actor.active_package = 0x0100_9000;
        actor.package_type = 5;
        actor.path_len = 1;
        actor.path_at = 0;
        actor.path[0] = [100.0, 200.0, 300.0];
        actor.walk_speed = 77.0;
        actor.animation_row = Some(0);
        actor.pose_matrices.push(Mat4::identity());
        let position = actor.position;
        let rotation = actor.rotation;
        let pose = actor.pose_matrices.clone();
        let mut actors = ActorSet::empty();
        actors.actors.push(actor);
        assert!(actors.mark_dead(1));
        assert_eq!(actors.is_dead(1), Some(true));
        let mut speed_queries = 0;
        actors.set_walking_tuning(77.0, 90.0, &mut |_| {
            speed_queries += 1;
            100.0
        });
        assert_eq!(speed_queries, 0);
        let package_bytes = empty_pkg1();
        let packages = PackageTable::parse(&package_bytes).unwrap();
        let mut package_callbacks = 0;
        actors.update(
            None,
            Some(&packages),
            &DeadTestWorld,
            &[],
            [0.0; 3],
            0.016,
            GameTime { month: None, day_of_month: None, day_of_week: 0, hour: 12.0 },
            &mut |_, _, _| package_callbacks += 1,
        );
        assert_eq!(package_callbacks, 0);
        assert_eq!(actors.actors.len(), 1);
        let corpse = &actors.actors[0];
        assert!(corpse.dead);
        assert_eq!(corpse.active_package, 0);
        assert_eq!(corpse.path_len, 0);
        assert_eq!(corpse.path_at, 0);
        assert_eq!(corpse.walk_speed, 0.0);
        assert_eq!(corpse.position, position);
        assert_eq!(corpse.rotation, rotation);
        assert_eq!(corpse.pose_matrices, pose);
        assert_eq!(corpse.animation_row, Some(0));
        assert!(!actors.mark_dead(1));
    }
    #[test]
    fn player_combat_override_stops_sandbox_and_turns_without_walking() {
        let mut actor = location_test_actor();
        actor.active_package = 0x0100_9000;
        actor.package_type = 12;
        actor.path_len = 1;
        actor.path_at = 0;
        actor.path[0] = [100.0, 200.0, 300.0];
        actor.path_to_sandbox_start = true;
        actor.path_to_sandbox_marker = true;
        actor.sandbox_marker_ref = Some(0x0100_1234);
        let start = actor.position;

        ActorSet::apply_combat_override(
            &mut actor, PLAYER_REF_ID, [50.0, 20.0, 30.0], 1.0,
        );

        assert_eq!(actor.position, start);
        assert_eq!(actor.active_package, 0);
        assert_eq!(actor.package_type, 0xFF);
        assert_eq!(actor.path_len, 0);
        assert_eq!(actor.path_at, 0);
        assert!(!actor.path_to_sandbox_start);
        assert!(!actor.path_to_sandbox_marker);
        assert_eq!(actor.sandbox_marker_ref, None);
        assert!((actor.rotation[2] - core::f32::consts::FRAC_PI_2).abs() < 1.0e-4);
    }
    fn hand_built_act1() -> Vec<u8> {
        let mut strings = b"GSSunnySmilesSunny Smilesmeshes\\characters\\_male\\skeleton.nif".to_vec();
        let actor_strings_len = strings.len();
        let source_path = b"characters\\head\\mouthhuman.nif";
        let source_path_at = strings.len() as u32;
        strings.extend_from_slice(source_path);
        let strings_at = ACT1_HEADER + ACT1_ACTOR_STRIDE + ACT1_SHAPE_STRIDE + 3 * ACT1_VERTEX_STRIDE;
        let mut out = Vec::new();
        out.extend_from_slice(ACT1_MAGIC);
        put_u16(&mut out, ACT1_VERSION_V2);
        put_u16(&mut out, ACT1_HEADER as u16);
        put_u32(&mut out, 1);
        put_u32(&mut out, 1);
        put_u32(&mut out, 3);
        put_u32(&mut out, ACT1_HEADER as u32);
        put_u32(&mut out, (ACT1_HEADER + ACT1_ACTOR_STRIDE) as u32);
        put_u32(&mut out, (ACT1_HEADER + ACT1_ACTOR_STRIDE + ACT1_SHAPE_STRIDE) as u32);
        put_u32(&mut out, strings_at as u32);
        put_u32(&mut out, strings.len() as u32);
        // Actor row: ref/base IDs, transform, one shape, then three string spans.
        put_u32(&mut out, 0x0100_1234);
        put_u32(&mut out, 0x000A_1234);
        for v in [10.0, 20.0, 30.0, 0.0, 0.0, 0.25] { put_f32(&mut out, v); }
        put_u32(&mut out, 0);
        put_u32(&mut out, 1);
        put_u32(&mut out, 0); put_u32(&mut out, 13);
        put_u32(&mut out, 13); put_u32(&mut out, 12);
        put_u32(&mut out, 25); put_u32(&mut out, (actor_strings_len - 25) as u32);
        put_u32(&mut out, 0); put_u32(&mut out, 0); put_u32(&mut out, 3);
        put_u32(&mut out, source_path_at);
        put_u32(&mut out, source_path.len() as u32);
        for p in [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
            for v in p { put_f32(&mut out, v); }
            for v in [0.0, 0.0, 1.0] { put_f32(&mut out, v); }
            for v in [0.0, 0.0] { put_f32(&mut out, v); }
            out.extend_from_slice(&[255, 255, 255, 255]);
        }
        out.extend_from_slice(&strings);
        out
    }

    #[test]
    fn parses_hand_built_actor_shape_and_optional_strings() {
        let bytes = hand_built_act1();
        let file = ActorFile::parse(&bytes).unwrap();
        let actor = file.actor(0).unwrap();
        assert_eq!(actor.reference_form_id, 0x0100_1234);
        assert_eq!(actor.base_form_id, 0x000A_1234);
        assert_eq!(actor.position, [10.0, 20.0, 30.0]);
        assert_eq!(actor.base_edid, "GSSunnySmiles");
        assert_eq!(actor.name, "Sunny Smiles");
        assert_eq!(actor.skeleton_path, "meshes\\characters\\_male\\skeleton.nif");
        let shape = file.shape(0).unwrap();
        assert_eq!(shape.source_path, "characters\\head\\mouthhuman.nif");
        assert_eq!(shape.material_id, 0);
        assert_eq!(shape.vertex_count, 3);
        assert_eq!(file.vertex_bytes(0, 3).unwrap().len(), 3 * ACT1_VERTEX_STRIDE);
    }

    #[test]
    fn parses_v3_skin_extension_without_changing_render_vertex_rows() {
        let mut bytes = hand_built_act1();
        bytes[4..6].copy_from_slice(&ACT1_VERSION.to_le_bytes());
        let identity = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]];
        let mut skin = Vec::new();
        skin.extend_from_slice(ACT1_SKIN_MAGIC);
        put_u32(&mut skin, 1); // shape rows
        put_u32(&mut skin, 3); // expanded vertex rows
        put_u32(&mut skin, 1); // bone rows
        put_u32(&mut skin, 4); // UTF-8 name bytes
        put_u32(&mut skin, 0); // shape's first global bone
        put_u16(&mut skin, 1); // shape bone count
        put_u16(&mut skin, 0); // reserved
        for row in identity { for value in row { put_f32(&mut skin, value); } }
        put_u32(&mut skin, 17); // selected skeleton's NIF block index
        put_u32(&mut skin, 0);  // bone name offset
        put_u32(&mut skin, 4);  // bone name length
        for row in identity { for value in row { put_f32(&mut skin, value); } }
        for _ in 0..3 {
            skin.extend_from_slice(&[0, 0, 0, 0]);
            skin.extend_from_slice(&[255, 0, 0, 0]);
        }
        skin.extend_from_slice(b"Root");
        bytes.extend_from_slice(&skin);

        let file = ActorFile::parse(&bytes).unwrap();
        assert_eq!(file.version, ACT1_VERSION);
        assert_eq!(file.skin_shape(0).unwrap().1, 1);
        assert_eq!(file.skin_bone(0).unwrap().0, 17);
        assert_eq!(file.skin_bone(0).unwrap().1, "Root");
        assert_eq!(file.vertex_influence(2).unwrap(), ([0; 4], [255, 0, 0, 0]));
        assert_eq!(file.vertex_bytes(0, 3).unwrap().len(), 3 * ACT1_VERTEX_STRIDE);
    }

    #[test]
    fn rejects_truncated_actor_instance_tables() {
        let mut bytes = hand_built_act1();
        bytes.pop();
        assert!(ActorFile::parse(&bytes).is_err());
    }
    #[test]
    fn debug_bounds_apply_actor_model_once() {
        let mut model = [0.0f32; 16];
        model[1] = 1.0;
        model[4] = -1.0;
        model[10] = 1.0;
        model[12] = 10.0;
        model[13] = 20.0;
        model[15] = 1.0;
        let (lo, hi) = transform_bounds(&model, [0.0, 0.0, 0.0], [1.0, 2.0, 0.0]);
        assert_eq!(lo, [8.0, 20.0, 0.0]);
        assert_eq!(hi, [10.0, 21.0, 0.0]);
    }
    #[test]
    fn model_matrix_turns_local_positive_y_toward_positive_x() {
        let actor = ActorState {
            reference_form_id: 1, base_form_id: 2, base_edid: String::new(), display_name: String::new(),
            owner_cell: String::new(),
            skeleton_path: String::new(), position: [0.0; 3], initial_position: [0.0; 3],
            initial_rotation: [0.0; 3],
            rotation: [0.0, 0.0, core::f32::consts::FRAC_PI_2], meshes: Vec::new(), skeleton_bones: Vec::new(), animation_bone_count: 0,
            dead: false,
            animation_row: None, pose_matrices: Vec::new(),
            path: [[0.0; 3]; MAX_PATH], path_len: 0, path_at: 0, walk_speed: 77.0,
            turn_rate_degrees: 90.0, active_package: 0,
            package_type: 0xFF, repath_timer: 0.0, pause_timer: 0.0, sandbox_start_done: false, path_to_sandbox_start: false, rng: 1,
            path_to_sandbox_marker: false, sandbox_marker_ref: None, sandbox_marker_yaw: 0.0,
            talk_bound: false, logged_choice: false, logged_default: false,
            forced_dialogue_topic: None, dialogue_request: None, dialogue_started: false,
        };
        let m = actor.model_matrix();
        // With the baked negative-angle xyz convention, local +Y rotates to +X.
        assert!((m[4] - 1.0).abs() < 1.0e-5);
        assert!(m[5].abs() < 1.0e-5);
    }

    #[test]
    fn sandbox_uses_pld2_as_wander_location_but_wander_uses_pldt() {
        let actor = location_test_actor();
        let first = PackageLocation { kind: 2, value: 0, radius: 100 };
        let second = PackageLocation { kind: 3, value: 0, radius: 250 };
        let sandbox = wander_origin(first, second, 12, 0, std::slice::from_ref(&actor), &[], [0.0; 3]).unwrap();
        assert_eq!(sandbox.0, actor.initial_position);
        assert_eq!(sandbox.1, 250.0);
        let wander = wander_origin(first, second, 5, 0, std::slice::from_ref(&actor), &[], [0.0; 3]).unwrap();
        assert_eq!(wander.0, actor.position);
        assert_eq!(wander.1, 100.0);
    }

    #[test]
    fn no_wandering_type_flag_disables_random_wander() {
        assert!(package_wander_enabled(0));
        assert!(!package_wander_enabled(0x0020));
        assert!(!package_wander_enabled(0x0021));
    }
    fn hand_built_idm1_two_markers() -> Vec<u8> {
        let mut out = b"IDM1".to_vec();
        put_u16(&mut out, 1);
        put_u16(&mut out, 12);
        put_u32(&mut out, 2);
        for (reference, base, position, yaw) in [
            (0x0100_0010, 0x0000_1000, [10.0, 0.0, 0.0], 0.25),
            (0x0100_0011, 0x0000_1001, [20.0, 0.0, 0.0], 1.0),
        ] {
            put_u32(&mut out, reference);
            put_u32(&mut out, base);
            for value in position { put_f32(&mut out, value); }
            put_f32(&mut out, yaw);
        }
        out
    }
    #[test]
    fn hand_built_idm1_selects_each_marker_without_repeating_the_last() {
        let bytes = hand_built_idm1_two_markers();
        let markers = IdleMarkerTable::parse(&bytes).unwrap();
        assert_eq!(markers.len(), 2);
        let details = PackageDetails {
            form_id: 0x0100_2000,
            package_type: 12,
            general_flags: 0,
            fallout_flags: 0,
            type_flags: 0,
            location1: PackageLocation { kind: 2, value: 0, radius: 100 },
            location2: PackageLocation { kind: 3, value: 0, radius: 100 },
            target1: game::packages::PackageTarget { kind: 0, value: 0, count_or_distance: 0, unknown: 0.0 },
            target2: game::packages::PackageTarget { kind: 0, value: 0, count_or_distance: 0, unknown: 0.0 },
        };
        let first = sandbox_idle_marker_target(
            details, [0.0; 3], [0.0; 3], 50.0, &markers, None,
        ).unwrap();
        assert_eq!(first.reference_form_id, 0x0100_0010);
        assert_eq!(first.position, [10.0, 0.0, 0.0]);
        assert_eq!(first.yaw, 0.25);
        let second = sandbox_idle_marker_target(
            details, [0.0; 3], [0.0; 3], 50.0, &markers, Some(first.reference_form_id),
        ).unwrap();
        assert_eq!(second.reference_form_id, 0x0100_0011);
        assert_eq!(second.position, [20.0, 0.0, 0.0]);
    }
    #[test]
    fn sandbox_marker_duration_uses_fnv_gmst_base_multiplier_and_range() {
        let mut rng = 1;
        let duration = sandbox_marker_duration(&mut rng, 10.0, 1.5, 0.25);
        assert!((11.25..=18.75).contains(&duration));
    }
    #[test]
    fn walk_step_uses_configured_speed_and_turn_rate() {
        let mut actor = ActorState {
            reference_form_id: 1, base_form_id: 2, base_edid: String::new(), display_name: String::new(),
            owner_cell: String::new(),
            skeleton_path: String::new(), position: [0.0; 3], initial_position: [0.0; 3],
            initial_rotation: [0.0; 3],
            rotation: [0.0; 3], meshes: Vec::new(), skeleton_bones: Vec::new(), animation_bone_count: 0, path: [[0.0; 3]; MAX_PATH],
            dead: false,
            animation_row: None, pose_matrices: Vec::new(),
            path_len: 1, path_at: 0, walk_speed: 70.0, turn_rate_degrees: 90.0, active_package: 0, package_type: 0xFF,
            repath_timer: 0.0, pause_timer: 0.0, sandbox_start_done: false, path_to_sandbox_start: false, rng: 1, talk_bound: false,
            path_to_sandbox_marker: false, sandbox_marker_ref: None, sandbox_marker_yaw: 0.0,
            logged_choice: false, logged_default: false,
            forced_dialogue_topic: None, dialogue_request: None, dialogue_started: false,
            skin_check_reported: false, skin_frame_us: 0, seated_on: 0, clip_kind: 0, clip_start: 0.0, enter_left: 0.0, loop_after: 0,
        };
        actor.path[0] = [70.0, 0.0, 0.0];
        move_actor(&mut actor, 0.1);
        assert!((actor.position[0] - 7.0).abs() < 1.0e-5);
        assert!(actor.position[1].abs() < 1.0e-5);
        assert!((actor.rotation[2] - core::f32::consts::FRAC_PI_2 / 10.0).abs() < 1.0e-5);
    }
    #[test]
    fn script_conversation_is_attached_to_the_matching_actor_and_player_only() {
        let actor = ActorState {
            reference_form_id: 0x0100_0001, base_form_id: 0x000A_0001,
            owner_cell: String::new(),
            base_edid: "TestNpc".to_string(), display_name: String::new(),
            skeleton_path: String::new(), position: [500.0, 0.0, 0.0],
            initial_position: [500.0, 0.0, 0.0], initial_rotation: [0.0; 3], skeleton_bones: Vec::new(), animation_bone_count: 0,
            dead: false,
            animation_row: None, pose_matrices: Vec::new(), rotation: [0.0; 3], meshes: Vec::new(),
            path: [[0.0; 3]; MAX_PATH], path_len: 0, path_at: 0,
            walk_speed: 77.0, turn_rate_degrees: 90.0,
            active_package: 0, package_type: 0xFF, repath_timer: 0.0,
            pause_timer: 0.0, rng: 1, talk_bound: false,
            sandbox_start_done: false, path_to_sandbox_start: false,
            path_to_sandbox_marker: false, sandbox_marker_ref: None, sandbox_marker_yaw: 0.0,
            logged_choice: false, logged_default: false,
            forced_dialogue_topic: None, dialogue_request: None, dialogue_started: false,
        };
        let mut actors = ActorSet::empty();
        actors.actors.push(actor);
        assert!(!actors.request_conversation(0x0100_0001, 0x0100_0002, 0x0100_1000));
        assert!(!actors.request_conversation(0xDEAD_BEEF, PLAYER_REF_ID, 0x0100_1000));
        assert!(actors.request_conversation(0x0100_0001, PLAYER_REF_ID, 0x0100_1000));
        assert_eq!(actors.dialogue_actor_edid(0x0100_0001), Some("TestNpc"));
        assert_eq!(actors.actors[0].forced_dialogue_topic, Some(0x0100_1000));
        let request = DialogueStartRequest {
            speaker_ref: 0x0100_0001,
            package_form_id: 0x0100_2000,
            topic_form_id: 0x0100_1000,
        };
        actors.actors[0].dialogue_request = Some(request);
        assert_eq!(actors.pop_dialogue_request(), Some(request));
        assert!(actors.pop_dialogue_request().is_none());
    }
    #[test]
    fn cpu_skinning_blends_a_two_bone_mesh_and_preserves_render_attributes() {
        let vertices = [
            ActorBindVertex { position: [1.0, 0.0, 0.0], normal: [1.0, 0.0, 0.0] },
            ActorBindVertex { position: [0.0, 1.0, 0.0], normal: [0.0, 1.0, 0.0] },
        ];
        let influences = [
            SkinInfluence { bone_indices: [0, 1, 0, 0], weights: [255, 0, 0, 0] },
            SkinInfluence { bone_indices: [0, 1, 0, 0], weights: [128, 127, 0, 0] },
        ];
        let matrices = [
            Mat4::identity(),
            Mat4 { rows: [
                [0.0, -1.0, 0.0, 0.0],
                [1.0,  0.0, 0.0, 0.0],
                [0.0,  0.0, 1.0, 0.0],
                [0.0,  0.0, 0.0, 1.0],
            ] },
        ];
        let attributes = [[0x31u8; 12], [0x72u8; 12]];
        let mut upload = vec![0u8; 2 * 36];
        upload[12..24].copy_from_slice(&attributes[0]);
        upload[36..48].copy_from_slice(&attributes[1]);
        let budget_started = Instant::now();
        let mut budget_exceeded = false;
        assert!(skin_mesh_cpu(
            &vertices, &influences, &matrices, &mut upload,
            &budget_started, 0, &mut budget_exceeded,
        ));
        assert!(!budget_exceeded);
        let mut budget_upload = vec![0xA5u8; 2 * 36];
        let mut already_over_budget = false;
        assert!(!skin_mesh_cpu(
            &vertices, &influences, &matrices, &mut budget_upload,
            &budget_started, NPC_SKIN_BUDGET_US, &mut already_over_budget,
        ));
        assert!(already_over_budget);
        assert!(budget_upload.iter().all(|byte| *byte == 0xA5));
        assert!((f32_at(&upload, 0).unwrap() - 1.0).abs() < 1.0e-5);
        assert!((f32_at(&upload, 24).unwrap() - (-127.0 / 255.0)).abs() < 1.0e-5);
        assert!((f32_at(&upload, 28).unwrap() - (128.0 / 255.0)).abs() < 1.0e-5);
        assert!((f32_at(&upload, 48).unwrap() - 1.0).abs() < 1.0e-5);
        let expected_normal_x = -127.0f32 / (127.0f32 * 127.0 + 128.0 * 128.0).sqrt();
        let expected_normal_y = 128.0f32 / (127.0f32 * 127.0 + 128.0 * 128.0).sqrt();
        assert!((f32_at(&upload, 60).unwrap() - expected_normal_x).abs() < 1.0e-4);
        assert!((f32_at(&upload, 64).unwrap() - expected_normal_y).abs() < 1.0e-4);
        assert_eq!(&upload[12..24], &attributes[0]);
        assert_eq!(&upload[36..48], &attributes[1]);
    }
    #[test]
    fn two_bone_skinning_blends_a_quarter_turn() {
        let poses = [
            SkinLocalPose::identity(),
            skin_pose_from_quantized(game::anm::QuantizedTransform {
                translation: [0, 0, 0],
                // ANM1 w,x,y,z quaternion for a 90-degree turn around +Z.
                rotation: [23170, 0, 0, 23170],
                scale: 4096,
            }),
        ];
        let parents = [-1i16, 0];
        let inverse_bind = [skin_matrix_identity(); 2];
        let root_parent_to_skin = skin_matrix_identity();
        let mut matrices = [skin_matrix_identity(); 2];
        assert!(build_bone_skin_matrices(
            &poses,
            &parents,
            &inverse_bind,
            &root_parent_to_skin,
            &mut matrices,
        ));

        let turned = skin_matrix_point(&matrices[1], [1.0, 0.0, 0.0]);
        assert!(turned[0].abs() < 2.0e-4);
        assert!((turned[1] - 1.0).abs() < 2.0e-4);

        // One mesh vertex is split between the unmoved root and its rotated child.
        let (position, normal) = skin_vertex(
            [1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0, 1, 0, 0],
            [128, 127, 0, 0],
            &matrices,
        ).unwrap();
        let expected_x = 128.0 / 255.0;
        let expected_y = 127.0 / 255.0;
        assert!((position[0] - expected_x).abs() < 2.0e-4);
        assert!((position[1] - expected_y).abs() < 2.0e-4);
        let expected_len = (expected_x * expected_x + expected_y * expected_y).sqrt();
        assert!((normal[0] - expected_x / expected_len).abs() < 2.0e-4);
        assert!((normal[1] - expected_y / expected_len).abs() < 2.0e-4);
    }
    #[test]
    fn distant_skin_sampling_uses_ini_lod_distance_without_changing_near_rate() {
        assert_eq!(skin_update_interval(499.0, 500.0), 0.0);
        assert!((skin_update_interval(501.0, 500.0) - 1.0 / 30.0).abs() < 1.0e-6);
    }
    #[test]
    fn skin_culling_rejects_behind_camera_offscreen_and_beyond_render_far_plane() {
        let identity = [
            1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            0.0, 0.0, 0.0, 1.0,
        ];
        let forward = [1.0, 0.0, 0.0];
        let right = [0.0, -1.0, 0.0];
        let camera = [0.0, 0.0, 0.0];
        assert!(skin_bounds_in_view(
            &identity, [99.0, -1.0, -1.0], [101.0, 1.0, 1.0],
            camera, forward, right, 70.0, 16.0 / 9.0,
        ));
        assert!(!skin_bounds_in_view(
            &identity, [-101.0, -1.0, -1.0], [-99.0, 1.0, 1.0],
            camera, forward, right, 70.0, 16.0 / 9.0,
        ));
        assert!(!skin_bounds_in_view(
            &identity, [99.0, 999.0, -1.0], [101.0, 1001.0, 1.0],
            camera, forward, right, 70.0, 16.0 / 9.0,
        ));
        assert!(!skin_bounds_in_view(
            &identity, [6099.0, -1.0, -1.0], [6101.0, 1.0, 1.0],
            camera, forward, right, 70.0, 16.0 / 9.0,
        ));
    }
    #[test]
    fn baked_pose_restore_copies_initial_upload_byte_for_byte() {
        // upload_mesh stores all 24-byte render rows first, then the 12-byte normal tail.
        let mut baked_upload = Vec::with_capacity(3 * 36);
        for vertex in 0..3 {
            for byte in 0..24 {
                baked_upload.push((vertex * 24 + byte) as u8);
            }
        }
        for vertex in 0..3 {
            for byte in 0..12 {
                baked_upload.push((0x80 + vertex * 12 + byte) as u8);
            }
        }
        let mut upload = vec![0xA5; baked_upload.len()];
        assert!(restore_baked_pose(&baked_upload, &mut upload));
        assert_eq!(upload, baked_upload);
    }
    #[test]
    fn pose_hash_is_stable_and_tracks_matrix_changes() {
        let pose = [Mat4::identity()];
        let original = skin_pose_hash(&pose);
        assert_eq!(original, skin_pose_hash(&pose));
        let mut changed = Mat4::identity();
        changed.rows[0][3] = 1.0;
        assert_ne!(original, skin_pose_hash(&[changed]));
    }
}
