//! The game's sounds on top of `nvv_audio`: the player's shots, creatures' attack, hit and
//! death sounds where they are (`cooked/actors/sounds.txt`, made by `nvv-actors` from the
//! CREA records), and dialogue voices (`cooked/voice`, made by `nvv-dialogue`).
//!
//! Effects are WAV files decoded once and kept: the player's at boot ([`GameSound::preload`]),
//! the others on a worker the first time they are wanted (played as soon as they are
//! decoded; reading and decoding on the main thread cost the Vita 50-160 ms frames, observed
//! 2026-11-28). A voice is Ogg Vorbis decoded on a worker and played when ready.

use glam::Vec3;
use nvv_audio::{Mixer, Shared, Sound, Volume};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A creature sound of one kind: attenuation distances and the files picked from at random.
#[derive(Clone)]
struct Kind {
    min: f32,
    max: f32,
    files: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum VoiceState {
    None,
    /// Being decoded (generation, to drop a voice that is no longer wanted).
    Decoding(u32),
    Playing(u32),
    /// Decoded wrong or missing.
    Failed,
}

pub struct GameSound {
    pub mixer: Shared,
    dir: PathBuf,
    cache: Arc<Mutex<HashMap<String, Option<Arc<Sound>>>>>,
    /// Runs decoding jobs on a worker; None decodes here (the PC examples).
    pub spawn: Option<fn(Box<dyn FnOnce() + Send>)>,
    creatures: HashMap<u32, HashMap<String, Kind>>,
    /// Footstep takes by (material, kind) (`sound/footsteps.txt`).
    footsteps: HashMap<(String, String), Vec<String>>,
    /// The sounds scripts play, by SOUN (`sound/script_sounds.txt`, `nvv-actors --soun`).
    scripted: HashMap<u32, Kind>,
    voice: Arc<Mutex<VoiceState>>,
    generation: u32,
    rng: u32,
}

/// Volumes of the kinds of sound [hypothesis: to taste until the game's settings are in].
pub const GUN_GAIN: f32 = 0.45;
pub const CREATURE_GAIN: f32 = 0.9;
pub const VOICE_GAIN: f32 = 1.0;
pub const FOOTSTEP_GAIN: f32 = 0.4;

impl GameSound {
    /// Reads `actors/sounds.txt` under the cooked folder `dir` (missing: no creature sounds).
    pub fn load(dir: &Path, mixer: Shared) -> GameSound {
        let mut creatures: HashMap<u32, HashMap<String, Kind>> = HashMap::new();
        if let Ok(t) = std::fs::read_to_string(dir.join("actors").join("sounds.txt")) {
            for l in t.lines() {
                let f: Vec<&str> = l.split(' ').collect();
                let (Some(r), Some(kind), Some(min), Some(max), Some(files)) = (f.first().and_then(|r| u32::from_str_radix(r, 16).ok()), f.get(1), f.get(2).and_then(|v| v.parse().ok()), f.get(3).and_then(|v| v.parse().ok()), f.get(4)) else { continue };
                creatures.entry(r).or_default().insert(kind.to_string(), Kind { min, max, files: files.split(',').map(|s| format!("sound/{s}")).collect() });
            }
        }
        let mut footsteps = HashMap::new();
        if let Ok(t) = std::fs::read_to_string(dir.join("sound").join("footsteps.txt")) {
            for l in t.lines() {
                let f: Vec<&str> = l.split(' ').collect();
                if f.len() == 4 && f[0] == "fst" {
                    footsteps.insert((f[1].to_string(), f[2].to_string()), f[3].split(',').map(|s| format!("sound/{s}")).collect::<Vec<_>>());
                }
            }
        }
        let mut scripted = HashMap::new();
        // The scripts' sounds, and the doors' and moving objects' (`nvv-actors --objects`).
        for file in ["script_sounds.txt", "object_sounds.txt", "weather_sounds.txt"] {
            let Ok(t) = std::fs::read_to_string(dir.join("sound").join(file)) else { continue };
            for l in t.lines() {
                let f: Vec<&str> = l.split(' ').collect();
                let (Some(id), Some(min), Some(max), Some(files)) = (f.first().and_then(|r| u32::from_str_radix(r, 16).ok()), f.get(1).and_then(|v| v.parse().ok()), f.get(2).and_then(|v| v.parse().ok()), f.get(3)) else { continue };
                scripted.insert(id, Kind { min, max, files: files.split(',').map(|s| format!("sound/{s}")).collect() });
            }
        }
        GameSound { mixer, dir: dir.to_path_buf(), cache: Default::default(), spawn: None, creatures, footsteps, scripted, voice: Arc::new(Mutex::new(VoiceState::None)), generation: 0, rng: 0x1234_5678 }
    }

