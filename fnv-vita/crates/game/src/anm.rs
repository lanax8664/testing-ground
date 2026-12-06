//! Borrowed reader for the per-cell ANM1 skeletal-animation sidecar.
//!
//! The parser allocates nothing and retains the source slice. It is suitable
//! for the Vita runtime as well as PC-side host validation.

const MAGIC: &[u8; 4] = b"ANM1";
const VERSION: u16 = 1;
const HEADER_SIZE: usize = 24;
const ACTOR_ROW_SIZE: usize = 24;
const BONE_ROW_SIZE: usize = 12;
const FRAME_HEADER_SIZE: usize = 4;
const TRANSFORM_SIZE: usize = 16;

/// One quantized local-space bone transform stored in ANM1.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QuantizedTransform {
    /// Translation in hundredths of one game unit.
    pub translation: [i16; 3],
    /// Normalized quaternion in KF (w, x, y, z) order, scaled by 32767.
    pub rotation: [i16; 4],
    /// Uniform scale in signed Q4.12 form.
    pub scale: i16,
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let value = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([value[0], value[1]]))
}
fn i16_at(bytes: &[u8], at: usize) -> Option<i16> {
    let value = bytes.get(at..at.checked_add(2)?)?;
    Some(i16::from_le_bytes([value[0], value[1]]))
}
fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let value = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}
fn checked_end(at: usize, count: usize, stride: usize) -> Option<usize> {
    at.checked_add(count.checked_mul(stride)?)
}

/// Borrowed ANM1 reader. It validates offsets and UTF-8 once and reads samples
/// directly from the file slice without allocating.
pub struct AnimFile<'a> {
    bytes: &'a [u8],
    actor_count: usize,
    actors_at: usize,
    strings_at: usize,
    strings_len: usize,
}

pub struct AnimActor<'a> {
    bytes: &'a [u8],
    strings_at: usize,
    strings_len: usize,
    row: usize,
    bone_count: usize,
    frame_count: usize,
    bones_at: usize,
    frames_at: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimBone<'a> {
    pub skeleton_index: u32,
    pub name: &'a str,
    pub track_index: Option<u16>,
}

impl<'a> AnimFile<'a> {
    /// Header-only view for bytes already accepted by [`AnimFile::parse`] (e.g. at
    /// sidecar load). Skips the per-actor frame/bone/UTF-8 walk, which cost O(file)
    /// every frame on the Vita. Accessors stay bounds-checked, so bad bytes give None.
    pub fn view(bytes: &'a [u8]) -> Result<Self, &'static str> {
        if bytes.len() < HEADER_SIZE { return Err("ANM1 header too short"); }
        if bytes.get(0..4) != Some(MAGIC.as_slice()) { return Err("bad ANM1 magic"); }
        if u16_at(bytes, 4) != Some(VERSION) { return Err("unsupported ANM1 version"); }
        if u16_at(bytes, 6).map(usize::from) != Some(HEADER_SIZE) { return Err("bad ANM1 header size"); }
        let actor_count = u32_at(bytes, 8).ok_or("ANM1 actor count missing")? as usize;
        let actors_at = u32_at(bytes, 12).ok_or("ANM1 actor offset missing")? as usize;
        let strings_at = u32_at(bytes, 16).ok_or("ANM1 string offset missing")? as usize;
        let strings_len = u32_at(bytes, 20).ok_or("ANM1 string length missing")? as usize;
        let actor_end = checked_end(actors_at, actor_count, ACTOR_ROW_SIZE)
            .filter(|end| actors_at >= HEADER_SIZE && *end <= bytes.len())
            .ok_or("ANM1 actor table out of bounds")?;
        let strings_end = strings_at.checked_add(strings_len)
            .filter(|end| *end == bytes.len() && strings_at >= actor_end)
            .ok_or("ANM1 string pool out of bounds")?;
        let _ = strings_end;
        Ok(Self { bytes, actor_count, actors_at, strings_at, strings_len })
    }

    pub fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        let file = Self::view(bytes)?;
        for index in 0..file.actor_count {
            let actor = file.actor(index).ok_or("ANM1 actor row invalid")?;
            if actor.cycle() > 2 { return Err("ANM1 actor cycle type invalid"); }
            let mut previous = None;
            for frame in 0..actor.frame_count {
                let time = actor.key_time_ms(frame).ok_or("ANM1 frame header invalid")?;
                if time > actor.duration_ms() || previous.is_some_and(|value| time <= value) {
                    return Err("ANM1 frame times invalid");
                }
                previous = Some(time);
            }
            for bone in 0..actor.bone_count {
                actor.bone(bone).ok_or("ANM1 bone row invalid")?;
            }
            if actor.frame_count > 0 && actor.bone_count == 0 {
                return Err("ANM1 frames exist without bones");
            }
        }
        Ok(file)
    }

    pub fn actor_count(&self) -> usize { self.actor_count }

