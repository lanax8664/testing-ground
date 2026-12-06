//! New Vitas sound: the game's sound files decoded (Ogg Vorbis voices, WAV effects, MP3
//! music; symphonia) and mixed into one 48 kHz stereo stream. The Vita app feeds the mix to
//! `sceAudioOut` from a thread of its own; the PC tools write it to a WAV file.
//!
//! Short sounds are decoded whole ([`Sound`]) and played as clips; music is decoded as it
//! plays ([`Mixer::play_stream`]). Every playing sound has a gain and a pan that the game
//! may change each frame (3D sounds: [`spatial`]); changes are ramped over one mix call so
//! they do not click.

use std::io::Cursor;
use std::sync::{Arc, Mutex};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, FormatReader};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

/// A stream opened outside the mixer ([`Mixer::prepare_stream`]).
pub struct Prepared(Box<Stream>);

/// Output rate (the Vita's main audio port runs at 48 kHz only).
pub const RATE: u32 = 48_000;

/// A decoded sound: interleaved 16-bit samples.
pub struct Sound {
    pub rate: u32,
    pub channels: u16,
    pub data: Vec<i16>,
}

impl Sound {
    pub fn frames(&self) -> usize {
        self.data.len() / self.channels.max(1) as usize
    }

    pub fn seconds(&self) -> f32 {
        self.frames() as f32 / self.rate.max(1) as f32
    }
}

struct Reader {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track: u32,
    rate: u32,
    channels: u16,
}

fn open(bytes: Arc<[u8]>, ext: &str) -> Result<Reader, String> {
    let mss = MediaSourceStream::new(Box::new(Cursor::new(ArcBytes(bytes))), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(ext);
    let probed = symphonia::default::get_probe().format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default()).map_err(|e| e.to_string())?;
    let format = probed.format;
    let track = format.default_track().ok_or("no audio track")?;
    let decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).map_err(|e| e.to_string())?;
    let rate = track.codec_params.sample_rate.ok_or("no sample rate")?;
    let channels = track.codec_params.channels.map_or(1, |c| c.count()) as u16;
    Ok(Reader { track: track.id, format, decoder, rate, channels })
}

impl Reader {
    /// The next decoded packet's samples (interleaved), None at the end.
    fn next(&mut self, out: &mut Vec<i16>) -> Option<()> {
        loop {
            let packet = match self.format.next_packet() {
                Ok(p) => p,
                Err(_) => return None,
            };
            if packet.track_id() != self.track {
                continue;
            }
            match self.decoder.decode(&packet) {
                Ok(buf) => {
                    let mut sb = SampleBuffer::<i16>::new(buf.capacity() as u64, *buf.spec());
                    sb.copy_interleaved_ref(buf);
                    out.extend_from_slice(sb.samples());
                    return Some(());
                }
                Err(Error::DecodeError(_)) => continue,
                Err(_) => return None,
            }
        }
    }
}

/// `Arc<[u8]>` as a byte slice for a `Cursor` (symphonia wants `AsRef<[u8]> + Send + Sync`).
struct ArcBytes(Arc<[u8]>);

impl AsRef<[u8]> for ArcBytes {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// A sound file's length in seconds, from its packets' lengths (nothing decoded).
pub fn duration(bytes: Arc<[u8]>, ext: &str) -> Option<f32> {
    let mut r = open(bytes, ext).ok()?;
    let mut frames = 0u64;
    while let Ok(p) = r.format.next_packet() {
        if p.track_id() == r.track {
            frames += p.dur;
        }
    }
    (r.rate > 0 && frames > 0).then(|| frames as f32 / r.rate as f32)
}

/// Decodes a whole sound file; `ext` (`ogg`, `wav`, `mp3`) is a hint for the format.
pub fn decode(bytes: Vec<u8>, ext: &str) -> Result<Sound, String> {
    let mut r = open(bytes.into(), ext)?;
    let mut data = Vec::new();
    while r.next(&mut data).is_some() {}
    if data.is_empty() {
        return Err("no samples".into());
    }
    Ok(Sound { rate: r.rate, channels: r.channels, data })
}

/// A sound decoded as it plays (music): a window of decoded samples ahead of the play point.
struct Stream {
    bytes: Arc<[u8]>,
    ext: String,
    reader: Reader,
    buf: Vec<i16>,
    /// Frames of `buf` already played (the rest is ahead).
    start: usize,
}

impl Stream {
    /// Makes sure `need` frames are ahead (fewer at the end of the file).
    fn fill(&mut self, need: usize, looping: bool) {
        let ch = self.reader.channels.max(1) as usize;
        if self.start > 0 {
            self.buf.drain(..self.start * ch);
            self.start = 0;
        }
        while self.buf.len() / ch < need {
            if self.reader.next(&mut self.buf).is_none() && !self.restart(looping) {
                return;
            }
        }
    }

