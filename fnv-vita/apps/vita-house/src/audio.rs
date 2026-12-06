//! apps/vita-house/src/audio.rs — 10-channel mixer for PS Vita.
//!
//! Output: SCE_AUDIO_OUT_PORT_TYPE_MAIN, 48 kHz stereo, grain 1024 frames
//! (multiple of SCE_AUDIO_MIN_LEN = 64). `sceAudioOutOutput` blocks one grain,
//! which paces the feeder thread.
//!
//! Channels: 1 voice (ch 0), 6 sound effects (ch 1..=6), 3 music layers (ch 7..=9).
//! Every clip is resampled to 48 kHz with linear interpolation (Q32.32 step).
//! Per-channel gain, 3D attenuation (linear rolloff between min/max distance)
//! and equal-power pan from the listener yaw. Priorities only matter for SFX:
//! when all 6 slots are busy, the lowest-priority (then oldest) slot is stolen.
//!
//! Clip formats (baked by fnv-bake):
//!   "VPC1": u32 rate, u32 samples, i16 mono[samples]
//!   "VPC2": u32 rate, u32 frames,  i16 interleaved L/R[frames*2]
//!
//! Voice/SFX loading remains on the calling thread. Music uses one reader thread
//! per layer and bounded 64 KiB blocks; the feeder only consumes ready blocks,
//! mixes into a preallocated buffer, and calls sceAudioOutOutput. No file I/O in
//! the feeder thread. Master volume defaults to 30 % (owner tests at night).
use std::io::{Read, Seek, SeekFrom};
use std::fmt::Write as FmtWrite;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::io::Cursor; // c-327 R3
use std::sync::atomic::{AtomicU32, Ordering};
/// c-347: mixer grains where a music stream had no decoded data ready (an audible gap). Read + reset by the frame log.
pub(crate) static AUDIO_STARVED_GRAINS: AtomicU32 = AtomicU32::new(0);
#[cfg(target_os = "vita")]
use std::os::raw::{c_int, c_void};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

pub const OUT_RATE: u32 = 24_000; // c-087: 48 kHz stuttered on device (thunder had the same; fixed with 24 kHz) — voices are 24 kHz → no resampling
pub const GRAIN_FRAMES: usize = 1024; // multiple of 64
pub const NUM_SFX: usize = 6;
pub const MUSIC_LAYERS: usize = 3;
pub const MUSIC_FIRST_CHANNEL: usize = 1 + NUM_SFX;
pub const NUM_CHANNELS: usize = 1 + NUM_SFX + MUSIC_LAYERS; // voice + sfx + three music layers
pub const MASTER_DEFAULT: f32 = 0.90; // c-088: owner: too quiet — v42 applied 30 % twice (mix × port = 9 %)
const MAX_CLIP_FRAMES: usize = 1 << 22; // 4 M frames cap (8 MB mono i16)
const MUSIC_BLOCK_BYTES: usize = 64 * 1024;
const MUSIC_BLOCK_QUEUE: usize = 2; // current + one queued block; bounded double buffer

struct MusicBlock {
    first_frame: usize,
    frames: usize,
    bytes: Vec<u8>,
}

enum MusicMessage {
    Ready { rate: u32, frames: usize, stereo: bool },
    Block(MusicBlock),
    End,
    Failed,
}

enum MusicCommand {
    Play { path: String, looping: bool, blocks: SyncSender<MusicMessage> },
    Stop,
}

// c-327 R3: background Ogg voice decoding
enum VoiceCommand {
    Decode {
        generation: u32,
        path: String,
        ogg: Vec<u8>,
        expected_rate: u32,
        expected_frames: usize,
    },
}

enum VoiceMessage {
    Ready {
        generation: u32,
        path: String,
        clip: Clip,
    },
    Failed {
        generation: u32,
        path: String,
    },
}

struct MusicStream {
    rx: Receiver<MusicMessage>,
    rate: u32,
    frames: usize,
    stereo: bool,
    ready: bool,
    ended: bool,
    failed: bool,
    current: Option<MusicBlock>,
    next: Option<MusicBlock>,
}

impl MusicStream {
    fn new(rx: Receiver<MusicMessage>) -> Self {
        Self {
            rx, rate: 0, frames: 0, stereo: false, ready: false,
            ended: false, failed: false, current: None, next: None,
        }
    }

    // Never blocks: the reader owns file I/O and at most two complete blocks
    // can be queued ahead of the block currently consumed by the mixer.
    fn poll(&mut self) {
        loop {
            if self.current.is_some() && self.next.is_some() { break; }
            match self.rx.try_recv() {
                Ok(MusicMessage::Ready { rate, frames, stereo }) => {
                    self.rate = rate;
                    self.frames = frames;
                    self.stereo = stereo;
                    self.ready = true;
                }
                Ok(MusicMessage::Block(block)) => {
                    if self.current.is_none() {
                        self.current = Some(block);
                    } else if self.next.is_none() {
                        self.next = Some(block);
                    }
                }
                Ok(MusicMessage::End) => self.ended = true,
                Ok(MusicMessage::Failed) => self.failed = true,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if !self.ended { self.failed = true; }
                    break;
                }
            }
        }
    }

    fn decode(block: &MusicBlock, frame: usize, stereo: bool) -> (f32, f32) {
        let channels = if stereo { 2 } else { 1 };
        let sample = (frame - block.first_frame) * channels * 2;
        let left = i16::from_le_bytes([block.bytes[sample], block.bytes[sample + 1]]) as f32;
        if stereo {
            let right = i16::from_le_bytes([block.bytes[sample + 2], block.bytes[sample + 3]]) as f32;
            (left, right)
        } else {
            (left, left)
        }
    }

    // `advance` is true for the actual source frame and false for the
    // interpolation look-ahead. Keeping the old block for look-ahead matters
    // when the source rate is below OUT_RATE and several outputs share a frame.
    fn frame_at(&mut self, frame: usize, advance: bool) -> Option<(f32, f32)> {
        loop {
            self.poll();
            if let Some(block) = self.current.as_ref() {
                if frame >= block.first_frame && frame < block.first_frame + block.frames {
                    return Some(Self::decode(block, frame, self.stereo));
                }
            }
            if let Some(block) = self.next.as_ref() {
                if frame >= block.first_frame && frame < block.first_frame + block.frames {
                    if !advance {
                        return Some(Self::decode(block, frame, self.stereo));
                    }
                    self.current = self.next.take();
                    continue;
                }
                if advance && frame >= block.first_frame + block.frames {
                    self.current = self.next.take();
                    continue;
                }
            }
            return None;
        }
    }

    fn lerp(&mut self, pos: u64) -> Option<(f32, f32)> {
        let idx = (pos >> 32) as usize;
        let frac = ((pos & 0xFFFF_FFFF) as f64 / 4_294_967_296.0) as f32;
        let a = self.frame_at(idx, true)?;
        let b = self.frame_at((idx + 1).min(self.frames - 1), false).unwrap_or(a);
        Some((a.0 + (b.0 - a.0) * frac, a.1 + (b.1 - a.1) * frac))
    }
}

