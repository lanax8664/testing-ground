//! ANM1 v1: per-cell, per-NPC sampled humanoid standing-idle clips.
//!
//! 24-byte header; 24-byte actor rows; per-actor 12-byte bone rows followed
//! by frames (u16 milliseconds + reserved u16 + 16 bytes per bone). The final
//! UTF-8 pool holds bone names. Actor rows store clip duration/loop length,
//! KF cycle mode, and absolute bone/frame offsets.
//!
//! The vanilla biped standing locomotion clip is shared by male and female NPC
//! skeletons: meshes\characters\_male\locomotion\mtidle.kf. This matches
//! the existing actor-pose path in actors.rs. ANM1 bone rows are the first-seen
//! union of ACT1 skin bones followed by their required ancestors, preserving
//! ACT1 shape/bone order so animated parent-only nodes are kept.
use crate::actor_instances::{ordered_skeleton_bones, ActorInstance};
use crate::bake::ArchiveSet;
use game::anm::QuantizedTransform;
#[cfg(test)]
use game::anm::AnimFile;
use nif::anim::{AnimClip, BoneTransform};
use nif::kf::{CycleType, KfAnimation};
use std::collections::BTreeSet;

const IDLE_PATH: &str = "meshes\\characters\\_male\\locomotion\\mtidle.kf";
const MAGIC: &[u8; 4] = b"ANM1";
const VERSION: u16 = 1;
const HEADER_SIZE: usize = 24;
const ACTOR_ROW_SIZE: usize = 24;
const BONE_ROW_SIZE: usize = 12;
const FRAME_HEADER_SIZE: usize = 4;
const TRANSFORM_SIZE: usize = 16;
const TRANSLATION_SCALE: f32 = 100.0;
const ROTATION_SCALE: f32 = 32767.0;
const SCALE_SCALE: f32 = 4096.0;
const SAMPLE_HZ: f32 = 30.0;

#[derive(Clone, Debug)]
struct BoneRecord {
    skeleton_index: u32,
    name: String,
    /// KF controlled-block index; None means the skeleton bind pose is retained.
    track_index: Option<u16>,
}

#[derive(Clone, Debug)]
struct FrameRecord {
    time_ms: u16,
    transforms: Vec<QuantizedTransform>,
}

#[derive(Clone, Debug)]
struct ActorRecord {
    reference_form_id: u32,
    base_form_id: u32,
    duration_ms: u16,
    cycle: u8,
    /// c-365: row byte 15 = clip kind (0 standing idle, 1 furniture sit loop, 4 furniture sleep loop).
    kind: u8,
    bones: Vec<BoneRecord>,
    frames: Vec<FrameRecord>,
}

/// Bake the shared vanilla standing-idle sequence for the exact ACT1 actor list.
/// If the game asset is absent, actors are retained in the sidecar with no clip
/// data; the cell bake itself remains usable and a stale previous ANM1 is cleared.
pub fn bake(
    actors: &[ActorInstance],
    skeleton_bind_poses: &[&[BoneTransform]],
    archives: &ArchiveSet,
) -> Result<Vec<u8>, String> {
    bake_with_extra(actors, skeleton_bind_poses, archives, &[])
}

/// c-365: the standing idle for every actor, then extra clip rows `(kind, clip path, actor indices)` (rows of the same
/// actor follow its idle row; readers that take the first row per actor keep the idle).
pub fn bake_with_extra(
    actors: &[ActorInstance],
    skeleton_bind_poses: &[&[BoneTransform]],
    archives: &ArchiveSet,
    extra: &[(u8, String, Option<String>, Vec<usize>)],
) -> Result<Vec<u8>, String> {
    if actors.is_empty() {
        return encode_records(&[]);
    }
    let Some(mut records) = bake_clip(actors, skeleton_bind_poses, archives, IDLE_PATH, 0, None, None)? else {
        return encode_unanimated_actors(actors);
    };
    for (kind, path, hold, only) in extra {
        match bake_clip(actors, skeleton_bind_poses, archives, path, *kind, Some(only), hold.as_deref())? {
            Some(rows) => records.extend(rows.into_iter().filter(|r| !r.frames.is_empty())),
            None => eprintln!("ANM1: extra clip {path} (kind {kind}) unavailable"),
        }
    }
    encode_records(&records)
}

