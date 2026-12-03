//! Allocation-free runtime sampling of a parsed Gamebryo KF animation.
//!
//! `AnimClip` owns the parsed `kf::KfAnimation`. Construction may move the
//! parsed key data into the clip; `sample` does not allocate. Output slot `i`
//! corresponds to `tracks()[i]` / `bone_name(i)`, i.e. the `ControlledBlock`
//! order retained by the KF parser. A short output slice samples only its
//! prefix; slots beyond the clip's track count are reset to identity.
//!
//! Time passed to `sample` is elapsed clip time (zero is `KF.start`). The KF's
//! own frequency and cycle mode are applied by `KfAnimation::sample`.
//!
//! Interpolation support is inherited from `kf.rs`: linear vector/scalar
//! interpolation, quadratic Hermite vector/scalar interpolation, TBC Hermite
//! vector/scalar interpolation, quaternion slerp, TBC quaternion SQUAD,
//! constant keys, XYZ Euler rotation, and the parsed B-spline / compact
//! B-spline transform channels. Unknown vector/scalar modes use that parser's
//! linear fallback; unknown quaternion modes use its slerp fallback.

use crate::kf::{BoneTrack, CycleType, KfAnimation};
#[cfg(test)]
use crate::kf;

/// One sampled bone transform. Rotations use KF's `(w, x, y, z)` order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoneTransform {
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: f32,
}

impl Default for BoneTransform {
    fn default() -> Self {
        Self {
            translation: [0.0, 0.0, 0.0],
            rotation: [1.0, 0.0, 0.0, 0.0],
            scale: 1.0,
        }
    }
}

/// A parsed KF sequence ready for repeated, allocation-free sampling.
#[derive(Debug, Clone)]
pub struct AnimClip {
    sequence: KfAnimation,
    start_time: f32,
    duration: f32,
    cycle_type: CycleType,
}

impl AnimClip {
    /// Move an already-parsed KF sequence into a sampling clip.
    pub fn from_kf(sequence: KfAnimation) -> Self {
        let start_time = sequence.start;
        let raw_duration = sequence.stop - sequence.start;
        let duration = if raw_duration.is_finite() && raw_duration > 0.0 {
            raw_duration
        } else {
            0.0
        };
        let cycle_type = sequence.cycle;
        Self {
            sequence,
            start_time,
            duration,
            cycle_type,
        }
    }

    /// Sequence name from the KF `NiControllerSequence`.
    pub fn name(&self) -> &str {
        &self.sequence.name
    }

    /// Duration in KF time units (`stop - start`), or zero for an invalid range.
    pub fn duration(&self) -> f32 {
        self.duration
    }

    /// The cycle mode parsed from the KF sequence.
    pub fn cycle_type(&self) -> CycleType {
        self.cycle_type
    }

    /// Number of controlled bone tracks in the parsed sequence.
    pub fn bone_count(&self) -> usize {
        self.sequence.tracks.len()
    }

    /// Name of the bone represented by output/track index `index`.
    pub fn bone_name(&self, index: usize) -> Option<&str> {
        self.sequence
            .tracks
            .get(index)
            .map(|track| track.bone_name.as_str())
    }

    /// Parsed per-bone translation, rotation, and scale key tracks.
    pub fn tracks(&self) -> &[BoneTrack] {
        &self.sequence.tracks
    }

    /// Sample every available output slot at elapsed clip time `time`.
    ///
    /// This method performs no heap allocation. `time` is relative to the KF
    /// sequence start; the KF sequence's frequency, Loop/Reverse/Clamp mode,
    /// and per-track interpolation type are applied by the original KF
    /// sampler. If `out` is shorter than `bone_count`, only its prefix is
    /// written. Extra slots are reset to identity.
    pub fn sample(&self, time: f32, out: &mut [BoneTransform]) {
        self.sample_with_bind(time, &[], out);
    }