fn stream_music_file(path: &str, looping: bool, out: SyncSender<MusicMessage>) {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(_) => { let _ = out.send(MusicMessage::Failed); return; }
    };
    let mut header = [0u8; 12];
    if file.read_exact(&mut header).is_err() {
        let _ = out.send(MusicMessage::Failed);
        return;
    }
    let stereo = match &header[..4] {
        b"VPC1" => false,
        b"VPC2" => true,
        _ => { let _ = out.send(MusicMessage::Failed); return; }
    };
    let rate = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    let frames = u32::from_le_bytes([header[8], header[9], header[10], header[11]]) as usize;
    let bytes_per_frame = if stereo { 4 } else { 2 };
    if rate == 0 || frames == 0 || frames > MAX_CLIP_FRAMES
        || frames.checked_mul(bytes_per_frame).is_none()
    {
        let _ = out.send(MusicMessage::Failed);
        return;
    }
    if out.send(MusicMessage::Ready { rate, frames, stereo }).is_err() { return; }

    let block_frames = MUSIC_BLOCK_BYTES / bytes_per_frame;
    let mut first_frame = 0usize;
    loop {
        if first_frame == frames {
            if !looping {
                let _ = out.send(MusicMessage::End);
                return;
            }
            if file.seek(SeekFrom::Start(12)).is_err() {
                let _ = out.send(MusicMessage::Failed);
                return;
            }
            first_frame = 0;
        }
        let count = block_frames.min(frames - first_frame);
        let byte_count = count * bytes_per_frame;
        let mut bytes = vec![0u8; byte_count];
        if file.read_exact(&mut bytes).is_err() {
            let _ = out.send(MusicMessage::Failed);
            return;
        }
        if out.send(MusicMessage::Block(MusicBlock {
            first_frame, frames: count, bytes,
        })).is_err() {
            return; // stopped/replaced: dropping the receiver cancels this reader
        }
        first_frame += count;
    }
}

fn spawn_music_reader() -> mpsc::Sender<MusicCommand> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(command) = rx.recv() {
            match command {
                MusicCommand::Play { path, looping, blocks } => {
                    stream_music_file(&path, looping, blocks);
                }
                MusicCommand::Stop => {}
            }
        }
    });
    tx
}
#[cfg(target_os = "vita")]
mod vita {
    use super::*;
    #[link(name = "SceAudio_stub", kind = "static")]
    extern "C" {
        pub fn sceAudioOutOpenPort(
            port_type: c_int,
            len: c_int,
            freq: c_int,
            mode: c_int,
        ) -> c_int;
        pub fn sceAudioOutOutput(port: c_int, buf: *const c_void) -> c_int;
        pub fn sceAudioOutSetVolume(port: c_int, ch: c_int, vol: *mut c_int) -> c_int;
    }
    pub const PORT_TYPE_MAIN: c_int = 1; // c-087: BGM port (accepts 24 kHz); the MAIN port is 48 kHz only
    pub const MODE_STEREO: c_int = 1;
    pub const VOLUME_FLAGS: c_int = 3; // L | R
}

// ---------------------------------------------------------------------------
// Clip
// ---------------------------------------------------------------------------

struct Clip {
    /// Mono: one i16 per frame. Stereo: two i16 per frame (L, R interleaved).
    pcm: Vec<i16>,
    frames: usize,
    rate: u32,
    stereo: bool,
}

impl Clip {
    fn new(pcm: Vec<i16>, frames: usize, rate: u32, stereo: bool) -> Option<Self> {
        if frames == 0 || frames > MAX_CLIP_FRAMES || rate == 0 { return None; }
        let need = if stereo { frames * 2 } else { frames };
        if pcm.len() < need { return None; }
        Some(Self { pcm, frames, rate, stereo })
    }

    fn step_q32(&self) -> u64 {
        // source frames per output frame, Q32.32
        ((self.rate as u64) << 32) / OUT_RATE as u64
    }
}

/// Parse a VPC1 or VPC2 blob. Returns None on any inconsistency.
pub fn parse_clip(bytes: &[u8]) -> Option<Clip> {
    if bytes.len() < 12 { return None; }
    let magic = &bytes[0..4];
    let rate = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let frames = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if frames == 0 || frames > MAX_CLIP_FRAMES || rate == 0 { return None; }
    match magic {
        b"VPC1" => {
            let need = frames.checked_mul(2)?;
            if bytes.len() < 12 + need { return None; }
            let pcm = bytes[12..12 + need]
                .chunks_exact(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]))
                .collect();
            Clip::new(pcm, frames, rate, false)
        }
        b"VPC2" => {
            let need = frames.checked_mul(4)?;
            if bytes.len() < 12 + need { return None; }
            let pcm = bytes[12..12 + need]
                .chunks_exact(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]))
                .collect();
            Clip::new(pcm, frames, rate, true)
        }
        _ => None,
    }
}

pub fn load_clip(path: &str) -> Option<Clip> {
    // c-303: archive-aware (voice/*.pcm come from voice.vca when it exists; loose files otherwise)
    let b = cells::read_file(std::path::Path::new(path)).ok()?;
    parse_clip(&b)
}

// ---------------------------------------------------------------------------
// Listener / 3D gains
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct Listener {
    pub pos: [f32; 3],
    /// Yaw in radians. Forward = (sin(yaw), cos(yaw)); right = (cos(yaw), -sin(yaw)).
    pub yaw: f32,
}

impl Listener {
    pub const fn at_origin() -> Self { Self { pos: [0.0; 3], yaw: 0.0 } }
}

/// Distance attenuation (linear rolloff between min and max) and equal-power
/// pan from the listener yaw. Returns (left_gain, right_gain), both 0..=1.
pub fn spatial_gains(l: &Listener, src: [f32; 3], min_d: f32, max_d: f32) -> (f32, f32) {
    let dx = src[0] - l.pos[0];
    let dy = src[1] - l.pos[1];
    let dz = src[2] - l.pos[2];
    let dist = (dx * dx + dy * dy + dz * dz).sqrt();
    let (min_d, max_d) = (min_d.max(0.0), max_d.max(min_d + 1e-3));
    let atten = if dist <= min_d {
        1.0
    } else if dist >= max_d {
        0.0
    } else {
        (max_d - dist) / (max_d - min_d)
    };
    if atten <= 0.0 { return (0.0, 0.0); }
    let right_x = l.yaw.cos();
    let right_y = -l.yaw.sin();
    let horiz = (dx * dx + dy * dy).sqrt();
    let pan = if horiz < 1e-4 { 0.0 } else {
        ((dx * right_x + dy * right_y) / horiz).clamp(-1.0, 1.0)
    };
    // Equal-power: pan -1 → (1,0); 0 → (0.707,0.707); +1 → (0,1).
    let angle = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
    (atten * angle.cos(), atten * angle.sin())
}

// ---------------------------------------------------------------------------
// Channel state
// ---------------------------------------------------------------------------