fn bake_clip(
    actors: &[ActorInstance],
    skeleton_bind_poses: &[&[BoneTransform]],
    archives: &ArchiveSet,
    clip_path: &str,
    kind: u8,
    only: Option<&[usize]>,
    hold_from: Option<&str>,
) -> Result<Option<Vec<ActorRecord>>, String> {
    // c-365: bones / channels the clip does not drive keep the pose `hold_from` (the getting-on clip) ends in, as the
    // game leaves the last pose of tracks a new clip lacks: the seat offset (Bip01) and the seated pelvis height.
    let hold_clip = hold_from.and_then(|p| archives.read(p)).and_then(|(b, _)| nif::kf::parse(&b).ok()).map(AnimClip::from_kf);
    let Some((bytes, source)) = archives.read(clip_path) else {
        eprintln!("ANM1: {clip_path} missing; writing actors without idle tracks");
        return Ok(None);
    };
    let animation = match nif::kf::parse(&bytes) {
        Ok(animation) => animation,
        Err(error) => {
            eprintln!("ANM1: {clip_path} from {source} failed to parse ({error}); writing actors without idle tracks");
            return Ok(None);
        }
    };
    let (duration_ms, times_ms) = match sample_times(&animation, (kind == 1 || kind == 4).then_some(10.0)) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("ANM1: {clip_path} has unsupported timing ({error}); writing actors without idle tracks");
            return Ok(None);
        }
    };
    let cycle = match animation.cycle {
        CycleType::Loop => 0,
        CycleType::Reverse => 1,
        CycleType::Clamp => 2,
    };
    let clip = AnimClip::from_kf(animation);
    let mut records = Vec::with_capacity(actors.len());
    if skeleton_bind_poses.len() != actors.len() {
        return Err(format!("ANM1 actor row count {} differs from skeleton bind-pose count {}", actors.len(), skeleton_bind_poses.len()));
    }
    for (actor_index, actor) in actors.iter().enumerate() {
        if only.is_some_and(|o| !o.contains(&actor_index)) { continue; }
        let bones = act1_bones(actor, &clip)?;
        if bones.is_empty()
            && crate::actors::actor_skin_diagnostics_enabled(
                std::env::var("FNV_ACT1_SKIN_DIAG").ok().as_deref(),
                &actor.base_edid,
            )
        {
            eprintln!("ANM1: npc={} ref={:08X} base={:08X} skeleton={} clip={} bones=0 frames=0 reason={}", actor.base_edid, actor.reference_form_id, actor.base_form_id, actor.skeleton_path, clip_path, empty_bone_reason(actor));
        }
        let mut frames = Vec::new();
        if !bones.is_empty() {
            let bind_pose = skeleton_bind_poses[actor_index];
            let held: std::collections::HashMap<String, BoneTransform> = hold_clip.as_ref().map(|h| {
                let names: Vec<String> = (0..h.bone_count()).map(|i| h.bone_name(i).unwrap_or("").to_owned()).collect();
                let ordered = ordered_skeleton_bones(actor).unwrap_or_default();
                let hb: Vec<BoneTransform> = names.iter().map(|n| ordered.iter().find(|b| &b.name == n).and_then(|b| bind_pose.get(b.skeleton_index as usize).copied()).unwrap_or_default()).collect();
                let mut out = vec![BoneTransform::default(); h.bone_count()];
                h.sample_with_bind(h.duration(), &hb, &mut out);
                names.into_iter().zip(out).collect()
            }).unwrap_or_default();
            let mut track_bind_pose = vec![BoneTransform::default(); clip.bone_count()];
            let mut bone_bind_pose = Vec::with_capacity(bones.len());
            for bone in &bones {
                let bind = bind_pose.get(bone.skeleton_index as usize).copied().ok_or_else(|| {
                    format!(
                        "ANM1 bone {} references missing skeleton node {}",
                        bone.name, bone.skeleton_index,
                    )
                })?;
                let bind = held.get(&bone.name).copied().unwrap_or(bind);
                bone_bind_pose.push(bind);
                if let Some(track_index) = bone.track_index {
                    let slot = track_bind_pose.get_mut(usize::from(track_index)).ok_or_else(|| {
                        format!("ANM1 bone {} references missing KF track {}", bone.name, track_index)
                    })?;
                    *slot = bind;
                }
            }
            let mut sampled = vec![BoneTransform::default(); clip.bone_count()];
            frames.reserve(times_ms.len());
            for &time_ms in &times_ms {
                clip.sample_with_bind(
                    f32::from(time_ms) / 1000.0,
                    &track_bind_pose,
                    &mut sampled,
                );
                let mut transforms = Vec::with_capacity(bones.len());
                for (bone, bind) in bones.iter().zip(&bone_bind_pose) {
                    let mut value = match bone.track_index {
                        Some(index) => sampled[index as usize],
                        None => *bind,
                    };
                    // c-367: locomotion rows (kind 2) keep the accumulation root in place: the runtime moves the actor.
                    if kind == 2 && bone.name == "Bip01" { value.translation[0] = 0.0; value.translation[1] = 0.0; }
                    transforms.push(quantize_transform(value)?);
                }
                frames.push(FrameRecord { time_ms, transforms });
            }
        }
        records.push(ActorRecord {
            reference_form_id: actor.reference_form_id,
            base_form_id: actor.base_form_id,
            duration_ms,
            cycle,
            kind,
            bones,
            frames,
        });
    }
    Ok(Some(records))
}

