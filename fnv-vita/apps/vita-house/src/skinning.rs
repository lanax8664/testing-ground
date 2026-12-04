#[cfg(test)]
mod legacy {
//! Allocation-free ACT1/ANM1 skeletal pose and skin-matrix math.
//!
//! Matrices use row-major storage and multiply column vectors. ACT1 skeleton
//! parent indices are actor-local indices; ANM1 bone rows identify skeleton
//! nodes by their original NIF `skeleton_index`.

use crate::npc_runtime::ActorSkeletonBone;
use game::anm::AnimActor;

/// Maximum number of ACT1 bones resolved in one pose. Humanoid ACT1 skeletons
/// are substantially smaller; the fixed bound keeps the resolver allocation-free.
const MAX_POSE_BONES: usize = 512;

/// Affine 4x4 matrix, row-major, multiplying column vectors.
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

/// One ACT1 skin bone, with its index into the actor-local pose array.
///
/// `pose_index` is not the NIF-global node index stored in the ACT1 skin row;
/// the caller resolves that node index against `ActorSkeletonBone::skeleton_index`
/// when constructing this small view.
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

/// Compute each ACT1 bone's model-space pose matrix.
///
/// A missing clip, a missing ANM1 bone row, or `track_index == 0xFFFF` retains
/// the ACT1 local bind TRS. ANM1 frame transforms are stored in ANM1 bone-row
/// order (not KF track order); `track_index` is only the animated/unanimated
/// marker here. No heap allocation occurs.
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

    let time_ms = clip.map(|value| clip_time_ms(value, t_seconds)).unwrap_or(0.0);
    let mut state = [0u8; MAX_POSE_BONES]; // 0=unseen, 1=visiting, 2=done
    let mut chain = [0usize; MAX_POSE_BONES];

    // Resolve parent chains iteratively. This accepts non-topological ACT1
    // bone order while detecting cycles without recursion or allocation.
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
            // 0xFFFF is explicitly static: use ACT1 bind TRS, not the frame data.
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

#[cfg(test)]
mod tests {
    use super::*;
    use game::anm::{AnimFile, QuantizedTransform};

