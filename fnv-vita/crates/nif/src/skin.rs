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
    /// Invert an affine transform (including non-uniform scale and shear).
    fn inverse_affine(self) -> Option<Self> {
        let m = self.rows;
        let (a, b, c) = (m[0][0], m[0][1], m[0][2]);
        let (d, e, f) = (m[1][0], m[1][1], m[1][2]);
        let (g, h, i) = (m[2][0], m[2][1], m[2][2]);
        let c00 = e * i - f * h;
        let c01 = c * h - b * i;
        let c02 = b * f - c * e;
        let c10 = f * g - d * i;
        let c11 = a * i - c * g;
        let c12 = c * d - a * f;
        let c20 = d * h - e * g;
        let c21 = b * g - a * h;
        let c22 = a * e - b * d;
        let determinant = a * c00 + b * c10 + c * c20;
        let determinant_scale = [a, b, c, d, e, f, g, h, i]
            .iter()
            .fold(0.0f32, |largest, value| largest.max(value.abs()));
        if !determinant.is_finite() || determinant_scale == 0.0
            || (determinant.abs() as f64) / (determinant_scale as f64).powi(3) <= 1.0e-12
        {
            return None;
        }
        let inverse_determinant = 1.0 / determinant;
        let mut rows = Self::identity().rows;
        rows[0][0] = c00 * inverse_determinant;
        rows[0][1] = c01 * inverse_determinant;
        rows[0][2] = c02 * inverse_determinant;
        rows[1][0] = c10 * inverse_determinant;
        rows[1][1] = c11 * inverse_determinant;
        rows[1][2] = c12 * inverse_determinant;
        rows[2][0] = c20 * inverse_determinant;
        rows[2][1] = c21 * inverse_determinant;
        rows[2][2] = c22 * inverse_determinant;
        for row in 0..3 {
            rows[row][3] = -(rows[row][0] * m[0][3]
                + rows[row][1] * m[1][3]
                + rows[row][2] * m[2][3]);
        }
        if rows.iter().flatten().any(|value| !value.is_finite()) {
            return None;
        }
        Some(Self { rows })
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
    InvalidRootParentIndex,
    SingularRootParentTransform,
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
/// An animated `<name> NonAccum` node also makes `<name>` an identity
/// accumulation root, matching the actor baker. No heap allocation occurs.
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
    // c-298: everything clip-dependent is resolved once per pose, not per bone:
    // frame pair, skeleton_index → row table, accumulation roots (was O(n²·m)
    // string compares + UTF-8 name checks per pose). Same results bit for bit.
    let lookup = match clip {
        Some(anim) => Some(AnimLookup::new(anim)?),
        None => None,
    };
    let pick = clip.and_then(|anim| pick_frames(anim, time_ms));
    let mut accum_root = [false; MAX_POSE_BONES];
    if let (Some(lookup), Some(_)) = (lookup.as_ref(), pick) {
        for candidate in skeleton {
            let Some(root_name) = candidate.name.strip_suffix(" NonAccum") else { continue };
            if !matches!(lookup.row(candidate.skeleton_index), Some((_, true))) { continue; }
            for (index, bone) in skeleton.iter().enumerate() {
                if bone.name == root_name { accum_root[index] = true; }
            }
        }
    }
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
            let local = if accum_root[index] {
                Mat4::identity()
            } else {
                local_bone_matrix(&skeleton[index], lookup.as_ref(), pick)?
            };
            out[index] = match skeleton[index].parent_index {
                Some(parent) => out[parent].mul(local),
                None => local,
            };
            state[index] = 2;
        }
    }
    Ok(())
}