/// Encode ACT1 actor IDs without animation payload, for recoverable bake errors.
pub fn encode_without_tracks(actors: &[ActorInstance]) -> Result<Vec<u8>, String> {
    encode_unanimated_actors(actors)
}

/// Valid empty sidecar used when actor baking is disabled or no actors exist.
pub fn encode_empty() -> Vec<u8> {
    encode_records(&[]).expect("empty ANM1 is representable")
}

fn encode_unanimated_actors(actors: &[ActorInstance]) -> Result<Vec<u8>, String> {
    let records: Vec<ActorRecord> = actors.iter().map(|actor| ActorRecord {
        reference_form_id: actor.reference_form_id,
        base_form_id: actor.base_form_id,
        duration_ms: 0,
        cycle: 0,
        kind: 0,
        bones: Vec::new(),
        frames: Vec::new(),
    }).collect();
    encode_records(&records)
}
fn empty_bone_reason(actor: &ActorInstance) -> &'static str {
    if actor.shapes.is_empty() { "no-ACT1-shapes" }
    else if actor.shapes.iter().all(|shape| shape.skinning.is_none()) {
        "no-ACT1-shape-skinning-payload"
    } else { "no-ordered-ACT1-skeleton-bones" }
}
fn act1_bones(actor: &ActorInstance, clip: &AnimClip) -> Result<Vec<BoneRecord>, String> {
    let track_names = (0..clip.bone_count())
        .map(|index| clip.bone_name(index))
        .collect::<Vec<_>>();
    act1_bones_with_track_names(actor, &track_names)
}
fn act1_bones_with_track_names(
    actor: &ActorInstance,
    track_names: &[Option<&str>],
) -> Result<Vec<BoneRecord>, String> {
    let ordered = ordered_skeleton_bones(actor)?;
    let mut bones = Vec::with_capacity(ordered.len());
    for bone in ordered {
        let track_index = track_names.iter().position(|name| {
            *name == Some(bone.name.as_str())
        }).map(|index| u16::try_from(index)
            .map_err(|_| "ANM1 KF track index exceeds u16".to_string()))
            .transpose()?;
        bones.push(BoneRecord {
            skeleton_index: bone.skeleton_index,
            name: bone.name.clone(),
            track_index,
        });
    }
    if bones.len() > u16::MAX as usize {
        return Err("ANM1 actor bone count exceeds u16".to_string());
    }
    Ok(bones)
}