struct Channel {
    clip: Option<Clip>,
    music: Option<MusicStream>,
    pos: u64,   // Q32.32 source frame position
    step: u64,  // Q32.32 source frames per output frame
    gain: f32,
    looping: bool,
    active: bool,
    priority: u8,
    age: u64,
    spatial: bool,
    pos3d: [f32; 3],
    min_dist: f32,
    max_dist: f32,
    asset_path: [u8; 128],
    asset_path_len: u8,
}
impl Channel {
    const fn idle() -> Self {
        Self {
            clip: None, music: None, pos: 0, step: 0, gain: 1.0, looping: false, active: false,
            priority: 0, age: 0, spatial: false, pos3d: [0.0; 3],
            min_dist: 0.0, max_dist: 1.0,
            asset_path: [0; 128], asset_path_len: 0,
        }
    }
    fn set_asset_path(&mut self, path: &str) {
        self.asset_path = [0; 128];
        let mut len = path.len().min(self.asset_path.len());
        while !path.is_char_boundary(len) { len -= 1; }
        self.asset_path[..len].copy_from_slice(&path.as_bytes()[..len]);
        self.asset_path_len = len as u8;
    }

    fn set_clip(&mut self, clip: Clip, gain: f32, looping: bool, age: u64) {
        self.step = clip.step_q32();
        self.clip = Some(clip);
        self.music = None;
        self.pos = 0;
        self.gain = gain;
        self.looping = looping;
        self.active = true;
        self.age = age;
    }

    fn set_music(&mut self, music: MusicStream, gain: f32, looping: bool, age: u64) {
        self.clip = None;
        self.music = Some(music);
        self.pos = 0;
        self.step = 0; // filled from the VPC header by the mixer
        self.gain = gain;
        self.looping = looping;
        self.active = true;
        self.age = age;
    }

    fn stop(&mut self) {
        self.active = false;
        self.clip = None;
        self.music = None; // closes the receiver and releases a blocked reader
        self.asset_path_len = 0;
    }
}
// ---------------------------------------------------------------------------
// Mixer state + pure mixing
// ---------------------------------------------------------------------------

pub struct MixerState {
    channels: [Channel; NUM_CHANNELS],
    pub master: f32,
    pub listener: Listener,
    age: u64,
}

impl MixerState {
    pub fn new() -> Self {
        Self {
            channels: [const { Channel::idle() }; NUM_CHANNELS],
            master: MASTER_DEFAULT,
            listener: Listener::at_origin(),
            age: 0,
        }
    }

    fn next_age(&mut self) -> u64 { self.age = self.age.wrapping_add(1); self.age }

    /// Allocate an SFX slot (0..NUM_SFX). Prefers idle slots; otherwise steals
    /// the lowest-priority (then oldest) active slot.
    fn alloc_sfx(&mut self) -> usize {
        for i in 0..NUM_SFX {
            if !self.channels[1 + i].active { return i; }
        }
        let mut best = 0usize;
        let mut best_key = (u8::MAX, u64::MAX);
        for i in 0..NUM_SFX {
            let c = &self.channels[1 + i];
            let key = (c.priority, c.age);
            if key < best_key { best_key = key; best = i; }
        }
        best
    }
}

#[inline]
fn frame_at(clip: &Clip, idx: usize) -> (f32, f32) {
    if clip.stereo {
        (clip.pcm[idx * 2] as f32, clip.pcm[idx * 2 + 1] as f32)
    } else {
        let s = clip.pcm[idx] as f32;
        (s, s)
    }
}
#[inline]
fn lerp_frame(clip: &Clip, pos: u64) -> (f32, f32) {
    let idx = (pos >> 32) as usize;
    let frac = ((pos & 0xFFFF_FFFF) as f64 / 4_294_967_296.0) as f32;
    let (l0, r0) = frame_at(clip, idx);
    let (l1, r1) = frame_at(clip, (idx + 1).min(clip.frames - 1));
    (l0 + (l1 - l0) * frac, r0 + (r1 - r0) * frac)
}

fn mix_music_stream(ch: &mut Channel, acc: &mut [f32], master: f32, listener: &Listener) {
    let (gl, gr) = if ch.spatial {
        spatial_gains(listener, ch.pos3d, ch.min_dist, ch.max_dist)
    } else {
        (1.0, 1.0)
    };
    let lg = ch.gain * master * gl;
    let rg = ch.gain * master * gr;
    let looping = ch.looping;
    let Some(stream) = ch.music.as_mut() else { ch.active = false; return; };
    stream.poll();
    if stream.failed { ch.active = false; return; }
    if !stream.ready { return; }
    if stream.frames == 0 { ch.active = false; return; }
    if ch.step == 0 {
        ch.step = ((stream.rate as u64) << 32) / OUT_RATE as u64;
    }
    let frames = stream.frames as u64;
    let loop_len = frames << 32;
    let step = ch.step;
    let mut pos = ch.pos;
    for i in 0..GRAIN_FRAMES {
        if (pos >> 32) >= frames {
            if looping {
                pos %= loop_len;
            } else {
                ch.active = false;
                break;
            }
        }
        match stream.lerp(pos) {
            Some((left, right)) => {
                acc[i * 2] += left * lg;
                acc[i * 2 + 1] += right * rg;
                pos += step;
            }
            None => {
                // Disk I/O never blocks the mixer. Keep the source position so
                // the next grain resumes when the reader has filled a block.
                if !stream.failed && !stream.ended { AUDIO_STARVED_GRAINS.fetch_add(1, Ordering::Relaxed); } // c-347: audible gap
                if stream.failed || stream.ended { ch.active = false; }
                break;
            }
        }
    }
    ch.pos = pos;
}
/// Mix one grain into `out` (GRAIN_FRAMES stereo frames = 2048 i16).
/// Pure: no FFI, no allocation. Tests call this directly.
pub fn mix_grain(state: &mut MixerState, out: &mut [i16]) {
    debug_assert_eq!(out.len(), GRAIN_FRAMES * 2);
    let master = state.master;
    let listener = state.listener;
    let mut acc = [0.0f32; GRAIN_FRAMES * 2];
    for ch in state.channels.iter_mut() {
        if !ch.active { continue; }
        if ch.music.is_some() {
            mix_music_stream(ch, &mut acc, master, &listener);
            continue;
        }
        let Some(clip) = ch.clip.as_ref() else { ch.active = false; continue; };
        if clip.frames == 0 { ch.active = false; continue; }

        let (gl, gr) = if ch.spatial {
            spatial_gains(&listener, ch.pos3d, ch.min_dist, ch.max_dist)
        } else {
            (1.0, 1.0)
        };
        let lg = ch.gain * master * gl;
        let rg = ch.gain * master * gr;
        let step = ch.step;
        let frames = clip.frames as u64;
        let loop_len = frames << 32;
        let mut pos = ch.pos;

        for i in 0..GRAIN_FRAMES {
            if (pos >> 32) >= frames {
                if ch.looping {
                    pos %= loop_len;
                } else {
                    ch.active = false;
                    break;
                }
            }
            let (l, r) = lerp_frame(clip, pos);
            acc[i * 2] += l * lg;
            acc[i * 2 + 1] += r * rg;
            pos += step;
        }
        ch.pos = pos;
    }

    for i in 0..GRAIN_FRAMES * 2 {
        out[i] = acc[i].clamp(-32768.0, 32767.0) as i16;
    }
}