/// Compute skin matrices when the skin has no separate root-parent node.
pub fn skin_matrices(
    pose: &[Mat4],
    skin_bones: &[SkinBone],
    out: &mut [Mat4],
) -> Result<(), SkinningError> {
    skin_matrices_with_root_parent(pose, skin_bones, None, Mat4::identity(), out)
}
/// Compute `RootParentToSkin * inverse(RootParentWorld) * BoneWorld * SkinToBone`.
/// `root_parent_pose_index` is an actor-local pose index, not a NIF block index.
/// The output length must equal `skin_bones.len()`; no heap allocation occurs.
pub fn skin_matrices_with_root_parent(
    pose: &[Mat4],
    skin_bones: &[SkinBone],
    root_parent_pose_index: Option<usize>,
    root_parent_to_skin: Mat4,
    out: &mut [Mat4],
) -> Result<(), SkinningError> {
    if out.len() != skin_bones.len() {
        return Err(SkinningError::OutputLength);
    }
    let root_parent_inverse = match root_parent_pose_index {
        Some(index) => pose.get(index).copied()
            .ok_or(SkinningError::InvalidRootParentIndex)?
            .inverse_affine().ok_or(SkinningError::SingularRootParentTransform)?,
        None => Mat4::identity(),
    };
    for bone in skin_bones {
        if bone.pose_index >= pose.len() {
            return Err(SkinningError::InvalidSkinBoneIndex);
        }
    }
    for (dst, bone) in out.iter_mut().zip(skin_bones) {
        *dst = root_parent_to_skin
            .mul(root_parent_inverse)
            .mul(pose[bone.pose_index])
            .mul(bone.inverse_bind);
    }
    Ok(())
}
/// The actor baker removes a root's local transform whenever its matching
/// `<root> NonAccum` KF track is present. ANM1 preserves that fact through the
/// animated marker on the corresponding skeleton row.
#[cfg(test)]
fn is_active_accumulation_root(
    bone: &ActorSkeletonBone,
    skeleton: &[ActorSkeletonBone],
    clip: Option<&AnimActor<'_>>,
) -> Result<bool, SkinningError> {
    let Some(anim) = clip else { return Ok(false) };
    if anim.frame_count() == 0 {
        return Ok(false);
    }
    for candidate in skeleton {
        if candidate.name.strip_suffix(" NonAccum") != Some(bone.name.as_str()) {
            continue;
        }
        for anim_index in 0..anim.bone_count() {
            let row = anim.bone(anim_index).ok_or(SkinningError::InvalidClip)?;
            if row.skeleton_index == candidate.skeleton_index {
                if row.track_index.is_some() {
                    return Ok(true);
                }
                break;
            }
        }
    }
    Ok(false)
}

/// Keyframe pair for one clip time, picked once per pose (c-298; was once per bone).
#[derive(Clone, Copy)]
enum FramePick {
    Single(usize),
    Lerp(usize, usize, f32),
}

/// Same selection as the per-bone linear walk in `sample_anim_bone`: frame times
/// are strictly increasing (checked by `AnimFile::parse` at sidecar load), so the
/// first `upper` with `time_ms <= key(upper)` is found by binary search.
fn pick_frames(clip: &AnimActor<'_>, time_ms: f32) -> Option<FramePick> {
    let frame_count = clip.frame_count();
    if frame_count == 0 {
        return None;
    }
    let first_time = clip.key_time_ms(0)? as f32;
    if frame_count == 1 || time_ms <= first_time {
        return Some(FramePick::Single(0));
    }
    let (mut lo, mut hi) = (1usize, frame_count);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if time_ms <= clip.key_time_ms(mid)? as f32 { hi = mid; } else { lo = mid + 1; }
    }
    if lo == frame_count {
        return Some(FramePick::Single(frame_count - 1));
    }
    let lower_time = clip.key_time_ms(lo - 1)? as f32;
    let span = clip.key_time_ms(lo)? as f32 - lower_time;
    let amount = if span > 0.0 { ((time_ms - lower_time) / span).clamp(0.0, 1.0) } else { 0.0 };
    Some(FramePick::Lerp(lo - 1, lo, amount))
}

