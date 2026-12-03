//! Gamebryo 20.2.0.7 KF animation reader (Fallout 3 / New Vegas family).
//!
//! This module deliberately reads only animation-bearing blocks. Unknown
//! blocks remain opaque, as they are allowed to coexist with animation data.
//! All block reads are bounds checked and no unsafe code is used.
//!
//! Layout references: NifTools nif.xml (20.2.0.7 / user 11 / BS 34) for
//! NiControllerSequence, ControlledBlock, NiTransformData, NiTextKeyExtraData,
//! BSAnimNotes, and the NiBSpline blocks. Spline control-point evaluation and
//! compact-channel reconstruction follow Niflib's NiBSpline implementation.
//! XYZ Euler ordering and exact TBC quaternion tangent conventions have not
//! been validated against FalloutNV.exe and should be treated as unverified.

use std::collections::BTreeMap;
use std::fmt;

use crate::{block_bytes, parse_header, BlockInfo, Nif, NifError};

const NO_REF: i32 = -1;
const NO_HANDLE: u32 = 0x0000_FFFF;
const MAX_ITEMS: usize = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CycleType {
    Loop,
    Reverse,
    Clamp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyInterpolation {
    Linear,
    Quadratic,
    Tbc,
    XyzRotation,
    Constant,
    BsplineControl,
    Unknown(u32),
}

impl KeyInterpolation {
    fn from_raw(v: u32) -> Self {
        match v {
            1 => Self::Linear,
            2 => Self::Quadratic,
            3 => Self::Tbc,
            4 => Self::XyzRotation,
            5 => Self::Constant,
            x => Self::Unknown(x),
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Tbc {
    pub tension: f32,
    pub bias: f32,
    pub continuity: f32,
}

#[derive(Debug, Clone)]
pub struct Vec3Key {
    pub time: f32,
    pub value: [f32; 3],
    pub forward: Option<[f32; 3]>,
    pub backward: Option<[f32; 3]>,
    pub tbc: Option<Tbc>,
}

#[derive(Debug, Clone)]
pub struct QuatKey {
    /// Quaternion components are stored and returned in (w, x, y, z) order.
    pub time: f32,
    pub value: [f32; 4],
    pub tbc: Option<Tbc>,
}

#[derive(Debug, Clone)]
pub struct FloatKey {
    pub time: f32,
    pub value: f32,
    pub forward: Option<f32>,
    pub backward: Option<f32>,
    pub tbc: Option<Tbc>,
}

#[derive(Debug, Clone)]
pub struct TextKey {
    pub time: f32,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct BsAnimNote {
    pub kind: u32,
    pub time: f32,
    pub arm: Option<u32>,
    pub gain: Option<f32>,
    pub state: Option<u32>,
}

#[derive(Debug, Clone)]
struct SplineTrack {
    start: f32,
    stop: f32,
    translation: Option<Vec<[f32; 3]>>,
    rotation: Option<Vec<[f32; 4]>>,
    scale: Option<Vec<f32>>,
}

#[derive(Debug, Clone)]
pub struct BoneTrack {
    pub bone_name: String,
    pub translation: Vec<Vec3Key>,
    pub rotation: Vec<QuatKey>,
    pub scale: Vec<FloatKey>,
    pub xyz_rotation: Option<[Vec<FloatKey>; 3]>,
    pub xyz_rotation_interpolation: [KeyInterpolation; 3],
    pub translation_interpolation: KeyInterpolation,
    pub rotation_interpolation: KeyInterpolation,
    pub scale_interpolation: KeyInterpolation,
    pub default_translation: Option<[f32; 3]>,
    pub default_rotation: Option<[f32; 4]>,
    pub default_scale: f32,
    spline: Option<SplineTrack>,
}

impl BoneTrack {
    fn new(name: String) -> Self {
        Self {
            bone_name: name,
            translation: Vec::new(),
            rotation: Vec::new(),
            scale: Vec::new(),
            xyz_rotation: None,
            xyz_rotation_interpolation: [KeyInterpolation::Linear; 3],
            translation_interpolation: KeyInterpolation::Linear,
            rotation_interpolation: KeyInterpolation::Linear,
            scale_interpolation: KeyInterpolation::Linear,
            default_translation: Some([0.0, 0.0, 0.0]),
            default_rotation: Some([1.0, 0.0, 0.0, 0.0]),
            default_scale: 1.0,
            spline: None,
        }
    }

    /// True when no translation key/channel overrides the unset default.
    pub fn translation_is_unset(&self) -> bool {
        let has_spline_keys = self.spline.as_ref().map_or(false, |spline| {
            spline.translation.as_ref().map_or(false, |keys| !keys.is_empty())
        });
        self.default_translation.is_none() && self.translation.is_empty() && !has_spline_keys
    }

    /// True when no rotation key/channel overrides the unset default.
    pub fn rotation_is_unset(&self) -> bool {
        let has_xyz_keys = self.xyz_rotation.as_ref()
            .map_or(false, |axes| axes.iter().any(|axis| !axis.is_empty()));
        let has_spline_keys = self.spline.as_ref().map_or(false, |spline| {
            spline.rotation.as_ref().map_or(false, |keys| !keys.is_empty())
        });
        self.default_rotation.is_none() && self.rotation.is_empty()
            && !has_xyz_keys && !has_spline_keys
    }
}
#[derive(Debug, Clone)]
pub struct KfAnimation {
    pub name: String,
    pub start: f32,
    pub stop: f32,
    pub cycle: CycleType,
    pub frequency: f32,
    pub text_keys: Vec<TextKey>,
    pub tracks: Vec<BoneTrack>,
    pub anim_notes: Vec<BsAnimNote>,
    /// One entry per controlled block with a non-null interpolator reference.
    pub interpolator_kinds: Vec<String>,
    /// Non-transform interpolator classes retained for scan diagnostics; they do not
    /// contribute skeletal BoneTrack values.
    pub skipped_interpolators: Vec<String>,
}

impl KfAnimation {
    /// Number of serialized animation keys/control points in this clip.
    pub fn key_count(&self) -> usize {
        let mut count = self.text_keys.len();
        for track in &self.tracks {
            if let Some(s) = &track.spline {
                count = count
                    .saturating_add(s.translation.as_ref().map_or(0, Vec::len))
                    .saturating_add(s.rotation.as_ref().map_or(0, Vec::len))
                    .saturating_add(s.scale.as_ref().map_or(0, Vec::len));
            } else {
                count = count
                    .saturating_add(track.translation.len())
                    .saturating_add(track.rotation.len())
                    .saturating_add(track.scale.len());
                if let Some(xyz) = &track.xyz_rotation {
                    count = count
                        .saturating_add(xyz[0].len())
                        .saturating_add(xyz[1].len())
                        .saturating_add(xyz[2].len());
                }
            }
        }
        count.saturating_add(self.anim_notes.len())
    }

    /// Sample a bone track at clip time `t`, returning translation, (w,x,y,z)
    /// rotation, and uniform scale. An invalid track index returns the identity
    /// transform. `t` is clip time; frequency and cycle mode are applied here.
    pub fn sample(&self, track: usize, t: f32) -> ([f32; 3], [f32; 4], f32) {
        let tr = match self.tracks.get(track) {
            Some(v) => v,
            None => return ([0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0], 1.0),
        };
        let local_t = self.map_time(t);
        if let Some(spline) = &tr.spline {
            let trans = spline
                .translation
                .as_ref()
                .map(|p| sample_spline(p, spline.start, spline.stop, local_t))
                .unwrap_or(tr.default_translation.unwrap_or([0.0, 0.0, 0.0]));
            let mut rot = spline
                .rotation
                .as_ref()
                .map(|p| sample_spline(p, spline.start, spline.stop, local_t))
                .unwrap_or(tr.default_rotation.unwrap_or([1.0, 0.0, 0.0, 0.0]));
            normalize_quat(&mut rot);
            let scale = spline
                .scale
                .as_ref()
                .map(|p| sample_spline_scalar(p, spline.start, spline.stop, local_t))
                .unwrap_or(tr.default_scale);
            return (trans, rot, scale);
        }
        let translation = sample_vec3(
            &tr.translation,
            tr.translation_interpolation,
            local_t,
            tr.default_translation.unwrap_or([0.0, 0.0, 0.0]),
        );
        let rotation = if let Some(xyz) = &tr.xyz_rotation {
            let x = sample_float(&xyz[0], tr.xyz_rotation_interpolation[0], local_t, 0.0);
            let y = sample_float(&xyz[1], tr.xyz_rotation_interpolation[1], local_t, 0.0);
            let z = sample_float(&xyz[2], tr.xyz_rotation_interpolation[2], local_t, 0.0);
            euler_xyz_to_quat(x, y, z)
        } else {
            sample_quat(&tr.rotation, tr.rotation_interpolation, local_t, tr.default_rotation.unwrap_or([1.0, 0.0, 0.0, 0.0]))
        };
        let scale = sample_float(
            &tr.scale,
            tr.scale_interpolation,
            local_t,
            tr.default_scale,
        );
        (translation, rotation, scale)
    }

    fn map_time(&self, t: f32) -> f32 {
        if !t.is_finite() || !self.start.is_finite() || !self.stop.is_finite() {
            return self.start;
        }
        let duration = self.stop - self.start;
        if duration <= 0.0 || !duration.is_finite() {
            return self.start;
        }
        let frequency = if self.frequency.is_finite() {
            self.frequency
        } else {
            1.0
        };
        let scaled = self.start + (t - self.start) * frequency;
        match self.cycle {
            CycleType::Clamp => scaled.max(self.start).min(self.stop),
            CycleType::Loop => self.start + (scaled - self.start).rem_euclid(duration),
            CycleType::Reverse => {
                let phase = (scaled - self.start).rem_euclid(duration * 2.0);
                if phase <= duration {
                    self.start + phase
                } else {
                    self.stop - (phase - duration)
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct KfError {
    pub block_type: String,
    pub kind: String,
    pub message: String,
}

impl fmt::Display for KfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} [{}]: {}", self.block_type, self.kind, self.message)
    }
}
impl std::error::Error for KfError {}

fn error(block_type: &str, kind: &str, message: impl Into<String>) -> KfError {
    KfError {
        block_type: block_type.to_string(),
        kind: kind.to_string(),
        message: message.into(),
    }
}

struct Cur<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Cur<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, p: 0 }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.p.checked_add(n).ok_or_else(|| "offset overflow".to_string())?;
        if end > self.b.len() {
            return Err(format!("truncated block at {}: need {}, have {}", self.p, n, self.b.len().saturating_sub(self.p)));
        }
        let out = &self.b[self.p..end];
        self.p = end;
        Ok(out)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn i16(&mut self) -> Result<i16, String> {
        let b = self.take(2)?;
        Ok(i16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(self.u32()? as i32)
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn count(&mut self, item_size: usize) -> Result<usize, String> {
        let n = self.u32()? as usize;
        if n > MAX_ITEMS || n.checked_mul(item_size).map_or(true, |v| v > self.left()) {
            return Err(format!("implausible count {} (item size {}, remaining {})", n, item_size, self.left()));
        }
        Ok(n)
    }
    fn left(&self) -> usize {
        self.b.len().saturating_sub(self.p)
    }
    fn sized_string(&mut self) -> Result<String, String> {
        let n = self.u32()? as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    fn finish(&self, block: &str) -> Result<(), String> {
        if self.p == self.b.len() {
            Ok(())
        } else {
            Err(format!("{} has {} trailing bytes", block, self.b.len() - self.p))
        }
    }
}

fn consume_legacy_transform_data(c: &mut Cur<'_>) -> Result<(), String> {
    let rotation_count = c.count(20)?;
    if rotation_count != 0 {
        let interpolation = KeyInterpolation::from_raw(c.u32()?);
        if interpolation == KeyInterpolation::XyzRotation {
            if rotation_count != 1 {
                return Err(format!(
                    "XYZ rotation requires one rotation key, got {}",
                    rotation_count
                ));
            }
            let _ = parse_float_group(c)?;
            let _ = parse_float_group(c)?;
            let _ = parse_float_group(c)?;
        } else {
            let _ = parse_quat_keys(c, rotation_count, interpolation)?;
        }
    }
    let _ = parse_vec3_group(c)?;
    let _ = parse_float_group(c)?;
    Ok(())
}

fn consume_legacy_block(block_type: &str, c: &mut Cur<'_>) -> Result<(), String> {
    match block_type {
        "NiControllerSequence" => {
            let _name = c.sized_string()?;
            let count = c.count(33)?;
            let _array_grow_by = c.u32()?;
            for _ in 0..count {
                let _interpolator = c.i32()?;
                let _controller = c.i32()?;
                let _priority = c.u8()?;
                let _palette = c.i32()?;
                for _ in 0..5 {
                    let _offset = c.u32()?;
                }
            }
            let _weight = c.f32()?;
            let _text_keys = c.i32()?;
            let _cycle_type = c.u32()?;
            let _frequency = c.f32()?;
            let _start_time = c.f32()?;
            let _stop_time = c.f32()?;
            let _manager = c.i32()?;
            let _accum_root_name = c.sized_string()?;
            let _string_palette = c.i32()?;
        }
        "NiTransformInterpolator" => {
            let _transform = parse_transform(c)?;
            let _data = c.i32()?;
        }
        "NiTransformData" => consume_legacy_transform_data(c)?,
        "NiStringPalette" => {
            let len = c.u32()? as usize;
            let _palette = c.take(len)?;
            let repeated_len = c.u32()? as usize;
            if repeated_len != len {
                return Err(format!(
                    "NiStringPalette length mismatch {} != {}",
                    len, repeated_len
                ));
            }
        }
        "NiTextKeyExtraData" => {
            let _name = c.sized_string()?;
            let count = c.count(8)?;
            for _ in 0..count {
                let _time = c.f32()?;
                let _text = c.sized_string()?;
            }
        }
        "NiBSplineCompTransformInterpolator" => {
            let _start = c.f32()?;
            let _stop = c.f32()?;
            let _data = c.i32()?;
            let _basis = c.i32()?;
            let _transform = parse_transform(c)?;
            for _ in 0..3 {
                let _handle = c.u32()?;
            }
            for _ in 0..6 {
                let _range = c.f32()?;
            }
        }
        "NiBSplineData" => {
            let float_count = c.count(4)?;
            c.take(float_count.checked_mul(4).ok_or_else(|| "float count overflow".to_string())?)?;
            let compact_count = c.count(2)?;
            c.take(compact_count.checked_mul(2).ok_or_else(|| "compact count overflow".to_string())?)?;
        }
        "NiBSplineBasisData" => {
            let _control_points = c.u32()?;
        }
        other => return Err(format!("unsupported 20.0.0.4 KF block type {}", other)),
    }
    Ok(())
}

/// Recover block boundaries for the 20.0.0.4 KF stream. That header has type
/// indices but no block-size table, so its known KF block layouts are walked
/// sequentially. The five vanilla files using this version contain only these
/// eight block types.
pub(crate) fn scan_legacy_blocks(
    bytes: &[u8],
    start: usize,
    block_types: &[String],
    type_indices: &[usize],
) -> Result<Vec<BlockInfo>, NifError> {
    let mut offset = start;
    let mut blocks = Vec::with_capacity(type_indices.len());
    for (block_index, &type_index) in type_indices.iter().enumerate() {
        let type_name = block_types.get(type_index).cloned().ok_or_else(|| {
            NifError::Other(format!(
                "legacy KF block {} has bad type index {}",
                block_index, type_index
            ))
        })?;
        let tail = bytes.get(offset..).ok_or(NifError::Eof { at: offset, need: 1 })?;
        let mut c = Cur::new(tail);
        consume_legacy_block(&type_name, &mut c).map_err(|e| {
            NifError::Other(format!(
                "legacy KF block {} ({}) at {}: {}",
                block_index, type_name, offset, e
            ))
        })?;
        if c.p == 0 {
            return Err(NifError::Other(format!(
                "legacy KF block {} ({}) consumed no bytes",
                block_index, type_name
            )));
        }
        let size = u32::try_from(c.p)
            .map_err(|_| NifError::Other(format!("legacy KF block {} is too large", block_index)))?;
        blocks.push(BlockInfo { type_name, offset, size });
        offset = offset
            .checked_add(c.p)
            .ok_or_else(|| NifError::Other("legacy KF block offset overflow".to_string()))?;
    }
    Ok(blocks)
}

fn block_cur<'a>(nif: &Nif, bytes: &'a [u8], index: usize, expected: &str) -> Result<Cur<'a>, KfError> {
    let info = nif.blocks.get(index).ok_or_else(|| error(expected, "Reference", format!("block {} is out of range", index)))?;
    if info.type_name != expected {
        return Err(error(expected, "Reference", format!("block {} is {}, not {}", index, info.type_name, expected)));
    }
    let block = block_bytes(nif, bytes, index);
    if block.len() != info.size as usize {
        return Err(error(expected, "Bounds", format!("block {} range is invalid", index)));
    }
    Ok(Cur::new(block))
}

fn string_at(nif: &Nif, index: u32, what: &str) -> Result<String, String> {
    nif.strings
        .get(index as usize)
        .cloned()
        .ok_or_else(|| format!("{} string index {} out of range ({} strings)", what, index, nif.strings.len()))
}

fn optional_ref(raw: i32, what: &str) -> Result<Option<usize>, String> {
    if raw == NO_REF {
        Ok(None)
    } else if raw < 0 {
        Err(format!("{} has invalid negative reference {}", what, raw))
    } else {
        Ok(Some(raw as usize))
    }
}

fn vec3(c: &mut Cur<'_>) -> Result<[f32; 3], String> {
    Ok([c.f32()?, c.f32()?, c.f32()?])
}

fn quat(c: &mut Cur<'_>) -> Result<[f32; 4], String> {
    Ok([c.f32()?, c.f32()?, c.f32()?, c.f32()?])
}

fn parse_transform(c: &mut Cur<'_>) -> Result<([f32; 3], [f32; 4], f32), String> {
    Ok((vec3(c)?, quat(c)?, c.f32()?))
}

fn parse_text_keys(nif: &Nif, bytes: &[u8], reference: i32) -> Result<Vec<TextKey>, KfError> {
    let index = match optional_ref(reference, "text-key reference")
        .map_err(|e| error("NiTextKeyExtraData", "Reference", e))? {
        Some(v) => v,
        None => return Ok(Vec::new()),
    };
    let mut c = block_cur(nif, bytes, index, "NiTextKeyExtraData")?;
    if nif.version < 0x1401_0001 {
        let _name = c.sized_string().map_err(|e| error("NiTextKeyExtraData", "Bounds", e))?;
    } else {
        let _name_index = c.u32().map_err(|e| error("NiTextKeyExtraData", "Bounds", e))?;
    }
    let count = c.count(8).map_err(|e| error("NiTextKeyExtraData", "Count", e))?;
    let mut result = Vec::with_capacity(count);
    for _ in 0..count {
        let time = c.f32().map_err(|e| error("NiTextKeyExtraData", "Bounds", e))?;
        let text = if nif.version < 0x1401_0001 {
            c.sized_string().map_err(|e| error("NiTextKeyExtraData", "Bounds", e))?
        } else {
            let text_index = c.u32().map_err(|e| error("NiTextKeyExtraData", "Bounds", e))?;
            string_at(nif, text_index, "text key")
                .map_err(|e| error("NiTextKeyExtraData", "StringIndex", e))?
        };
        result.push(TextKey { time, text });
    }
    c.finish("NiTextKeyExtraData")
        .map_err(|e| error("NiTextKeyExtraData", "Size", e))?;
    Ok(result)
}

fn parse_anim_notes(nif: &Nif, bytes: &[u8], refs: &[i32]) -> Result<Vec<BsAnimNote>, KfError> {
    let mut out = Vec::new();
    for &r in refs {
        let array_index = match optional_ref(r, "BSAnimNotes reference")
            .map_err(|e| error("BSAnimNotes", "Reference", e))? {
            Some(v) => v,
            None => continue,
        };
        let mut array = block_cur(nif, bytes, array_index, "BSAnimNotes")?;
        let count = array.u16().map_err(|e| error("BSAnimNotes", "Bounds", e))? as usize;
        if count > MAX_ITEMS || count.saturating_mul(4) > array.left() {
            return Err(error("BSAnimNotes", "Count", format!("invalid note count {}", count)));
        }
        let mut note_refs = Vec::with_capacity(count);
        for _ in 0..count {
            note_refs.push(array.i32().map_err(|e| error("BSAnimNotes", "Bounds", e))?);
        }
        array.finish("BSAnimNotes")
            .map_err(|e| error("BSAnimNotes", "Size", e))?;
        for nr in note_refs {
            let note_index = match optional_ref(nr, "BSAnimNote reference")
                .map_err(|e| error("BSAnimNote", "Reference", e))? {
                Some(v) => v,
                None => continue,
            };
            let mut note = block_cur(nif, bytes, note_index, "BSAnimNote")?;
            let kind = note.u32().map_err(|e| error("BSAnimNote", "Bounds", e))?;
            let time = note.f32().map_err(|e| error("BSAnimNote", "Bounds", e))?;
            let (arm, gain, state) = match kind {
                1 => (Some(note.u32().map_err(|e| error("BSAnimNote", "Bounds", e))?), None, None),
                2 => (
                    None,
                    Some(note.f32().map_err(|e| error("BSAnimNote", "Bounds", e))?),
                    Some(note.u32().map_err(|e| error("BSAnimNote", "Bounds", e))?),
                ),
                _ => (None, None, None),
            };
            note.finish("BSAnimNote").map_err(|e| error("BSAnimNote", "Size", e))?;
            out.push(BsAnimNote { kind, time, arm, gain, state });
        }
    }
    Ok(out)
}

#[derive(Debug, Clone)]
struct Palette {
    bytes: Vec<u8>,
}

impl Palette {
    fn parse(block: &[u8]) -> Result<Self, String> {
        let mut c = Cur::new(block);
        let n = c.u32()? as usize;
        let data = c.take(n)?.to_vec();
        let repeated = c.u32()? as usize;
        if repeated != n {
            return Err(format!("NiStringPalette length mismatch {} != {}", n, repeated));
        }
        c.finish("NiStringPalette")?;
        Ok(Self { bytes: data })
    }
    fn get(&self, offset: u32) -> Result<String, String> {
        let start = offset as usize;
        if start >= self.bytes.len() {
            return Err(format!("palette offset {} out of range {}", start, self.bytes.len()));
        }
        let tail = &self.bytes[start..];
        let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
        Ok(String::from_utf8_lossy(&tail[..end]).into_owned())
    }
}

#[derive(Debug, Clone)]
struct Controlled {
    interpolator: Option<usize>,
    node_name: String,
    palette_ref: Option<usize>,
    node_name_offset: Option<u32>,
}

fn parse_controlled_blocks(
    nif: &Nif,
    _bytes: &[u8],
    c: &mut Cur<'_>,
) -> Result<Vec<Controlled>, KfError> {
    let count = c.u32().map_err(|e| error("NiControllerSequence", "Bounds", e))? as usize;
    if count > MAX_ITEMS {
        return Err(error("NiControllerSequence", "Count", format!("controlled block count {}", count)));
    }
    if nif.version >= 0x1401_0003 {
        // Current (20.1.0.3+) IDTag form: strings are indices in the NIF header table.
        let _array_grow_by = c.u32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
        let min_size = 4usize + 4 + 1 + 5 * 4;
        if count.checked_mul(min_size).map_or(true, |v| v > c.left()) {
            return Err(error("NiControllerSequence", "Count", "controlled block array exceeds block"));
        }
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let interp_raw = c.i32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
            let _controller = c.i32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
            let _priority = c.u8().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
            let node_idx = c.u32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
            let _property_type = c.u32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
            let _controller_type = c.u32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
            let _controller_id = c.u32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
            let _interpolator_id = c.u32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
            let node_name = string_at(nif, node_idx, "controlled node")
                .map_err(|e| error("NiControllerSequence", "StringIndex", e))?;
            let interpolator = optional_ref(interp_raw, "interpolator reference")
                .map_err(|e| error("NiControllerSequence", "Reference", e))?;
            out.push(Controlled { interpolator, node_name, palette_ref: None, node_name_offset: None });
        }
        Ok(out)
    } else if nif.version >= 0x0A02_0000 {
        // 10.2.0.0 through 20.1.0.2: NiStringPalette reference and 5 offsets.
        let _array_grow_by = c.u32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
        let min_size = 4 + 4 + 1 + 4 + 5 * 4;
        if count.checked_mul(min_size).map_or(true, |v| v > c.left()) {
            return Err(error("NiControllerSequence", "Count", "controlled block array exceeds block"));
        }
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let interp_raw = c.i32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
            let _controller = c.i32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
            let _priority = c.u8().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
            let palette_raw = c.i32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
            let node_offset = c.u32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
            for _ in 0..4 {
                let _ = c.u32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
            }
            let palette_ref = optional_ref(palette_raw, "NiStringPalette reference")
                .map_err(|e| error("NiControllerSequence", "Reference", e))?;
            let interpolator = optional_ref(interp_raw, "interpolator reference")
                .map_err(|e| error("NiControllerSequence", "Reference", e))?;
            out.push(Controlled {
                interpolator,
                node_name: String::new(),
                palette_ref,
                node_name_offset: Some(node_offset),
            });
        }
        Ok(out)
    } else {
        Err(error("NiControllerSequence", "Version", format!("unsupported KF version 0x{:08x}", nif.version)))
    }
}

#[derive(Debug, Clone)]
struct SplineData {
    floats: Vec<f32>,
    shorts: Vec<i16>,
}

fn parse_spline_data(nif: &Nif, bytes: &[u8], index: usize) -> Result<SplineData, KfError> {
    let mut c = block_cur(nif, bytes, index, "NiBSplineData")?;
    let nf = c.count(4).map_err(|e| error("NiBSplineData", "Count", e))?;
    let mut floats = Vec::with_capacity(nf);
    for _ in 0..nf {
        floats.push(c.f32().map_err(|e| error("NiBSplineData", "Bounds", e))?);
    }
    let ns = c.count(2).map_err(|e| error("NiBSplineData", "Count", e))?;
    let mut shorts = Vec::with_capacity(ns);
    for _ in 0..ns {
        shorts.push(c.i16().map_err(|e| error("NiBSplineData", "Bounds", e))?);
    }
    c.finish("NiBSplineData").map_err(|e| error("NiBSplineData", "Size", e))?;
    Ok(SplineData { floats, shorts })
}

fn parse_basis_count(nif: &Nif, bytes: &[u8], index: usize) -> Result<usize, KfError> {
    let mut c = block_cur(nif, bytes, index, "NiBSplineBasisData")?;
    let n = c.u32().map_err(|e| error("NiBSplineBasisData", "Bounds", e))? as usize;
    c.finish("NiBSplineBasisData").map_err(|e| error("NiBSplineBasisData", "Size", e))?;
    if n > MAX_ITEMS {
        return Err(error("NiBSplineBasisData", "Count", format!("control point count {}", n)));
    }
    Ok(n)
}

fn channel_floats(data: &SplineData, handle: u32, count: usize, dim: usize) -> Result<Option<Vec<Vec<f32>>>, String> {
    if handle == NO_HANDLE || handle == u32::MAX {
        return Ok(None);
    }
    let start = handle as usize;
    let len = count.checked_mul(dim).ok_or_else(|| "spline channel length overflow".to_string())?;
    let end = start.checked_add(len).ok_or_else(|| "spline channel offset overflow".to_string())?;
    if end > data.floats.len() {
        return Err(format!("float spline channel {}..{} exceeds {} control values", start, end, data.floats.len()));
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let p = start + i * dim;
        out.push(data.floats[p..p + dim].to_vec());
    }
    Ok(Some(out))
}

fn channel_shorts(
    data: &SplineData,
    handle: u32,
    count: usize,
    dim: usize,
    offset: f32,
    half_range: f32,
) -> Result<Option<Vec<Vec<f32>>>, String> {
    if handle == NO_HANDLE || handle == u32::MAX {
        return Ok(None);
    }
    let start = handle as usize;
    let len = count.checked_mul(dim).ok_or_else(|| "spline channel length overflow".to_string())?;
    let end = start.checked_add(len).ok_or_else(|| "spline channel offset overflow".to_string())?;
    if end > data.shorts.len() {
        return Err(format!("compact spline channel {}..{} exceeds {} control values", start, end, data.shorts.len()));
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let p = start + i * dim;
        let mut row = Vec::with_capacity(dim);
        for &v in &data.shorts[p..p + dim] {
            row.push(offset + half_range * (v as f32 / 32767.0));
        }
        out.push(row);
    }
    Ok(Some(out))
}

fn to_vec3_rows(rows: Option<Vec<Vec<f32>>>, what: &str) -> Result<Option<Vec<[f32; 3]>>, String> {
    rows.map(|r| {
        r.into_iter()
            .map(|v| {
                if v.len() != 3 { Err(format!("{} channel has {} components, expected 3", what, v.len())) }
                else { Ok([v[0], v[1], v[2]]) }
            })
            .collect()
    }).transpose()
}

fn to_quat_rows(rows: Option<Vec<Vec<f32>>>) -> Result<Option<Vec<[f32; 4]>>, String> {
    rows.map(|r| {
        r.into_iter()
            .map(|v| {
                if v.len() != 4 { Err(format!("rotation channel has {} components, expected 4", v.len())) }
                else { Ok([v[0], v[1], v[2], v[3]]) }
            })
            .collect()
    }).transpose()
}

fn to_scalar_rows(rows: Option<Vec<Vec<f32>>>) -> Result<Option<Vec<f32>>, String> {
    rows.map(|r| {
        r.into_iter()
            .map(|v| {
                if v.len() != 1 { Err(format!("scale channel has {} components, expected 1", v.len())) }
                else { Ok(v[0]) }
            })
            .collect()
    }).transpose()
}

fn parse_spline_interpolator(
    nif: &Nif,
    bytes: &[u8],
    index: usize,
    compact: bool,
    track: &mut BoneTrack,
) -> Result<(), KfError> {
    let block_type = if compact { "NiBSplineCompTransformInterpolator" } else { "NiBSplineTransformInterpolator" };
    let mut c = block_cur(nif, bytes, index, block_type)?;
    let start = c.f32().map_err(|e| error(block_type, "Bounds", e))?;
    let stop = c.f32().map_err(|e| error(block_type, "Bounds", e))?;
    let data_raw = c.i32().map_err(|e| error(block_type, "Bounds", e))?;
    let basis_raw = c.i32().map_err(|e| error(block_type, "Bounds", e))?;
    let (default_t, default_r, default_s) = parse_transform(&mut c).map_err(|e| error(block_type, "Bounds", e))?;
    let trans_handle = c.u32().map_err(|e| error(block_type, "Bounds", e))?;
    let rot_handle = c.u32().map_err(|e| error(block_type, "Bounds", e))?;
    let scale_handle = c.u32().map_err(|e| error(block_type, "Bounds", e))?;
    let (trans_off, trans_half, rot_off, rot_half, scale_off, scale_half) = if compact {
        (c.f32().map_err(|e| error(block_type, "Bounds", e))?,
         c.f32().map_err(|e| error(block_type, "Bounds", e))?,
         c.f32().map_err(|e| error(block_type, "Bounds", e))?,
         c.f32().map_err(|e| error(block_type, "Bounds", e))?,
         c.f32().map_err(|e| error(block_type, "Bounds", e))?,
         c.f32().map_err(|e| error(block_type, "Bounds", e))?)
    } else {
        (0.0, 1.0, 0.0, 1.0, 0.0, 1.0)
    };
    c.finish(block_type).map_err(|e| error(block_type, "Size", e))?;
    track.default_translation = valid_translation(default_t);
    track.default_rotation = valid_rotation(default_r);
    track.default_scale = valid_scale(default_s);
    let data_index = optional_ref(data_raw, "NiBSplineData reference")
        .map_err(|e| error(block_type, "Reference", e))?;
    let basis_index = optional_ref(basis_raw, "NiBSplineBasisData reference")
        .map_err(|e| error(block_type, "Reference", e))?;
    let (data, control_count) = match (data_index, basis_index) {
        (Some(di), Some(bi)) => (parse_spline_data(nif, bytes, di)?, parse_basis_count(nif, bytes, bi)?),
        // c-136: a missing data OR basis ref (261 FNV 1st-person KFs: data set, basis -1) → no spline to evaluate;
        // Gamebryo then keeps the interpolator defaults (static track), same as both missing.
        (None, None) | (Some(_), None) | (None, Some(_)) => {
            track.spline = Some(SplineTrack { start, stop, translation: None, rotation: None, scale: None });
            return Ok(());
        }
    };
    if control_count < 4 {
        return Err(error(block_type, "Basis", format!("cubic spline has only {} control points", control_count)));
    }
    let (translation, rotation, scale) = if compact {
        (
            to_vec3_rows(channel_shorts(&data, trans_handle, control_count, 3, trans_off, trans_half)
                .map_err(|e| error(block_type, "SplineChannel", e))?, "translation")
                .map_err(|e| error(block_type, "SplineChannel", e))?,
            to_quat_rows(channel_shorts(&data, rot_handle, control_count, 4, rot_off, rot_half)
                .map_err(|e| error(block_type, "SplineChannel", e))?)
                .map_err(|e| error(block_type, "SplineChannel", e))?,
            to_scalar_rows(channel_shorts(&data, scale_handle, control_count, 1, scale_off, scale_half)
                .map_err(|e| error(block_type, "SplineChannel", e))?)
                .map_err(|e| error(block_type, "SplineChannel", e))?,
        )
    } else {
        (
            to_vec3_rows(channel_floats(&data, trans_handle, control_count, 3)
                .map_err(|e| error(block_type, "SplineChannel", e))?, "translation")
                .map_err(|e| error(block_type, "SplineChannel", e))?,
            to_quat_rows(channel_floats(&data, rot_handle, control_count, 4)
                .map_err(|e| error(block_type, "SplineChannel", e))?)
                .map_err(|e| error(block_type, "SplineChannel", e))?,
            to_scalar_rows(channel_floats(&data, scale_handle, control_count, 1)
                .map_err(|e| error(block_type, "SplineChannel", e))?)
                .map_err(|e| error(block_type, "SplineChannel", e))?,
        )
    };
    track.translation_interpolation = KeyInterpolation::BsplineControl;
    track.rotation_interpolation = KeyInterpolation::BsplineControl;
    track.scale_interpolation = KeyInterpolation::BsplineControl;
    track.translation = translation.as_ref().map(|p| p.iter().enumerate().map(|(i, v)| Vec3Key {
        time: spline_control_time(start, stop, i, p.len()), value: *v, forward: None, backward: None, tbc: None,
    }).collect()).unwrap_or_default();
    track.rotation = rotation.as_ref().map(|p| p.iter().enumerate().map(|(i, v)| QuatKey {
        time: spline_control_time(start, stop, i, p.len()), value: *v, tbc: None,
    }).collect()).unwrap_or_default();
    track.scale = scale.as_ref().map(|p| p.iter().enumerate().map(|(i, v)| FloatKey {
        time: spline_control_time(start, stop, i, p.len()), value: *v, forward: None, backward: None, tbc: None,
    }).collect()).unwrap_or_default();
    track.spline = Some(SplineTrack { start, stop, translation, rotation, scale });
    Ok(())
}

fn spline_control_time(start: f32, stop: f32, i: usize, n: usize) -> f32 {
    if n <= 1 { start } else { start + (stop - start) * (i as f32 / (n - 1) as f32) }
}

fn parse_transform_interpolator(
    nif: &Nif,
    bytes: &[u8],
    index: usize,
    block_type: &str,
    track: &mut BoneTrack,
) -> Result<(), KfError> {
    let mut c = block_cur(nif, bytes, index, block_type)?;
    let (t, r, s) = parse_transform(&mut c).map_err(|e| error(block_type, "Bounds", e))?;
    let data_raw = c.i32().map_err(|e| error(block_type, "Bounds", e))?;
    c.finish(block_type).map_err(|e| error(block_type, "Size", e))?;
    track.default_translation = valid_translation(t);
    track.default_rotation = valid_rotation(r);
    track.default_scale = valid_scale(s);
    let data_index = match optional_ref(data_raw, "NiTransformData reference")
        .map_err(|e| error(block_type, "Reference", e))? {
        Some(v) => v,
        None => return Ok(()),
    };
    parse_transform_data(nif, bytes, data_index, track)
}

fn read_tbc(c: &mut Cur<'_>) -> Result<Tbc, String> {
    Ok(Tbc { tension: c.f32()?, bias: c.f32()?, continuity: c.f32()? })
}

fn parse_vec3_group(c: &mut Cur<'_>) -> Result<(KeyInterpolation, Vec<Vec3Key>), String> {
    let count = c.count(16)?;
    if count == 0 { return Ok((KeyInterpolation::Linear, Vec::new())); }
    let interp = KeyInterpolation::from_raw(c.u32()?);
    let mut keys = Vec::with_capacity(count);
    for _ in 0..count {
        let time = c.f32()?;
        let value = vec3(c)?;
        let (forward, backward, tbc) = match interp {
            KeyInterpolation::Quadratic => (Some(vec3(c)?), Some(vec3(c)?), None),
            KeyInterpolation::Tbc => (None, None, Some(read_tbc(c)?)),
            _ => (None, None, None),
        };
        keys.push(Vec3Key { time, value, forward, backward, tbc });
    }
    Ok((interp, keys))
}

fn parse_float_group(c: &mut Cur<'_>) -> Result<(KeyInterpolation, Vec<FloatKey>), String> {
    let count = c.count(8)?;
    if count == 0 { return Ok((KeyInterpolation::Linear, Vec::new())); }
    let interp = KeyInterpolation::from_raw(c.u32()?);
    let mut keys = Vec::with_capacity(count);
    for _ in 0..count {
        let time = c.f32()?;
        let value = c.f32()?;
        let (forward, backward, tbc) = match interp {
            KeyInterpolation::Quadratic => (Some(c.f32()?), Some(c.f32()?), None),
            KeyInterpolation::Tbc => (None, None, Some(read_tbc(c)?)),
            _ => (None, None, None),
        };
        keys.push(FloatKey { time, value, forward, backward, tbc });
    }
    Ok((interp, keys))
}

fn parse_quat_keys(c: &mut Cur<'_>, count: usize, interp: KeyInterpolation) -> Result<Vec<QuatKey>, String> {
    let mut keys = Vec::with_capacity(count);
    for _ in 0..count {
        let time = c.f32()?;
        let value = quat(c)?;
        let tbc = if interp == KeyInterpolation::Tbc { Some(read_tbc(c)?) } else { None };
        keys.push(QuatKey { time, value, tbc });
    }
    Ok(keys)
}

fn parse_transform_data(nif: &Nif, bytes: &[u8], index: usize, track: &mut BoneTrack) -> Result<(), KfError> {
    let mut c = block_cur(nif, bytes, index, "NiTransformData")?;
    let rot_count = c.u32().map_err(|e| error("NiTransformData", "Bounds", e))? as usize;
    if rot_count > MAX_ITEMS { return Err(error("NiTransformData", "Count", format!("rotation count {}", rot_count))); }
    if rot_count > 0 {
        let raw = c.u32().map_err(|e| error("NiTransformData", "Bounds", e))?;
        let interp = KeyInterpolation::from_raw(raw);
        track.rotation_interpolation = interp;
        if interp == KeyInterpolation::XyzRotation {
            if rot_count != 1 {
                return Err(error("NiTransformData", "RotationKeys", format!("XYZ rotation requires Num Rotation Keys = 1, got {}", rot_count)));
            }
            let (mx, kx) = parse_float_group(&mut c)
                .map_err(|e| error("NiTransformData", "RotationKeys", e))?;
            let (my, ky) = parse_float_group(&mut c)
                .map_err(|e| error("NiTransformData", "RotationKeys", e))?;
            let (mz, kz) = parse_float_group(&mut c)
                .map_err(|e| error("NiTransformData", "RotationKeys", e))?;
            track.xyz_rotation = Some([kx, ky, kz]);
            track.xyz_rotation_interpolation = [mx, my, mz];
            track.rotation.clear();
        } else {
            track.rotation = parse_quat_keys(&mut c, rot_count, interp)
                .map_err(|e| error("NiTransformData", "RotationKeys", e))?;
        }
    }
    let (translation_mode, translation) = parse_vec3_group(&mut c)
        .map_err(|e| error("NiTransformData", "TranslationKeys", e))?;
    let (scale_mode, scale) = parse_float_group(&mut c)
        .map_err(|e| error("NiTransformData", "ScaleKeys", e))?;
    c.finish("NiTransformData").map_err(|e| error("NiTransformData", "Size", e))?;
    track.translation_interpolation = translation_mode;
    track.translation = translation;
    track.scale_interpolation = scale_mode;
    track.scale = scale;
    Ok(())
}

/// Resolve a node name from an older KF `NiStringPalette` block and a byte offset.
/// The 20.2.0.7 / BS 34 format uses header strings in `ControlledBlock` instead.
pub fn string_palette_lookup(nif: &Nif, bytes: &[u8], palette_ref: i32, offset: u32) -> Result<String, KfError> {
    let index = optional_ref(palette_ref, "NiStringPalette reference")
        .map_err(|e| error("NiStringPalette", "Reference", e))?
        .ok_or_else(|| error("NiStringPalette", "Reference", "null palette reference"))?;
    let b = block_bytes(nif, bytes, index);
    if b.is_empty() {
        return Err(error("NiStringPalette", "Bounds", format!("palette block {} is empty or out of range", index)));
    }
    let palette = Palette::parse(b).map_err(|e| error("NiStringPalette", "Layout", e))?;
    palette.get(offset).map_err(|e| error("NiStringPalette", "Offset", e))
}

/// Parse a Gamebryo KF. The first `NiControllerSequence` block is the clip root.
pub fn parse(bytes: &[u8]) -> Result<KfAnimation, KfError> {
    let nif = parse_header(bytes).map_err(|e: NifError| {
        let kind = crate::error_kind(&e);
        error("<header>", kind, e.to_string())
    })?;
    let seq_index = nif.blocks.iter().position(|b| b.type_name == "NiControllerSequence")
        .ok_or_else(|| error("NiControllerSequence", "Missing", "no NiControllerSequence block"))?;
    let mut c = block_cur(&nif, bytes, seq_index, "NiControllerSequence")?;
    let name = if nif.version < 0x1401_0001 {
        c.sized_string().map_err(|e| error("NiControllerSequence", "Bounds", e))?
    } else {
        let name_index = c.u32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
        string_at(&nif, name_index, "sequence name")
            .map_err(|e| error("NiControllerSequence", "StringIndex", e))?
    };
    let controlled = parse_controlled_blocks(&nif, bytes, &mut c)?;

    // NiControllerSequence fields after NiSequence::Controlled Blocks.
    let _weight = c.f32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
    let text_ref = c.i32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
    let cycle_raw = c.u32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
    let cycle = match cycle_raw {
        0 => CycleType::Loop,
        1 => CycleType::Reverse,
        2 => CycleType::Clamp,
        v => return Err(error("NiControllerSequence", "CycleType", format!("unknown cycle type {}", v))),
    };
    let frequency = c.f32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
    let start = c.f32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
    let stop = c.f32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
    let _manager = c.i32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
    if nif.version < 0x1401_0001 {
        let _accum_root_name = c.sized_string().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
    } else {
        let _accum_root_name = c.u32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
    }
    if nif.version <= 0x1401_0000 {
        let _string_palette = c.i32().map_err(|e| error("NiControllerSequence", "Bounds", e))?;
    }
    // BS version 34+ stores an array of BSAnimNotes references.
    let mut note_refs = Vec::new();
    if nif.bs_version > 28 {
        let n = c.u16().map_err(|e| error("NiControllerSequence", "Bounds", e))? as usize;
        if n > MAX_ITEMS || n.saturating_mul(4) > c.left() {
            return Err(error("NiControllerSequence", "AnimNotes", format!("invalid note array count {}", n)));
        }
        note_refs.reserve(n);
        for _ in 0..n {
            note_refs.push(c.i32().map_err(|e| error("NiControllerSequence", "Bounds", e))?);
        }
    } else if nif.bs_version >= 24 {
        note_refs.push(c.i32().map_err(|e| error("NiControllerSequence", "Bounds", e))?);
    }
    c.finish("NiControllerSequence").map_err(|e| error("NiControllerSequence", "Size", e))?;

    let text_keys = parse_text_keys(&nif, bytes, text_ref)?;
    let anim_notes = parse_anim_notes(&nif, bytes, &note_refs)?;
    let mut tracks = Vec::new();
    let mut interpolator_kinds = Vec::new();
    let mut skipped_interpolators = Vec::new();
    let mut palette_cache: BTreeMap<usize, Palette> = BTreeMap::new();
    for control in controlled {
        let bone_name = if !control.node_name.is_empty() {
            control.node_name
        } else {
            let palette_ref = control.palette_ref.ok_or_else(|| error("ControlledBlock", "Palette", "missing palette reference"))?;
            let palette_index = palette_ref;
            if !palette_cache.contains_key(&palette_index) {
                let p = Palette::parse(block_bytes(&nif, bytes, palette_index))
                    .map_err(|e| error("NiStringPalette", "Layout", e))?;
                palette_cache.insert(palette_index, p);
            }
            palette_cache.get(&palette_index)
                .ok_or_else(|| error("NiStringPalette", "Reference", "palette cache miss"))?
                .get(control.node_name_offset.unwrap_or(0))
                .map_err(|e| error("NiStringPalette", "Offset", e))?
        };
        let interp_index = match control.interpolator {
            Some(v) => v,
            None => continue,
        };
        let info = nif.blocks.get(interp_index)
            .ok_or_else(|| error("ControlledBlock", "Reference", format!("interpolator block {} out of range", interp_index)))?;
        let mut track = BoneTrack::new(bone_name);
        interpolator_kinds.push(info.type_name.clone());
        match info.type_name.as_str() {
            "NiTransformInterpolator" => {
                parse_transform_interpolator(&nif, bytes, interp_index, info.type_name.as_str(), &mut track)?;
                tracks.push(track);
            }
            "NiBSplineTransformInterpolator" => {
                parse_spline_interpolator(&nif, bytes, interp_index, false, &mut track)?;
                tracks.push(track);
            }
            "NiBSplineCompTransformInterpolator" => {
                parse_spline_interpolator(&nif, bytes, interp_index, true, &mut track)?;
                tracks.push(track);
            }
            _ => skipped_interpolators.push(info.type_name.clone()),
        }
    }

    Ok(KfAnimation {
        name,
        start,
        stop,
        cycle,
        frequency,
        text_keys,
        tracks,
        anim_notes,
        interpolator_kinds,
        skipped_interpolators,
    })
}

fn sample_vec3(keys: &[Vec3Key], mode: KeyInterpolation, t: f32, default: [f32; 3]) -> [f32; 3] {
    if keys.is_empty() { return default; }
    if keys.len() == 1 || t <= keys[0].time { return keys[0].value; }
    let last = keys.len() - 1;
    if t >= keys[last].time { return keys[last].value; }
    let i = segment_vec3(keys, t);
    let a = &keys[i];
    let b = &keys[i + 1];
    let dt = b.time - a.time;
    if dt <= 0.0 { return b.value; }
    let u = ((t - a.time) / dt).max(0.0).min(1.0);
    match mode {
        KeyInterpolation::Constant => a.value,
        KeyInterpolation::Quadratic => {
            let m0 = a.forward.unwrap_or([0.0; 3]);
            let m1 = b.backward.unwrap_or([0.0; 3]);
            hermite3(a.value, b.value, scale3(m0, dt), scale3(m1, dt), u)
        }
        KeyInterpolation::Tbc => {
            let prev = if i > 0 { keys[i - 1].value } else { a.value };
            let next = if i + 2 < keys.len() { keys[i + 2].value } else { b.value };
            let ta = a.tbc.unwrap_or_default();
            let tb = b.tbc.unwrap_or_default();
            let out = tbc_tangent3(prev, a.value, b.value, ta, true);
            let incoming = tbc_tangent3(a.value, b.value, next, tb, false);
            hermite3(a.value, b.value, scale3(out, dt), scale3(incoming, dt), u)
        }
        _ => lerp3(a.value, b.value, u),
    }
}

fn sample_float(keys: &[FloatKey], mode: KeyInterpolation, t: f32, default: f32) -> f32 {
    if keys.is_empty() { return default; }
    if keys.len() == 1 || t <= keys[0].time { return keys[0].value; }
    let last = keys.len() - 1;
    if t >= keys[last].time { return keys[last].value; }
    let i = segment_float(keys, t);
    let a = &keys[i];
    let b = &keys[i + 1];
    let dt = b.time - a.time;
    if dt <= 0.0 { return b.value; }
    let u = ((t - a.time) / dt).max(0.0).min(1.0);
    match mode {
        KeyInterpolation::Constant => a.value,
        KeyInterpolation::Quadratic => hermite(
            a.value,
            b.value,
            a.forward.unwrap_or(0.0) * dt,
            b.backward.unwrap_or(0.0) * dt,
            u,
        ),
        KeyInterpolation::Tbc => {
            let prev = if i > 0 { keys[i - 1].value } else { a.value };
            let next = if i + 2 < keys.len() { keys[i + 2].value } else { b.value };
            let out = tbc_tangent(prev, a.value, b.value, a.tbc.unwrap_or_default(), true);
            let incoming = tbc_tangent(a.value, b.value, next, b.tbc.unwrap_or_default(), false);
            hermite(a.value, b.value, out * dt, incoming * dt, u)
        }
        _ => a.value + (b.value - a.value) * u,
    }
}

fn sample_quat(keys: &[QuatKey], mode: KeyInterpolation, t: f32, default: [f32; 4]) -> [f32; 4] {
    if keys.is_empty() { return normalize_quat_value(default); }
    if keys.len() == 1 || t <= keys[0].time { return normalize_quat_value(keys[0].value); }
    let last = keys.len() - 1;
    if t >= keys[last].time { return normalize_quat_value(keys[last].value); }
    let i = segment_quat(keys, t);
    let a = &keys[i];
    let b = &keys[i + 1];
    let dt = b.time - a.time;
    if dt <= 0.0 { return normalize_quat_value(b.value); }
    let u = ((t - a.time) / dt).max(0.0).min(1.0);
    match mode {
        KeyInterpolation::Constant => normalize_quat_value(a.value),
        KeyInterpolation::Tbc => {
            let prev = if i > 0 { keys[i - 1].value } else { a.value };
            let next = if i + 2 < keys.len() { keys[i + 2].value } else { b.value };
            let ca = quat_squad_control(prev, a.value, b.value, a.tbc.unwrap_or_default());
            let cb = quat_squad_control(a.value, b.value, next, b.tbc.unwrap_or_default());
            quat_squad(a.value, b.value, ca, cb, u)
        }
        _ => quat_slerp(a.value, b.value, u),
    }
}

fn segment_vec3(keys: &[Vec3Key], t: f32) -> usize {
    let mut lo = 0usize; let mut hi = keys.len() - 1;
    while lo + 1 < hi { let mid = (lo + hi) / 2; if keys[mid].time <= t { lo = mid; } else { hi = mid; } }
    lo
}
fn segment_float(keys: &[FloatKey], t: f32) -> usize {
    let mut lo = 0usize; let mut hi = keys.len() - 1;
    while lo + 1 < hi { let mid = (lo + hi) / 2; if keys[mid].time <= t { lo = mid; } else { hi = mid; } }
    lo
}
fn segment_quat(keys: &[QuatKey], t: f32) -> usize {
    let mut lo = 0usize; let mut hi = keys.len() - 1;
    while lo + 1 < hi { let mid = (lo + hi) / 2; if keys[mid].time <= t { lo = mid; } else { hi = mid; } }
    lo
}

fn sample_spline<const N: usize>(points: &[[f32; N]], start: f32, stop: f32, t: f32) -> [f32; N] {
    if points.is_empty() { return [0.0; N]; }
    if points.len() < 4 || stop <= start { return points[0]; }
    let segments = points.len() - 3;
    let u = ((t - start) / (stop - start)).max(0.0).min(1.0) * segments as f32;
    let n = points.len();
    let degree = 3usize;
    let span = if u >= segments as f32 { n - 1 } else { (u.floor() as usize + degree).min(n - 1) };
    let mut d = [[0.0f32; N]; 4];
    for j in 0..=degree { d[j] = points[span - degree + j]; }
    for r in 1..=degree {
        for j in (r..=degree).rev() {
            let i = span - degree + j;
            let left_knot = knot(i, degree, n, segments);
            let right_knot = knot(i + degree - r + 1, degree, n, segments);
            let denom = right_knot - left_knot;
            let alpha = if denom.abs() < f32::EPSILON { 0.0 } else { (u - left_knot) / denom };
            for k in 0..N {
                d[j][k] = (1.0 - alpha) * d[j - 1][k] + alpha * d[j][k];
            }
        }
    }
    d[degree]
}

fn sample_spline_scalar(points: &[f32], start: f32, stop: f32, t: f32) -> f32 {
    if points.is_empty() { return 0.0; }
    if points.len() < 4 || stop <= start { return points[0]; }
    let segments = points.len() - 3;
    let u = ((t - start) / (stop - start)).max(0.0).min(1.0) * segments as f32;
    let n = points.len();
    let degree = 3usize;
    let span = if u >= segments as f32 { n - 1 } else { (u.floor() as usize + degree).min(n - 1) };
    let mut d = [0.0f32; 4];
    for j in 0..=degree { d[j] = points[span - degree + j]; }
    for r in 1..=degree {
        for j in (r..=degree).rev() {
            let i = span - degree + j;
            let left_knot = knot(i, degree, n, segments);
            let right_knot = knot(i + degree - r + 1, degree, n, segments);
            let denom = right_knot - left_knot;
            let alpha = if denom.abs() < f32::EPSILON { 0.0 } else { (u - left_knot) / denom };
            d[j] = (1.0 - alpha) * d[j - 1] + alpha * d[j];
        }
    }
    d[degree]
}

fn knot(i: usize, degree: usize, point_count: usize, segments: usize) -> f32 {
    if i <= degree { 0.0 }
    else if i >= point_count { segments as f32 }
    else { (i - degree) as f32 }
}

fn lerp3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}
fn scale3(a: [f32; 3], s: f32) -> [f32; 3] { [a[0] * s, a[1] * s, a[2] * s] }
fn hermite3(a: [f32; 3], b: [f32; 3], m0: [f32; 3], m1: [f32; 3], t: f32) -> [f32; 3] {
    let t2 = t * t; let t3 = t2 * t;
    let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
    let h10 = t3 - 2.0 * t2 + t;
    let h01 = -2.0 * t3 + 3.0 * t2;
    let h11 = t3 - t2;
    [h00*a[0]+h10*m0[0]+h01*b[0]+h11*m1[0], h00*a[1]+h10*m0[1]+h01*b[1]+h11*m1[1], h00*a[2]+h10*m0[2]+h01*b[2]+h11*m1[2]]
}
fn hermite(a: f32, b: f32, m0: f32, m1: f32, t: f32) -> f32 {
    let t2=t*t; let t3=t2*t;
    (2.0*t3-3.0*t2+1.0)*a + (t3-2.0*t2+t)*m0 + (-2.0*t3+3.0*t2)*b + (t3-t2)*m1
}
fn tbc_tangent(prev: f32, current: f32, next: f32, tbc: Tbc, outgoing: bool) -> f32 {
    let t = tbc.tension; let b = tbc.bias; let c = tbc.continuity;
    if outgoing {
        0.5 * (1.0 - t) * ((1.0 + c) * (1.0 + b) * (current - prev) + (1.0 - c) * (1.0 - b) * (next - current))
    } else {
        0.5 * (1.0 - t) * ((1.0 - c) * (1.0 + b) * (current - prev) + (1.0 + c) * (1.0 - b) * (next - current))
    }
}
fn tbc_tangent3(prev: [f32;3], cur: [f32;3], next: [f32;3], tbc: Tbc, outgoing: bool) -> [f32;3] {
    let mut out=[0.0;3];
    for i in 0..3 { out[i]=tbc_tangent(prev[i],cur[i],next[i],tbc,outgoing); }
    out
}

fn normalize_quat(q: &mut [f32; 4]) {
    let len = (q[0]*q[0] + q[1]*q[1] + q[2]*q[2] + q[3]*q[3]).sqrt();
    if len > 1.0e-8 && len.is_finite() { for v in q.iter_mut() { *v /= len; } }
    else { *q = [1.0, 0.0, 0.0, 0.0]; }
}
fn normalize_quat_value(mut q: [f32;4]) -> [f32;4] { normalize_quat(&mut q); q }

/// Shortest-path quaternion spherical interpolation in (w,x,y,z) order.
pub fn quat_slerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let qa = normalize_quat_value(a);
    let mut qb = normalize_quat_value(b);
    let mut dot = qa[0]*qb[0] + qa[1]*qb[1] + qa[2]*qb[2] + qa[3]*qb[3];
    if dot < 0.0 { for v in qb.iter_mut() { *v = -*v; } dot = -dot; }
    if dot > 0.9995 {
        let mut q = [0.0;4];
        for i in 0..4 { q[i] = qa[i] + t*(qb[i]-qa[i]); }
        normalize_quat(&mut q);
        return q;
    }
    dot = dot.max(-1.0).min(1.0);
    let theta = dot.acos();
    let sin_theta = theta.sin();
    if sin_theta.abs() < 1.0e-8 { return qa; }
    let wa = ((1.0 - t) * theta).sin() / sin_theta;
    let wb = (t * theta).sin() / sin_theta;
    let mut q = [0.0;4];
    for i in 0..4 { q[i] = wa*qa[i] + wb*qb[i]; }
    normalize_quat(&mut q);
    q
}

fn quat_mul(a: [f32;4], b: [f32;4]) -> [f32;4] {
    [a[0]*b[0]-a[1]*b[1]-a[2]*b[2]-a[3]*b[3],
     a[0]*b[1]+a[1]*b[0]+a[2]*b[3]-a[3]*b[2],
     a[0]*b[2]-a[1]*b[3]+a[2]*b[0]+a[3]*b[1],
     a[0]*b[3]+a[1]*b[2]-a[2]*b[1]+a[3]*b[0]]
}
fn euler_xyz_to_quat(x: f32, y: f32, z: f32) -> [f32; 4] {
    let (sx, cx) = (0.5 * x).sin_cos();
    let (sy, cy) = (0.5 * y).sin_cos();
    let (sz, cz) = (0.5 * z).sin_cos();
    let qx = [cx, sx, 0.0, 0.0];
    let qy = [cy, 0.0, sy, 0.0];
    let qz = [cz, 0.0, 0.0, sz];
    normalize_quat_value(quat_mul(quat_mul(qz, qy), qx))
}
fn quat_conj(q: [f32;4]) -> [f32;4] { [q[0], -q[1], -q[2], -q[3]] }
fn quat_log(q: [f32;4]) -> [f32;3] {
    let vlen=(q[1]*q[1]+q[2]*q[2]+q[3]*q[3]).sqrt();
    if vlen < 1.0e-8 { [0.0;3] }
    else { let a=q[0].max(-1.0).min(1.0).acos()/vlen; [q[1]*a,q[2]*a,q[3]*a] }
}
fn quat_exp(v: [f32;3]) -> [f32;4] {
    let a=(v[0]*v[0]+v[1]*v[1]+v[2]*v[2]).sqrt();
    if a < 1.0e-8 { [1.0,v[0],v[1],v[2]] }
    else { let s=a.sin()/a; [a.cos(),v[0]*s,v[1]*s,v[2]*s] }
}
fn quat_squad_control(prev: [f32;4], current: [f32;4], next: [f32;4], tbc: Tbc) -> [f32;4] {
    let q = normalize_quat_value(current);
    let mut p = normalize_quat_value(prev);
    let mut n = normalize_quat_value(next);
    if q[0]*p[0]+q[1]*p[1]+q[2]*p[2]+q[3]*p[3] < 0.0 { for v in p.iter_mut() { *v = -*v; } }
    if q[0]*n[0]+q[1]*n[1]+q[2]*n[2]+q[3]*n[3] < 0.0 { for v in n.iter_mut() { *v = -*v; } }
    let lp = quat_log(quat_mul(quat_conj(q), p));
    let ln = quat_log(quat_mul(quat_conj(q), n));
    let t = tbc.tension; let b = tbc.bias; let c = tbc.continuity;
    let (wp, wn) = (0.25*(1.0-t)*(1.0+c)*(1.0+b), 0.25*(1.0-t)*(1.0-c)*(1.0-b));
    let tangent = [-(wp*lp[0]+wn*ln[0]), -(wp*lp[1]+wn*ln[1]), -(wp*lp[2]+wn*ln[2])];
    normalize_quat_value(quat_mul(q, quat_exp(tangent)))
}
fn quat_squad(q0:[f32;4], q1:[f32;4], a:[f32;4], b:[f32;4], t:f32) -> [f32;4] {
    let p=quat_slerp(q0,q1,t); let q=quat_slerp(a,b,t);
    quat_slerp(p,q,2.0*t*(1.0-t))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_u8(v: &mut Vec<u8>, x: u8) { v.push(x); }
    fn push_u16(v: &mut Vec<u8>, x: u16) { v.extend_from_slice(&x.to_le_bytes()); }
    fn push_i16(v: &mut Vec<u8>, x: i16) { v.extend_from_slice(&x.to_le_bytes()); }
    fn push_u32(v: &mut Vec<u8>, x: u32) { v.extend_from_slice(&x.to_le_bytes()); }
    fn push_i32(v: &mut Vec<u8>, x: i32) { push_u32(v, x as u32); }
    fn push_f32(v: &mut Vec<u8>, x: f32) { push_u32(v, x.to_bits()); }
    fn push_sized(v: &mut Vec<u8>, s: &str) { push_u32(v, s.len() as u32); v.extend_from_slice(s.as_bytes()); }

    fn make_nif(types: &[&str], blocks: &[Vec<u8>], strings: &[&str], root: usize) -> Vec<u8> {
        let mut b = b"Gamebryo File Format, Version 20.2.0.7\n".to_vec();
        push_u32(&mut b, 0x1402_0007);
        push_u8(&mut b, 1);
        push_u32(&mut b, 11);
        push_u32(&mut b, blocks.len() as u32);
        push_u32(&mut b, 34);
        for _ in 0..3 { push_u8(&mut b, 0); }
        push_u16(&mut b, types.len() as u16);
        for t in types { push_sized(&mut b, t); }
        for i in 0..blocks.len() { push_u16(&mut b, i as u16); }
        for blk in blocks { push_u32(&mut b, blk.len() as u32); }
        push_u32(&mut b, strings.len() as u32);
        push_u32(&mut b, strings.iter().map(|s| s.len()).max().unwrap_or(0) as u32);
        for s in strings { push_sized(&mut b, s); }
        push_u32(&mut b, 0);
        for blk in blocks { b.extend_from_slice(blk); }
        push_u32(&mut b, 1);
        push_i32(&mut b, root as i32);
        b
    }

    fn push_transform(v: &mut Vec<u8>, t: [f32;3], q: [f32;4], s: f32) {
        for x in t { push_f32(v,x); }
        for x in q { push_f32(v,x); }
        push_f32(v,s);
    }

    fn synthetic_linear_kf() -> Vec<u8> {
        // Blocks: sequence, transform interpolator, transform data, text keys.
        let mut seq = Vec::new();
        push_u32(&mut seq, 0); // name string
        push_u32(&mut seq, 1); // num controlled blocks
        push_u32(&mut seq, 1); // array grow by
        push_i32(&mut seq, 1); // interpolator
        push_i32(&mut seq, -1); // controller
        push_u8(&mut seq, 0); // priority
        for idx in [1u32, 0, 0, 0, 0] { push_u32(&mut seq, idx); }
        push_f32(&mut seq, 1.0); // weight
        push_i32(&mut seq, 3); // text keys ref
        push_u32(&mut seq, 0); // loop
        push_f32(&mut seq, 1.0); // frequency
        push_f32(&mut seq, 0.0); // start
        push_f32(&mut seq, 1.0); // stop
        push_i32(&mut seq, -1); // manager
        push_u32(&mut seq, 0); // accum root
        push_u16(&mut seq, 0); // BS34 anim note arrays

        let mut interp = Vec::new();
        push_transform(&mut interp, [0.0,0.0,0.0], [1.0,0.0,0.0,0.0], 1.0);
        push_i32(&mut interp, 2);

        let mut data = Vec::new();
        push_u32(&mut data, 2); // rotation keys
        push_u32(&mut data, 1); // linear
        push_f32(&mut data, 0.0); push_transform_rotation(&mut data, [1.0,0.0,0.0,0.0]);
        push_f32(&mut data, 1.0); push_transform_rotation(&mut data, [0.0,0.0,0.0,1.0]);
        push_u32(&mut data, 2); // translation keys
        push_u32(&mut data, 1);
        push_f32(&mut data, 0.0); for x in [0.0,0.0,0.0] { push_f32(&mut data,x); }
        push_f32(&mut data, 1.0); for x in [10.0,0.0,0.0] { push_f32(&mut data,x); }
        push_u32(&mut data, 2); // scale keys
        push_u32(&mut data, 1);
        push_f32(&mut data, 0.0); push_f32(&mut data, 1.0);
        push_f32(&mut data, 1.0); push_f32(&mut data, 3.0);

        let mut text = Vec::new();
        push_u32(&mut text, 0); // NiExtraData name
        push_u32(&mut text, 2);
        push_f32(&mut text, 0.0); push_u32(&mut text, 2);
        push_f32(&mut text, 1.0); push_u32(&mut text, 3);

        make_nif(
            &["NiControllerSequence", "NiTransformInterpolator", "NiTransformData", "NiTextKeyExtraData"],
            &[seq, interp, data, text],
            &["walk", "Bip01", "start", "end"],
            0,
        )
    }
    fn make_legacy_nif(types: &[&str], blocks: &[Vec<u8>], root: usize) -> Vec<u8> {
        let mut b = b"Gamebryo File Format, Version 20.0.0.4\n".to_vec();
        push_u32(&mut b, 0x1400_0004);
        push_u8(&mut b, 1);
        push_u32(&mut b, 11);
        push_u32(&mut b, blocks.len() as u32);
        push_u32(&mut b, 11); // BS header version
        for _ in 0..3 {
            push_u8(&mut b, 0); // empty export strings
        }
        push_u16(&mut b, types.len() as u16);
        for t in types {
            push_sized(&mut b, t);
        }
        for i in 0..blocks.len() {
            push_u16(&mut b, i as u16);
        }
        // 20.0.0.4 has neither a block-size table nor a header string table.
        push_u32(&mut b, 0); // number of groups
        for block in blocks {
            b.extend_from_slice(block);
        }
        push_u32(&mut b, 1); // number of roots
        push_i32(&mut b, root as i32);
        b
    }
    fn synthetic_legacy_kf() -> Vec<u8> {
        let mut sequence = Vec::new();
        push_sized(&mut sequence, "walk");
        push_u32(&mut sequence, 1); // controlled block count
        push_u32(&mut sequence, 1); // array grow by
        push_i32(&mut sequence, 1); // interpolator
        push_i32(&mut sequence, -1); // controller
        push_u8(&mut sequence, 0); // priority
        push_i32(&mut sequence, 4); // controlled-block string palette
        for _ in 0..5 {
            push_u32(&mut sequence, 0); // five string-palette offsets
        }
        push_f32(&mut sequence, 1.0); // weight
        push_i32(&mut sequence, 3); // text keys
        push_u32(&mut sequence, 0); // loop
        push_f32(&mut sequence, 1.0); // frequency
        push_f32(&mut sequence, 0.0); // start
        push_f32(&mut sequence, 1.0); // stop
        push_i32(&mut sequence, -1); // manager
        push_sized(&mut sequence, ""); // accumulation root name
        push_i32(&mut sequence, 4); // sequence string palette

        let mut interpolator = Vec::new();
        push_transform(&mut interpolator, [0.0; 3], [1.0, 0.0, 0.0, 0.0], 1.0);
        push_i32(&mut interpolator, 2); // transform data

        let mut data = Vec::new();
        push_u32(&mut data, 2); // rotation keys
        push_u32(&mut data, 1); // linear
        push_f32(&mut data, 0.0);
        push_transform_rotation(&mut data, [1.0, 0.0, 0.0, 0.0]);
        push_f32(&mut data, 1.0);
        push_transform_rotation(&mut data, [0.0, 0.0, 0.0, 1.0]);
        push_u32(&mut data, 2); // translation keys
        push_u32(&mut data, 1); // linear
        push_f32(&mut data, 0.0);
        for x in [0.0, 0.0, 0.0] { push_f32(&mut data, x); }
        push_f32(&mut data, 1.0);
        for x in [10.0, 0.0, 0.0] { push_f32(&mut data, x); }
        push_u32(&mut data, 2); // scale keys
        push_u32(&mut data, 1); // linear
        push_f32(&mut data, 0.0);
        push_f32(&mut data, 1.0);
        push_f32(&mut data, 1.0);
        push_f32(&mut data, 3.0);

        let mut text_keys = Vec::new();
        push_sized(&mut text_keys, "Text Keys"); // NiExtraData name
        push_u32(&mut text_keys, 2);
        push_f32(&mut text_keys, 0.0);
        push_sized(&mut text_keys, "start");
        push_f32(&mut text_keys, 1.0);
        push_sized(&mut text_keys, "end");

        let mut palette = Vec::new();
        push_sized(&mut palette, "Bip01\0");
        push_u32(&mut palette, 6); // repeated palette byte length

        let mut spline_interp = Vec::new();
        push_f32(&mut spline_interp, 0.0);
        push_f32(&mut spline_interp, 1.0);
        push_i32(&mut spline_interp, 6); // spline data
        push_i32(&mut spline_interp, 7); // spline basis
        push_transform(&mut spline_interp, [0.0; 3], [1.0, 0.0, 0.0, 0.0], 1.0);
        for _ in 0..3 { push_u32(&mut spline_interp, 0xFFFF); }
        for value in [0.0, 1.0, 0.0, 1.0, 0.0, 1.0] { push_f32(&mut spline_interp, value); }

        let mut spline_data = Vec::new();
        push_u32(&mut spline_data, 2);
        push_f32(&mut spline_data, 0.25);
        push_f32(&mut spline_data, 0.75);
        push_u32(&mut spline_data, 3);
        push_i16(&mut spline_data, -1);
        push_i16(&mut spline_data, 0);
        push_i16(&mut spline_data, 1);

        let mut spline_basis = Vec::new();
        push_u32(&mut spline_basis, 4);

        make_legacy_nif(
            &[
                "NiControllerSequence",
                "NiTransformInterpolator",
                "NiTransformData",
                "NiTextKeyExtraData",
                "NiStringPalette",
                "NiBSplineCompTransformInterpolator",
                "NiBSplineData",
                "NiBSplineBasisData",
            ],
            &[sequence, interpolator, data, text_keys, palette, spline_interp, spline_data, spline_basis],
            0,
        )
    }
    fn push_transform_rotation(v: &mut Vec<u8>, q: [f32;4]) { for x in q { push_f32(v,x); } }

    fn synthetic_spline_kf() -> Vec<u8> {
        let mut seq = Vec::new();
        push_u32(&mut seq, 0); push_u32(&mut seq, 1); push_u32(&mut seq, 1);
        push_i32(&mut seq, 1); push_i32(&mut seq, -1); push_u8(&mut seq, 0);
        for idx in [1u32, 0, 0, 0, 0] { push_u32(&mut seq, idx); }
        push_f32(&mut seq, 1.0); push_i32(&mut seq, -1); push_u32(&mut seq, 2);
        push_f32(&mut seq, 1.0); push_f32(&mut seq, 0.0); push_f32(&mut seq, 1.0);
        push_i32(&mut seq, -1); push_u32(&mut seq, 0); push_u16(&mut seq, 0);

        let mut interp = Vec::new();
        push_f32(&mut interp, 0.0); push_f32(&mut interp, 1.0); // spline times
        push_i32(&mut interp, 2); push_i32(&mut interp, 3); // data, basis
        push_transform(&mut interp, [0.0;3], [1.0,0.0,0.0,0.0], 1.0);
        push_u32(&mut interp, 0); // translation handle
        push_u32(&mut interp, 12); // rotation handle
        push_u32(&mut interp, 28); // scale handle
        for (off, half) in [(0.0,3.0),(0.0,1.0),(0.0,1.0)] { push_f32(&mut interp,off); push_f32(&mut interp,half); }

        let mut spline_data = Vec::new();
        push_u32(&mut spline_data, 0); // float points
        push_u32(&mut spline_data, 32); // short points
        for x in [0,0,0, 10922,0,0, 21845,0,0, 32767,0,0] { push_i16(&mut spline_data,x); }
        for _ in 0..4 { for x in [32767,0,0,0] { push_i16(&mut spline_data,x); } }
        for _ in 0..4 { push_i16(&mut spline_data,32767); }
        let mut basis = Vec::new(); push_u32(&mut basis,4);
        make_nif(
            &["NiControllerSequence", "NiBSplineCompTransformInterpolator", "NiBSplineData", "NiBSplineBasisData"],
            &[seq, interp, spline_data, basis],
            &["walk", "Bip01"],
            0,
        )
    }

    #[test]
    fn parses_linear_keys_and_text_keys_and_samples_midpoint() {
        let bytes = synthetic_linear_kf();
        let clip = parse(&bytes).expect("synthetic KF should parse");
        assert_eq!(clip.name, "walk");
        assert_eq!(clip.cycle, CycleType::Loop);
        assert_eq!(clip.text_keys[0].text, "start");
        assert_eq!(clip.text_keys[1].text, "end");
        let (t, q, s) = clip.sample(0, 0.5);
        assert!((t[0] - 5.0).abs() < 0.001);
        assert!((s - 2.0).abs() < 0.001);
        assert!((q[0] - 0.7071067).abs() < 0.001);
        assert!((q[3] - 0.7071067).abs() < 0.001);
    }

    #[test]
    fn compact_bspline_samples_open_uniform_endpoints() {
        let bytes = synthetic_spline_kf();
        let clip = parse(&bytes).expect("synthetic spline KF should parse");
        let (a, _, _) = clip.sample(0, 0.0);
        let (b, _, _) = clip.sample(0, 1.0);
        assert!(a[0].abs() < 0.001);
        assert!((b[0] - 3.0).abs() < 0.002);
    }

    #[test]
    fn slerp_midpoint_is_half_angle() {
        let q = quat_slerp([1.0,0.0,0.0,0.0], [0.0,0.0,0.0,1.0], 0.5);
        assert!((q[0] - core::f32::consts::FRAC_1_SQRT_2).abs() < 0.0001);
        assert!((q[3] - core::f32::consts::FRAC_1_SQRT_2).abs() < 0.0001);
    }

    #[test]
    fn malformed_truncated_header_is_reported() {
        let result = parse(b"Gamebryo File Format, Version 20.2.0.7\n");
        assert!(result.is_err());
    }

    #[test]
    fn parses_legacy_200004_inline_strings_and_samples_two_keys() {
        let bytes = synthetic_legacy_kf();
        let nif = crate::parse_header(&bytes).expect("20.0.0.4 header should parse");
        assert_eq!(nif.version, 0x1400_0004);
        assert!(nif.strings.is_empty());
        assert_eq!(nif.blocks.len(), 8);
        assert_eq!(nif.blocks[0].type_name, "NiControllerSequence");

        let clip = parse(&bytes).expect("20.0.0.4 KF should parse");
        assert_eq!(clip.name, "walk");
        assert_eq!(clip.tracks.len(), 1);
        assert_eq!(clip.tracks[0].bone_name, "Bip01");
        assert_eq!(clip.text_keys[0].text, "start");
        assert_eq!(clip.text_keys[1].text, "end");
        let (translation, rotation, scale) = clip.sample(0, 0.5);
        assert!((translation[0] - 5.0).abs() < 0.001);
        assert!((scale - 2.0).abs() < 0.001);
        assert!((rotation[0] - 0.7071067).abs() < 0.001);
        assert!((rotation[3] - 0.7071067).abs() < 0.001);
    }
}

/// c-250: Gamebryo NiQuatTransform marks an unset component with -FLT_MAX ("keep the node's own value");
/// skeleton bones are unscaled, so an unset scale samples as 1.0.
fn valid_scale(s: f32) -> f32 {
    if s.is_finite() && s.abs() < 1.0e30 { s } else { 1.0 }
}

/// NiQuatTransform uses -FLT_MAX to mark an unset translation component.
fn valid_translation(value: [f32; 3]) -> Option<[f32; 3]> {
    if value.iter().all(|v| v.is_finite() && v.abs() < 1.0e30) {
        Some(value)
    } else {
        None
    }
}

/// NiQuatTransform uses -FLT_MAX to mark an unset rotation component.
fn valid_rotation(value: [f32; 4]) -> Option<[f32; 4]> {
    if value.iter().all(|v| v.is_finite() && v.abs() < 1.0e30) {
        Some(value)
    } else {
        None
    }
}
