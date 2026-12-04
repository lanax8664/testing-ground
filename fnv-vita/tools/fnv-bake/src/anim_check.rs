//! Host-side validation that ANM1 at t=0 reproduces the ACT1 v4 baked pose.
//! Uses `nif::skin`, the same pose and vertex-skinning code linked by Vita.

use game::anm::AnimFile;
use nif::skin::{pose_bones, skin_matrices_with_root_parent, skin_vertex, ActorSkeletonBone, Mat4, SkinBone};
use std::fs;
use std::path::Path;

const ACT1_HEADER: usize = 40;
const ACT1_ACTOR: usize = 64;
const ACT1_SHAPE: usize = 20;
const ACT1_VERTEX: usize = 36;
const SKN3_HEADER: usize = 20;
const SKN3_SHAPE: usize = 72;
const SKN3_BONE: usize = 76;
const SKN3_INFLUENCE: usize = 8;
const SKN4_HEADER: usize = 20;
const SKN4_ACTOR: usize = 12;
const SKN4_BONE: usize = 68;
const SKN4_BIND_VERTEX: usize = 24;
const PASS_ERROR: f32 = 0.5;

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let value = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([value[0], value[1]]))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let value = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}

fn f32_at(bytes: &[u8], at: usize) -> Option<f32> {
    Some(f32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn section_end(at: usize, count: usize, stride: usize) -> Option<usize> {
    at.checked_add(count.checked_mul(stride)?)
}

fn read_string<'a>(
    bytes: &'a [u8],
    pool_at: usize,
    pool_len: usize,
    offset: u32,
    len: u32,
) -> Option<&'a str> {
    let offset = offset as usize;
    let len = len as usize;
    if offset.checked_add(len)? > pool_len {
        return None;
    }
    let start = pool_at.checked_add(offset)?;
    std::str::from_utf8(bytes.get(start..start.checked_add(len)?)?).ok()
}

#[derive(Clone, Copy)]
struct Act1 {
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
    influences_at: usize,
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
    first_shape: usize,
    shape_count: usize,
    name: &'a str,
}

#[derive(Clone, Copy)]
struct ShapeRow {
    first_vertex: usize,
    vertex_count: usize,
}

impl Act1 {
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < ACT1_HEADER || bytes.get(0..4) != Some(b"ACT1") {
            return Err("ACT1 header or magic invalid".into());
        }
        if u16_at(bytes, 4) != Some(4) || u16_at(bytes, 6) != Some(ACT1_HEADER as u16) {
            return Err("anim-check requires ACT1 version 4".into());
        }
        let actor_count = u32_at(bytes, 8).ok_or("ACT1 actor count missing")? as usize;
        let shape_count = u32_at(bytes, 12).ok_or("ACT1 shape count missing")? as usize;
        let vertex_count = u32_at(bytes, 16).ok_or("ACT1 vertex count missing")? as usize;
        let actor_at = u32_at(bytes, 20).ok_or("ACT1 actor offset missing")? as usize;
        let shape_at = u32_at(bytes, 24).ok_or("ACT1 shape offset missing")? as usize;
        let vertex_at = u32_at(bytes, 28).ok_or("ACT1 vertex offset missing")? as usize;
        let strings_at = u32_at(bytes, 32).ok_or("ACT1 string offset missing")? as usize;
        let strings_len = u32_at(bytes, 36).ok_or("ACT1 string length missing")? as usize;
        let actor_end = section_end(actor_at, actor_count, ACT1_ACTOR)
            .ok_or("ACT1 actor table overflow")?;
        let shape_end = section_end(shape_at, shape_count, ACT1_SHAPE)
            .ok_or("ACT1 shape table overflow")?;
        let vertex_end = section_end(vertex_at, vertex_count, ACT1_VERTEX)
            .ok_or("ACT1 vertex table overflow")?;
        let strings_end = strings_at.checked_add(strings_len).ok_or("ACT1 string pool overflow")?;
        if actor_at != ACT1_HEADER
            || shape_at != actor_end
            || vertex_at != shape_end
            || strings_at != vertex_end
            || strings_end > bytes.len()
        {
            return Err("ACT1 base section offsets or lengths are inconsistent".into());
        }

        let skin_at = strings_end;
        if bytes.get(skin_at..skin_at + 4) != Some(b"SKN3") {
            return Err("ACT1 v4 SKN3 extension missing".into());
        }
        let skin_header_end = skin_at.checked_add(SKN3_HEADER).ok_or("SKN3 header overflow")?;
        if u32_at(bytes, skin_at + 4).map(|v| v as usize) != Some(shape_count)
            || u32_at(bytes, skin_at + 8).map(|v| v as usize) != Some(vertex_count)
        {
            return Err("SKN3 counts differ from ACT1 base tables".into());
        }
        let skin_bone_count = u32_at(bytes, skin_at + 12).ok_or("SKN3 bone count missing")? as usize;
        let skin_names_len = u32_at(bytes, skin_at + 16).ok_or("SKN3 names length missing")? as usize;
        let skin_shapes_at = skin_header_end;
        let skin_bones_at = section_end(skin_shapes_at, shape_count, SKN3_SHAPE)
            .ok_or("SKN3 shape table overflow")?;
        let influences_at = section_end(skin_bones_at, skin_bone_count, SKN3_BONE)
            .ok_or("SKN3 bone table overflow")?;
        let skin_names_at = section_end(influences_at, vertex_count, SKN3_INFLUENCE)
            .ok_or("SKN3 influence table overflow")?;
        let skin_end = skin_names_at.checked_add(skin_names_len).ok_or("SKN3 names overflow")?;
        if skin_end > bytes.len() {
            return Err("SKN3 extension truncated".into());
        }