// ---------------------------------------------------------------------------
// Public Audio handle
// ---------------------------------------------------------------------------

pub struct Audio {
    shared: Arc<Mutex<MixerState>>,
    music_readers: [mpsc::Sender<MusicCommand>; MUSIC_LAYERS],
    voice_reader: mpsc::Sender<VoiceCommand>, // c-327 R3
    voice_generation: Arc<AtomicU32>,
    ok: bool,
}

// c-327 R3: Ogg voice decoding helpers
fn ogg_path_for_voice(path: &str) -> Option<String> {
    let source = std::path::Path::new(path);
    let extension = source.extension()?.to_str()?;
    if !extension.eq_ignore_ascii_case("pcm") {
        return None;
    }
    let mut ogg = source.to_path_buf();
    ogg.set_extension("ogg");
    ogg.to_str().map(|value| value.to_owned())
}


/// Return (sample rate, decoded frames) from a single-stream Vorbis Ogg file.
/// The final page granule position is the exact PCM sample count per channel.
fn ogg_vorbis_info(bytes: &[u8]) -> Option<(u32, usize)> {
    let mut offset = 0usize;
    let mut stream_serial = None;
    let mut identification_packet = Vec::with_capacity(30);
    let mut sample_rate = None;
    let mut final_granule = None;

    while offset < bytes.len() {
        let header_end = offset.checked_add(27)?;
        let header = bytes.get(offset..header_end)?;
        if &header[..4] != b"OggS" || header[4] != 0 {
            return None;
        }

        let page_serial = u32::from_le_bytes(header[14..18].try_into().ok()?);
        let selected_serial = *stream_serial.get_or_insert(page_serial);
        let segment_count = header[26] as usize;
        let table_end = header_end.checked_add(segment_count)?;
        let lacing = bytes.get(header_end..table_end)?;
        let mut payload_at = table_end;

        for &segment_len in lacing {
            let segment_end = payload_at.checked_add(segment_len as usize)?;
            let segment = bytes.get(payload_at..segment_end)?;
            if page_serial == selected_serial && sample_rate.is_none() {
                identification_packet.extend_from_slice(segment);
                if segment_len < 255 {
                    if !identification_packet.starts_with(b"\x01vorbis") {
                        return None;
                    }
                    let channels = *identification_packet.get(11)?;
                    let rate = u32::from_le_bytes(
                        identification_packet.get(12..16)?.try_into().ok()?,
                    );
                    if channels == 0 || rate == 0 {
                        return None;
                    }
                    sample_rate = Some(rate);
                }
            }
            payload_at = segment_end;
        }

        let granule = u64::from_le_bytes(header[6..14].try_into().ok()?);
        if page_serial == selected_serial && granule != u64::MAX {
            final_granule = Some(granule);
        }
        offset = payload_at;
    }

    if offset != bytes.len() {
        return None;
    }
    let rate = sample_rate?;
    let frames = usize::try_from(final_granule?).ok()?;
    if frames == 0 || frames > MAX_CLIP_FRAMES {
        return None;
    }
    Some((rate, frames))
}


/// Decode Ogg Vorbis to the same VPC1 shape as the old baker: first channel only.
fn decode_ogg_clip(bytes: &[u8]) -> Option<Clip> {
    let mut reader = lewton::inside_ogg::OggStreamReader::new(Cursor::new(bytes)).ok()?;
    let rate = reader.ident_hdr.audio_sample_rate;
    let channels = reader.ident_hdr.audio_channels.max(1) as usize;
    if rate == 0 {
        return None;
    }

    let mut pcm = Vec::new();
    while let Some(packet) = reader.read_dec_packet_itl().ok()? {
        for sample in packet.iter().step_by(channels) {
            if pcm.len() == MAX_CLIP_FRAMES {
                return None;
            }
            pcm.push(*sample);
        }
    }
    let frames = pcm.len();
    Clip::new(pcm, frames, rate, false)
}


/// One background worker decodes voice Ogg data and falls back to the matching VPC1 file.
fn spawn_voice_reader() -> (mpsc::Sender<VoiceCommand>, Receiver<VoiceMessage>) {
    let (commands_tx, commands_rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(command) = commands_rx.recv() {
            match command {
                VoiceCommand::Decode {
                    generation,
                    path,
                    ogg,
                    expected_rate,
                    expected_frames,
                } => {
                    let decoded = decode_ogg_clip(&ogg).filter(|clip| {
                        clip.rate == expected_rate && clip.frames == expected_frames
                    });
                    let clip = decoded.or_else(|| {
                        load_clip(&path).filter(|clip| {
                            clip.rate == expected_rate && clip.frames == expected_frames
                        })
                    });
                    let message = match clip {
                        Some(clip) => VoiceMessage::Ready {
                            generation,
                            path,
                            clip,
                        },
                        None => VoiceMessage::Failed { generation, path },
                    };
                    if ready_tx.send(message).is_err() {
                        break;
                    }
                }
            }
        }
    });
    (commands_tx, ready_rx)
}


/// Install a fully decoded voice clip and emit the same start/end events as VPC1 playback.
fn install_voice_clip(shared: &Arc<Mutex<MixerState>>, path: &str, clip: Clip) {
    let duration = clip.frames as f32 / clip.rate as f32;
    let mut state = shared.lock().unwrap();
    let age = state.next_age();
    let replaced_voice = state.channels[0].asset_path_len != 0;
    state.channels[0].set_clip(clip, 1.0, false, age);
    state.channels[0].spatial = false;
    state.channels[0].set_asset_path(path);
    drop(state);

    if replaced_voice {
        crate::debug_snapshot::record(
            crate::debug_snapshot::Category::Dialogue,
            crate::debug_snapshot::Code::DialogueLineEnd,
            0,
            0,
        );
    }
    crate::debug_snapshot::record(
        crate::debug_snapshot::Category::Audio,
        crate::debug_snapshot::Code::SoundStart,
        crate::debug_snapshot::hash32(path),
        0,
    );
    crate::debug_snapshot::record(
        crate::debug_snapshot::Category::Dialogue,
        crate::debug_snapshot::Code::DialogueLineStart,
        crate::debug_snapshot::hash32(path),
        (duration * 1000.0).max(0.0) as u32,
    );
}


/// Called by the feeder thread between grains; never waits for the decoder worker.
fn poll_voice_messages(
    shared: &Arc<Mutex<MixerState>>,
    ready: &Receiver<VoiceMessage>,
    latest_generation: &AtomicU32,
) {
    loop {
        match ready.try_recv() {
            Ok(VoiceMessage::Ready {
                generation,
                path,
                clip,
            }) => {
                if generation == latest_generation.load(Ordering::Acquire) {
                    install_voice_clip(shared, &path, clip);
                }
            }
            Ok(VoiceMessage::Failed { generation, path }) => {
                if generation == latest_generation.load(Ordering::Acquire) {
                    crate::debug_snapshot::record(
                        crate::debug_snapshot::Category::Audio,
                        crate::debug_snapshot::Code::SoundMissing,
                        crate::debug_snapshot::hash32(&path),
                        0,
                    );
                }
            }
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
        }
    }
}