/// Collect all authored transform-key times plus a 30 Hz sampling grid. The
/// extra grid preserves the shape of channels represented by compact B-splines,
/// whose control points do not expose per-key times through the current KF API.
/// `grid_hz`: Some = a uniform grid only (c-365 furniture loops: 10 Hz, the runtime interpolates); None = every key + 30 Hz.
fn sample_times(animation: &KfAnimation, grid_hz: Option<f32>) -> Result<(u16, Vec<u16>), String> {
    if !animation.start.is_finite() || !animation.stop.is_finite() {
        return Err("non-finite KF start/stop".to_string());
    }
    let raw_duration = animation.stop - animation.start;
    if !raw_duration.is_finite() || raw_duration <= 0.0 {
        return Err("non-positive KF duration".to_string());
    }
    if !animation.frequency.is_finite() || animation.frequency <= 0.0 {
        return Err("non-positive or non-finite KF frequency".to_string());
    }
    let elapsed_duration = raw_duration / animation.frequency;
    let duration_ms = millis(elapsed_duration)?;
    if duration_ms == 0 {
        return Err("KF duration rounds to zero milliseconds".to_string());
    }
    let mut times = BTreeSet::new();
    times.insert(0u16);
    times.insert(duration_ms);
    for track in animation.tracks.iter().filter(|_| grid_hz.is_none()) {
        for key in &track.translation {
            insert_key_time(&mut times, key.time, animation)?;
        }
        for key in &track.rotation {
            insert_key_time(&mut times, key.time, animation)?;
        }
        for key in &track.scale {
            insert_key_time(&mut times, key.time, animation)?;
        }
        if let Some(axes) = &track.xyz_rotation {
            for axis in axes {
                for key in axis {
                    insert_key_time(&mut times, key.time, animation)?;
                }
            }
        }
    }
    let seconds = elapsed_duration;
    let steps = (seconds * grid_hz.unwrap_or(SAMPLE_HZ)).ceil().max(1.0) as u32;
    for step in 0..=steps {
        let elapsed = seconds * step as f32 / steps as f32;
        times.insert(millis(elapsed)?);
    }
    let values: Vec<u16> = times.into_iter().collect();
    if values.len() > u16::MAX as usize {
        return Err("ANM1 frame count exceeds u16".to_string());
    }
    Ok((duration_ms, values))
}

fn insert_key_time(times: &mut BTreeSet<u16>, absolute: f32, animation: &KfAnimation) -> Result<(), String> {
    if !absolute.is_finite() {
        return Err("non-finite KF key time".to_string());
    }
    let elapsed = (absolute - animation.start) / animation.frequency;
    let time = millis(elapsed)?;
    let duration = millis((animation.stop - animation.start) / animation.frequency)?;
    if time <= duration {
        times.insert(time);
    }
    Ok(())
}

fn millis(seconds: f32) -> Result<u16, String> {
    if !seconds.is_finite() || seconds < 0.0 {
        return Err("invalid animation time".to_string());
    }
    let value = (seconds * 1000.0).round();
    if value > u16::MAX as f32 {
        return Err("ANM1 time exceeds 65.535 seconds".to_string());
    }
    Ok(value as u16)
}

fn quantize_transform(value: BoneTransform) -> Result<QuantizedTransform, String> {
    let translation = [
        quantize_i16(value.translation[0], TRANSLATION_SCALE, "translation x")?,
        quantize_i16(value.translation[1], TRANSLATION_SCALE, "translation y")?,
        quantize_i16(value.translation[2], TRANSLATION_SCALE, "translation z")?,
    ];
    let mut rotation = value.rotation;
    let length_sq = rotation.iter().map(|v| v * v).sum::<f32>();
    if !length_sq.is_finite() || length_sq <= 1.0e-12 {
        rotation = [1.0, 0.0, 0.0, 0.0];
    } else {
        let inverse = 1.0 / length_sq.sqrt();
        for component in &mut rotation {
            *component *= inverse;
        }
    }
    let mut quantized_rotation = [0i16; 4];
    for (index, component) in rotation.into_iter().enumerate() {
        quantized_rotation[index] = quantize_i16(component, ROTATION_SCALE, "rotation")?;
    }
    let scale = quantize_i16(value.scale, SCALE_SCALE, "scale")?;
    Ok(QuantizedTransform {
        translation,
        rotation: quantized_rotation,
        scale,
    })
}

