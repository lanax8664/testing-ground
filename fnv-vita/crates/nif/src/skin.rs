//! Shared ACT1/ANM1 skeletal pose and CPU skinning math.
//!
//! This is the single implementation used by the Vita renderer and the
//! host-side `fnv-bake anim-check` validator. Matrices are row-major and
//! multiply column vectors; ACT1 parent indices are actor-local indices.

use game::anm::AnimActor;

const MAX_POSE_BONES: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat4 {
    pub rows: [[f32; 4]; 4],
}

impl Mat4 {
    pub const fn identity() -> Self {
        Self {
            rows: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    pub const fn translation(value: [f32; 3]) -> Self {
        Self {
            rows: [
                [1.0, 0.0, 0.0, value[0]],
                [0.0, 1.0, 0.0, value[1]],
                [0.0, 0.0, 1.0, value[2]],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    /// Matrix product `self * rhs`.
    pub fn mul(self, rhs: Self) -> Self {
        let mut out = [[0.0f32; 4]; 4];
        for row in 0..4 {
            for col in 0..4 {
                out[row][col] = self.rows[row][0] * rhs.rows[0][col]
                    + self.rows[row][1] * rhs.rows[1][col]
                    + self.rows[row][2] * rhs.rows[2][col]
                    + self.rows[row][3] * rhs.rows[3][col];
            }
        }
        Self { rows: out }
    }

    /// Transform an affine point (implicit homogeneous coordinate 1).
    pub fn transform_point(self, point: [f32; 3]) -> [f32; 3] {
        [
            self.rows[0][0] * point[0]
                + self.rows[0][1] * point[1]
                + self.rows[0][2] * point[2]
                + self.rows[0][3],
            self.rows[1][0] * point[0]
                + self.rows[1][1] * point[1]
                + self.rows[1][2] * point[2]
                + self.rows[1][3],
            self.rows[2][0] * point[0]
                + self.rows[2][1] * point[1]
                + self.rows[2][2] * point[2]
                + self.rows[2][3],
        ]
    }
}

#[derive(Clone, Debug)]
pub struct ActorSkeletonBone {
    pub skeleton_index: u32,
    pub parent_index: Option<usize>,
    pub name: String,
    pub translation: [f32; 3],
    pub rotation: [[f32; 3]; 3],
    pub scale: f32,
}

/// One ACT1 skin bone, with its index into the actor-local pose array.
/// `pose_index` is resolved from the NIF-global `skeleton_index`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkinBone {
    pub pose_index: usize,
    pub inverse_bind: Mat4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkinningError {
    OutputLength,
    TooManyBones,
    InvalidParent,
    ParentCycle,
    InvalidClip,
    InvalidSkinBoneIndex,
}

#[derive(Clone, Copy)]
struct LocalTrs {
    translation: [f32; 3],
    /// Quaternion in ANM1 order: (w, x, y, z).
    rotation: [f32; 4],
    scale: f32,
}

/// Compute each ACT1 bone's model-space pose matrix. A missing clip, missing
/// ANM1 bone row, or `track_index == 0xFFFF` retains the ACT1 local bind TRS.
/// No heap allocation occurs.
pub fn pose_bones(
    skeleton: &[ActorSkeletonBone],
    clip: Option<&AnimActor<'_>>,
    t_seconds: f32,
    out: &mut [Mat4],
) -> Result<(), SkinningError> {
    let count = skeleton.len();
    if out.len() != count {
        return Err(SkinningError::OutputLength);
    }
    if count > MAX_POSE_BONES {
        return Err(SkinningError::TooManyBones);
    }
    for bone in skeleton {
        if bone.parent_index.is_some_and(|parent| parent >= count) {
            return Err(SkinningError::InvalidParent);
        }
    }
    let time_ms = clip
        .map(|value| clip_time_ms(value, t_seconds))
        .unwrap_or(0.0);
    let mut state = [0u8; MAX_POSE_BONES]; // 0=unseen, 1=visiting, 2=done
    let mut chain = [0usize; MAX_POSE_BONES];
    for start in 0..count {
        if state[start] == 2 {
            continue;
        }
        let mut current = start;
        let mut depth = 0usize;
        loop {
            if state[current] == 2 {
                break;
            }
            if state[current] == 1 {
                return Err(SkinningError::ParentCycle);
            }
            if depth >= MAX_POSE_BONES {
                return Err(SkinningError::TooManyBones);
            }
            state[current] = 1;
            chain[depth] = current;
            depth += 1;
            match skeleton[current].parent_index {
                Some(parent) => current = parent,
                None => break,
            }
        }
        while depth != 0 {
            depth -= 1;
            let index = chain[depth];
            let local = local_bone_matrix(&skeleton[index], clip, time_ms)?;
            out[index] = match skeleton[index].parent_index {
                Some(parent) => out[parent].mul(local),
                None => local,
            };
            state[index] = 2;
        }
    }
    Ok(())
}

/// Compute `pose[skin_bone.pose_index] * skin_bone.inverse_bind` for each
/// ACT1 skin bone. The output length must equal `skin_bones.len()`.
pub fn skin_matrices(
    pose: &[Mat4],
    skin_bones: &[SkinBone],
    out: &mut [Mat4],
) -> Result<(), SkinningError> {
    if out.len() != skin_bones.len() {
        return Err(SkinningError::OutputLength);
    }
    for bone in skin_bones {
        if bone.pose_index >= pose.len() {
            return Err(SkinningError::InvalidSkinBoneIndex);
        }
    }
    for (dst, bone) in out.iter_mut().zip(skin_bones) {
        *dst = pose[bone.pose_index].mul(bone.inverse_bind);
    }
    Ok(())
}

fn local_bone_matrix(
    bone: &ActorSkeletonBone,
    clip: Option<&AnimActor<'_>>,
    time_ms: f32,
) -> Result<Mat4, SkinningError> {
    if let Some(anim) = clip {
        for anim_index in 0..anim.bone_count() {
            let anim_bone = anim.bone(anim_index).ok_or(SkinningError::InvalidClip)?;
            if anim_bone.skeleton_index != bone.skeleton_index {
                continue;
            }
            if anim_bone.track_index.is_some() && anim.frame_count() != 0 {
                let trs = sample_anim_bone(anim, anim_index, time_ms)
                    .ok_or(SkinningError::InvalidClip)?;
                return Ok(matrix_from_quaternion(trs));
            }
            // 0xFFFF is explicitly static: use ACT1 bind TRS, not frame data.
            break;
        }
    }
    Ok(matrix_from_bind(bone))
}

fn matrix_from_bind(bone: &ActorSkeletonBone) -> Mat4 {
    let mut rows = Mat4::identity().rows;
    for row in 0..3 {
        for col in 0..3 {
            rows[row][col] = bone.rotation[row][col] * bone.scale;
        }
    }
    rows[0][3] = bone.translation[0];
    rows[1][3] = bone.translation[1];
    rows[2][3] = bone.translation[2];
    Mat4 { rows }
}

fn matrix_from_quaternion(value: LocalTrs) -> Mat4 {
    let q = normalize_quaternion(value.rotation);
    let (w, x, y, z) = (q[0], q[1], q[2], q[3]);
    let scale = value.scale;
    let mut rows = Mat4::identity().rows;
    rows[0][0] = (1.0 - 2.0 * (y * y + z * z)) * scale;
    rows[0][1] = (2.0 * (x * y - z * w)) * scale;
    rows[0][2] = (2.0 * (x * z + y * w)) * scale;
    rows[1][0] = (2.0 * (x * y + z * w)) * scale;
    rows[1][1] = (1.0 - 2.0 * (x * x + z * z)) * scale;
    rows[1][2] = (2.0 * (y * z - x * w)) * scale;
    rows[2][0] = (2.0 * (x * z - y * w)) * scale;
    rows[2][1] = (2.0 * (y * z + x * w)) * scale;
    rows[2][2] = (1.0 - 2.0 * (x * x + y * y)) * scale;
    rows[0][3] = value.translation[0];
    rows[1][3] = value.translation[1];
    rows[2][3] = value.translation[2];
    Mat4 { rows }
}

fn clip_time_ms(clip: &AnimActor<'_>, t_seconds: f32) -> f32 {
    let duration = clip.duration_ms() as f32;
    if duration <= 0.0 {
        return 0.0;
    }
    let elapsed = if t_seconds.is_finite() {
        t_seconds * 1000.0
    } else {
        0.0
    };
    match clip.cycle() {
        0 => elapsed.rem_euclid(duration),
        1 => {
            let phase = elapsed.rem_euclid(duration * 2.0);
            if phase <= duration {
                phase
            } else {
                duration * 2.0 - phase
            }
        }
        _ => elapsed.clamp(0.0, duration),
    }
}

fn sample_anim_bone(
    clip: &AnimActor<'_>,
    bone_index: usize,
    time_ms: f32,
) -> Option<LocalTrs> {
    let frame_count = clip.frame_count();
    if frame_count == 0 {
        return None;
    }
    let first_time = clip.key_time_ms(0)? as f32;
    let first = decode_transform(clip.transform(0, bone_index)?);
    if frame_count == 1 || time_ms <= first_time {
        return Some(first);
    }
    let mut lower = 0usize;
    for upper in 1..frame_count {
        let upper_time = clip.key_time_ms(upper)? as f32;
        if time_ms <= upper_time {
            let lower_time = clip.key_time_ms(lower)? as f32;
            let a = decode_transform(clip.transform(lower, bone_index)?);
            let b = decode_transform(clip.transform(upper, bone_index)?);
            let span = upper_time - lower_time;
            let amount = if span > 0.0 {
                ((time_ms - lower_time) / span).clamp(0.0, 1.0)
            } else {
                0.0
            };
            return Some(interpolate_trs(a, b, amount));
        }
        lower = upper;
    }
    Some(decode_transform(clip.transform(frame_count - 1, bone_index)?))
}

fn decode_transform(value: game::anm::QuantizedTransform) -> LocalTrs {
    LocalTrs {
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

fn interpolate_trs(a: LocalTrs, b: LocalTrs, amount: f32) -> LocalTrs {
    let mut translation = [0.0; 3];
    for axis in 0..3 {
        translation[axis] = a.translation[axis]
            + (b.translation[axis] - a.translation[axis]) * amount;
    }
    LocalTrs {
        translation,
        rotation: slerp(a.rotation, b.rotation, amount),
        scale: a.scale + (b.scale - a.scale) * amount,
    }
}

fn normalize_quaternion(value: [f32; 4]) -> [f32; 4] {
    let length_sq = value[0] * value[0]
        + value[1] * value[1]
        + value[2] * value[2]
        + value[3] * value[3];
    if !length_sq.is_finite() || length_sq <= 1.0e-12 {
        return [1.0, 0.0, 0.0, 0.0];
    }
    let inverse = 1.0 / length_sq.sqrt();
    [
        value[0] * inverse,
        value[1] * inverse,
        value[2] * inverse,
        value[3] * inverse,
    ]
}

fn slerp(a: [f32; 4], b: [f32; 4], amount: f32) -> [f32; 4] {
    let qa = normalize_quaternion(a);
    let mut qb = normalize_quaternion(b);
    let t = amount.clamp(0.0, 1.0);
    let mut dot = qa[0] * qb[0] + qa[1] * qb[1] + qa[2] * qb[2] + qa[3] * qb[3];
    if dot < 0.0 {
        dot = -dot;
        for component in &mut qb {
            *component = -*component;
        }
    }
    if dot > 0.9995 {
        return normalize_quaternion([
            qa[0] + (qb[0] - qa[0]) * t,
            qa[1] + (qb[1] - qa[1]) * t,
            qa[2] + (qb[2] - qa[2]) * t,
            qa[3] + (qb[3] - qa[3]) * t,
        ]);
    }
    let angle = dot.clamp(-1.0, 1.0).acos();
    let sin_angle = angle.sin();
    if sin_angle.abs() <= 1.0e-6 {
        return qa;
    }
    let weight_a = ((1.0 - t) * angle).sin() / sin_angle;
    let weight_b = (t * angle).sin() / sin_angle;
    normalize_quaternion([
        qa[0] * weight_a + qb[0] * weight_b,
        qa[1] * weight_a + qb[1] * weight_b,
        qa[2] * weight_a + qb[2] * weight_b,
        qa[3] * weight_a + qb[3] * weight_b,
    ])
}

/// CPU linear-blend skinning used by both the Vita upload path and host check.
/// Returns transformed position and inverse-transpose transformed normal.
pub fn skin_vertex(
    position: [f32; 3],
    normal: [f32; 3],
    bone_indices: [u8; 4],
    weights: [u8; 4],
    matrices: &[Mat4],
) -> Option<([f32; 3], [f32; 3])> {
    let mut total_weight = 0u32;
    let mut out_position = [0.0f32; 3];
    let mut out_normal = [0.0f32; 3];
    for slot in 0..4 {
        let weight = weights[slot];
        if weight == 0 {
            continue;
        }
        let matrix = matrices.get(bone_indices[slot] as usize)?;
        let point = matrix.transform_point(position);
        let transformed_normal = transform_normal(matrix, normal)?;
        let weight_f = weight as f32;
        for axis in 0..3 {
            out_position[axis] += point[axis] * weight_f;
            out_normal[axis] += transformed_normal[axis] * weight_f;
        }
        total_weight += weight as u32;
    }
    if total_weight == 0 {
        return Some((position, normalize_vector(normal)));
    }
    let inverse_weight = 1.0 / total_weight as f32;
    for axis in 0..3 {
        out_position[axis] *= inverse_weight;
        out_normal[axis] *= inverse_weight;
    }
    Some((out_position, normalize_vector(out_normal)))
}

// Normals use the inverse transpose of the matrix's 3x3 linear part.
fn transform_normal(matrix: &Mat4, normal: [f32; 3]) -> Option<[f32; 3]> {
    let (a, b, c) = (matrix.rows[0][0], matrix.rows[0][1], matrix.rows[0][2]);
    let (d, e, f) = (matrix.rows[1][0], matrix.rows[1][1], matrix.rows[1][2]);
    let (g, h, i) = (matrix.rows[2][0], matrix.rows[2][1], matrix.rows[2][2]);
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
    if !determinant.is_finite() || determinant.abs() < 1.0e-12 {
        return None;
    }
    let inverse_determinant = 1.0 / determinant;
    Some([
        (c00 * normal[0] + c01 * normal[1] + c02 * normal[2]) * inverse_determinant,
        (c10 * normal[0] + c11 * normal[1] + c12 * normal[2]) * inverse_determinant,
        (c20 * normal[0] + c21 * normal[1] + c22 * normal[2]) * inverse_determinant,
    ])
}

fn normalize_vector(normal: [f32; 3]) -> [f32; 3] {
    let length_sq = normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2];
    if length_sq.is_finite() && length_sq > 1.0e-20 {
        let inverse_length = 1.0 / length_sq.sqrt();
        [
            normal[0] * inverse_length,
            normal[1] * inverse_length,
            normal[2] * inverse_length,
        ]
    } else {
        normal
    }
}