impl Audio {
    /// Opens the MAIN port (48 kHz stereo) and starts the feeder thread.
    /// On non-Vita builds this returns a stub that accepts calls but produces
    /// no sound, so PC tests compile.
    pub fn start() -> (Audio, String) {
        let shared = Arc::new(Mutex::new(MixerState::new()));
        let music_readers: [mpsc::Sender<MusicCommand>; MUSIC_LAYERS] =
            std::array::from_fn(|_| spawn_music_reader());
        let (voice_reader, voice_ready) = spawn_voice_reader();
        let voice_generation = Arc::new(AtomicU32::new(0));

        #[cfg(target_os = "vita")]
        {
            let port = unsafe {
                vita::sceAudioOutOpenPort(
                    vita::PORT_TYPE_MAIN,
                    GRAIN_FRAMES as c_int,
                    OUT_RATE as c_int,
                    vita::MODE_STEREO,
                )
            };
            if port < 0 {
                return (
                    Audio {
                        shared,
                        music_readers,
                        voice_reader,
                        voice_generation,
                        ok: false,
                    },
                    format!("audio: open MAIN port failed {port:#x}"),
                );
            }
            let v = 32768; // c-088: port at 0 dB; loudness is set once, by the mix master
            let mut vols = [v, v];
            let rc = unsafe {
                vita::sceAudioOutSetVolume(port, vita::VOLUME_FLAGS, vols.as_mut_ptr())
            };
            let feeder_state = shared.clone();
            let feeder_generation = voice_generation.clone();
            std::thread::spawn(move || {
                let mut buf = [0i16; GRAIN_FRAMES * 2];
                loop {
                    poll_voice_messages(&feeder_state, &voice_ready, &feeder_generation);
                    {
                        let mut state = feeder_state.lock().unwrap();
                        mix_grain(&mut state, &mut buf);
                    }
                    // Blocks one grain -> paces the loop. Safe with the one buffer:
                    // the call does not return until the grain is consumed.
                    unsafe {
                        vita::sceAudioOutOutput(port, buf.as_ptr() as *const c_void);
                    }
                }
            });
            (
                Audio {
                    shared,
                    music_readers,
                    voice_reader,
                    voice_generation,
                    ok: true,
                },
                format!("audio: MAIN port {port} 48 kHz stereo, volume rc {rc}"),
            )
        }
        #[cfg(not(target_os = "vita"))]
        {
            drop(voice_ready);
            (
                Audio {
                    shared,
                    music_readers,
                    voice_reader,
                    voice_generation,
                    ok: false,
                },
                "audio: stub (not on Vita)".to_string(),
            )
        }
    }

    pub fn ok(&self) -> bool { self.ok }

    pub(crate) fn write_debug_snapshot(&self, out: &mut String) {
        let state = self.shared.lock().unwrap();
        let mut active_count = 0usize;
        for (index, channel) in state.channels.iter().enumerate() {
            if !channel.active { continue; }
            active_count += 1;
            let path = std::str::from_utf8(&channel.asset_path[..channel.asset_path_len as usize]).unwrap_or("<invalid-path>");
            let _ = writeln!(
                out,
                "sound channel={} path={:?} frame={} gain={} looping={} spatial={} pos={:?}",
                index, path, channel.pos >> 32, channel.gain, channel.looping, channel.spatial, channel.pos3d,
            );
        }
        let _ = writeln!(out, "playing_sounds={}", active_count);
    }

    /// Play a voice line on the dedicated voice channel. Returns duration (s).
    /// Ogg page metadata supplies the exact decoded duration immediately; Lewton
    /// performs the actual decode on the voice reader thread.
    pub fn play_voice(&self, path: &str) -> Option<f32> {
        let generation = self
            .voice_generation
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);

        if let Some(ogg_path) = ogg_path_for_voice(path) {
            if let Ok(ogg) = cells::read_file(std::path::Path::new(&ogg_path)) {
                if let Some((rate, frames)) = ogg_vorbis_info(&ogg) {
                    let duration = frames as f32 / rate as f32;
                    let replaced_voice = {
                        let mut state = self.shared.lock().unwrap();
                        let replaced = state.channels[0].asset_path_len != 0;
                        state.channels[0].stop();
                        replaced
                    };
                    if replaced_voice {
                        crate::debug_snapshot::record(
                            crate::debug_snapshot::Category::Dialogue,
                            crate::debug_snapshot::Code::DialogueLineEnd,
                            0,
                            0,
                        );
                    }

                    let command = VoiceCommand::Decode {
                        generation,
                        path: path.to_owned(),
                        ogg,
                        expected_rate: rate,
                        expected_frames: frames,
                    };
                    if self.voice_reader.send(command).is_ok() {
                        return Some(duration);
                    }
                }
            }
        }