    /// Gives reference `new` the creature sounds cooked for `like` (a spawn template: the
    /// references the game creates from an actor base sound as it does).
    pub fn alias_creature(&mut self, new: u32, like: u32) {
        if let Some(k) = self.creatures.get(&like).cloned() {
            self.creatures.insert(new, k);
        }
    }

    /// How many sounds scripts can play.
    pub fn scripted_count(&self) -> usize {
        self.scripted.len()
    }

    /// A sound a script plays (`PlaySound`, `PlaySound3D`): SOUN `id`, at `at` (heard from
    /// `ear` facing `forward`, attenuated by its own distances) or, without a place, as
    /// it is. False when it was not cooked.
    pub fn scripted(&mut self, id: u32, at: Option<Vec3>, ear: Vec3, forward: Vec3) -> bool {
        let Some(k) = self.scripted.get(&id) else { return false };
        let (min, max, files) = (k.min, k.max, k.files.clone());
        match at {
            Some(p) => self.effect_at(&files, p, min, max.max(min + 1.0), ear, forward, CREATURE_GAIN),
            None => self.effect(&files, CREATURE_GAIN),
        }
        true
    }

    /// SOUN `id` (cooked as a script's) not placed, among the music: not slowed with the
    /// world ([`nvv_audio::Mixer::set_speed`]); the death's sting, MUSDeath.
    pub fn sting(&mut self, id: u32, gain: f32) -> bool {
        let Some(k) = self.scripted.get(&id) else { return false };
        let files = k.files.clone();
        self.effect_on(&files, gain, Volume::Music);
        true
    }

    /// The world's time rate for its sounds (1 normal; music and the radio keep theirs).
    pub fn set_speed(&mut self, speed: f32) {
        self.mixer().set_speed(speed);
    }

    pub fn creature_count(&self) -> usize {
        self.creatures.len()
    }

    pub fn footstep_count(&self) -> usize {
        self.footsteps.len()
    }

    /// The footstep takes of `materials` (to preload).
    pub fn footstep_files(&self, materials: &[&str]) -> Vec<String> {
        self.footsteps.iter().filter(|((m, _), _)| materials.contains(&m.as_str())).flat_map(|(_, f)| f.iter().cloned()).collect()
    }

    /// The player's footstep of `kind` on `material` (dirt's when the material has none).
    pub fn footstep(&mut self, material: &str, kind: &str) {
        let files = self.footsteps.get(&(material.to_string(), kind.to_string())).or_else(|| self.footsteps.get(&("Dirt".to_string(), kind.to_string()))).cloned();
        if let Some(f) = files {
            self.effect_on(&f, FOOTSTEP_GAIN, Volume::Footsteps);
        }
    }

    fn random(&mut self, n: usize) -> usize {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        self.rng as usize % n.max(1)
    }

    fn decode(dir: &Path, rel: &str) -> Option<Arc<Sound>> {
        let ext = rel.rsplit('.').next().unwrap_or("wav").to_string();
        std::fs::read(dir.join(rel)).ok().and_then(|b| nvv_audio::decode(b, &ext).ok()).map(Arc::new)
    }

    /// Decodes `files` now (the sounds the player makes, at boot); how many decoded.
    pub fn preload(&mut self, files: &[String]) -> usize {
        let mut n = 0;
        for f in files {
            let s = Self::decode(&self.dir, f);
            n += s.is_some() as usize;
            self.cache.lock().unwrap_or_else(|p| p.into_inner()).insert(f.clone(), s);
        }
        n
    }

    /// Decodes `files` on workers (with `spawn` set; else here): each is ready when its job
    /// ends, and a sound wanted before plays once it is.
    pub fn preload_async(&mut self, files: &[String]) {
        let Some(spawn) = self.spawn else {
            self.preload(files);
            return;
        };
        for f in files {
            let mut cache = self.cache.lock().unwrap_or_else(|p| p.into_inner());
            if cache.contains_key(f) {
                continue;
            }
            cache.insert(f.clone(), None);
            drop(cache);
            let (dir, rel, cache) = (self.dir.clone(), f.clone(), self.cache.clone());
            spawn(Box::new(move || {
                let snd = Self::decode(&dir, &rel);
                cache.lock().unwrap_or_else(|p| p.into_inner()).insert(rel, snd);
            }));
        }
    }