        for index in 0..shape_count {
            let row = skin_shapes_at + index * SKN3_SHAPE;
            let first = u32_at(bytes, row).ok_or("SKN3 shape first bone missing")? as usize;
            let count = u16_at(bytes, row + 4).ok_or("SKN3 shape bone count missing")? as usize;
            if count > 256 || first.checked_add(count).filter(|end| *end <= skin_bone_count).is_none() {
                return Err(format!("SKN3 shape {index} bone span invalid"));
            }
            for item in 0..16 {
                if !f32_at(bytes, row + 8 + item * 4)
                    .ok_or("SKN3 root-parent matrix truncated")?.is_finite()
                {
                    return Err(format!("SKN3 shape {index} root-parent matrix non-finite"));
                }
            }
        }
        for index in 0..skin_bone_count {
            let row = skin_bones_at + index * SKN3_BONE;
            let name_offset = u32_at(bytes, row + 4).ok_or("SKN3 bone name offset missing")?;
            let name_len = u32_at(bytes, row + 8).ok_or("SKN3 bone name length missing")?;
            if read_string(bytes, skin_names_at, skin_names_len, name_offset, name_len).is_none() {
                return Err(format!("SKN3 bone {index} name invalid"));
            }
            for item in 0..16 {
                if !f32_at(bytes, row + 12 + item * 4)
                    .ok_or("SKN3 inverse-bind matrix truncated")?.is_finite()
                {
                    return Err(format!("SKN3 bone {index} inverse-bind matrix non-finite"));
                }
            }
        }

        let skeleton_at = skin_end;
        if bytes.get(skeleton_at..skeleton_at + 4) != Some(b"SKN4") {
            return Err("ACT1 v4 SKN4 extension missing".into());
        }
        let skeleton_header_end = skeleton_at.checked_add(SKN4_HEADER)
            .ok_or("SKN4 header overflow")?;
        if u32_at(bytes, skeleton_at + 4).map(|v| v as usize) != Some(actor_count)
            || u32_at(bytes, skeleton_at + 8).map(|v| v as usize) != Some(vertex_count)
        {
            return Err("SKN4 counts differ from ACT1 base tables".into());
        }
        let skeleton_bone_count = u32_at(bytes, skeleton_at + 12).ok_or("SKN4 bone count missing")? as usize;
        let skeleton_names_len = u32_at(bytes, skeleton_at + 16).ok_or("SKN4 names length missing")? as usize;
        let skeleton_actors_at = skeleton_header_end;
        let skeleton_bones_at = section_end(skeleton_actors_at, actor_count, SKN4_ACTOR)
            .ok_or("SKN4 actor table overflow")?;
        let bind_vertices_at = section_end(skeleton_bones_at, skeleton_bone_count, SKN4_BONE)
            .ok_or("SKN4 bone table overflow")?;
        let skeleton_names_at = section_end(bind_vertices_at, vertex_count, SKN4_BIND_VERTEX)
            .ok_or("SKN4 bind vertex table overflow")?;
        let file_end = skeleton_names_at.checked_add(skeleton_names_len)
            .ok_or("SKN4 name pool overflow")?;
        if file_end != bytes.len() {
            return Err("SKN4 extension length does not end at EOF".into());
        }