        // Older bakes remain playable; this is also the fallback when the Ogg
        // header is malformed or the voice worker is no longer available.
        let Some(clip) = load_clip(path) else {
            crate::debug_snapshot::record(
                crate::debug_snapshot::Category::Audio,
                crate::debug_snapshot::Code::SoundMissing,
                crate::debug_snapshot::hash32(path),
                0,
            );
            return None;
        };
        let duration = clip.frames as f32 / clip.rate as f32;
        install_voice_clip(&self.shared, path, clip);
        Some(duration)
    }
    pub fn stop_voice(&self) {
        self.voice_generation.fetch_add(1, Ordering::AcqRel);
        let mut state = self.shared.lock().unwrap();
        let was_active = state.channels[0].asset_path_len != 0;
        state.channels[0].stop();
        drop(state);
        if was_active {
            crate::debug_snapshot::record(
                crate::debug_snapshot::Category::Dialogue,
                crate::debug_snapshot::Code::DialogueLineEnd,
                0,
                0,
            );
        }
    }
    /// Play a one-shot SFX. `pos = None` → 2D (no attenuation/pan).
    /// Returns the SFX slot (0..NUM_SFX) so the caller can stop it later.
    pub fn play_sfx(
        &self,
        path: &str,
        pos: Option<[f32; 3]>,
        min_dist: f32,
        max_dist: f32,
        priority: u8,
    ) -> Option<usize> {
        self.play_sfx_mode(path, pos, min_dist, max_dist, priority, false)
    }
    /// Play a looping placed emitter. The slot is stopped when its cell unloads.
    pub fn play_sfx_looping(
        &self,
        path: &str,
        pos: Option<[f32; 3]>,
        min_dist: f32,
        max_dist: f32,
        priority: u8,
    ) -> Option<usize> {
        self.play_sfx_mode(path, pos, min_dist, max_dist, priority, true)
    }
    fn play_sfx_mode(
        &self,
        path: &str,
        pos: Option<[f32; 3]>,
        min_dist: f32,
        max_dist: f32,
        priority: u8,
        looping: bool,
    ) -> Option<usize> {
        let Some(clip) = load_clip(path) else {
            crate::debug_snapshot::record(
                crate::debug_snapshot::Category::Audio,
                crate::debug_snapshot::Code::SoundMissing,
                crate::debug_snapshot::hash32(path),
                1,
            );
            return None;
        };
        let mut st = self.shared.lock().unwrap();
        let slot = st.alloc_sfx();
        let age = st.next_age();
        let ch = &mut st.channels[1 + slot];
        ch.set_clip(clip, 1.0, looping, age);
        ch.set_asset_path(path);
        ch.priority = priority;
        match pos {
            Some(p) => { ch.spatial = true; ch.pos3d = p; ch.min_dist = min_dist; ch.max_dist = max_dist; }
            None => { ch.spatial = false; }
        }
        drop(st);
        crate::debug_snapshot::record(
            crate::debug_snapshot::Category::Audio,
            crate::debug_snapshot::Code::SoundStart,
            crate::debug_snapshot::hash32(path),
            (1 + slot) as u32,
        );
        Some(slot)
    }
    pub fn stop_sfx(&self, slot: usize) {
        if slot >= NUM_SFX { return; }
        self.shared.lock().unwrap().channels[1 + slot].stop();
    }
    /// Current occupied SFX slots. One mutex acquisition lets the runtime reap
    /// completed one-shots without allocating or probing the six channels separately.
    pub fn sfx_active_mask(&self) -> u8 {
        let st = self.shared.lock().unwrap();
        let mut mask = 0u8;
        for slot in 0..NUM_SFX {
            if st.channels[1 + slot].active {
                mask |= 1u8 << slot;
            }
        }
        mask
    }
    /// Play the primary music stream on layer zero. VPC2 is stereo; VPC1 is
    /// accepted and upmixed to dual-mono by the mixer.
    pub fn play_music(&self, path: &str, looping: bool) -> bool {
        self.play_music_layer(0, path, looping, 1.0)
    }
    /// Play or replace one of the three location-music layers.
    pub fn play_music_layer(&self, layer: usize, path: &str, looping: bool, gain: f32) -> bool {
        if layer >= MUSIC_LAYERS { return false; }
        let (blocks_tx, blocks_rx) = mpsc::sync_channel(MUSIC_BLOCK_QUEUE);
        let mut st = self.shared.lock().unwrap();
        let age = st.next_age();
        let channel = MUSIC_FIRST_CHANNEL + layer;
        st.channels[channel].set_music(MusicStream::new(blocks_rx), gain.clamp(0.0, 1.0), looping, age);
        st.channels[channel].spatial = false;
        drop(st);
        self.music_readers[layer].send(MusicCommand::Play {
            path: path.to_owned(), looping, blocks: blocks_tx,
        }).is_ok()
    }
    /// Update the gain of an already-playing location-music layer.
    pub fn set_music_layer_gain(&self, layer: usize, gain: f32) {
        if layer >= MUSIC_LAYERS { return; }
        self.shared.lock().unwrap().channels[MUSIC_FIRST_CHANNEL + layer].gain = gain.clamp(0.0, 1.0);
    }
    pub fn stop_music_layer(&self, layer: usize) {
        if layer >= MUSIC_LAYERS { return; }
        self.shared.lock().unwrap().channels[MUSIC_FIRST_CHANNEL + layer].stop();
        let _ = self.music_readers[layer].send(MusicCommand::Stop);
    }
    pub fn stop_music(&self) {
        {
            let mut st = self.shared.lock().unwrap();
            for layer in 0..MUSIC_LAYERS {
                st.channels[MUSIC_FIRST_CHANNEL + layer].stop();
            }
        }
        for reader in &self.music_readers {
            let _ = reader.send(MusicCommand::Stop);
        }
    }

    /// Update the listener for the next grain.
    pub fn set_listener(&self, pos: [f32; 3], yaw: f32) {
        let mut st = self.shared.lock().unwrap();
        st.listener = Listener { pos, yaw };
    }

    /// Master volume 0..=1 (default 0.30).
    pub fn set_master(&self, v: f32) {
        self.shared.lock().unwrap().master = v.clamp(0.0, 1.0);
    }

    pub fn stop_all(&self) {
        self.voice_generation.fetch_add(1, Ordering::AcqRel);
        {
            let mut state = self.shared.lock().unwrap();
            for channel in state.channels.iter_mut() {
                channel.stop();
            }
        }
        for reader in &self.music_readers {
            let _ = reader.send(MusicCommand::Stop);
        }
    }
}

