//! Lip sync data for the Vita: each voice's `.lip` (NVForever docs/spec-notes/lipsync.md
//! §2–§3: 33 channels a frame at 30 frames a second, frame f at (f + S) ÷ 30 s of the
//! sound) kept as bytes, the channels a face uses only, in one pack.
//!
//! One animation (`NVL1`): the frame count (u16), the start frame S (i16), the channel count
//! (u8), then per channel its number (u8) and one byte a frame. Kept: the 16 phonemes
//! (0 to 1 as 0 to 255), `BlinkLeft` (16; `BlinkRight` is the same in every file), the
//! brows up (22; 23 the same; 0 to 1.5), the eyes' looks (24–27, 0 to 0.25) and the head
//! turns (30–32, signed, ±0.25 as ±127)
//! [lipsync.md §3.1: the ranges and the equal pairs, observed over all files]. A channel
//! that stays at 0 is left out. Packed (`crate::pack`).
//!
//! The pack: `lips/lips.idx` and `lips/lips.000`, `.001`, … (up to 32 MiB each), the index
//! as the voice pack's (`nvv-voicepak`): `NVVP`, version 2, the count, 257 bucket starts by
//! the key's low byte, then 20-byte entries (key, part, padding, offset, length) sorted by
//! (low byte, key). The key is the FNV-1a hash of the voice's lower-case archive path, the
//! name its cooked voice has.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const MAGIC: &[u8; 4] = b"NVL1";
pub const FPS: f32 = 30.0;
pub const CHANNELS: usize = 33;
pub const DIR: &str = "lips";
pub const INDEX: &str = "lips.idx";
const PART_BYTES: u64 = 32 << 20;
const HEAD: u64 = 12 + 257 * 4;

/// The channels kept and how a byte reads.
fn kept(id: usize) -> Option<(f32, bool)> {
    match id {
        0..=16 => Some((1.0 / 255.0, false)),
        22 => Some((1.5 / 255.0, false)),
        // LookDown, LookLeft, LookRight, LookUp: weights to about 0.18 (lipsync.md §3.3).
        24..=27 => Some((0.25 / 255.0, false)),
        30..=32 => Some((0.25 / 127.0, true)),
        _ => None,
    }
}

/// One voice's face movement.
#[derive(Debug, Clone, PartialEq)]
pub struct LipAnim {
    pub start: i16,
    pub frames: usize,
    pub channels: Vec<(u8, Vec<u8>)>,
}

impl LipAnim {
    /// From a `.lip`'s start frame and frames (33 weights each).
    pub fn encode(start: i32, frames: &[[f32; CHANNELS]]) -> Vec<u8> {
        let n = frames.len().min(u16::MAX as usize);
        let mut w = MAGIC.to_vec();
        w.extend_from_slice(&(n as u16).to_le_bytes());
        w.extend_from_slice(&(start.clamp(i16::MIN as i32, i16::MAX as i32) as i16).to_le_bytes());
        let mut chans: Vec<(u8, Vec<u8>)> = Vec::new();
        for id in 0..CHANNELS {
            let Some((unit, signed)) = kept(id) else { continue };
            let bytes: Vec<u8> = frames[..n]
                .iter()
                .map(|f| {
                    let q = (f[id] / unit).round();
                    if signed {
                        q.clamp(-127.0, 127.0) as i8 as u8
                    } else {
                        q.clamp(0.0, 255.0) as u8
                    }
                })
                .collect();
            if bytes.iter().any(|&b| b != 0) {
                chans.push((id as u8, bytes));
            }
        }
        w.push(chans.len() as u8);
        for (id, b) in chans {
            w.push(id);
            w.extend_from_slice(&b);
        }
        crate::pack(&w)
    }