    /// Back to the start of the file when looping; false at the end otherwise.
    fn restart(&mut self, looping: bool) -> bool {
        if !looping {
            return false;
        }
        match open(self.bytes.clone(), &self.ext) {
            Ok(r) if r.channels == self.reader.channels => {
                self.reader = r;
                true
            }
            _ => false,
        }
    }

    /// Moves `n` frames on without decoding them, where it can (a silent stream keeping its
    /// place, music layers being stems of one length): whole packets are passed over by
    /// their length, the one the new place falls in is decoded after a decoder reset (its
    /// first frames may be off; the stream is silent while skipping). False at the end.
    fn skip(&mut self, mut n: usize, looping: bool) -> bool {
        let ch = self.reader.channels.max(1) as usize;
        let ahead = self.buf.len() / ch - self.start;
        if ahead >= n {
            self.start += n;
            return true;
        }
        n -= ahead;
        self.buf.clear();
        self.start = 0;
        let mut reset = true;
        loop {
            let packet = match self.reader.format.next_packet() {
                Ok(p) => p,
                Err(_) => {
                    if !self.restart(looping) {
                        return false;
                    }
                    reset = false; // a fresh decoder
                    continue;
                }
            };
            if packet.track_id() != self.reader.track {
                continue;
            }
            let dur = packet.dur as usize;
            if dur > n || dur == 0 {
                if reset {
                    self.reader.decoder.reset();
                }
                if let Ok(buf) = self.reader.decoder.decode(&packet) {
                    let mut sb = SampleBuffer::<i16>::new(buf.capacity() as u64, *buf.spec());
                    sb.copy_interleaved_ref(buf);
                    self.buf.extend_from_slice(sb.samples());
                }
                self.start = n.min(self.buf.len() / ch);
                return true;
            }
            n -= dur;
        }
    }
}

enum Body {
    Clip(Arc<Sound>),
    Stream(Box<Stream>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Volume {
    Master,
    Effects,
    Footsteps,
    Voice,
    Music,
    Radio,
}

impl Volume {
    pub const ALL: [Self; 6] = [Self::Master, Self::Effects, Self::Footsteps, Self::Voice, Self::Music, Self::Radio];
}

struct Playing {
    id: u32,
    volume: Volume,
    body: Body,
    /// Position in source frames (fractional: resampling).
    pos: f64,
    looping: bool,
    /// Left and right gain wanted, and those of the last mix (ramped between).
    target: [f32; 2],
    current: [f32; 2],
}

/// The sounds playing and their mix.
pub struct Mixer {
    playing: Vec<Playing>,
    next_id: u32,
    volumes: [f32; Volume::ALL.len()],
    /// Scratch for one mix call (f32 stereo).
    acc: Vec<f32>,
    /// The world's time rate (1 normal): the world's sounds play that much slower and
    /// lower, as the original's slow motion (the death camera's time ×0.5); music and the
    /// radio keep theirs.
    speed: f32,
}

impl Default for Mixer {
    fn default() -> Self {
        Self { playing: Vec::new(), next_id: 1, volumes: [1.0; Volume::ALL.len()], acc: Vec::new(), speed: 1.0 }
    }
}

/// A mixer shared between the game (which starts and moves sounds) and the output thread.
pub type Shared = Arc<Mutex<Mixer>>;

/// Gain of each side for a pan in -1 (left) .. 1 (right), constant power.
fn sides(gain: f32, pan: f32) -> [f32; 2] {
    let a = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    [gain * a.cos(), gain * a.sin()]
}

impl Mixer {
    pub fn new() -> Mixer {
        Self::default()
    }

    pub fn shared() -> Shared {
        Arc::new(Mutex::new(Mixer::new()))
    }

    /// The world's time rate for its sounds ([`Mixer::speed`]), 0.1 to 1.
    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed.clamp(0.1, 1.0);
    }

    pub fn set_volume(&mut self, volume: Volume, gain: f32) {
        self.volumes[volume as usize] = gain.clamp(0.0, 1.0);
    }

    fn add(&mut self, body: Body, gain: f32, pan: f32, looping: bool, volume: Volume) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        let s = sides(gain, pan);
        let volume_gain = self.volumes[Volume::Master as usize] * self.volumes[volume as usize];
        self.playing.push(Playing { id, volume, body, pos: 0.0, looping, target: s, current: s.map(|x| x * volume_gain) });
        id
    }