        let file = Self {
            actor_count,
            shape_count,
            vertex_count,
            actor_at,
            shape_at,
            vertex_at,
            strings_at,
            strings_len,
            skin_shapes_at,
            skin_bones_at,
            skin_bone_count,
            influences_at,
            skin_names_at,
            skin_names_len,
            skeleton_actors_at,
            skeleton_bones_at,
            skeleton_bone_count,
            bind_vertices_at,
            skeleton_names_at,
            skeleton_names_len,
        };
        for index in 0..actor_count {
            let actor_row = actor_at + index * ACT1_ACTOR;
            for (offset_at, length_at) in [
                (actor_row + 40, actor_row + 44),
                (actor_row + 48, actor_row + 52),
                (actor_row + 56, actor_row + 60),
            ] {
                let offset = u32_at(bytes, offset_at).ok_or("ACT1 actor string offset missing")?;
                let length = u32_at(bytes, length_at).ok_or("ACT1 actor string length missing")?;
                if read_string(bytes, strings_at, strings_len, offset, length).is_none() {
                    return Err(format!("ACT1 actor {index} string is invalid"));
                }
            }
            let actor = file.actor(bytes, index).ok_or("ACT1 actor row invalid")?;
            if actor.first_shape.checked_add(actor.shape_count)
                .filter(|end| *end <= shape_count).is_none()
            {
                return Err(format!("ACT1 actor {index} shape span out of bounds"));
            }
            let skel = file.skeleton_actor(bytes, index)?;
            if skel.2 > skel.1 || skel.0.checked_add(skel.1)
                .filter(|end| *end <= skeleton_bone_count).is_none()
            {
                return Err(format!("SKN4 actor {index} skeleton span invalid"));
            }
            for local in 0..skel.1 {
                let global = skel.0 + local;
                let bone = file.skeleton_bone(bytes, global)?;
                if bone.parent_index.is_some_and(|parent| parent >= skel.1) {
                    return Err(format!("SKN4 actor {index} bone {local} parent out of bounds"));
                }
                if !bone.scale.is_finite()
                    || bone.translation.iter().any(|value| !value.is_finite())
                    || bone.rotation.iter().flatten().any(|value| !value.is_finite())
                {
                    return Err(format!("SKN4 actor {index} bone {local} transform is not finite"));
                }
            }
        }
        for index in 0..shape_count {
            let shape = file.shape(bytes, index).ok_or("ACT1 shape row invalid")?;
            if shape.first_vertex.checked_add(shape.vertex_count)
                .filter(|end| *end <= vertex_count).is_none()
            {
                return Err(format!("ACT1 shape {index} vertex span out of bounds"));
            }
            if shape.vertex_count % 3 != 0 {
                return Err(format!("ACT1 shape {index} vertex count is not triangular"));
            }
            let row = shape_at + index * ACT1_SHAPE;
            let source_offset = u32_at(bytes, row + 12).ok_or("ACT1 shape source path offset missing")?;
            let source_length = u32_at(bytes, row + 16).ok_or("ACT1 shape source path length missing")?;
            if read_string(bytes, strings_at, strings_len, source_offset, source_length).is_none() {
                return Err(format!("ACT1 shape {index} source path is invalid"));
            }
        }
        for index in 0..vertex_count {
            let baked = file.baked_position(bytes, index)?;
            let (bind_position, bind_normal) = file.bind_vertex(bytes, index)?;
            if baked.iter().any(|value| !value.is_finite())
                || bind_position.iter().any(|value| !value.is_finite())
                || bind_normal.iter().any(|value| !value.is_finite())
            {
                return Err(format!("ACT1 vertex {index} contains a non-finite position or normal"));
            }
        }
        Ok(file)
    }

    fn actor<'a>(&self, bytes: &'a [u8], index: usize) -> Option<ActorRow<'a>> {
        if index >= self.actor_count {
            return None;
        }
        let row = self.actor_at.checked_add(index.checked_mul(ACT1_ACTOR)?)?;
        Some(ActorRow {
            reference_form_id: u32_at(bytes, row)?,
            base_form_id: u32_at(bytes, row + 4)?,
            first_shape: u32_at(bytes, row + 32)? as usize,
            shape_count: u32_at(bytes, row + 36)? as usize,
            name: read_string(
                bytes,
                self.strings_at,
                self.strings_len,
                u32_at(bytes, row + 48)?,
                u32_at(bytes, row + 52)?,
            )?,
        })
    }

    fn shape(&self, bytes: &[u8], index: usize) -> Option<ShapeRow> {
        if index >= self.shape_count {
            return None;
        }
        let row = self.shape_at.checked_add(index.checked_mul(ACT1_SHAPE)?)?;
        Some(ShapeRow {
            first_vertex: u32_at(bytes, row + 4)? as usize,
            vertex_count: u32_at(bytes, row + 8)? as usize,
        })
    }

    fn skeleton_actor(&self, bytes: &[u8], index: usize) -> Result<(usize, usize, usize), String> {
        if index >= self.actor_count {
            return Err("SKN4 actor index out of bounds".into());
        }
        let row = self.skeleton_actors_at + index * SKN4_ACTOR;
        Ok((
            u32_at(bytes, row).ok_or("SKN4 first bone missing")? as usize,
            u32_at(bytes, row + 4).ok_or("SKN4 bone count missing")? as usize,
            u32_at(bytes, row + 8).ok_or("SKN4 animation bone count missing")? as usize,
        ))
    }

    fn skeleton_bone(&self, bytes: &[u8], index: usize) -> Result<ActorSkeletonBone, String> {
        if index >= self.skeleton_bone_count {
            return Err("SKN4 bone index out of bounds".into());
        }
        let row = self.skeleton_bones_at + index * SKN4_BONE;
        let parent = u32_at(bytes, row + 4).ok_or("SKN4 parent missing")?;
        let name = read_string(
            bytes,
            self.skeleton_names_at,
            self.skeleton_names_len,
            u32_at(bytes, row + 8).ok_or("SKN4 name offset missing")?,
            u32_at(bytes, row + 12).ok_or("SKN4 name length missing")?,
        ).ok_or("SKN4 bone name invalid")?;
        let mut translation = [0.0; 3];
        for axis in 0..3 {
            translation[axis] = f32_at(bytes, row + 16 + axis * 4).ok_or("SKN4 translation truncated")?;
        }
        let mut rotation = [[0.0; 3]; 3];
        for r in 0..3 {
            for c in 0..3 {
                rotation[r][c] = f32_at(bytes, row + 28 + (r * 3 + c) * 4)
                    .ok_or("SKN4 rotation truncated")?;
            }
        }
        let scale = f32_at(bytes, row + 64).ok_or("SKN4 scale missing")?;
        Ok(ActorSkeletonBone {
            skeleton_index: u32_at(bytes, row).ok_or("SKN4 skeleton index missing")?,
            parent_index: if parent == u32::MAX { None } else { Some(parent as usize) },
            name: name.to_string(),
            translation,
            rotation,
            scale,
        })
    }

    fn shape_skin(&self, bytes: &[u8], index: usize) -> Result<(usize, usize, Option<usize>, Mat4), String> {
        if index >= self.shape_count {
            return Err("SKN3 shape index out of bounds".into());
        }
        let row = self.skin_shapes_at + index * SKN3_SHAPE;
        let first = u32_at(bytes, row).ok_or("SKN3 first bone missing")? as usize;
        let count = u16_at(bytes, row + 4).ok_or("SKN3 bone count missing")? as usize;
        let root_parent_pose_index = u16_at(bytes, row + 6)
            .ok_or("SKN3 root-parent pose index missing")?
            .checked_sub(1).map(usize::from);
        let mut rows = [[0.0f32; 4]; 4];
        for r in 0..4 {
            for c in 0..4 {
                rows[r][c] = f32_at(bytes, row + 8 + (r * 4 + c) * 4)
                    .ok_or("SKN3 root-parent matrix truncated")?;
            }
        }
        Ok((first, count, root_parent_pose_index, Mat4 { rows }))
    }

    fn skin_bone(&self, bytes: &[u8], index: usize) -> Result<(u32, Mat4), String> {
        if index >= self.skin_bone_count {
            return Err("SKN3 bone index out of bounds".into());
        }
        let row = self.skin_bones_at + index * SKN3_BONE;
        let skeleton_index = u32_at(bytes, row).ok_or("SKN3 skeleton index missing")?;
        let mut rows = [[0.0f32; 4]; 4];
        for r in 0..4 {
            for c in 0..4 {
                rows[r][c] = f32_at(bytes, row + 12 + (r * 4 + c) * 4)
                    .ok_or("SKN3 inverse-bind matrix truncated")?;
            }
        }
        Ok((skeleton_index, Mat4 { rows }))
    }

    fn influence(&self, bytes: &[u8], vertex: usize) -> Result<([u8; 4], [u8; 4]), String> {
        if vertex >= self.vertex_count {
            return Err("SKN3 influence vertex out of bounds".into());
        }
        let row = self.influences_at + vertex * SKN3_INFLUENCE;
        let data = bytes.get(row..row + SKN3_INFLUENCE).ok_or("SKN3 influence truncated")?;
        Ok((
            data[0..4].try_into().map_err(|_| "SKN3 bone indices invalid")?,
            data[4..8].try_into().map_err(|_| "SKN3 weights invalid")?,
        ))
    }

    fn bind_vertex(&self, bytes: &[u8], vertex: usize) -> Result<([f32; 3], [f32; 3]), String> {
        if vertex >= self.vertex_count {
            return Err("SKN4 bind vertex out of bounds".into());
        }
        let row = self.bind_vertices_at + vertex * SKN4_BIND_VERTEX;
        let mut position = [0.0; 3];
        let mut normal = [0.0; 3];
        for axis in 0..3 {
            position[axis] = f32_at(bytes, row + axis * 4).ok_or("SKN4 bind position truncated")?;
            normal[axis] = f32_at(bytes, row + 12 + axis * 4).ok_or("SKN4 bind normal truncated")?;
        }
        Ok((position, normal))
    }

    fn baked_position(&self, bytes: &[u8], vertex: usize) -> Result<[f32; 3], String> {
        if vertex >= self.vertex_count {
            return Err("ACT1 baked vertex out of bounds".into());
        }
        let row = self.vertex_at + vertex * ACT1_VERTEX;
        Ok([
            f32_at(bytes, row).ok_or("ACT1 baked position truncated")?,
            f32_at(bytes, row + 4).ok_or("ACT1 baked position truncated")?,
            f32_at(bytes, row + 8).ok_or("ACT1 baked position truncated")?,
        ])
    }
}