    /// Plays a short sound (path relative to the cooked folder): now if it is decoded, else
    /// once a worker has decoded it.
    fn play(&mut self, rel: &str, gain: f32, pan: f32, volume: Volume) {
        let known = self.cache.lock().unwrap_or_else(|p| p.into_inner()).get(rel).cloned();
        match known {
            Some(Some(snd)) => {
                self.mixer().play_on(snd, gain, pan, false, volume);
            }
            Some(None) => {} // missing, or being decoded
            None => {
                self.cache.lock().unwrap_or_else(|p| p.into_inner()).insert(rel.to_string(), None);
                let (dir, rel, cache, mixer) = (self.dir.clone(), rel.to_string(), self.cache.clone(), self.mixer.clone());
                let job = move || {
                    let snd = Self::decode(&dir, &rel);
                    if let Some(x) = &snd {
                        mixer.lock().unwrap_or_else(|p| p.into_inner()).play_on(x.clone(), gain, pan, false, volume);
                    }
                    cache.lock().unwrap_or_else(|p| p.into_inner()).insert(rel, snd);
                };
                match self.spawn {
                    Some(spawn) => spawn(Box::new(job)),
                    None => job(),
                }
            }
        }
    }

    fn mixer(&self) -> std::sync::MutexGuard<'_, Mixer> {
        self.mixer.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// One of the player's sounds `sound/<base>_<1..n>.wav`, not placed.
    pub fn player(&mut self, base: &str, n: usize, gain: f32) {
        let k = self.random(n) + 1;
        self.play(&format!("sound/{base}_{k}.wav"), gain, 0.0, Volume::Effects);
    }

    /// One of `files` (relative to the cooked folder) at random, not placed (the player's
    /// weapon).
    pub fn effect(&mut self, files: &[String], gain: f32) {
        self.effect_on(files, gain, Volume::Effects);
    }

    fn effect_on(&mut self, files: &[String], gain: f32, volume: Volume) {
        if files.is_empty() {
            return;
        }
        let pick = files[self.random(files.len())].clone();
        self.play(&pick, gain, 0.0, volume);
    }

    /// One of `files` at `at`, heard from `ear` facing `forward`, attenuated between `min`
    /// and `max` (a gunman's shot).
    #[allow(clippy::too_many_arguments)]
    pub fn effect_at(&mut self, files: &[String], at: Vec3, min: f32, max: f32, ear: Vec3, forward: Vec3, gain: f32) {
        if files.is_empty() {
            return;
        }
        let (g, pan) = nvv_audio::spatial(ear, forward, at, min, max);
        if g <= 0.001 {
            return;
        }
        let pick = files[self.random(files.len())].clone();
        self.play(&pick, g * gain, pan, Volume::Effects);
    }

    /// The sounds scripts play, weapon sounds, etc.
    /// The sound of the player's weapon for `event`, from its cooked sounds (the shot falls
    /// back to `sound/gun_fire_<n>.wav`).
    pub fn gun(&mut self, def: &crate::weapon::WeaponDef, event: &crate::weapon::GunEvent) {
        self.gun_with_silence(def, event, false);
    }

    /// Plays `event` for `def`, using `fire_silenced` (or quieter `fire`) when `silenced` is true.
    pub fn gun_with_silence(&mut self, def: &crate::weapon::WeaponDef, event: &crate::weapon::GunEvent, silenced: bool) {
        use crate::weapon::GunEvent;
        let (kind, gain_mul) = match event {
            GunEvent::Shot if silenced && def.sounds.contains_key("fire_silenced") => ("fire_silenced".to_string(), 1.0),
            GunEvent::Shot if silenced => ("fire".to_string(), 0.45),
            GunEvent::Shot => ("fire".to_string(), 1.0),
            GunEvent::Dry | GunEvent::Jammed => ("dry".to_string(), 1.4),
            GunEvent::Drawn => ("equip".to_string(), 1.4),
            GunEvent::Holstering => ("unequip".to_string(), 1.4),
            GunEvent::ReloadSound(n) => (format!("reload{n}"), 1.4),
            GunEvent::ReloadStart if def.sounds.contains_key("reload") => ("reload".to_string(), 1.4),
            GunEvent::ReloadStart | GunEvent::ReloadDone => return,
        };
        match def.sounds.get(&kind) {
            Some(files) => {
                let files = files.clone();
                let base = if kind == "fire" || kind == "fire_silenced" { GUN_GAIN } else { GUN_GAIN * 1.4 };
                self.effect(&files, base * gain_mul);
            }
            None if kind == "fire" => self.player("gun_fire", 4, GUN_GAIN * gain_mul),
            None => {}
        }
    }