    pub fn decode(bytes: &[u8]) -> io::Result<LipAnim> {
        let raw = crate::unpack(bytes)?;
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "not a cooked lip animation");
        if raw.len() < 9 || &raw[0..4] != MAGIC {
            return Err(bad());
        }
        let frames = u16::from_le_bytes([raw[4], raw[5]]) as usize;
        let start = i16::from_le_bytes([raw[6], raw[7]]);
        let count = raw[8] as usize;
        let mut at = 9;
        let mut channels = Vec::with_capacity(count);
        for _ in 0..count {
            let id = *raw.get(at).ok_or_else(bad)?;
            let b = raw.get(at + 1..at + 1 + frames).ok_or_else(bad)?.to_vec();
            at += 1 + frames;
            channels.push((id, b));
        }
        Ok(LipAnim { start, frames, channels })
    }

    /// Seconds after the sound's start at which the last frame shows.
    pub fn end_seconds(&self) -> f32 {
        (self.frames as f32 - 1.0 + self.start as f32) / FPS
    }

    /// The weights `seconds` after the sound started, the two nearest frames mixed
    /// [NVForever lipsync.md §5: hypothesis]; zero before the sound and after the last
    /// frame. `BlinkRight` and `BrowUpRight` repeat their left channel.
    pub fn sample(&self, seconds: f32, out: &mut [f32; CHANNELS]) {
        *out = [0.0; CHANNELS];
        let f = seconds * FPS - self.start as f32;
        if self.frames == 0 || f < 0.0 || f > (self.frames - 1) as f32 {
            return;
        }
        let f0 = f.floor() as usize;
        let f1 = (f0 + 1).min(self.frames - 1);
        let u = f - f0 as f32;
        for (id, b) in &self.channels {
            let id = *id as usize;
            let Some((unit, signed)) = kept(id) else { continue };
            let v = |q: u8| if signed { q as i8 as f32 * unit } else { q as f32 * unit };
            if id < CHANNELS {
                out[id] = v(b[f0]) * (1.0 - u) + v(b[f1]) * u;
            }
        }
        out[17] = out[16];
        out[23] = out[22];
    }
}

/// The lip pack of a cooked folder, read on demand.
pub struct LipPack {
    dir: PathBuf,
    starts: Vec<u32>,
    /// The index and the parts, opened once and kept open (an open on the card at each
    /// line held the frame).
    idx: Mutex<Option<File>>,
    parts: Mutex<Vec<Option<File>>>,
}

impl LipPack {
    pub fn open(cooked: &Path) -> Option<LipPack> {
        let dir = cooked.join(DIR);
        let mut f = File::open(dir.join(INDEX)).ok()?;
        let mut head = vec![0u8; HEAD as usize];
        f.read_exact(&mut head).ok()?;
        if &head[0..4] != b"NVVP" || u32::from_le_bytes(head[4..8].try_into().ok()?) != 2 {
            return None;
        }
        let starts = head[12..].chunks_exact(4).map(|c| u32::from_le_bytes(c.try_into().unwrap())).collect();
        Some(LipPack { dir, starts, idx: Mutex::new(Some(f)), parts: Mutex::new(Vec::new()) })
    }