#[derive(Debug)]
enum ActorStatus {
    Pass,
    Fail(String),
    Skip(String),
}

#[derive(Debug)]
struct ActorReport {
    reference_form_id: u32,
    base_form_id: u32,
    display_name: String,
    vertices: usize,
    max_error: Option<f32>,
    mean_error: Option<f64>,
    worst_bone: Option<String>,
    status: ActorStatus,
}
#[derive(Debug)]
struct BoneErrorReport {
    name: String,
    parent: Option<String>,
    vertices: usize,
    max_error: Option<f32>,
    mean_error: Option<f64>,
}
#[derive(Debug)]
struct CheckReport {
    actors: Vec<ActorReport>,
    worst_actor_name: Option<String>,
    worst_actor_bones: Vec<BoneErrorReport>,
}

fn bone_error_table(
    skeleton: &[ActorSkeletonBone],
    error_sum: &[f64],
    error_max: &[f32],
    vertex_count: &[usize],
) -> Vec<BoneErrorReport> {
    let mut order: Vec<usize> = (0..skeleton.len()).collect();
    order.sort_by_key(|&index| {
        let mut depth = 0usize;
        let mut parent = skeleton[index].parent_index;
        while let Some(parent_index) = parent {
            if parent_index >= skeleton.len() || depth >= skeleton.len() {
                break;
            }
            depth += 1;
            parent = skeleton[parent_index].parent_index;
        }
        depth
    });
    order.into_iter().map(|index| {
        let count = vertex_count[index];
        BoneErrorReport {
            name: skeleton[index].name.clone(),
            parent: skeleton[index].parent_index
                .and_then(|parent| skeleton.get(parent))
                .map(|bone| bone.name.clone()),
            vertices: count,
            max_error: (count != 0).then_some(error_max[index]),
            mean_error: (count != 0).then_some(error_sum[index] / count as f64),
        }
    }).collect()
}