fn sample_picked(clip: &AnimActor<'_>, bone_index: usize, pick: FramePick) -> Option<LocalTrs> {
    match pick {
        FramePick::Single(frame) => Some(decode_transform(clip.transform(frame, bone_index)?)),
        FramePick::Lerp(a, b, amount) => Some(interpolate_trs(
            decode_transform(clip.transform(a, bone_index)?),
            decode_transform(clip.transform(b, bone_index)?),
            amount,
        )),
    }
}

const NO_ANIM_BONE: u16 = u16::MAX;

/// Per-pose lookup: skeleton_index → first ANM1 bone row carrying it (the old
/// per-bone scans also took the first match). Indices ≥ MAX_POSE_BONES fall back
/// to a scan. Reads only (skeleton_index, track), never the bone name.
struct AnimLookup<'c, 'a> {
    clip: &'c AnimActor<'a>,
    by_skeleton: [u16; MAX_POSE_BONES],
}

impl<'c, 'a> AnimLookup<'c, 'a> {
    fn new(clip: &'c AnimActor<'a>) -> Result<Self, SkinningError> {
        let mut by_skeleton = [NO_ANIM_BONE; MAX_POSE_BONES];
        let rows = clip.bone_count().min(NO_ANIM_BONE as usize);
        for i in (0..rows).rev() {
            let (skel, _) = clip.bone_key(i).ok_or(SkinningError::InvalidClip)?;
            if (skel as usize) < MAX_POSE_BONES { by_skeleton[skel as usize] = i as u16; }
        }
        Ok(Self { clip, by_skeleton })
    }

    /// (row, animated) of the first row for `skeleton_index`.
    fn row(&self, skeleton_index: u32) -> Option<(usize, bool)> {
        let row = if (skeleton_index as usize) < MAX_POSE_BONES {
            let value = self.by_skeleton[skeleton_index as usize];
            (value != NO_ANIM_BONE).then_some(value as usize)?
        } else {
            (0..self.clip.bone_count())
                .find(|&i| self.clip.bone_key(i).is_some_and(|(s, _)| s == skeleton_index))?
        };
        let (_, track) = self.clip.bone_key(row)?;
        Some((row, track.is_some()))
    }
}