    /// How many animations it holds.
    pub fn len(&self) -> usize {
        self.starts.last().copied().unwrap_or(0) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The animation of voice `key`, if the pack has it.
    pub fn read(&self, key: u64) -> Option<LipAnim> {
        let b = (key & 0xFF) as usize;
        let (a, z) = (*self.starts.get(b)? as u64, *self.starts.get(b + 1)? as u64);
        if z <= a {
            return None;
        }
        let mut buf = vec![0u8; ((z - a) * 20) as usize];
        {
            let mut g = self.idx.lock().unwrap_or_else(|p| p.into_inner());
            if g.is_none() {
                *g = File::open(self.dir.join(INDEX)).ok();
            }
            let f = g.as_mut()?;
            if f.seek(SeekFrom::Start(HEAD + a * 20)).is_err() || f.read_exact(&mut buf).is_err() {
                *g = None;
                return None;
            }
        }
        let e = buf.chunks_exact(20).find(|e| u64::from_le_bytes(e[0..8].try_into().unwrap()) == key)?;
        let part = u16::from_le_bytes([e[8], e[9]]) as usize;
        let off = u32::from_le_bytes(e[12..16].try_into().unwrap()) as u64;
        let len = u32::from_le_bytes(e[16..20].try_into().unwrap()) as usize;
        let mut parts = self.parts.lock().unwrap_or_else(|p| p.into_inner());
        if parts.len() <= part {
            parts.resize_with(part + 1, || None);
        }
        if parts[part].is_none() {
            parts[part] = File::open(self.dir.join(format!("lips.{part:03}"))).ok();
        }
        let file = parts[part].as_mut()?;
        let mut bytes = vec![0u8; len];
        if file.seek(SeekFrom::Start(off)).is_err() || file.read_exact(&mut bytes).is_err() {
            parts[part] = None;
            return None;
        }
        LipAnim::decode(&bytes).ok()
    }
}

/// Writes the pack from (key, cooked animation) pairs; the number of parts back.
pub fn write_pack(cooked: &Path, mut entries: Vec<(u64, Vec<u8>)>) -> io::Result<usize> {
    let dir = cooked.join(DIR);
    std::fs::create_dir_all(&dir)?;
    entries.sort_by_key(|e| (e.0 & 0xFF, e.0));
    entries.dedup_by_key(|e| e.0);
    let mut starts = [0u32; 257];
    for e in &entries {
        starts[(e.0 & 0xFF) as usize + 1] += 1;
    }
    for b in 1..257 {
        starts[b] += starts[b - 1];
    }
    let mut idx: Vec<u8> = Vec::with_capacity(HEAD as usize + entries.len() * 20);
    idx.extend_from_slice(b"NVVP");
    idx.extend_from_slice(&2u32.to_le_bytes());
    idx.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for s in starts {
        idx.extend_from_slice(&s.to_le_bytes());
    }
    let (mut part, mut buf) = (0u16, Vec::<u8>::new());
    for (key, bytes) in &entries {
        if !buf.is_empty() && buf.len() as u64 + bytes.len() as u64 > PART_BYTES {
            std::fs::write(dir.join(format!("lips.{part:03}")), &buf)?;
            part += 1;
            buf.clear();
        }
        idx.extend_from_slice(&key.to_le_bytes());
        idx.extend_from_slice(&part.to_le_bytes());
        idx.extend_from_slice(&0u16.to_le_bytes());
        idx.extend_from_slice(&(buf.len() as u32).to_le_bytes());
        idx.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        buf.extend_from_slice(bytes);
    }
    std::fs::write(dir.join(format!("lips.{part:03}")), &buf)?;
    let tmp = dir.join(format!("{INDEX}.tmp"));
    File::create(&tmp)?.write_all(&idx)?;
    std::fs::rename(&tmp, dir.join(INDEX))?;
    Ok(part as usize + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames() -> Vec<[f32; CHANNELS]> {
        (0..10)
            .map(|f| {
                let mut x = [0f32; CHANNELS];
                x[2] = f as f32 / 9.0; // BMP rising
                x[16] = if f == 5 { 1.0 } else { 0.0 };
                x[17] = x[16];
                x[22] = 1.2;
                x[23] = 1.2;
                x[30] = -0.05;
                x
            })
            .collect()
    }

    #[test]
    fn round_trip_and_sample() {
        let a = LipAnim::decode(&LipAnim::encode(-3, &frames())).unwrap();
        assert_eq!((a.start, a.frames), (-3, 10));
        assert_eq!(a.channels.iter().map(|c| c.0).collect::<Vec<_>>(), vec![2, 16, 22, 30]);
        let mut w = [0f32; CHANNELS];
        // Frame 5 is at (5 - 3) / 30 s.
        a.sample(2.0 / FPS, &mut w);
        assert!((w[2] - 5.0 / 9.0).abs() < 0.01);
        assert_eq!((w[16], w[17]), (1.0, 1.0));
        assert!((w[22] - 1.2).abs() < 0.01 && (w[23] - 1.2).abs() < 0.01);
        assert!((w[30] + 0.05).abs() < 0.003);
        // Before the first frame and after the last: at rest.
        a.sample(-1.0, &mut w);
        assert_eq!(w[2], 0.0);
        a.sample(a.end_seconds() + 0.1, &mut w);
        assert_eq!(w[22], 0.0);
    }

    #[test]
    fn pack_and_read() {
        let dir = std::env::temp_dir().join(format!("nvv_lips_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = LipAnim::encode(0, &frames());
        let b = LipAnim::encode(-5, &frames()[..4]);
        assert_eq!(write_pack(&dir, vec![(0x1234_5601, a), (0xFFFF_0001, b)]).unwrap(), 1);
        let p = LipPack::open(&dir).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p.read(0xFFFF_0001).unwrap().frames, 4);
        assert_eq!(p.read(0x1234_5601).unwrap().start, 0);
        assert!(p.read(0x42).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