    /// Sample tracks while retaining caller-supplied bind components for
    /// NiQuatTransform channels marked unset. `bind_pose[i]` corresponds to
    /// controlled-block / track index `i`; a missing entry uses identity.
    pub fn sample_with_bind(
        &self,
        time: f32,
        bind_pose: &[BoneTransform],
        out: &mut [BoneTransform],
    ) {
        let sampled = out.len().min(self.sequence.tracks.len());
        let kf_time = self.start_time + time;
        for (index, dst) in out[..sampled].iter_mut().enumerate() {
            let (translation, rotation, scale) = self.sequence.sample(index, kf_time);
            let mut value = BoneTransform {
                translation,
                rotation,
                scale,
            };
            let bind = bind_pose.get(index).copied().unwrap_or_default();
            let track = &self.sequence.tracks[index];
            if track.translation_is_unset() {
                value.translation = bind.translation;
            }
            if track.rotation_is_unset() {
                value.rotation = bind.rotation;
            }
            *dst = value;
        }
        for dst in out[sampled..].iter_mut() {
            *dst = BoneTransform::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_u8(out: &mut Vec<u8>, value: u8) {
        out.push(value);
    }

    fn push_u16(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn push_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn push_i32(out: &mut Vec<u8>, value: i32) {
        push_u32(out, value as u32);
    }

    fn push_f32(out: &mut Vec<u8>, value: f32) {
        push_u32(out, value.to_bits());
    }

    fn push_sized(out: &mut Vec<u8>, value: &str) {
        push_u32(out, value.len() as u32);
        out.extend_from_slice(value.as_bytes());
    }

    fn make_nif(
        types: &[&str],
        blocks: &[Vec<u8>],
        strings: &[&str],
        root: usize,
    ) -> Vec<u8> {
        let mut bytes = b"Gamebryo File Format, Version 20.2.0.7\n".to_vec();
        push_u32(&mut bytes, 0x1402_0007);
        push_u8(&mut bytes, 1);
        push_u32(&mut bytes, 11);
        push_u32(&mut bytes, blocks.len() as u32);
        push_u32(&mut bytes, 34);
        for _ in 0..3 {
            push_u8(&mut bytes, 0);
        }
        push_u16(&mut bytes, types.len() as u16);
        for type_name in types {
            push_sized(&mut bytes, type_name);
        }
        for index in 0..blocks.len() {
            push_u16(&mut bytes, index as u16);
        }
        for block in blocks {
            push_u32(&mut bytes, block.len() as u32);
        }
        push_u32(&mut bytes, strings.len() as u32);
        push_u32(
            &mut bytes,
            strings.iter().map(|value| value.len()).max().unwrap_or(0) as u32,
        );
        for value in strings {
            push_sized(&mut bytes, value);
        }
        push_u32(&mut bytes, 0); // number of groups
        for block in blocks {
            bytes.extend_from_slice(block);
        }
        push_u32(&mut bytes, 1);
        push_i32(&mut bytes, root as i32);
        bytes
    }

    fn push_transform(
        out: &mut Vec<u8>,
        translation: [f32; 3],
        rotation: [f32; 4],
        scale: f32,
    ) {
        for value in translation {
            push_f32(out, value);
        }
        for value in rotation {
            push_f32(out, value);
        }
        push_f32(out, scale);
    }

    fn synthetic_linear_kf(cycle_type: u32) -> Vec<u8> {
        // NiControllerSequence -> NiTransformInterpolator -> NiTransformData,
        // plus two text keys. There is one Bip01 track with two keys per channel.
        let mut sequence = Vec::new();
        push_u32(&mut sequence, 0); // sequence name: "walk"
        push_u32(&mut sequence, 1); // controlled block count
        push_u32(&mut sequence, 1); // array grow by
        push_i32(&mut sequence, 1); // interpolator block
        push_i32(&mut sequence, -1); // controller
        push_u8(&mut sequence, 0); // priority
        for index in [1u32, 0, 0, 0, 0] {
            push_u32(&mut sequence, index);
        }
        push_f32(&mut sequence, 1.0); // weight
        push_i32(&mut sequence, 3); // text keys block
        push_u32(&mut sequence, cycle_type);
        push_f32(&mut sequence, 1.0); // frequency
        push_f32(&mut sequence, 0.0); // start
        push_f32(&mut sequence, 1.0); // stop
        push_i32(&mut sequence, -1); // manager
        push_u32(&mut sequence, 0); // accumulation root string
        push_u16(&mut sequence, 0); // BS34 animation note references

        let mut interpolator = Vec::new();
        push_transform(
            &mut interpolator,
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            1.0,
        );
        push_i32(&mut interpolator, 2); // NiTransformData block

        let mut data = Vec::new();
        push_u32(&mut data, 2); // rotation key count
        push_u32(&mut data, 1); // linear rotation interpolation
        push_f32(&mut data, 0.0);
        for value in [1.0, 0.0, 0.0, 0.0] {
            push_f32(&mut data, value);
        }
        push_f32(&mut data, 1.0);
        for value in [0.0, 0.0, 0.0, 1.0] {
            push_f32(&mut data, value);
        }

        push_u32(&mut data, 2); // translation key count
        push_u32(&mut data, 1); // linear translation interpolation
        push_f32(&mut data, 0.0);
        for value in [0.0, 0.0, 0.0] {
            push_f32(&mut data, value);
        }
        push_f32(&mut data, 1.0);
        for value in [10.0, 0.0, 0.0] {
            push_f32(&mut data, value);
        }

        push_u32(&mut data, 2); // scale key count
        push_u32(&mut data, 1); // linear scale interpolation
        push_f32(&mut data, 0.0);
        push_f32(&mut data, 1.0);
        push_f32(&mut data, 1.0);
        push_f32(&mut data, 3.0);

        let mut text_keys = Vec::new();
        push_u32(&mut text_keys, 0); // NiExtraData name
        push_u32(&mut text_keys, 2);
        push_f32(&mut text_keys, 0.0);
        push_u32(&mut text_keys, 2); // "start"
        push_f32(&mut text_keys, 1.0);
        push_u32(&mut text_keys, 3); // "end"

        make_nif(
            &[
                "NiControllerSequence",
                "NiTransformInterpolator",
                "NiTransformData",
                "NiTextKeyExtraData",
            ],
            &[sequence, interpolator, data, text_keys],
            &["walk", "Bip01", "start", "end"],
            0,
        )
    }
    fn synthetic_unset_translation_kf() -> Vec<u8> {
        // Full sequence/data/text-key layout; only the translation channel is absent.
        let mut sequence = Vec::new();
        push_u32(&mut sequence, 0); // sequence name: "unset"
        push_u32(&mut sequence, 1); // controlled block count
        push_u32(&mut sequence, 1); // array grow by
        push_i32(&mut sequence, 1); // interpolator block
        push_i32(&mut sequence, -1); // controller
        push_u8(&mut sequence, 0); // priority
        for index in [1u32, 0, 0, 0, 0] {
            push_u32(&mut sequence, index);
        }
        push_f32(&mut sequence, 1.0); // weight
        push_i32(&mut sequence, 3); // text keys block
        push_u32(&mut sequence, 2); // clamp
        push_f32(&mut sequence, 1.0); // frequency
        push_f32(&mut sequence, 0.0); // start
        push_f32(&mut sequence, 1.0); // stop
        push_i32(&mut sequence, -1); // manager
        push_u32(&mut sequence, 0); // accumulation root string
        push_u16(&mut sequence, 0); // BS34 animation note references

        let mut interpolator = Vec::new();
        push_transform(
            &mut interpolator,
            [-f32::MAX, -f32::MAX, -f32::MAX],
            [1.0, 0.0, 0.0, 0.0],
            1.0,
        );
        push_i32(&mut interpolator, 2); // NiTransformData block

        let mut data = Vec::new();
        push_u32(&mut data, 2); // rotation key count
        push_u32(&mut data, 1); // linear rotation interpolation
        push_f32(&mut data, 0.0);
        for value in [1.0, 0.0, 0.0, 0.0] {
            push_f32(&mut data, value);
        }
        push_f32(&mut data, 1.0);
        for value in [0.0, 0.0, 0.0, 1.0] {
            push_f32(&mut data, value);
        }
        push_u32(&mut data, 0); // no translation keys
        push_u32(&mut data, 2); // scale key count
        push_u32(&mut data, 1); // linear scale interpolation
        push_f32(&mut data, 0.0);
        push_f32(&mut data, 1.0);
        push_f32(&mut data, 1.0);
        push_f32(&mut data, 1.0);

        let mut text_keys = Vec::new();
        push_u32(&mut text_keys, 0); // NiExtraData name
        push_u32(&mut text_keys, 2);
        push_f32(&mut text_keys, 0.0);
        push_u32(&mut text_keys, 2); // "start"
        push_f32(&mut text_keys, 1.0);
        push_u32(&mut text_keys, 3); // "end"
        make_nif(
            &[
                "NiControllerSequence",
                "NiTransformInterpolator",
                "NiTransformData",
                "NiTextKeyExtraData",
            ],
            &[sequence, interpolator, data, text_keys],
            &["unset", "Bip01", "start", "end"],
            0,
        )
    }
    #[test]
    fn unset_translation_samples_the_supplied_bind_translation() {
        let parsed = kf::parse(&synthetic_unset_translation_kf())
            .expect("synthetic unset-component KF parses");
        assert_eq!(parsed.tracks[0].default_translation, None);
        assert!(!parsed.tracks[0].rotation_is_unset());
        let clip = AnimClip::from_kf(parsed);
        let bind = [BoneTransform {
            translation: [12.5, -3.25, 8.0],
            rotation: [0.0, 1.0, 0.0, 0.0],
            scale: 2.0,
        }];
        let mut output = [BoneTransform::default()];
        clip.sample_with_bind(0.5, &bind, &mut output);
        assert_eq!(output[0].translation, bind[0].translation);
        let half_angle = core::f32::consts::FRAC_1_SQRT_2;
        assert!((output[0].rotation[0] - half_angle).abs() < 0.001);
        assert!((output[0].rotation[3] - half_angle).abs() < 0.001);
        assert_eq!(output[0].scale, 1.0);
    }
    #[test]
    fn samples_two_key_linear_clip_at_start_midpoint_and_end() {
        let parsed = kf::parse(&synthetic_linear_kf(2)).expect("synthetic KF parses");
        let clip = AnimClip::from_kf(parsed);
        assert_eq!(clip.name(), "walk");
        assert_eq!(clip.bone_count(), 1);
        assert_eq!(clip.bone_name(0), Some("Bip01"));
        assert_eq!(clip.duration(), 1.0);
        assert_eq!(clip.cycle_type(), CycleType::Clamp);

        let mut output = [BoneTransform::default()];
        clip.sample(0.0, &mut output);
        assert!((output[0].translation[0] - 0.0).abs() < 0.001);
        assert!((output[0].scale - 1.0).abs() < 0.001);
        assert!((output[0].rotation[0] - 1.0).abs() < 0.001);

        clip.sample(0.5, &mut output);
        assert!((output[0].translation[0] - 5.0).abs() < 0.001);
        assert!((output[0].scale - 2.0).abs() < 0.001);
        let half_angle = core::f32::consts::FRAC_1_SQRT_2;
        assert!((output[0].rotation[0] - half_angle).abs() < 0.001);
        assert!((output[0].rotation[3] - half_angle).abs() < 0.001);

        clip.sample(1.0, &mut output);
        assert!((output[0].translation[0] - 10.0).abs() < 0.001);
        assert!((output[0].scale - 3.0).abs() < 0.001);
        assert!(output[0].rotation[0].abs() < 0.001);
        assert!((output[0].rotation[3] - 1.0).abs() < 0.001);
    }

    #[test]
    fn loop_cycle_wraps_after_duration_without_allocating_output() {
        let parsed = kf::parse(&synthetic_linear_kf(0)).expect("synthetic KF parses");
        let clip = AnimClip::from_kf(parsed);
        assert_eq!(clip.cycle_type(), CycleType::Loop);

        let mut output = [BoneTransform::default(); 2];
        clip.sample(1.0, &mut output);
        assert!((output[0].translation[0] - 0.0).abs() < 0.001);
        clip.sample(1.25, &mut output);
        assert!((output[0].translation[0] - 2.5).abs() < 0.001);
        assert!((output[0].scale - 1.5).abs() < 0.001);
        assert_eq!(output[1], BoneTransform::default());
    }
}