    /// A creature's sound of `kind` (`attack`, `hit`, `death`) where it is.
    pub fn creature(&mut self, form_id: u32, kind: &str, at: Vec3, ear: Vec3, forward: Vec3) {
        let Some(k) = self.creatures.get(&form_id).and_then(|c| c.get(kind)) else { return };
        let (min, max, n) = (k.min, k.max, k.files.len());
        let file = k.files[0..n].to_vec();
        let pick = file[self.random(n)].clone();
        let (gain, pan) = nvv_audio::spatial(ear, forward, at, min, max);
        if gain <= 0.001 {
            return;
        }
        self.play(&pick, gain * CREATURE_GAIN, pan, Volume::Effects);
    }

    /// Starts a voice file (relative to the cooked folder), stopping the one before. Decoded by
    /// `spawn` on a worker.
    pub fn voice(&mut self, rel: &str, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        self.stop_voice();
        self.generation = self.generation.wrapping_add(1);
        let gen = self.generation;
        *self.voice.lock().unwrap_or_else(|p| p.into_inner()) = VoiceState::Decoding(gen);
        // "pak:<part>:<offset>:<length>": a voice in `voice/voices.<part>` (`nvv-voicepak`).
        let slice = rel.strip_prefix("pak:").and_then(|r| {
            let mut f = r.split(':');
            Some((f.next()?.parse::<u16>().ok()?, f.next()?.parse::<u64>().ok()?, f.next()?.parse::<usize>().ok()?))
        });
        let path = match slice {
            Some((part, ..)) => self.dir.join("voice").join(format!("voices.{part:03}")),
            None => self.dir.join(rel),
        };
        let (state, mixer) = (self.voice.clone(), self.mixer.clone());
        spawn(Box::new(move || {
            let bytes = match slice {
                Some((_, off, len)) => read_slice(&path, off, len),
                None => std::fs::read(&path).ok(),
            };
            let sound = bytes.and_then(|b| nvv_audio::decode(b, "ogg").ok());
            let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
            if *st != VoiceState::Decoding(gen) {
                return; // another line by now
            }
            *st = match sound {
                Some(s) => VoiceState::Playing(mixer.lock().unwrap_or_else(|p| p.into_inner()).play_on(Arc::new(s), VOICE_GAIN, 0.0, false, Volume::Voice)),
                None => VoiceState::Failed,
            };
        }));
    }

    /// Whether the voice started last is still being decoded (not heard yet): a face's
    /// lip sync waits for it.
    pub fn voice_decoding(&self) -> bool {
        matches!(*self.voice.lock().unwrap_or_else(|p| p.into_inner()), VoiceState::Decoding(_))
    }

    pub fn stop_voice(&mut self) {
        let mut st = self.voice.lock().unwrap_or_else(|p| p.into_inner());
        if let VoiceState::Playing(id) = *st {
            self.mixer.lock().unwrap_or_else(|p| p.into_inner()).stop(id);
        }
        *st = VoiceState::None;
    }

    /// Whether the voice started last has finished (or could not play); false while it is
    /// being decoded or playing.
    pub fn voice_done(&self) -> bool {
        match *self.voice.lock().unwrap_or_else(|p| p.into_inner()) {
            VoiceState::Decoding(_) => false,
            // Not waiting for the mixer while the audio thread mixes: asked again next frame.
            VoiceState::Playing(id) => match self.mixer.try_lock() {
                Ok(m) => !m.is_playing(id),
                Err(_) => false,
            },
            VoiceState::None | VoiceState::Failed => true,
        }
    }
}

/// `len` bytes of a file from `off` (a voice in a part of the voice pack).
pub fn read_slice(path: &std::path::Path, off: u64, len: usize) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path).ok()?;
    f.seek(SeekFrom::Start(off)).ok()?;
    let mut b = vec![0u8; len];
    f.read_exact(&mut b).ok()?;
    Some(b)
}