fn quantize_i16(value: f32, factor: f32, label: &str) -> Result<i16, String> {
    if !value.is_finite() {
        return Err(format!("ANM1 non-finite {label}"));
    }
    let scaled = (value * factor).round();
    if scaled < i16::MIN as f32 || scaled > i16::MAX as f32 {
        return Err(format!("ANM1 {label} outside quantized i16 range ({value})"));
    }
    Ok(scaled as i16)
}

fn encode_records(records: &[ActorRecord]) -> Result<Vec<u8>, String> {
    let actor_count = u32::try_from(records.len())
        .map_err(|_| "ANM1 actor count exceeds u32".to_string())?;
    let actor_table_len = records.len().checked_mul(ACTOR_ROW_SIZE)
        .ok_or_else(|| "ANM1 actor table size overflow".to_string())?;
    let mut actor_table = vec![0u8; actor_table_len];
    let mut payload = Vec::new();
    let mut strings = Vec::new();

    for (index, actor) in records.iter().enumerate() {
        if actor.bones.len() > u16::MAX as usize || actor.frames.len() > u16::MAX as usize {
            return Err("ANM1 actor bone/frame count exceeds u16".to_string());
        }
        if actor.cycle > 2 {
            return Err("ANM1 actor cycle type is invalid".to_string());
        }
        for frame in &actor.frames {
            if frame.transforms.len() != actor.bones.len() || frame.time_ms > actor.duration_ms {
                return Err("ANM1 frame dimensions/time are inconsistent".to_string());
            }
        }
        if actor.frames.windows(2).any(|pair| pair[0].time_ms >= pair[1].time_ms) {
            return Err("ANM1 frame times are not strictly increasing".to_string());
        }

        let bones_at = HEADER_SIZE.checked_add(actor_table_len)
            .and_then(|v| v.checked_add(payload.len()))
            .ok_or_else(|| "ANM1 bone offset overflow".to_string())?;
        for bone in &actor.bones {
            let name_at = u32::try_from(strings.len())
                .map_err(|_| "ANM1 string offset exceeds u32".to_string())?;
            let name_len = u16::try_from(bone.name.len())
                .map_err(|_| "ANM1 bone name exceeds u16".to_string())?;
            strings.extend_from_slice(bone.name.as_bytes());
            push_u32(&mut payload, bone.skeleton_index);
            push_u32(&mut payload, name_at);
            push_u16(&mut payload, name_len);
            push_u16(&mut payload, bone.track_index.unwrap_or(u16::MAX));
        }
        let frames_at = HEADER_SIZE.checked_add(actor_table_len)
            .and_then(|v| v.checked_add(payload.len()))
            .ok_or_else(|| "ANM1 frame offset overflow".to_string())?;
        for frame in &actor.frames {
            push_u16(&mut payload, frame.time_ms);
            push_u16(&mut payload, 0);
            for transform in &frame.transforms {
                for value in transform.translation { push_i16(&mut payload, value); }
                for value in transform.rotation { push_i16(&mut payload, value); }
                push_i16(&mut payload, transform.scale);
            }
        }

        let row = &mut actor_table[index * ACTOR_ROW_SIZE..(index + 1) * ACTOR_ROW_SIZE];
        row[0..4].copy_from_slice(&actor.reference_form_id.to_le_bytes());
        row[4..8].copy_from_slice(&actor.base_form_id.to_le_bytes());
        row[8..10].copy_from_slice(&actor.duration_ms.to_le_bytes());
        row[10..12].copy_from_slice(&(actor.frames.len() as u16).to_le_bytes());
        row[12..14].copy_from_slice(&(actor.bones.len() as u16).to_le_bytes());
        row[14] = actor.cycle;
        row[15] = actor.kind; // c-365 clip kind
        row[16..20].copy_from_slice(&u32::try_from(bones_at)
            .map_err(|_| "ANM1 bone offset exceeds u32".to_string())?.to_le_bytes());
        row[20..24].copy_from_slice(&u32::try_from(frames_at)
            .map_err(|_| "ANM1 frame offset exceeds u32".to_string())?.to_le_bytes());
    }

    let strings_at = HEADER_SIZE.checked_add(actor_table_len)
        .and_then(|v| v.checked_add(payload.len()))
        .ok_or_else(|| "ANM1 string offset overflow".to_string())?;
    let total_len = strings_at.checked_add(strings.len())
        .ok_or_else(|| "ANM1 total size overflow".to_string())?;
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(MAGIC);
    push_u16(&mut out, VERSION);
    push_u16(&mut out, HEADER_SIZE as u16);
    push_u32(&mut out, actor_count);
    push_u32(&mut out, HEADER_SIZE as u32);
    push_u32(&mut out, u32::try_from(strings_at)
        .map_err(|_| "ANM1 string offset exceeds u32".to_string())?);
    push_u32(&mut out, u32::try_from(strings.len())
        .map_err(|_| "ANM1 string pool exceeds u32".to_string())?);
    out.extend_from_slice(&actor_table);
    out.extend_from_slice(&payload);
    out.extend_from_slice(&strings);
    if out.len() != total_len {
        return Err("ANM1 internal size mismatch".to_string());
    }
    Ok(out)
}