    fn write_u16(bytes: &mut [u8], at: usize, value: u16) {
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    fn write_u32(bytes: &mut [u8], at: usize, value: u32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn write_i16(bytes: &mut [u8], at: usize, value: i16) {
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    fn identity_transform(translation: [i16; 3]) -> QuantizedTransform {
        QuantizedTransform {
            translation,
            rotation: [32767, 0, 0, 0],
            scale: 4096,
        }
    }

    // Build an ANM1 payload with a full actor row, named bone rows, two timed
    // frames, and a string pool. Tests never read installed game data.
    fn anm1_bytes(
        duration_ms: u16,
        cycle: u8,
        bones: &[(u32, &str, Option<u16>)],
        frames: &[(u16, Vec<QuantizedTransform>)],
    ) -> Vec<u8> {
        let bones_at = 48usize;
        let frames_at = bones_at + bones.len() * 12;
        let frame_stride = 4 + bones.len() * 16;
        let strings_at = frames_at + frames.len() * frame_stride;
        let mut bytes = vec![0u8; strings_at];
        let mut strings = Vec::new();

        bytes[0..4].copy_from_slice(b"ANM1");
        write_u16(&mut bytes, 4, 1);
        write_u16(&mut bytes, 6, 24);
        write_u32(&mut bytes, 8, 1);
        write_u32(&mut bytes, 12, 24);
        write_u32(&mut bytes, 16, strings_at as u32);
        write_u32(&mut bytes, 20, 0);

        let actor = 24usize;
        write_u32(&mut bytes, actor, 0x0100_1234);
        write_u32(&mut bytes, actor + 4, 0x0000_0456);
        write_u16(&mut bytes, actor + 8, duration_ms);
        write_u16(&mut bytes, actor + 10, frames.len() as u16);
        write_u16(&mut bytes, actor + 12, bones.len() as u16);
        bytes[actor + 14] = cycle;
        write_u32(&mut bytes, actor + 16, bones_at as u32);
        write_u32(&mut bytes, actor + 20, frames_at as u32);

        for (index, (skeleton_index, name, track_index)) in bones.iter().enumerate() {
            let row = bones_at + index * 12;
            let name_at = strings.len() as u32;
            strings.extend_from_slice(name.as_bytes());
            write_u32(&mut bytes, row, *skeleton_index);
            write_u32(&mut bytes, row + 4, name_at);
            write_u16(&mut bytes, row + 8, name.len() as u16);
            write_u16(&mut bytes, row + 10, track_index.unwrap_or(u16::MAX));
        }
        for (frame_index, (time_ms, transforms)) in frames.iter().enumerate() {
            assert_eq!(transforms.len(), bones.len());
            let mut at = frames_at + frame_index * frame_stride;
            write_u16(&mut bytes, at, *time_ms);
            write_u16(&mut bytes, at + 2, 0);
            at += 4;
            for transform in transforms {
                for value in transform.translation {
                    write_i16(&mut bytes, at, value);
                    at += 2;
                }
                for value in transform.rotation {
                    write_i16(&mut bytes, at, value);
                    at += 2;
                }
                write_i16(&mut bytes, at, transform.scale);
                at += 2;
            }
        }
        bytes.extend_from_slice(&strings);
        write_u32(&mut bytes, 20, strings.len() as u32);
        bytes
    }

    fn bone(
        skeleton_index: u32,
        parent_index: Option<usize>,
        translation: [f32; 3],
    ) -> ActorSkeletonBone {
        ActorSkeletonBone {
            skeleton_index,
            parent_index,
            name: format!("Bone{skeleton_index}"),
            translation,
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            scale: 1.0,
        }
    }

    fn assert_identity(matrix: Mat4) {
        let identity = Mat4::identity();
        for row in 0..4 {
            for col in 0..4 {
                assert!((matrix.rows[row][col] - identity.rows[row][col]).abs() < 1.0e-4);
            }
        }
    }

    #[test]
    fn bind_pose_without_tracks_produces_identity_skin_matrices() {
        let skeleton = [
            bone(0, None, [0.0, 0.0, 0.0]),
            bone(1, Some(0), [1.0, 0.0, 0.0]),
        ];
        let root = identity_transform([0, 0, 0]);
        let child = identity_transform([100, 0, 0]);
        let bytes = anm1_bytes(
            1000,
            0,
            &[(0, "Root", None), (1, "Child", None)],
            &[(0, vec![root, child]), (1000, vec![root, child])],
        );
        let file = AnimFile::parse(&bytes).unwrap();
        let clip = file.actor(0).unwrap();
        let mut pose = [Mat4::identity(); 2];
        pose_bones(&skeleton, Some(&clip), 0.37, &mut pose).unwrap();

        let skin_bones = [
            SkinBone { pose_index: 0, inverse_bind: Mat4::identity() },
            SkinBone { pose_index: 1, inverse_bind: Mat4::translation([-1.0, 0.0, 0.0]) },
        ];
        let mut skin = [Mat4::identity(); 2];
        skin_matrices(&pose, &skin_bones, &mut skin).unwrap();
        assert_identity(skin[0]);
        assert_identity(skin[1]);
    }

    #[test]
    fn animated_child_rotates_its_own_vertices_without_moving_root_vertices() {
        let skeleton = [
            bone(0, None, [0.0, 0.0, 0.0]),
            bone(1, Some(0), [1.0, 0.0, 0.0]),
        ];
        let root = identity_transform([0, 0, 0]);
        let child_start = identity_transform([100, 0, 0]);
        let child_end = QuantizedTransform {
            translation: [100, 0, 0],
            rotation: [23170, 0, 0, 23170], // approximately 90 degrees around Z
            scale: 4096,
        };
        let bytes = anm1_bytes(
            1000,
            2, // Clamp: t=1s selects the 90-degree endpoint.
            &[(0, "Root", None), (1, "Child", Some(0))],
            &[
                (0, vec![root, child_start]),
                (1000, vec![root, child_end]),
            ],
        );
        let file = AnimFile::parse(&bytes).unwrap();
        let clip = file.actor(0).unwrap();
        let mut pose = [Mat4::identity(); 2];
        pose_bones(&skeleton, Some(&clip), 1.0, &mut pose).unwrap();

        let skin_bones = [
            SkinBone { pose_index: 0, inverse_bind: Mat4::identity() },
            SkinBone { pose_index: 1, inverse_bind: Mat4::translation([-1.0, 0.0, 0.0]) },
        ];
        let mut skin = [Mat4::identity(); 2];
        skin_matrices(&pose, &skin_bones, &mut skin).unwrap();

        let root_vertex = skin[0].transform_point([2.0, 0.0, 0.0]);
        let child_vertex = skin[1].transform_point([2.0, 0.0, 0.0]);
        assert!((root_vertex[0] - 2.0).abs() < 1.0e-4);
        assert!(root_vertex[1].abs() < 1.0e-4);
        assert!((child_vertex[0] - 1.0).abs() < 1.0e-3);
        assert!((child_vertex[1] - 1.0).abs() < 1.0e-3);
        assert!(child_vertex[2].abs() < 1.0e-4);
    }
}
}
pub use nif::skin::{
    pose_bones, skin_matrices, skin_matrices_with_root_parent, skin_vertex,
    ActorSkeletonBone, Mat4, SkinBone, SkinningError,
};