    /// Starts a decoded sound; returns its id.
    pub fn play(&mut self, sound: Arc<Sound>, gain: f32, pan: f32, looping: bool) -> u32 {
        self.play_on(sound, gain, pan, looping, Volume::Effects)
    }

    pub fn play_on(&mut self, sound: Arc<Sound>, gain: f32, pan: f32, looping: bool, volume: Volume) -> u32 {
        self.add(Body::Clip(sound), gain, pan, looping, volume)
    }

    /// Opens a stream (and passes `seconds` into it) without the mixer: the work that held the
    /// mixer's lock for 50-160 ms on the Vita, the audio thread waiting (observed 2026-11-28:
    /// a late buffer on each battle music start and radio tune). [`Mixer::add_prepared`]
    /// then starts it at once.
    pub fn prepare_stream(bytes: Arc<[u8]>, ext: &str, seconds: f32) -> Result<Prepared, String> {
        let reader = open(bytes.clone(), ext)?;
        let frames = (seconds.max(0.0) * reader.rate as f32) as usize;
        let mut st = Stream { bytes, ext: ext.to_string(), reader, buf: Vec::new(), start: 0 };
        if frames > 0 && !st.skip(frames, false) {
            return Err("past the end".into());
        }
        Ok(Prepared(Box::new(st)))
    }

    /// Starts a stream made by [`Mixer::prepare_stream`]; returns its id.
    pub fn add_prepared(&mut self, p: Prepared, gain: f32, looping: bool, volume: Volume) -> u32 {
        self.add(Body::Stream(p.0), gain, 0.0, looping, volume)
    }

    /// Starts a sound decoded as it plays (music); `ext` as for [`decode`].
    pub fn play_stream(&mut self, bytes: Arc<[u8]>, ext: &str, gain: f32, looping: bool) -> Result<u32, String> {
        let reader = open(bytes.clone(), ext)?;
        Ok(self.add(Body::Stream(Box::new(Stream { bytes, ext: ext.to_string(), reader, buf: Vec::new(), start: 0 })), gain, 0.0, looping, Volume::Effects))
    }

    /// Starts a stream `seconds` into the file (tuning in to a radio station mid-song): the
    /// packets before are passed over by their length, not decoded.
    pub fn play_stream_from(&mut self, bytes: Arc<[u8]>, ext: &str, gain: f32, seconds: f32) -> Result<u32, String> {
        let reader = open(bytes.clone(), ext)?;
        let frames = (seconds.max(0.0) * reader.rate as f32) as usize;
        let mut st = Stream { bytes, ext: ext.to_string(), reader, buf: Vec::new(), start: 0 };
        if frames > 0 && !st.skip(frames, false) {
            return Err("past the end".into());
        }
        Ok(self.add(Body::Stream(Box::new(st)), gain, 0.0, false, Volume::Effects))
    }

    /// Changes a playing sound's gain and pan (ramped over the next mix).
    pub fn set(&mut self, id: u32, gain: f32, pan: f32) {
        if let Some(p) = self.playing.iter_mut().find(|p| p.id == id) {
            p.target = sides(gain, pan);
        }
    }

    pub fn stop(&mut self, id: u32) {
        self.playing.retain(|p| p.id != id);
    }

    pub fn is_playing(&self, id: u32) -> bool {
        self.playing.iter().any(|p| p.id == id)
    }

    pub fn count(&self) -> usize {
        self.playing.len()
    }