fn push_u16(out: &mut Vec<u8>, value: u16) { out.extend_from_slice(&value.to_le_bytes()); }
fn push_i16(out: &mut Vec<u8>, value: i16) { out.extend_from_slice(&value.to_le_bytes()); }
fn push_u32(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_le_bytes()); }
#[cfg(test)]
mod tests {
    use super::*;

    fn actor_with_parent_chain() -> ActorInstance {
        use crate::actor_instances::{
            ActorBindVertex, ActorInfluence, ActorShape, ActorSkinBone, ActorSkinning,
            ActorSkeletonBone, ActorVertex,
        };
        let identity4 = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let identity3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let skeleton_bones = vec![
            ActorSkeletonBone {
                skeleton_index: 3,
                parent_skeleton_index: None,
                name: "Bip01".to_string(),
                local_translation: [100.0, 0.0, 0.0],
                local_rotation: identity3,
                local_scale: 1.0,
            },
            ActorSkeletonBone {
                skeleton_index: 4,
                parent_skeleton_index: Some(3),
                name: "Bip01 NonAccum".to_string(),
                local_translation: [0.0, 0.0, 1.0],
                local_rotation: identity3,
                local_scale: 1.0,
            },
            ActorSkeletonBone {
                skeleton_index: 5,
                parent_skeleton_index: Some(4),
                name: "Bip01 Finger".to_string(),
                local_translation: [0.0, 0.0, 3.0],
                local_rotation: identity3,
                local_scale: 1.0,
            },
        ];
        let vertices = (0..3).map(|index| ActorVertex {
            position: [index as f32, 0.0, 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0, 0.0],
            color: [255; 4],
        }).collect();
        ActorInstance {
            reference_form_id: 0x0100_1234,
            base_form_id: 0x0000_0456,
            position: [0.0; 3],
            rotation: [0.0; 3],
            base_edid: "TestNpc".to_string(),
            name: "Test NPC".to_string(),
            skeleton_path: "characters\\_male\\skeleton.nif".to_string(),
            shapes: vec![ActorShape {
                material_id: 0,
                source_path: "characters\\body\\test.nif".to_string(),
                vertices,
                skinning: Some(ActorSkinning {
                    root_parent_to_skin: identity4,
                    root_parent_skeleton_index: None,
                    bones: vec![ActorSkinBone {
                        skeleton_index: 5,
                        name: "Bip01 Finger".to_string(),
                        inverse_bind: identity4,
                    }],
                    influences: vec![ActorInfluence::default(); 3],
                    skeleton_bones,
                    bind_vertices: vec![ActorBindVertex::default(); 3],
                }),
            }],
        }
    }