fn check_bytes(act1_bytes: &[u8], anm1_bytes: &[u8]) -> Result<CheckReport, String> {
    let act1 = Act1::parse(act1_bytes)?;
    let animations = AnimFile::parse(anm1_bytes).map_err(|error| error.to_string())?;
    let mut reports = Vec::with_capacity(act1.actor_count);
    let mut worst_actor: Option<(f32, String, Vec<BoneErrorReport>)> = None;
    for actor_index in 0..act1.actor_count {
        let actor = act1.actor(act1_bytes, actor_index).ok_or("ACT1 actor row invalid")?;
        let mut skinned_shapes = 0usize;
        for shape_index in actor.first_shape..actor.first_shape + actor.shape_count {
            let (_, bone_count, _, _) = act1.shape_skin(act1_bytes, shape_index)?;
            let shape = act1.shape(act1_bytes, shape_index).ok_or("ACT1 shape row invalid")?;
            if bone_count != 0 && shape.vertex_count != 0 {
                skinned_shapes += 1;
            }
        }
        if skinned_shapes == 0 {
            reports.push(ActorReport {
                reference_form_id: actor.reference_form_id,
                base_form_id: actor.base_form_id,
                display_name: actor.name.to_string(),
                vertices: 0,
                max_error: None,
                mean_error: None,
                worst_bone: None,
                status: ActorStatus::Skip("no skinned shape".into()),
            });
            continue;
        }

        let clip_index = (0..animations.actor_count()).find(|&index| {
            animations.actor(index).is_some_and(|clip| {
                clip.reference_form_id() == actor.reference_form_id
                    && clip.base_form_id() == actor.base_form_id
                    && clip.frame_count() != 0
                    && clip.bone_count() != 0
            })
        });
        let Some(clip_index) = clip_index else {
            reports.push(ActorReport {
                reference_form_id: actor.reference_form_id,
                base_form_id: actor.base_form_id,
                display_name: actor.name.to_string(),
                vertices: 0,
                max_error: None,
                mean_error: None,
                worst_bone: None,
                status: ActorStatus::Fail("matching non-empty ANM1 clip missing".into()),
            });
            continue;
        };
        let clip = animations.actor(clip_index).ok_or("ANM1 actor row vanished")?;
        let (first_skeleton_bone, skeleton_bone_count, _) = act1.skeleton_actor(act1_bytes, actor_index)?;
        if skeleton_bone_count == 0 {
            reports.push(ActorReport {
                reference_form_id: actor.reference_form_id,
                base_form_id: actor.base_form_id,
                display_name: actor.name.to_string(),
                vertices: 0,
                max_error: None,
                mean_error: None,
                worst_bone: None,
                status: ActorStatus::Fail("skinned actor has an empty SKN4 skeleton".into()),
            });
            continue;
        }
        let mut skeleton = Vec::with_capacity(skeleton_bone_count);
        for local in 0..skeleton_bone_count {
            skeleton.push(act1.skeleton_bone(act1_bytes, first_skeleton_bone + local)?);
        }
        let mut pose = vec![Mat4::identity(); skeleton.len()];
        if let Err(error) = pose_bones(&skeleton, Some(&clip), 0.0, &mut pose) {
            reports.push(ActorReport {
                reference_form_id: actor.reference_form_id,
                base_form_id: actor.base_form_id,
                display_name: actor.name.to_string(),
                vertices: 0,
                max_error: None,
                mean_error: None,
                worst_bone: None,
                status: ActorStatus::Fail(format!("pose evaluation failed: {error:?}")),
            });
            continue;
        }

        let mut total_vertices = 0usize;
        let mut sum_error = 0.0f64;
        let mut max_error = 0.0f32;
        let mut bone_error = vec![0.0f64; skeleton.len()];
        let mut bone_weight = vec![0u64; skeleton.len()];
        let mut dominant_error_sum = vec![0.0f64; skeleton.len()];
        let mut dominant_error_max = vec![0.0f32; skeleton.len()];
        let mut dominant_vertex_count = vec![0usize; skeleton.len()];
        let mut actor_error: Option<String> = None;
        for shape_index in actor.first_shape..actor.first_shape + actor.shape_count {
            let shape = act1.shape(act1_bytes, shape_index).ok_or("ACT1 shape row invalid")?;
            let (first_skin_bone, skin_bone_count, root_parent_pose_index, root_parent_to_skin) =
                act1.shape_skin(act1_bytes, shape_index)?;
            if skin_bone_count == 0 {
                continue;
            }
            let mut skin_bones = Vec::with_capacity(skin_bone_count);
            for local_bone in 0..skin_bone_count {
                let (skeleton_index, inverse_bind) = act1.skin_bone(act1_bytes, first_skin_bone + local_bone)?;
                let Some(pose_index) = skeleton.iter().position(|bone| bone.skeleton_index == skeleton_index) else {
                    actor_error = Some(format!("shape {shape_index} skin bone references missing skeleton node {skeleton_index}"));
                    break;
                };
                skin_bones.push(SkinBone { pose_index, inverse_bind });
            }
            if actor_error.is_some() {
                break;
            }
            let mut matrices = vec![Mat4::identity(); skin_bones.len()];
            if let Err(error) = skin_matrices_with_root_parent(
                &pose, &skin_bones, root_parent_pose_index, root_parent_to_skin, &mut matrices,
            ) {
                actor_error = Some(format!("shape {shape_index} skin matrix failed: {error:?}"));
                break;
            }
            for vertex_index in shape.first_vertex..shape.first_vertex + shape.vertex_count {
                let (bind_position, bind_normal) = act1.bind_vertex(act1_bytes, vertex_index)?;
                let (bone_indices, weights) = act1.influence(act1_bytes, vertex_index)?;
                let Some((skinned_position, _skinned_normal)) = skin_vertex(
                    bind_position,
                    bind_normal,
                    bone_indices,
                    weights,
                    &matrices,
                ) else {
                    actor_error = Some(format!("shape {shape_index} vertex {vertex_index} has an invalid influence"));
                    break;
                };
                let baked_position = act1.baked_position(act1_bytes, vertex_index)?;
                let dx = skinned_position[0] - baked_position[0];
                let dy = skinned_position[1] - baked_position[1];
                let dz = skinned_position[2] - baked_position[2];
                let error = (dx * dx + dy * dy + dz * dz).sqrt();
                if !error.is_finite() {
                    actor_error = Some(format!("shape {shape_index} vertex {vertex_index} produced non-finite error"));
                    break;
                }
                max_error = max_error.max(error);
                sum_error += error as f64;
                total_vertices += 1;
                let mut dominant: Option<(usize, u8)> = None;
                for slot in 0..4 {
                    let weight = weights[slot];
                    if weight == 0 {
                        continue;
                    }
                    let Some(skin_bone) = skin_bones.get(bone_indices[slot] as usize) else {
                        actor_error = Some(format!("shape {shape_index} vertex {vertex_index} bone index out of range"));
                        break;
                    };
                    bone_error[skin_bone.pose_index] += error as f64 * weight as f64;
                    bone_weight[skin_bone.pose_index] += weight as u64;
                    if dominant.map_or(true, |(_, dominant_weight)| weight > dominant_weight) {
                        dominant = Some((skin_bone.pose_index, weight));
                    }
                }
                if actor_error.is_some() {
                    break;
                }
                if let Some((pose_index, _)) = dominant {
                    dominant_error_sum[pose_index] += error as f64;
                    dominant_error_max[pose_index] = dominant_error_max[pose_index].max(error);
                    dominant_vertex_count[pose_index] += 1;
                }
            }
            if actor_error.is_some() {
                break;
            }
        }

        if let Some(reason) = actor_error {
            reports.push(ActorReport {
                reference_form_id: actor.reference_form_id,
                base_form_id: actor.base_form_id,
                display_name: actor.name.to_string(),
                vertices: total_vertices,
                max_error: (total_vertices != 0).then_some(max_error),
                mean_error: (total_vertices != 0).then_some(sum_error / total_vertices as f64),
                worst_bone: None,
                status: ActorStatus::Fail(reason),
            });
            continue;
        }
        if total_vertices == 0 {
            reports.push(ActorReport {
                reference_form_id: actor.reference_form_id,
                base_form_id: actor.base_form_id,
                display_name: actor.name.to_string(),
                vertices: 0,
                max_error: None,
                mean_error: None,
                worst_bone: None,
                status: ActorStatus::Fail("skinned shapes contained no vertices".into()),
            });
            continue;
        }
        let worst_bone_index = bone_weight.iter().enumerate()
            .filter(|(_, weight)| **weight != 0)
            .max_by(|(a, wa), (b, wb)| {
                (bone_error[*a] / **wa as f64).total_cmp(&(bone_error[*b] / **wb as f64))
            })
            .map(|(index, _)| index);
        let worst_bone = worst_bone_index.map(|index| skeleton[index].name.clone());
        let bone_table = bone_error_table(
            &skeleton, &dominant_error_sum, &dominant_error_max, &dominant_vertex_count,
        );
        if worst_actor.as_ref().map_or(true, |(prior_max, _, _)| max_error > *prior_max) {
            worst_actor = Some((max_error, actor.name.to_string(), bone_table));
        }
        let pass = max_error < PASS_ERROR;
        reports.push(ActorReport {
            reference_form_id: actor.reference_form_id,
            base_form_id: actor.base_form_id,
            display_name: actor.name.to_string(),
            vertices: total_vertices,
            max_error: Some(max_error),
            mean_error: Some(sum_error / total_vertices as f64),
            worst_bone,
            status: if pass { ActorStatus::Pass } else { ActorStatus::Fail(format!("max error is not below {PASS_ERROR:.2}")) },
        });
    }
    let (worst_actor_name, worst_actor_bones) = match worst_actor {
        Some((_, name, bones)) => (Some(name), bones),
        None => (None, Vec::new()),
    };
    Ok(CheckReport { actors: reports, worst_actor_name, worst_actor_bones })
}