    /// Mixes the next `out.len() / 2` frames (interleaved stereo at [`RATE`]).
    pub fn mix(&mut self, out: &mut [i16]) {
        let frames = out.len() / 2;
        self.acc.clear();
        self.acc.resize(frames * 2, 0.0);
        let acc = &mut self.acc;
        let volumes = self.volumes;
        let speed = self.speed as f64;
        self.playing.retain_mut(|p| {
            let (rate, channels) = match &p.body {
                Body::Clip(s) => (s.rate, s.channels as usize),
                Body::Stream(s) => (s.reader.rate, s.reader.channels as usize),
            };
            let slowed = !matches!(p.volume, Volume::Music | Volume::Radio);
            let step = rate as f64 / RATE as f64 * if slowed { speed } else { 1.0 };
            // The source frames this call reads: from the play point to past the last.
            let need = (p.pos + step * frames as f64).ceil() as usize + 2;
            let clip = matches!(p.body, Body::Clip(_));
            let volume = volumes[Volume::Master as usize] * volumes[p.volume as usize];
            let (g0, g1) = (p.current, p.target.map(|x| x * volume));
            // A silent stream keeps its place without being decoded.
            if let (Body::Stream(s), true) = (&mut p.body, g0 == [0.0; 2] && g1 == [0.0; 2]) {
                let to = p.pos + step * frames as f64;
                let n = to.floor() as usize;
                p.pos = to - n as f64;
                let alive = s.skip(n, p.looping);
                let ch = s.reader.channels.max(1) as usize;
                let played = s.start.min(s.buf.len() / ch);
                s.buf.drain(..played * ch);
                s.start = 0;
                return alive;
            }
            let alive_after;
            let data: &[i16] = match &mut p.body {
                Body::Clip(s) => &s.data,
                Body::Stream(s) => {
                    let skip = p.pos.floor() as usize;
                    s.start = skip;
                    p.pos -= skip as f64;
                    s.fill(need - skip, p.looping);
                    &s.buf
                }
            };
            let total = data.len() / channels.max(1);
            if total == 0 {
                return false;
            }
            let mut pos = p.pos;
            let mut ended = false;
            for f in 0..frames {
                let mut i = pos.floor() as usize;
                if i >= total {
                    if clip && p.looping {
                        pos -= total as f64;
                        i = pos.floor() as usize;
                    } else {
                        ended = true;
                        break;
                    }
                }
                let frac = (pos - i as f64) as f32;
                let j = if i + 1 < total { i + 1 } else if clip && p.looping { 0 } else { i };
                let t = f as f32 / frames as f32;
                let gl = g0[0] + (g1[0] - g0[0]) * t;
                let gr = g0[1] + (g1[1] - g0[1]) * t;
                let sample = |c: usize| {
                    let a = data[i * channels + c] as f32;
                    let b = data[j * channels + c] as f32;
                    a + (b - a) * frac
                };
                let (l, r) = if channels >= 2 { (sample(0), sample(1)) } else { let m = sample(0); (m, m) };
                acc[f * 2] += l * gl;
                acc[f * 2 + 1] += r * gr;
                pos += step;
            }
            p.pos = pos;
            p.current = g1;
            alive_after = !ended;
            alive_after
        });
        for (o, a) in out.iter_mut().zip(self.acc.iter()) {
            // Soft knee above 3/4 of full scale, so sounds that pile up do not clip: past it
            // the level bends smoothly toward full scale and never reaches it (a hard clip
            // is heard as crackling).
            let x = *a;
            let knee = 24_576.0;
            let room = 32_767.0 - knee;
            let y = if x.abs() <= knee { x } else { x.signum() * (knee + room * ((x.abs() - knee) / room).tanh()) };
            *o = y.clamp(-32768.0, 32767.0) as i16;
        }
    }
}

/// Gain and pan of a sound at `at` heard from `ear` facing `forward` (z up): full volume
/// within `min` units, falling linearly to silence at `max` [hypothesis: a stand-in for the
/// game's attenuation curve].
pub fn spatial(ear: glam::Vec3, forward: glam::Vec3, at: glam::Vec3, min: f32, max: f32) -> (f32, f32) {
    let to = at - ear;
    let d = to.length();
    let gain = if d <= min { 1.0 } else if d >= max { 0.0 } else { 1.0 - (d - min) / (max - min) };
    let right = glam::Vec3::new(forward.y, -forward.x, 0.0).normalize_or_zero();
    let pan = if d > 1.0 { (to / d).dot(right) * 0.8 } else { 0.0 };
    (gain * gain, pan)
}

/// A WAV file (16-bit stereo at [`RATE`]) of interleaved samples, for the PC tests.
pub fn wav_bytes(samples: &[i16]) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + data_len as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&RATE.to_le_bytes());
    v.extend_from_slice(&(RATE * 4).to_le_bytes());
    v.extend_from_slice(&4u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, seconds: f32) -> Sound {
        let n = (rate as f32 * seconds) as usize;
        Sound { rate, channels: 1, data: (0..n).map(|i| ((i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 10000.0) as i16).collect() }
    }

    #[test]
    fn volume_changes_apply_to_a_playing_channel_and_master() {
        let sound = Arc::new(tone(RATE, 0.5));
        let mut mixer = Mixer::new();
        mixer.set_volume(Volume::Music, 0.0);
        let id = mixer.play_on(sound.clone(), 1.0, 0.0, true, Volume::Music);
        let mut buffer = [0; 512];
        mixer.mix(&mut buffer);
        assert!(buffer.iter().all(|&sample| sample == 0));

        mixer.play(sound, 0.25, 0.0, false);
        mixer.mix(&mut buffer);
        assert!(buffer.iter().any(|&sample| sample != 0), "effects remain audible");
        mixer.set_volume(Volume::Master, 0.0);
        mixer.set_volume(Volume::Music, 1.0);
        mixer.mix(&mut buffer);
        mixer.mix(&mut buffer);
        assert!(buffer.iter().all(|&sample| sample == 0));
        mixer.set_volume(Volume::Master, 1.0);
        mixer.set_volume(Volume::Effects, 0.0);
        mixer.mix(&mut buffer);
        assert!(buffer.iter().any(|&sample| sample != 0));
        assert!(mixer.is_playing(id));
    }

    #[test]
    fn clips_resample_end_and_pan() {
        let mut m = Mixer::new();
        // 0.5 s at 22,050 Hz: 24,000 output frames.
        let id = m.play(Arc::new(tone(22_050, 0.5)), 1.0, -1.0, false);
        let mut out = vec![0i16; 2 * 1000];
        let mut frames = 0;
        let mut right_energy = 0i64;
        while m.is_playing(id) && frames < 100_000 {
            m.mix(&mut out);
            right_energy += out.chunks(2).map(|f| (f[1] as i64).abs()).sum::<i64>();
            frames += 1000;
        }
        assert!((24_000..=25_000).contains(&frames), "{frames}");
        assert!(right_energy < 1000, "panned hard left, right side silent: {right_energy}");
    }

    #[test]
    fn a_silent_stream_keeps_its_place() {
        // 4 s of a slow ramp at 44.1 kHz mono as a WAV stream.
        let n = 44_100 * 4;
        let mono: Vec<i16> = (0..n).map(|i| ((i % 20_000) as i32 - 10_000) as i16).collect();
        let stereo: Vec<i16> = mono.iter().flat_map(|&s| [s, s]).collect();
        let bytes: Arc<[u8]> = wav_bytes(&stereo).into();
        let (mut heard, mut muted) = (Mixer::new(), Mixer::new());
        let a = heard.play_stream(bytes.clone(), "wav", 1.0, true).unwrap();
        let b = muted.play_stream(bytes, "wav", 0.0, true).unwrap();
        let (mut x, mut y) = (vec![0i16; 2000], vec![0i16; 2000]);
        for _ in 0..150 {
            heard.mix(&mut x);
            muted.mix(&mut y);
        }
        assert!(y.iter().all(|&s| s == 0));
        heard.set(a, 1.0, 0.0);
        muted.set(b, 1.0, 0.0);
        heard.mix(&mut x); // the unmuted one ramps up during this call
        muted.mix(&mut y);
        heard.mix(&mut x);
        muted.mix(&mut y);
        assert_eq!(x, y, "the stream that was silent plays from the same place");
    }

    #[test]
    fn a_stream_starts_part_way_in() {
        // Two seconds of a 1 kHz-ish square wave at 48 kHz.
        let samples: Vec<i16> = (0..96_000).map(|i| if (i / 24) % 2 == 0 { 8000 } else { -8000 }).collect();
        let stereo: Vec<i16> = samples.iter().flat_map(|&v| [v, v]).collect();
        let bytes: Arc<[u8]> = wav_bytes(&stereo).into();
        assert!((duration(bytes.clone(), "wav").unwrap() - 2.0).abs() < 0.01);
        let mut m = Mixer::new();
        let id = m.play_stream_from(bytes.clone(), "wav", 1.0, 1.5).unwrap();
        let mut buf = vec![0i16; 2 * 4800];
        let mut mixed = 0;
        while m.is_playing(id) && mixed < 40 {
            m.mix(&mut buf);
            mixed += 1;
        }
        // Half a second left: about five 0.1 s buffers.
        assert!((4..=7).contains(&mixed), "{mixed}");
        assert!(m.play_stream_from(bytes, "wav", 1.0, 5.0).is_err());
    }

    #[test]
    fn wav_round_trip() {
        let s: Vec<i16> = (0..9600).map(|i| (i % 200) as i16 * 100).collect();
        let d = decode(wav_bytes(&s), "wav").unwrap();
        assert_eq!((d.rate, d.channels, d.data.len()), (RATE, 2, s.len()));
        assert_eq!(&d.data[..10], &s[..10]);
    }
}