    #[test]
    fn anm1_contains_animated_parent_only_skeleton_nodes() {
        let actor = actor_with_parent_chain();
        let bones = act1_bones_with_track_names(
            &actor,
            &[Some("Bip01 NonAccum"), Some("Bip01 Finger")],
        ).unwrap();
        assert_eq!(bones.iter().map(|bone| bone.name.as_str()).collect::<Vec<_>>(),
            vec!["Bip01 Finger", "Bip01 NonAccum", "Bip01"]);
        assert_eq!(bones[0].track_index, Some(1));
        assert_eq!(bones[1].track_index, Some(0));
        assert_eq!(bones[2].track_index, None);

        let bytes = encode_records(&[ActorRecord {
            reference_form_id: actor.reference_form_id,
            base_form_id: actor.base_form_id,
            duration_ms: 1000,
            cycle: 2,
            kind: 0,
            frames: vec![FrameRecord {
                time_ms: 0,
                transforms: vec![sample(0); bones.len()],
            }],
            bones,
        }]).unwrap();
        let file = AnimFile::parse(&bytes).unwrap();
        let clip = file.actor(0).unwrap();
        assert_eq!(clip.bone_count(), 3);
        assert_eq!(clip.bone(1).unwrap().name, "Bip01 NonAccum");
        assert_eq!(clip.bone(1).unwrap().track_index, Some(0));
    }

    fn bone(skeleton_index: u32, name: &str, track_index: Option<u16>) -> BoneRecord {
        BoneRecord { skeleton_index, name: name.to_string(), track_index }
    }

    fn sample(tx: i16) -> QuantizedTransform {
        QuantizedTransform {
            translation: [tx, -25, 50],
            rotation: [32767, 0, 0, 0],
            scale: 4096,
        }
    }

    #[test]
    fn round_trip_multiple_frames_and_static_bone() {
        let records = vec![ActorRecord {
            reference_form_id: 0x0100_1234,
            base_form_id: 0x0000_0456,
            duration_ms: 1000,
            cycle: 0,
            kind: 0,
            bones: vec![bone(7, "Bip01 Spine", Some(2)), bone(9, "Bip01 Finger", None)],
            frames: vec![
                FrameRecord { time_ms: 0, transforms: vec![sample(0), sample(0)] },
                FrameRecord { time_ms: 500, transforms: vec![sample(125), sample(0)] },
                FrameRecord { time_ms: 1000, transforms: vec![sample(0), sample(0)] },
            ],
        }];
        let bytes = encode_records(&records).unwrap();
        let file = AnimFile::parse(&bytes).unwrap();
        assert_eq!(file.actor_count(), 1);
        let actor = file.actor(0).unwrap();
        assert_eq!(actor.reference_form_id(), 0x0100_1234);
        assert_eq!(actor.base_form_id(), 0x0000_0456);
        assert_eq!(actor.duration_ms(), 1000);
        assert_eq!(actor.cycle(), 0);
        assert_eq!(actor.bone_count(), 2);
        assert_eq!(actor.frame_count(), 3);
        let spine = actor.bone(0).unwrap();
        assert_eq!(spine.skeleton_index, 7);
        assert_eq!(spine.name, "Bip01 Spine");
        assert_eq!(spine.track_index, Some(2));
        let static_bone = actor.bone(1).unwrap();
        assert_eq!(static_bone.track_index, None);
        assert_eq!(actor.key_time_ms(1), Some(500));
        assert_eq!(actor.transform(1, 0), Some(sample(125)));
        assert_eq!(actor.transform(1, 1), Some(sample(0)));
        assert_eq!(actor.transform(3, 0), None);
    }

    #[test]
    fn empty_anm1_round_trips_and_rejects_bad_magic() {
        let bytes = encode_empty();
        assert_eq!(AnimFile::parse(&bytes).unwrap().actor_count(), 0);
        let mut bad = bytes;
        bad[0] = b'X';
        assert!(matches!(AnimFile::parse(&bad), Err("bad ANM1 magic")));
    }
}