// ---------------------------------------------------------------------------
// Tests (PC only; no Vita calls)
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    const OGG_TEST_FIXTURE_B64: &str = concat!(
        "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",
        "2XRd2XZlV7dVWdZt0XV9XZVl4Tdl2fdlW9d9WbeVYXRd21dlWfdNWRZ+2ZaF3dV1X5hEUVU9VZVdUVVd13RdW1dd17Y11ZRd03Vt",
        "2VRdWVZlWfddV9Z1TVVl2ZRl2zZdV5ZVWfZ1V5Z1W3RdXTdlWfhVV9Z1V7eNY7ZtXxhdV/dNWdZ9VZZ1X9Z1YZh129c1VdV9U3Z9",
        "4XRlXdh93xhmXReOz3V9X5Vt4Vhl2fh14ReWW9eF33NdX1dt2RhW2TaG3feNYfZ941h12xhmWze6uk4YfmE4bt84qrYtdHVbWF7d",
        "NurGT7iN36ipqq+brmv8piz7uqzbwnD7vnJ8ruv7qiwbvyrbwm/runLsvk/5XNcXVlkWhtWWhWHWdWHZhWGp2royvLpvHK+tK8Pt",
        "C43fV4aqbRvLq9vCMPu28NvCbxy7sTMGAAAMOAAABJhQBgoNWREAxAkAWCTJ8yzLEkXLskRRNEVVFUVRVS1NM01N80xT0zzTNE1T",
        "dUXTVF1L00xT8zTT1DzNNE3VdFXTNGVTNE3XNVXTdkVVlWXVlWVZdV1dFk3TlUXVdGXTVF1ZdV1XVl1XliVNM03N80xT8zzTNFXT",
        "lU1TdV3L81RT80TT9URRVVVTVV1TVWVX8zxT9URPNT1RVFXTNWXVVFVZNlXTlk1TlWXTVW3ZVWVXll3Ztk1VlWVTNV3ZdF3Xdl3X",
        "dl3ZFXZJ00xT8zzT1DxPNU1TdV1TVV3Z8jzV9ERRVTVPNFVVVV3XNFVXtjzPVD1RVFVN1FTTdF1ZVlVTVkXVtGVVVXXZNFVZdmXZ",
        "tl3VdWVTVV3ZVF1ZNlVTdl1XtrmyKqueacqyqaq2bKqq7Mq2beuu6+q2qJqya5qqbKuqqruya+u+LMu2LKqq65quKsumqsq2LMu6",
        "Lsu2sKuua9um6sq6K8t0WbVd3/Ztuuq6tq/Krq+7smzrru3qsm7bvu+ZpiybqinbpqrKsiy7tm3Lsi+Mpunapqvasqm6su26rq7L",
        "smzbomnKsqm6rm2qpizLsmz7sizbturKuuzasu27rizbsm0Lu+wKs6+6sq27sm0Lq6vatuzbPltXdVUAAMCAAwBAgAlloNCQlQBA",
        "FAAAYAxjjEFolHLOOQiNUs45ByFzDkIIqWTOQQihpMw5CKWklDkHoZSUQgilpNRaCKGUlForAACgwAEAIMAGTYnFAQoNWQkApAIA",
        "GBxH00zTdWXZGBbLEkVVlWXbNobFskRRVWXZtoVjE0VVlWXb1nU0UVRVWbZt3VeOU1Vl2bZ9XTgyVVWWbVvXfSNVlm1b14WhkirL",
        "tm3rvlFJtm1dN4bjqCTbtu77vnEs8YWhsCyV8JVfOCqBAADwBAcAoAIbVkc4KRoLLDRkJQCQAQAAGKSUUUopo5RSSinGlFKMCQAA",
        "GHAAAAgwoQwUGrIiAIgCAACcc84555xzzjnnnHPOOeecc8455xhjjDHGGGOMMcYYY4wxxhhjjDHGGGOMMcYYY4wxxgQA7EQ4AOxE",
        "WAiFhqwEAMIBAACEFIKSUimllBI556SUUkoppZTIQQillFJKKaVE0kkppZRSSimlcVBKKaWUUkopoZRSSimllFJKCaWUUkoppZRS",
        "SimllFJKKaWUUkoppZRSSimllFJKKaWUUkoppZRSSimllFJKKaWUUkoppZRSSimllFJKKaWUUkoppZRSSimllFJKKaWUUkoppZRS",
        "SgEAJg8OAFAJNs6wknRWOBpcaMhKACA3AABQijnGJJSQSkglhBBK5RiEzkkJKbVWQgqthAo6aJ2jkFJLrZWUSkmZhBBCKKGEUlop",
        "JbVSMgihhFBKCCGlUkoJoWVQQgollJRSSS20VErJIIRQWgmpldRaCiWVlEEpqYSSUiqttZRKSq2D0lIprbXWSkohlZZSB6WkllIp",
        "pbUWSmuttU5SKS2k1lJrrZVWSimdpZRKSa21llprKaVWQimttNJaKSW11lJrLZXUWkutpdZSa62l1kopJaWWWmuttZZaKim1lEIp",
        "pZWSQmqppdZKKi2E0FJJpZVWWmsppZRKKCWVlFoqqbWWUmilhdJKSSWllkoqKaXUUiqhlBJSKqGV1FJrqaWWSiottdRSK6mUlkpK",
        "qRQAAHTgAAAQYESlhdhpxpVH4IhChgkoAAAQBAAYiJCZQKAACgxkAMABQoIUAFBYYChd6IIQIkgXQRYPXDhx44kbTujQBgAYiJCZ",
        "AKEYIiRkA8AERYV0ALC4wChd6IIQIkgXQRYPXDhx44kbTujQAgEAAAAAwAEAHwAABwYQEdFchsYGR4fHB0iICAAAAAAAAAAAAAAA",
        "gE9nZ1MABLAEAAAAAAAAxomELgIAAADcPA8OBBkUHTUyWe7o1QGUR+AIQP8sAQAARN7tzbrcmykASl/JngaAgQQ4Auj1LwAAAIA5",
        "CwBCX+7SYYZCuRz5RwDrnzuAAEDTzJpk/T0BMLivAw5Jbe/bTwU0cAywvloalAQDLK5+3uz+j3UJLbjcrtl+76K3StGbLD/e4nmz",
        "Js2aQLvyChMA",
    );
    
    fn decode_base64_fixture(input: &str) -> Vec<u8> {
        let mut output = Vec::with_capacity(input.len() * 3 / 4);
        let mut accumulator = 0u32;
        let mut bits = 0u8;
        for byte in input.bytes() {
            let value = match byte {
                b'A'..=b'Z' => byte - b'A',
                b'a'..=b'z' => byte - b'a' + 26,
                b'0'..=b'9' => byte - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' => break,
                _ => continue,
            };
            accumulator = (accumulator << 6) | value as u32;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                output.push((accumulator >> bits) as u8);
                accumulator &= (1u32 << bits) - 1;
            }
        }
        output
    }

    fn clip_mono(samples: &[i16], rate: u32) -> Clip {
        Clip::new(samples.to_vec(), samples.len(), rate, false).unwrap()
    }

    #[test]
    fn music_reader_streams_64k_blocks_and_wraps_for_looping() {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

        let path = std::env::temp_dir().join(format!(
            "fnv-vita-music-{}-{}.vpc",
            std::process::id(), NEXT_FILE.fetch_add(1, Ordering::Relaxed),
        ));
        let frames = MUSIC_BLOCK_BYTES / 2 + 3; // mono: one full block plus three frames
        let mut bytes = Vec::with_capacity(12 + frames * 2);
        bytes.extend_from_slice(b"VPC1");
        bytes.extend_from_slice(&24_000u32.to_le_bytes());
        bytes.extend_from_slice(&(frames as u32).to_le_bytes());
        for frame in 0..frames {
            bytes.extend_from_slice(&(frame as i16).to_le_bytes());
        }
        std::fs::write(&path, bytes).unwrap();

        let (tx, rx) = mpsc::sync_channel(MUSIC_BLOCK_QUEUE);
        let path_text = path.to_string_lossy().into_owned();
        let reader = std::thread::spawn(move || stream_music_file(&path_text, true, tx));

        match rx.recv().unwrap() {
            MusicMessage::Ready { rate, frames: got, stereo } => {
                assert_eq!(rate, 24_000);
                assert_eq!(got, frames);
                assert!(!stereo);
            }
            _ => panic!("expected stream header"),
        }
        let first = match rx.recv().unwrap() {
            MusicMessage::Block(block) => block,
            _ => panic!("expected first data block"),
        };
        assert_eq!(first.first_frame, 0);
        assert_eq!(first.frames, MUSIC_BLOCK_BYTES / 2);
        assert_eq!(i16::from_le_bytes([first.bytes[0], first.bytes[1]]), 0);
        let tail = match rx.recv().unwrap() {
            MusicMessage::Block(block) => block,
            _ => panic!("expected tail block"),
        };
        assert_eq!(tail.first_frame, MUSIC_BLOCK_BYTES / 2);
        assert_eq!(tail.frames, 3);
        assert_eq!(i16::from_le_bytes([tail.bytes[4], tail.bytes[5]]), (frames - 1) as i16);
        let wrapped = match rx.recv().unwrap() {
            MusicMessage::Block(block) => block,
            _ => panic!("expected wrapped block"),
        };
        assert_eq!(wrapped.first_frame, 0);
        assert_eq!(wrapped.frames, MUSIC_BLOCK_BYTES / 2);
        assert_eq!(i16::from_le_bytes([wrapped.bytes[0], wrapped.bytes[1]]), 0);

        drop(rx); // cancels the reader while it is producing the next loop block
        reader.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }

    fn state_with(ch: usize, clip: Clip) -> MixerState {
        let mut s = MixerState::new();
        s.master = 1.0;
        s.channels[ch].set_clip(clip, 1.0, false, 0);
        s.channels[ch].spatial = false;
        s
    }

    #[test]
    fn step_identity_at_48k() {
        let c = clip_mono(&[0; 8], 48_000);
        assert_eq!(c.step_q32(), 1u64 << 32);
    }

    #[test]
    fn step_24k_is_half() {
        let c = clip_mono(&[0; 8], 24_000);
        assert_eq!(c.step_q32(), 1u64 << 31);
    }

    #[test]
    fn step_44100_is_about_0_91875() {
        let c = clip_mono(&[0; 8], 44_100);
        let expected = ((44_100u64 << 32) / 48_000) as u64;
        assert_eq!(c.step_q32(), expected);
    }

    #[test]
    fn identity_mix_48k() {
        let mut pcm = vec![0i16; 1024];
        for s in pcm.iter_mut() { *s = 100; }
        let mut st = state_with(0, clip_mono(&pcm, 48_000));
        let mut out = [0i16; GRAIN_FRAMES * 2];
        mix_grain(&mut st, &mut out);
        assert!(out.iter().all(|&v| v == 100));
        assert!(st.channels[0].active); // still has frames left? exactly 1024 consumed → pos = 1024<<32
    }

    #[test]
    fn resample_24k_linear_interpolation() {
        // 24 kHz source, samples [0, 1000, 0, -1000]; step 0.5.
        let c = clip_mono(&[0, 1000, 0, -1000], 24_000);
        let mut st = state_with(0, c);
        let mut out = [0i16; GRAIN_FRAMES * 2];
        mix_grain(&mut st, &mut out);
        // Output positions 0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5 (then clip ends).
        let got: Vec<i16> = out[..8].iter().step_by(2).copied().collect(); // left channel
        assert_eq!(got, vec![0, 500, 1000, 500, 0, -500, -1000, -500]);
        assert!(!st.channels[0].active);
    }

    #[test]
    fn attenuation_within_min_is_one() {
        let l = Listener::at_origin();
        let (gl, gr) = spatial_gains(&l, [1.0, 0.0, 0.0], 2.0, 50.0);
        let a = (gl * gl + gr * gr).sqrt(); // equal-power vector length = atten
        assert!((a - 1.0).abs() < 1e-5);
    }

    #[test]
    fn attenuation_beyond_max_is_zero() {
        let l = Listener::at_origin();
        let (gl, gr) = spatial_gains(&l, [100.0, 0.0, 0.0], 2.0, 50.0);
        assert_eq!((gl, gr), (0.0, 0.0));
    }

    #[test]
    fn attenuation_linear_midpoint() {
        let l = Listener::at_origin();
        // dist 26, min 2, max 50 → (50-26)/(50-2) = 0.5
        let (gl, gr) = spatial_gains(&l, [26.0, 0.0, 0.0], 2.0, 50.0);
        let a = (gl * gl + gr * gr).sqrt();
        assert!((a - 0.5).abs() < 1e-4);
    }

    #[test]
    fn pan_center_is_equal_power() {
        let l = Listener::at_origin(); // yaw 0, forward +Y
        let (gl, gr) = spatial_gains(&l, [0.0, 10.0, 0.0], 1.0, 100.0);
        // atten = (100-10)/(100-1) = 90/99
        let atten = 90.0 / 99.0;
        assert!((gl - atten * 0.70710678).abs() < 1e-4);
        assert!((gr - atten * 0.70710678).abs() < 1e-4);
    }

    #[test]
    fn pan_full_left() {
        let l = Listener::at_origin();
        let (gl, gr) = spatial_gains(&l, [-10.0, 0.0, 0.0], 1.0, 100.0);
        let atten = 90.0 / 99.0;
        assert!((gl - atten).abs() < 1e-4);
        assert!(gr < 1e-4);
    }

    #[test]
    fn mix_two_channels_sums_and_clamps() {
        let c1 = clip_mono(&[20_000i16; 1024], 48_000);
        let c2 = clip_mono(&[20_000i16; 1024], 48_000);
        let mut st = MixerState::new();
        st.master = 1.0;
        st.channels[0].set_clip(c1, 1.0, false, 0);
        st.channels[1].set_clip(c2, 1.0, false, 0);
        let mut out = [0i16; GRAIN_FRAMES * 2];
        mix_grain(&mut st, &mut out);
        assert!(out.iter().all(|&v| v == 32767));
    }

    #[test]
    fn looping_wraps_without_panic() {
        let c = clip_mono(&[100, 200, 300, 400], 48_000);
        let mut st = MixerState::new();
        st.master = 1.0;
        st.channels[0].set_clip(c, 1.0, true, 0);
        let mut out = [0i16; GRAIN_FRAMES * 2];
        mix_grain(&mut st, &mut out);
        assert!(st.channels[0].active);
        // 1024 output frames over a 4-frame loop: frame 1024 maps back to 0.
        assert_eq!(out[0], 100);
        assert_eq!(out[2], 200);
        assert_eq!(out[4], 300);
        assert_eq!(out[6], 400);
        assert_eq!(out[8], 100); // wrapped
    }

    #[test]
    fn parse_vpc1() {
        let mut b = Vec::new();
        b.extend_from_slice(b"VPC1");
        b.extend_from_slice(&24_000u32.to_le_bytes());
        b.extend_from_slice(&4u32.to_le_bytes());
        for s in [1i16, -1, 100, -100] { b.extend_from_slice(&s.to_le_bytes()); }
        let c = parse_clip(&b).unwrap();
        assert_eq!(c.rate, 24_000);
        assert_eq!(c.frames, 4);
        assert!(!c.stereo);
        assert_eq!(c.pcm, vec![1, -1, 100, -100]);
    }

    #[test]
    fn parse_vpc2_stereo() {
        let mut b = Vec::new();
        b.extend_from_slice(b"VPC2");
        b.extend_from_slice(&48_000u32.to_le_bytes());
        b.extend_from_slice(&2u32.to_le_bytes());
        for s in [10i16, 20, 30, 40] { b.extend_from_slice(&s.to_le_bytes()); }
        let c = parse_clip(&b).unwrap();
        assert!(c.stereo);
        assert_eq!(c.frames, 2);
        assert_eq!(c.pcm, vec![10, 20, 30, 40]);
    }

    #[test]
    fn parse_rejects_truncated() {
        let mut b = Vec::new();
        b.extend_from_slice(b"VPC1");
        b.extend_from_slice(&48_000u32.to_le_bytes());
        b.extend_from_slice(&100u32.to_le_bytes());
        b.extend_from_slice(&[0u8; 10]); // far too short
        assert!(parse_clip(&b).is_none());
    }

        #[test]
        fn lewton_ogg_fixture_decodes_to_the_exact_granule_sample_count() {
            let ogg = decode_base64_fixture(OGG_TEST_FIXTURE_B64);
            assert!(ogg.starts_with(b"OggS"));
            assert_eq!(ogg_vorbis_info(&ogg), Some((24_000, 1_200)));
    
            let clip = decode_ogg_clip(&ogg).expect("the embedded Vorbis fixture must decode");
            assert_eq!(clip.rate, 24_000);
            assert_eq!(clip.frames, 1_200);
            assert_eq!(clip.pcm.len(), 1_200);
            assert!(!clip.stereo);
        }
    
}