    pub fn actor(&self, index: usize) -> Option<AnimActor<'a>> {
        if index >= self.actor_count { return None; }
        let row = self.actors_at.checked_add(index.checked_mul(ACTOR_ROW_SIZE)?)?;
        let frame_count = u16_at(self.bytes, row + 10)? as usize;
        let bone_count = u16_at(self.bytes, row + 12)? as usize;
        let bones_at = u32_at(self.bytes, row + 16)? as usize;
        let frames_at = u32_at(self.bytes, row + 20)? as usize;
        let bones_end = checked_end(bones_at, bone_count, BONE_ROW_SIZE)?;
        let frame_stride = FRAME_HEADER_SIZE.checked_add(bone_count.checked_mul(TRANSFORM_SIZE)?)?;
        let frames_end = checked_end(frames_at, frame_count, frame_stride)?;
        if bones_at < HEADER_SIZE || bones_end > self.strings_at
            || frames_at < bones_end || frames_end > self.strings_at {
            return None;
        }
        Some(AnimActor {
            bytes: self.bytes,
            strings_at: self.strings_at,
            strings_len: self.strings_len,
            row,
            bone_count,
            frame_count,
            bones_at,
            frames_at,
        })
    }
}

impl<'a> AnimActor<'a> {
    pub fn reference_form_id(&self) -> u32 { u32_at(self.bytes, self.row).unwrap_or(0) }
    pub fn base_form_id(&self) -> u32 { u32_at(self.bytes, self.row + 4).unwrap_or(0) }
    pub fn duration_ms(&self) -> u16 { u16_at(self.bytes, self.row + 8).unwrap_or(0) }
    /// 0 = Loop, 1 = Reverse, 2 = Clamp.
    pub fn cycle(&self) -> u8 { self.bytes.get(self.row + 14).copied().unwrap_or(0) }
    /// c-365: clip kind (row byte 15): 0 standing idle, 1 furniture sit loop, 4 furniture sleep loop.
    pub fn clip_kind(&self) -> u8 { self.bytes.get(self.row + 15).copied().unwrap_or(0) }
    pub fn bone_count(&self) -> usize { self.bone_count }
    pub fn frame_count(&self) -> usize { self.frame_count }

    pub fn bone(&self, index: usize) -> Option<AnimBone<'a>> {
        if index >= self.bone_count { return None; }
        let row = self.bones_at.checked_add(index.checked_mul(BONE_ROW_SIZE)?)?;
        let skeleton_index = u32_at(self.bytes, row)?;
        let name_at = u32_at(self.bytes, row + 4)? as usize;
        let name_len = u16_at(self.bytes, row + 8)? as usize;
        let track = u16_at(self.bytes, row + 10)?;
        if name_at.checked_add(name_len)? > self.strings_len { return None; }
        let start = self.strings_at.checked_add(name_at)?;
        let name = std::str::from_utf8(self.bytes.get(start..start.checked_add(name_len)?)?).ok()?;
        Some(AnimBone {
            skeleton_index,
            name,
            track_index: if track == u16::MAX { None } else { Some(track) },
        })
    }

    /// (skeleton_index, track_index) of a bone row without decoding its name.
    pub fn bone_key(&self, index: usize) -> Option<(u32, Option<u16>)> {
        if index >= self.bone_count { return None; }
        let row = self.bones_at.checked_add(index.checked_mul(BONE_ROW_SIZE)?)?;
        let track = u16_at(self.bytes, row + 10)?;
        Some((u32_at(self.bytes, row)?, if track == u16::MAX { None } else { Some(track) }))
    }

    pub fn key_time_ms(&self, frame: usize) -> Option<u16> {
        if frame >= self.frame_count { return None; }
        let frame_stride = FRAME_HEADER_SIZE.checked_add(self.bone_count.checked_mul(TRANSFORM_SIZE)?)?;
        let at = self.frames_at.checked_add(frame.checked_mul(frame_stride)?)?;
        u16_at(self.bytes, at)
    }

    pub fn transform(&self, frame: usize, bone: usize) -> Option<QuantizedTransform> {
        if frame >= self.frame_count || bone >= self.bone_count { return None; }
        let frame_stride = FRAME_HEADER_SIZE.checked_add(self.bone_count.checked_mul(TRANSFORM_SIZE)?)?;
        let at = self.frames_at.checked_add(frame.checked_mul(frame_stride)?)?
            .checked_add(FRAME_HEADER_SIZE)?.checked_add(bone.checked_mul(TRANSFORM_SIZE)?)?;
        Some(QuantizedTransform {
            translation: [i16_at(self.bytes, at)?, i16_at(self.bytes, at + 2)?, i16_at(self.bytes, at + 4)?],
            rotation: [i16_at(self.bytes, at + 6)?, i16_at(self.bytes, at + 8)?, i16_at(self.bytes, at + 10)?, i16_at(self.bytes, at + 12)?],
            scale: i16_at(self.bytes, at + 14)?,
        })
    }
}