pub fn run(out_dir: &Path, cell: &str) -> Result<(), String> {
    if cell.is_empty() || cell.contains('/') || cell.contains('\\') || cell == "." || cell == ".." {
        return Err("anim-check expects a single cell basename".into());
    }
    let act1_path = out_dir.join(format!("{cell}.act1"));
    let anm1_path = out_dir.join(format!("{cell}.anm1"));
    let act1_bytes = fs::read(&act1_path).map_err(|error| format!("{}: {error}", act1_path.display()))?;
    let anm1_bytes = fs::read(&anm1_path).map_err(|error| format!("{}: {error}", anm1_path.display()))?;
    let report = check_bytes(&act1_bytes, &anm1_bytes)?;
    println!("anim-check {cell}: ACT1={} bytes ANM1={} bytes", act1_bytes.len(), anm1_bytes.len());

    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut skipped = 0usize;
    let mut tested_vertices = 0usize;
    for actor in &report.actors {
        match &actor.status {
            ActorStatus::Pass => {
                passed += 1;
                tested_vertices += actor.vertices;
                println!(
                    "  {:08X} base={:08X} {} verts={} max={:.6} mean={:.6} worstBone={} PASS",
                    actor.reference_form_id,
                    actor.base_form_id,
                    actor.display_name,
                    actor.vertices,
                    actor.max_error.unwrap_or(0.0),
                    actor.mean_error.unwrap_or(0.0),
                    actor.worst_bone.as_deref().unwrap_or("<none>"),
                );
            }
            ActorStatus::Fail(reason) => {
                failed += 1;
                tested_vertices += actor.vertices;
                println!(
                    "  {:08X} base={:08X} {} verts={} max={} mean={} worstBone={} FAIL: {}",
                    actor.reference_form_id,
                    actor.base_form_id,
                    actor.display_name,
                    actor.vertices,
                    actor.max_error.map(|value| format!("{value:.6}")).unwrap_or_else(|| "n/a".into()),
                    actor.mean_error.map(|value| format!("{value:.6}")).unwrap_or_else(|| "n/a".into()),
                    actor.worst_bone.as_deref().unwrap_or("<none>"),
                    reason,
                );
            }
            ActorStatus::Skip(reason) => {
                skipped += 1;
                println!(
                    "  {:08X} base={:08X} {} SKIP: {}",
                    actor.reference_form_id, actor.base_form_id, actor.display_name, reason,
                );
            }
        }
    }
    if let Some(name) = report.worst_actor_name.as_deref() {
        println!("  per-bone dominant-vertex errors for {name} (parent-first):");
        for bone in &report.worst_actor_bones {
            println!(
                "    {:<28} parent={} vertices={} max={} mean={}",
                bone.name,
                bone.parent.as_deref().unwrap_or("<root>"),
                bone.vertices,
                bone.max_error.map(|value| format!("{value:.6}")).unwrap_or_else(|| "n/a".into()),
                bone.mean_error.map(|value| format!("{value:.6}")).unwrap_or_else(|| "n/a".into()),
            );
        }
    }
    println!(
        "anim-check {cell}: actors={} pass={} fail={} skipped={} vertices={} threshold=max<{PASS_ERROR:.2}",
        report.actors.len(), passed, failed, skipped, tested_vertices,
    );
    if failed != 0 {
        Err(format!("anim-check failed for {failed} actor(s)"))
    } else if passed == 0 {
        Err("anim-check had no skinned actor with an ANM1 clip to validate".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u16(bytes: &mut [u8], at: usize, value: u16) {
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn put_i16(bytes: &mut [u8], at: usize, value: i16) {
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    fn put_f32(bytes: &mut [u8], at: usize, value: f32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn put_matrix(bytes: &mut [u8], at: usize, matrix: [[f32; 4]; 4]) {
        for row in 0..4 {
            for col in 0..4 {
                put_f32(bytes, at + (row * 4 + col) * 4, matrix[row][col]);
            }
        }
    }
    fn identity() -> [[f32; 4]; 4] {
        [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ]
    }

    // Includes all three ACT1 base string fields, SKN3 names and influence
    // rows, SKN4 actor/bone tables and bind vertices, plus a real ANM1 string pool.
    fn fixture() -> (Vec<u8>, Vec<u8>) {
        let mut base_strings = Vec::new();
        let mut append = |value: &str| {
            let offset = base_strings.len() as u32;
            base_strings.extend_from_slice(value.as_bytes());
            (offset, value.len() as u32)
        };
        let (edid_at, edid_len) = append("TestNpc");
        let (name_at, name_len) = append("Test NPC");
        let (skeleton_path_at, skeleton_len) = append("meshes\\actors\\test.nif");
        let (shape_path_at, shape_path_len) = append("meshes\\actors\\test.nif");
        drop(append);

        let actor_at = ACT1_HEADER;
        let shape_at = actor_at + ACT1_ACTOR;
        let vertex_at = shape_at + ACT1_SHAPE;
        let strings_at = vertex_at + 3 * ACT1_VERTEX;
        let skin_at = strings_at + base_strings.len();
        let skin_shapes_at = skin_at + SKN3_HEADER;
        let skin_bones_at = skin_shapes_at + SKN3_SHAPE;
        let influences_at = skin_bones_at + SKN3_BONE;
        let skin_names_at = influences_at + 3 * SKN3_INFLUENCE;
        let skin_names = b"Root";
        let skin_end = skin_names_at + skin_names.len();
        let skeleton_at = skin_end;
        let skeleton_actors_at = skeleton_at + SKN4_HEADER;
        let skeleton_bones_at = skeleton_actors_at + SKN4_ACTOR;
        let bind_vertices_at = skeleton_bones_at + SKN4_BONE;
        let skeleton_names_at = bind_vertices_at + 3 * SKN4_BIND_VERTEX;
        let skeleton_names = b"Root";
        let mut act1 = vec![0u8; skeleton_names_at + skeleton_names.len()];

        act1[0..4].copy_from_slice(b"ACT1");
        put_u16(&mut act1, 4, 4);
        put_u16(&mut act1, 6, ACT1_HEADER as u16);
        put_u32(&mut act1, 8, 1);
        put_u32(&mut act1, 12, 1);
        put_u32(&mut act1, 16, 3);
        put_u32(&mut act1, 20, actor_at as u32);
        put_u32(&mut act1, 24, shape_at as u32);
        put_u32(&mut act1, 28, vertex_at as u32);
        put_u32(&mut act1, 32, strings_at as u32);
        put_u32(&mut act1, 36, base_strings.len() as u32);

        put_u32(&mut act1, actor_at, 0x0100_1234);
        put_u32(&mut act1, actor_at + 4, 0x000A_0567);
        put_u32(&mut act1, actor_at + 32, 0);
        put_u32(&mut act1, actor_at + 36, 1);
        put_u32(&mut act1, actor_at + 40, edid_at);
        put_u32(&mut act1, actor_at + 44, edid_len);
        put_u32(&mut act1, actor_at + 48, name_at);
        put_u32(&mut act1, actor_at + 52, name_len);
        put_u32(&mut act1, actor_at + 56, skeleton_path_at);
        put_u32(&mut act1, actor_at + 60, skeleton_len);

        put_u32(&mut act1, shape_at, 0);
        put_u32(&mut act1, shape_at + 4, 0);
        put_u32(&mut act1, shape_at + 8, 3);
        put_u32(&mut act1, shape_at + 12, shape_path_at);
        put_u32(&mut act1, shape_at + 16, shape_path_len);

        let positions = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        for (index, position) in positions.iter().enumerate() {
            let row = vertex_at + index * ACT1_VERTEX;
            for axis in 0..3 {
                put_f32(
                    &mut act1,
                    row + axis * 4,
                    position[axis] + if axis == 0 { 1.0 } else { 0.0 },
                );
                put_f32(&mut act1, row + 12 + axis * 4, if axis == 2 { 1.0 } else { 0.0 });
            }
            act1[row + 32..row + 36].copy_from_slice(&[255, 255, 255, 255]);
        }
        act1[strings_at..strings_at + base_strings.len()].copy_from_slice(&base_strings);

        act1[skin_at..skin_at + 4].copy_from_slice(b"SKN3");
        put_u32(&mut act1, skin_at + 4, 1);
        put_u32(&mut act1, skin_at + 8, 3);
        put_u32(&mut act1, skin_at + 12, 1);
        put_u32(&mut act1, skin_at + 16, skin_names.len() as u32);
        put_u32(&mut act1, skin_shapes_at, 0);
        put_u16(&mut act1, skin_shapes_at + 4, 1);
        let mut root_parent = identity();
        root_parent[0][3] = 0.25;
        put_matrix(&mut act1, skin_shapes_at + 8, root_parent);
        put_u32(&mut act1, skin_bones_at, 0);
        put_u32(&mut act1, skin_bones_at + 4, 0);
        put_u32(&mut act1, skin_bones_at + 8, 4);
        put_matrix(&mut act1, skin_bones_at + 12, identity());
        for index in 0..3 {
            let row = influences_at + index * SKN3_INFLUENCE;
            act1[row..row + 4].copy_from_slice(&[0, 0, 0, 0]);
            act1[row + 4..row + 8].copy_from_slice(&[255, 0, 0, 0]);
        }
        act1[skin_names_at..skin_names_at + skin_names.len()].copy_from_slice(skin_names);

        act1[skeleton_at..skeleton_at + 4].copy_from_slice(b"SKN4");
        put_u32(&mut act1, skeleton_at + 4, 1);
        put_u32(&mut act1, skeleton_at + 8, 3);
        put_u32(&mut act1, skeleton_at + 12, 1);
        put_u32(&mut act1, skeleton_at + 16, skeleton_names.len() as u32);
        put_u32(&mut act1, skeleton_actors_at, 0);
        put_u32(&mut act1, skeleton_actors_at + 4, 1);
        put_u32(&mut act1, skeleton_actors_at + 8, 1);
        put_u32(&mut act1, skeleton_bones_at, 0);
        put_u32(&mut act1, skeleton_bones_at + 4, u32::MAX);
        put_u32(&mut act1, skeleton_bones_at + 8, 0);
        put_u32(&mut act1, skeleton_bones_at + 12, 4);
        for axis in 0..3 {
            put_f32(&mut act1, skeleton_bones_at + 16 + axis * 4, 0.0);
        }
        let bind_rotation = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        for row in 0..3 {
            for col in 0..3 {
                put_f32(&mut act1, skeleton_bones_at + 28 + (row * 3 + col) * 4, bind_rotation[row][col]);
            }
        }
        put_f32(&mut act1, skeleton_bones_at + 64, 1.0);
        for (index, position) in positions.iter().enumerate() {
            let row = bind_vertices_at + index * SKN4_BIND_VERTEX;
            for axis in 0..3 {
                put_f32(&mut act1, row + axis * 4, position[axis]);
                put_f32(&mut act1, row + 12 + axis * 4, if axis == 2 { 1.0 } else { 0.0 });
            }
        }
        act1[skeleton_names_at..skeleton_names_at + skeleton_names.len()].copy_from_slice(skeleton_names);

        // ANM1: one actor row, one tracked bone, one frame and a non-empty name pool.
        let mut anm1 = vec![0u8; 84];
        anm1[0..4].copy_from_slice(b"ANM1");
        put_u16(&mut anm1, 4, 1);
        put_u16(&mut anm1, 6, 24);
        put_u32(&mut anm1, 8, 1);
        put_u32(&mut anm1, 12, 24);
        put_u32(&mut anm1, 16, 80);
        put_u32(&mut anm1, 20, 4);
        put_u32(&mut anm1, 24, 0x0100_1234);
        put_u32(&mut anm1, 28, 0x000A_0567);
        put_u16(&mut anm1, 32, 1000);
        put_u16(&mut anm1, 34, 1);
        put_u16(&mut anm1, 36, 1);
        anm1[38] = 2; // Clamp cycle.
        put_u32(&mut anm1, 40, 48);
        put_u32(&mut anm1, 44, 60);
        put_u32(&mut anm1, 48, 0); // skeleton index
        put_u32(&mut anm1, 52, 0); // string pool offset
        put_u16(&mut anm1, 56, 4);
        put_u16(&mut anm1, 58, 0); // tracked
        put_u16(&mut anm1, 60, 0); // frame time
        put_i16(&mut anm1, 64, 75); // t=0 pose translates the root by 0.75.
        put_i16(&mut anm1, 66, 0);
        put_i16(&mut anm1, 68, 0);
        put_i16(&mut anm1, 70, 32767); // identity quaternion w
        put_i16(&mut anm1, 72, 0);
        put_i16(&mut anm1, 74, 0);
        put_i16(&mut anm1, 76, 0);
        put_i16(&mut anm1, 78, 4096); // unit scale
        anm1[80..84].copy_from_slice(b"Root");
        (act1, anm1)
    }

    #[test]
    fn anim_check_matches_baked_pose_using_runtime_skinning_math() {
        let (act1, anm1) = fixture();
        let report = check_bytes(&act1, &anm1).expect("synthetic ACT1/ANM1 must parse");
        assert_eq!(report.actors.len(), 1);
        let actor = &report.actors[0];
        assert!(matches!(&actor.status, ActorStatus::Pass));
        assert_eq!(actor.vertices, 3);
        assert!(actor.max_error.unwrap() < PASS_ERROR);
        assert_eq!(actor.worst_bone.as_deref(), Some("Root"));
    }

    #[test]
    fn anim_check_fails_when_baked_vertex_exceeds_half_unit_tolerance() {
        let (mut act1, anm1) = fixture();
        let first_vertex = ACT1_HEADER + ACT1_ACTOR + ACT1_SHAPE;
        put_f32(&mut act1, first_vertex, 2.0);
        let report = check_bytes(&act1, &anm1).expect("synthetic ACT1/ANM1 must parse");
        assert!(matches!(&report.actors[0].status, ActorStatus::Fail(_)));
        assert_eq!(report.actors[0].max_error, Some(1.0));
    }
    #[test]
    fn dominant_vertex_error_table_is_parent_first() {
        let make_bone = |skeleton_index, parent_index, name: &str| ActorSkeletonBone {
            skeleton_index,
            parent_index,
            name: name.to_string(),
            translation: [0.0; 3],
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            scale: 1.0,
        };
        let skeleton = vec![
            make_bone(5, Some(1), "Bip01 Finger"),
            make_bone(4, Some(2), "Bip01 NonAccum"),
            make_bone(3, None, "Bip01"),
        ];
        let rows = bone_error_table(
            &skeleton, &[8.0, 6.0, 2.0], &[5.0, 4.0, 2.0], &[2, 2, 1],
        );
        assert_eq!(rows.iter().map(|row| row.name.as_str()).collect::<Vec<_>>(),
            vec!["Bip01", "Bip01 NonAccum", "Bip01 Finger"]);
        assert_eq!(rows[2].parent.as_deref(), Some("Bip01 NonAccum"));
        assert_eq!(rows[2].vertices, 2);
        assert_eq!(rows[2].max_error, Some(5.0));
        assert_eq!(rows[2].mean_error, Some(4.0));
    }
}