fn local_bone_matrix(
    bone: &ActorSkeletonBone,
    lookup: Option<&AnimLookup<'_, '_>>,
    pick: Option<FramePick>,
) -> Result<Mat4, SkinningError> {
    if let (Some(lookup), Some(pick)) = (lookup, pick) {
        if let Some((row, true)) = lookup.row(bone.skeleton_index) {
            let trs = sample_picked(lookup.clip, row, pick).ok_or(SkinningError::InvalidClip)?;
            return Ok(matrix_from_quaternion(trs));
        }
        // 0xFFFF is explicitly static: use ACT1 bind TRS, not frame data.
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

#[cfg(test)]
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

#[cfg(test)]
mod tests {
    use super::*;
    use game::anm::AnimFile;

    fn put_u16(bytes: &mut [u8], at: usize, value: u16) {
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn put_i16(bytes: &mut [u8], at: usize, value: i16) {
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    fn hand_built_clip(non_accum_track: Option<u16>) -> Vec<u8> {
        let names = ["Bip01 Finger", "Bip01 NonAccum", "Bip01"];
        let tracks = [None, non_accum_track, None];
        let skeleton_indices = [5u32, 4, 3];
        let mut strings = Vec::new();
        let mut name_spans = [(0usize, 0usize); 3];
        for (index, name) in names.iter().enumerate() {
            name_spans[index] = (strings.len(), name.len());
            strings.extend_from_slice(name.as_bytes());
        }

        let actors_at = 24usize;
        let bones_at = actors_at + 24;
        let frames_at = bones_at + 3 * 12;
        let strings_at = frames_at + 4 + 3 * 16;
        let mut bytes = vec![0u8; strings_at + strings.len()];
        bytes[0..4].copy_from_slice(b"ANM1");
        put_u16(&mut bytes, 4, 1);
        put_u16(&mut bytes, 6, 24);
        put_u32(&mut bytes, 8, 1);
        put_u32(&mut bytes, 12, actors_at as u32);
        put_u32(&mut bytes, 16, strings_at as u32);
        put_u32(&mut bytes, 20, strings.len() as u32);

        put_u32(&mut bytes, actors_at, 0x0100_0001);
        put_u32(&mut bytes, actors_at + 4, 0x0000_0002);
        put_u16(&mut bytes, actors_at + 8, 1000);
        put_u16(&mut bytes, actors_at + 10, 1);
        put_u16(&mut bytes, actors_at + 12, 3);
        bytes[actors_at + 14] = 2;
        put_u32(&mut bytes, actors_at + 16, bones_at as u32);
        put_u32(&mut bytes, actors_at + 20, frames_at as u32);

        for index in 0..3 {
            let row = bones_at + index * 12;
            put_u32(&mut bytes, row, skeleton_indices[index]);
            put_u32(&mut bytes, row + 4, name_spans[index].0 as u32);
            put_u16(&mut bytes, row + 8, name_spans[index].1 as u16);
            put_u16(&mut bytes, row + 10, tracks[index].unwrap_or(u16::MAX));
        }
        put_u16(&mut bytes, frames_at, 0);
        put_u16(&mut bytes, frames_at + 2, 0);
        let translations = [[0i16, 0, 0], [0, 0, 200], [0, 0, 0]];
        for index in 0..3 {
            let row = frames_at + 4 + index * 16;
            for axis in 0..3 {
                put_i16(&mut bytes, row + axis * 2, translations[index][axis]);
            }
            for (component, value) in [32767i16, 0, 0, 0].iter().enumerate() {
                put_i16(&mut bytes, row + 6 + component * 2, *value);
            }
            put_i16(&mut bytes, row + 14, 4096);
        }
        bytes[strings_at..].copy_from_slice(&strings);
        bytes
    }
    fn test_bone(
        skeleton_index: u32,
        parent_index: Option<usize>,
        name: &str,
        translation: [f32; 3],
    ) -> ActorSkeletonBone {
        ActorSkeletonBone {
            skeleton_index,
            parent_index,
            name: name.to_string(),
            translation,
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            scale: 1.0,
        }
    }
    fn build_anm1(duration: u16, cycle: u8, bones: &[(u32, &str, Option<u16>)], frames: &[(u16, Vec<([i16; 3], [i16; 4], i16)>)]) -> Vec<u8> {
        let bones_at = 48usize;
        let frames_at = bones_at + bones.len() * 12;
        let stride = 4 + bones.len() * 16;
        let strings_at = frames_at + frames.len() * stride;
        let mut bytes = vec![0u8; strings_at];
        let mut strings = Vec::new();
        bytes[0..4].copy_from_slice(b"ANM1");
        put_u16(&mut bytes, 4, 1);
        put_u16(&mut bytes, 6, 24);
        put_u32(&mut bytes, 8, 1);
        put_u32(&mut bytes, 12, 24);
        put_u32(&mut bytes, 16, strings_at as u32);
        put_u16(&mut bytes, 32, duration);
        put_u16(&mut bytes, 34, frames.len() as u16);
        put_u16(&mut bytes, 36, bones.len() as u16);
        bytes[38] = cycle;
        put_u32(&mut bytes, 40, bones_at as u32);
        put_u32(&mut bytes, 44, frames_at as u32);
        for (i, (skel, name, track)) in bones.iter().enumerate() {
            let row = bones_at + i * 12;
            put_u32(&mut bytes, row, *skel);
            put_u32(&mut bytes, row + 4, strings.len() as u32);
            put_u16(&mut bytes, row + 8, name.len() as u16);
            put_u16(&mut bytes, row + 10, track.unwrap_or(u16::MAX));
            strings.extend_from_slice(name.as_bytes());
        }
        for (f, (time, list)) in frames.iter().enumerate() {
            let mut at = frames_at + f * stride;
            put_u16(&mut bytes, at, *time);
            at += 4;
            for (t, r, s) in list {
                for v in t.iter().chain(r.iter()).chain(std::iter::once(s)) {
                    put_i16(&mut bytes, at, *v);
                    at += 2;
                }
            }
        }
        put_u32(&mut bytes, 20, strings.len() as u32);
        bytes.extend_from_slice(&strings);
        bytes
    }

    /// c-298: the per-pose lookup path must equal the old per-bone scans bit for
    /// bit (first-match rows, static rows, NonAccum roots, out-of-table indices,
    /// loop/reverse/clamp, times before/after/between keys).
    #[test]
    fn fast_pose_matches_reference_per_bone_scans() {
        fn reference_local(bone: &ActorSkeletonBone, anim: &AnimActor<'_>, time_ms: f32) -> Mat4 {
            for i in 0..anim.bone_count() {
                let row = anim.bone(i).unwrap();
                if row.skeleton_index != bone.skeleton_index { continue; }
                if row.track_index.is_some() && anim.frame_count() != 0 {
                    return matrix_from_quaternion(sample_anim_bone(anim, i, time_ms).unwrap());
                }
                break;
            }
            matrix_from_bind(bone)
        }
        let skeleton = vec![
            test_bone(3, None, "Bip01", [100.0, 0.0, 0.0]),
            test_bone(4, Some(0), "Bip01 NonAccum", [0.0, 0.0, 1.0]),
            test_bone(700, Some(1), "Bip01 Spine", [0.0, 2.0, 0.0]),
            test_bone(5, Some(2), "Bip01 Finger", [0.0, 0.0, 3.0]),
            test_bone(9, Some(1), "Static", [1.0, 1.0, 1.0]),
        ];
        let frames: Vec<(u16, Vec<([i16; 3], [i16; 4], i16)>)> = [0u16, 40, 41, 300, 777]
            .iter().enumerate().map(|(k, &time)| {
                let k = k as i16;
                (time, vec![
                    ([k * 10, 0, -k], [32767 - k * 900, k * 1200, 0, k * 300], 4096 + k * 50),
                    ([0, k * 7, 3], [30000, 0, k * 2000, -k * 700], 4096),
                    ([1, 2, 3], [32767, 0, 0, 0], 4096 - k * 20),
                    ([k, k, k], [0, 32767, 0, 0], 4096),
                    ([5, 5, 5], [32767, 0, 0, 0], 4096),
                    ([9, k, 9], [20000, 20000, 0, 0], 4096),
                ])
            }).collect();
        for non_accum in [Some(1u16), None] {
            for cycle in 0..3u8 {
                let bytes = build_anm1(800, cycle, &[
                    (4, "Bip01 NonAccum", non_accum), (700, "Bip01 Spine", Some(0)),
                    (5, "Bip01 Finger", Some(2)), (5, "Dup", Some(3)),
                    (9, "Static", None), (3, "Bip01", Some(4)),
                ], &frames);
                let file = AnimFile::parse(&bytes).unwrap();
                let clip = file.actor(0).unwrap();
                let mut pose = vec![Mat4::identity(); skeleton.len()];
                for step in 0..400 {
                    let seconds = step as f32 * 0.0037 - 0.1;
                    pose_bones(&skeleton, Some(&clip), seconds, &mut pose).unwrap();
                    let time_ms = clip_time_ms(&clip, seconds);
                    let mut want = vec![Mat4::identity(); skeleton.len()];
                    for (i, bone) in skeleton.iter().enumerate() {
                        let local = if is_active_accumulation_root(bone, &skeleton, Some(&clip)).unwrap() {
                            Mat4::identity()
                        } else {
                            reference_local(bone, &clip, time_ms)
                        };
                        want[i] = match bone.parent_index { Some(p) => want[p].mul(local), None => local };
                    }
                    for (got, want) in pose.iter().zip(&want) {
                        assert_eq!(got.rows, want.rows, "accum {non_accum:?} cycle {cycle} t {seconds}");
                    }
                }
            }
        }
    }
    fn test_skeleton() -> Vec<ActorSkeletonBone> {
        vec![
            test_bone(5, Some(1), "Bip01 Finger", [0.0, 0.0, 3.0]),
            test_bone(4, Some(2), "Bip01 NonAccum", [0.0, 0.0, 1.0]),
            test_bone(3, None, "Bip01", [100.0, 0.0, 0.0]),
        ]
    }
    #[test]
    fn skin_matrix_factors_out_root_parent_world_translation() {
        // The hand-built NonAccum track animates the root parent by 230 units.
        let mut bytes = hand_built_clip(Some(0));
        // First frame, second ANM1 bone row: x=230.00, y=z=0.
        put_i16(&mut bytes, 104, 23_000);
        put_i16(&mut bytes, 106, 0);
        put_i16(&mut bytes, 108, 0);
        let animation = AnimFile::parse(&bytes).unwrap();
        let clip = animation.actor(0).unwrap();
        let skeleton = vec![
            test_bone(4, None, "Bip01 NonAccum", [0.0, 0.0, 0.0]),
            test_bone(99, Some(0), "Bip02", [0.0, 0.0, 0.0]),
        ];
        let mut pose = [Mat4::identity(); 2];
        pose_bones(&skeleton, Some(&clip), 0.0, &mut pose).unwrap();
        assert_eq!(pose[0].transform_point([0.0; 3]), [230.0, 0.0, 0.0]);
        let bones = [SkinBone { pose_index: 1, inverse_bind: Mat4::identity() }];
        let mut corrected = [Mat4::identity(); 1];
        skin_matrices_with_root_parent(
            &pose, &bones, Some(0), Mat4::identity(), &mut corrected,
        ).unwrap();
        assert_eq!(corrected[0].transform_point([0.0; 3]), [0.0, 0.0, 0.0]);
        let mut legacy = [Mat4::identity(); 1];
        skin_matrices(&pose, &bones, &mut legacy).unwrap();
        assert_eq!(legacy[0].transform_point([0.0; 3]), [230.0, 0.0, 0.0]);
    }
    #[test]
    fn animated_non_accum_track_suppresses_accumulation_root_bind_transform() {
        let bytes = hand_built_clip(Some(0));
        let animation = AnimFile::parse(&bytes).unwrap();
        let clip = animation.actor(0).unwrap();
        let skeleton = test_skeleton();
        let mut pose = [Mat4::identity(); 3];
        pose_bones(&skeleton, Some(&clip), 0.0, &mut pose).unwrap();
        assert_eq!(pose[2].transform_point([0.0; 3]), [0.0, 0.0, 0.0]);
        assert_eq!(pose[1].transform_point([0.0; 3]), [0.0, 0.0, 2.0]);
        assert_eq!(pose[0].transform_point([0.0; 3]), [0.0, 0.0, 5.0]);
    }

    #[test]
    fn static_non_accum_row_keeps_accumulation_root_bind_transform() {
        let bytes = hand_built_clip(None);
        let animation = AnimFile::parse(&bytes).unwrap();
        let clip = animation.actor(0).unwrap();
        let skeleton = test_skeleton();
        let mut pose = [Mat4::identity(); 3];
        pose_bones(&skeleton, Some(&clip), 0.0, &mut pose).unwrap();
        assert_eq!(pose[2].transform_point([0.0; 3]), [100.0, 0.0, 0.0]);
        assert_eq!(pose[1].transform_point([0.0; 3]), [100.0, 0.0, 1.0]);
    }
}
