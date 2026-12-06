//! Lip sync: the face of whoever says a line moves with its voice, as the original's do
//! with the `.lip` beside each voice (NVForever docs/spec-notes/lipsync.md). The line and
//! its speaker come from NVForever's game (`GameLayer::lip_line`); the animation from the
//! lip pack (`nvv-lips`); the head parts and their morphs from the actor cook
//! (`nvv_cooked::face`). The speaker gets its own copies of its head parts' batches
//! (`ActorSet::face_begin`), whose vertices are rewritten each frame: the resting vertices
//! plus the phonemes, blinks and brows of the voice's animation and the response's emotion
//! (lipsync.md §5, §5.2). When the line ends or another starts the face eases back to rest
//! over 0.15 s and the actor gets its shared model back [lipsync.md §5: engine choice].
//!
//! The head channels turn the speaker's head (taken as radians, lipsync.md §5.1); the look
//! channels move its eyes (eye `.tri` Look morphs). Between lines the faces of the nearest
//! actors (within [`IDLE_REACH`] of the camera, at most [`IDLE_FACES`]) blink and glance
//! about (lipsync.md §5.3, NVForever's design: a 0.2 s blink every 1.5 to 5 s, glances
//! within ±0.06 sideways and ±0.04 up and down every 0.6 to 2.5 s).

use nvv_cooked::lips::{LipAnim, CHANNELS};
use nvv_cooked::face::{self, FaceRigs, MorphSet, IDS};
use nvv_game::lip_stream::{Clip, LipStream};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

/// Seconds the face takes back to rest when its line ends [lipsync.md §5].
const FADE: f32 = 0.15;
/// Seconds a response's emotion takes to come in [lipsync.md §5.2].
const EMOTION_IN: f32 = 0.3;
/// The idle face: within this of the camera, at most this many at once [NVForever: 700
/// units; the Vita's count is a design].
pub const IDLE_REACH: f32 = 700.0;
const IDLE_FACES: usize = 3;
const BLINK: usize = 16;
const BLINK_R: usize = 17;
const LOOK_DOWN: usize = 24;
const LOOK_LEFT: usize = 25;
const LOOK_RIGHT: usize = 26;
const LOOK_UP: usize = 27;

/// A face at rest near the camera: its blinks and glances.
struct Idle {
    actor: usize,
    parts: Vec<Part>,
    verts: HashMap<usize, Vec<u8>>,
    last: [f32; IDS],
    scratch: Vec<[f32; 3]>,
    blink: Option<f32>,
    next_blink: f32,
    look: [f32; 2],
    goal: [f32; 2],
    next_look: f32,
    rng: u32,
}

impl Idle {
    fn random(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng >> 8) as f32 / (1u32 << 24) as f32
    }
}

struct Part {
    batch: usize,
    first: usize,
    set: Rc<MorphSet>,
    base: Vec<[f32; 3]>,
}

/// One face moving with one line.
struct Speaking {
    actor: usize,
    key: u64,
    anim: Arc<LipAnim>,
    t: f32,
    out: Option<f32>,
    emotion: Option<(usize, f32)>,
    parts: Vec<Part>,
    /// The speaker's own copy of each head batch's vertices.
    verts: HashMap<usize, Vec<u8>>,
    last: [f32; IDS],
    scratch: Vec<[f32; 3]>,
}

pub struct LipDriver {
    dir: PathBuf,
    stream: LipStream,
    line: Option<(usize, u64)>,
    line_time: f32,
    rigs: FaceRigs,
    sets: HashMap<String, Option<Rc<MorphSet>>>,
    now: Option<Speaking>,
    ending: Option<Speaking>,
    /// The last line tried that could not be shown (no animation, no face rig).
    tried: Option<(usize, u64)>,
    told: HashSet<String>,
    pub lines: usize,
    idle: Vec<Idle>,
    /// Actors whose face cannot rest (no rig), not tried again.
    no_face: HashSet<usize>,
    /// Model files read for faces (a few: reading one held the frame).
    files: Vec<(String, Rc<nvv_cooked::actors::ModelFile>)>,
    pub blinks: usize,
    /// What a worker is reading (a model `m:<name>`, a morph set `s:<name>`), what it hands
    /// back, and the models that did not read. A face waits for its files instead of reading
    /// them in the frame (up to 1.2 s a face on the device, 2026-11-30).
    loading: HashSet<String>,
    tx: std::sync::mpsc::Sender<Loaded>,
    rx: std::sync::mpsc::Receiver<Loaded>,
    bad_models: HashSet<String>,
}

/// A file a worker read for a face.
enum Loaded {
    Model(String, Option<nvv_cooked::actors::ModelFile>),
    Set(String, Option<MorphSet>),
}

impl LipDriver {
    pub fn new(cooked: &Path) -> LipDriver {
        let (tx, rx) = std::sync::mpsc::channel();
        LipDriver { dir: cooked.to_path_buf(), stream: LipStream::open(cooked), line: None, line_time: 0.0, rigs: FaceRigs::load(cooked), sets: HashMap::new(), now: None, ending: None, tried: None, told: HashSet::new(), lines: 0, idle: Vec::new(), no_face: HashSet::new(), files: Vec::new(), blinks: 0, loading: HashSet::new(), tx, rx, bad_models: HashSet::new() }
    }

    pub fn describe(&self) -> String {
        format!(
            "{}; {} actor models with a face rig (actors/faces.txt)",
            self.stream.count().map_or("no lip pack (nvv-lips)".to_string(), |count| format!("the lip pack holds {count} voices' animations")),
            self.rigs.models()
        )
    }

    /// One frame: `line` is the line said now (the speaker's actor, its voice's key, the
    /// response's emotion and value), if any; `waiting`: its voice is not heard yet (being
    /// decoded), and the face waits with it. A log line back when a face starts moving.
    pub fn frame(&mut self, r: &mut nvv_render::Renderer, actors: &mut nvv_render::actors::ActorSet, line: Option<(usize, u64, u8, i32)>, waiting: bool, near: &[usize], dt: f32) -> Option<String> {
        let mut log = None;
        // What the workers read since the last frame.
        while let Ok(l) = self.rx.try_recv() {
            match l {
                Loaded::Model(name, f) => {
                    self.loading.remove(&format!("m:{name}"));
                    match f {
                        Some(f) => {
                            if self.files.len() >= 6 {
                                self.files.remove(0);
                            }
                            self.files.push((name, Rc::new(f)));
                        }
                        None => {
                            self.bad_models.insert(name);
                        }
                    }
                }
                Loaded::Set(name, s) => {
                    self.loading.remove(&format!("s:{name}"));
                    self.sets.insert(name, s.map(Rc::new));
                }
            }
        }
        let identity = line.map(|(actor, key, ..)| (actor, key));
        if self.line != identity {
            self.line = identity;
            self.line_time = 0.0;
        }
        let voice_key = identity.map(|(_, key)| key);
        let clip = self.stream.poll(voice_key, |read| crate::jobs::spawn(move || {
            let start = crate::now_us();
            read();
            let ms = (crate::now_us() - start) as f32 / 1000.0;
            if ms > 20.0 {
                crate::info!("Lip pack: voice {:016x} read on worker in {ms:.0} ms", voice_key.unwrap_or_default());
            }
        }));
        // The voice's decoder is asked for after this call on the line's first frame.
        // If the lip read or head setup takes longer, join the line at its current time.
        let step = if waiting && self.line_time < 0.1 { 0.0 } else { dt };
        // The same speaker's next line: its face goes on with the new animation (its head
        // parts are set up already; reading its model again at each line held the frame).
        if let (Some(s), Some((actor, key, emotion, value))) = (self.now.as_mut(), line) {
            if s.actor == actor && s.key != key {
                if let Clip::Ready(anim) = &clip {
                    log = Some(format!("lip: actor {actor} says voice {key:016x} ({} frames, {:.1} s), same face", anim.frames, anim.end_seconds()));
                    s.anim = anim.clone();
                    s.key = key;
                    s.t = self.line_time;
                    s.emotion = face::emotion_weight(emotion, value);
                    self.lines += 1;
                }
            }
        }
        let same = |s: &Speaking| line.is_some_and(|(a, k, ..)| a == s.actor && k == s.key);
        let keep_head = |s: &Speaking| matches!(&clip, Clip::Pending) && identity.is_some_and(|(a, _)| a == s.actor);
        if self.now.as_ref().is_some_and(|s| !same(s) && !keep_head(s)) {
            if let Some(old) = self.ending.take() {
                actors.face_end(r, old.actor);
            }
            let mut s = self.now.take().unwrap();
            s.out = Some(0.0);
            self.ending = Some(s);
        }
        if let (None, Some((actor, key, emotion, value))) = (&self.now, line) {
            if self.tried != Some((actor, key)) {
                let requested = match clip {
                    Clip::Ready(anim) => self.start(r, actors, actor, key, anim, emotion, value),
                    Clip::Missing => Err(Some(format!("no lip animation for voice {key:016x}"))),
                    Clip::Pending => Err(None),
                };
                match requested {
                    Ok(s) => {
                        // The face that was easing out on the same actor is replaced.
                        if self.ending.as_ref().is_some_and(|e| e.actor == actor) {
                            self.ending = None;
                        }
                        log = Some(format!(
                            "lip: actor {actor} says voice {key:016x} ({} frames, {:.1} s from {:+.2} s), {} head parts{}",
                            s.anim.frames,
                            s.anim.end_seconds(),
                            s.anim.start as f32 / nvv_cooked::lips::FPS,
                            s.parts.len(),
                            s.emotion.map_or(String::new(), |(id, w)| format!(", emotion morph {id} at {w:.2}"))
                        ));
                        self.lines += 1;
                        self.now = Some(s);
                    }
                    Err(Some(why)) => {
                        self.tried = Some((actor, key));
                        if self.told.insert(why.clone()) {
                            log = Some(format!("lip: {why}"));
                        }
                    }
                    // Its model is not in yet: tried again next frame.
                    Err(None) => {}
                }
            }
        }
        if let Some(s) = self.now.as_mut().filter(|s| same(s)) {
            Self::update(s, r, actors, step);
        }
        if identity.is_some() {
            self.line_time += step;
        }
        if let Some(s) = self.ending.as_mut() {
            Self::update(s, r, actors, dt);
        }
        if self.ending.as_ref().is_some_and(|s| s.out.is_some_and(|o| o >= FADE)) {
            let s = self.ending.take().unwrap();
            actors.nod.remove(&s.actor);
            // Still near: its face rests with the copies it has.
            if near.iter().take(IDLE_FACES).any(|&a| a == s.actor) && !self.idle.iter().any(|f| f.actor == s.actor) && self.idle.len() < IDLE_FACES {
                let rng = 0x9E37_79B9 ^ (s.actor as u32).wrapping_mul(0x85EB_CA6B);
                let mut f = Idle { actor: s.actor, parts: s.parts, verts: s.verts, last: [1.0; IDS], scratch: Vec::new(), blink: None, next_blink: 0.0, look: [0.0; 2], goal: [0.0; 2], next_look: 0.0, rng };
                f.next_blink = 1.5 + 3.5 * f.random();
                f.next_look = 0.6 + 1.9 * f.random();
                self.idle.push(f);
            } else {
                actors.face_end(r, s.actor);
            }
        }
        self.idle_faces(r, actors, near, dt);
        log
    }

    /// The faces at rest near the camera (`near`: the actors nearest first): set up, blink
    /// and glance; given back when they leave or speak.
    fn idle_faces(&mut self, r: &mut nvv_render::Renderer, actors: &mut nvv_render::actors::ActorSet, near: &[usize], dt: f32) {
        let speaking: Vec<usize> = self.now.iter().chain(self.ending.iter()).map(|s| s.actor).collect();
        let want: Vec<usize> = near.iter().copied().filter(|a| !speaking.contains(a) && !self.no_face.contains(a)).take(IDLE_FACES).collect();
        let mut i = 0;
        while i < self.idle.len() {
            if want.contains(&self.idle[i].actor) {
                i += 1;
            } else {
                let f = self.idle.swap_remove(i);
                if !speaking.contains(&f.actor) {
                    actors.face_end(r, f.actor);
                }
            }
        }
        // At most one new face a frame (each reads its parts).
        if let Some(&a) = want.iter().find(|a| !self.idle.iter().any(|f| f.actor == **a)) {
            let got = self.setup(r, actors, a);
            if let Err(Some(_)) = &got {
                self.no_face.insert(a);
            }
            if let Ok((parts, verts)) = got {
                let rng = 0x9E37_79B9 ^ (a as u32).wrapping_mul(0x85EB_CA6B);
                let mut f = Idle { actor: a, parts, verts, last: [0.0; IDS], scratch: Vec::new(), blink: None, next_blink: 0.0, look: [0.0; 2], goal: [0.0; 2], next_look: 0.0, rng };
                f.next_blink = 1.5 + 3.5 * f.random();
                f.next_look = 0.6 + 1.9 * f.random();
                self.idle.push(f);
            }
        }
        for f in self.idle.iter_mut() {
            // Blinks: up in 0.07 s, down in 0.13 s.
            f.next_blink -= dt;
            if f.blink.is_none() && f.next_blink <= 0.0 {
                f.blink = Some(0.0);
                f.next_blink = 1.5 + 3.5 * f.random();
                self.blinks += 1;
            }
            let mut b = 0.0;
            if let Some(t) = f.blink.as_mut() {
                *t += dt;
                b = if *t < 0.07 { *t / 0.07 } else { (1.0 - (*t - 0.07) / 0.13).max(0.0) };
                if *t >= 0.2 {
                    f.blink = None;
                }
            }
            // Glances: a third of the time back to the middle.
            f.next_look -= dt;
            if f.next_look <= 0.0 {
                f.next_look = 0.6 + 1.9 * f.random();
                f.goal = if f.random() < 0.33 { [0.0; 2] } else { [(f.random() * 2.0 - 1.0) * 0.06, (f.random() * 2.0 - 1.0) * 0.04] };
            }
            let k = (dt / 0.05).min(1.0);
            for c in 0..2 {
                f.look[c] += (f.goal[c] - f.look[c]) * k;
            }
            let mut w = [0f32; IDS];
            w[BLINK] = b;
            w[BLINK_R] = b;
            if f.look[0] > 0.0 {
                w[LOOK_LEFT] = f.look[0];
            } else {
                w[LOOK_RIGHT] = -f.look[0];
            }
            if f.look[1] > 0.0 {
                w[LOOK_UP] = f.look[1];
            } else {
                w[LOOK_DOWN] = -f.look[1];
            }
            if w.iter().zip(&f.last).all(|(a, b)| (a - b).abs() < 0.004) {
                continue;
            }
            f.last = w;
            for p in &f.parts {
                p.set.apply(&p.base, &w, &mut f.scratch);
                if let Some(v) = f.verts.get_mut(&p.batch) {
                    face::write_positions(v, p.first, &f.scratch);
                }
            }
            for (&bt, v) in &f.verts {
                actors.face_update(r, f.actor, bt, v);
            }
        }
    }

    /// Actor `actor`'s head parts with their morph sets, and its own copies of their batches
    /// (uploaded). Err(None): its model is not in yet; Err(Some(why)): it has no face.
    fn setup(&mut self, r: &mut nvv_render::Renderer, actors: &mut nvv_render::actors::ActorSet, actor: usize) -> Result<(Vec<Part>, HashMap<usize, Vec<u8>>), Option<String>> {
        let (model, loaded) = actors.model_of(actor).map(|(m, l)| (m.to_string(), l)).ok_or(None)?;
        if !loaded {
            return Err(None);
        }
        let parts = self.rigs.parts(&model).map(<[_]>::to_vec).ok_or_else(|| Some(format!("model {model} has no face rig (a creature, a robot, a helmet)")))?;
        if self.bad_models.contains(&model) {
            return Err(Some(format!("model {model} could not be read")));
        }
        // Its files, read by a worker: asked for now, the face set up once they are all in.
        let mut waiting = false;
        if !self.files.iter().any(|(m, _)| *m == model) {
            waiting = true;
            if self.loading.insert(format!("m:{model}")) {
                let (dir, name, tx) = (self.dir.clone(), model.clone(), self.tx.clone());
                rayon::spawn(move || {
                    let f = nvv_cooked::texpak::read_actor_file(&dir, "models", &name).and_then(|b| nvv_cooked::actors::ModelFile::from_bytes(&b).ok());
                    let _ = tx.send(Loaded::Model(name, f));
                });
            }
        }
        for p in &parts {
            if !self.sets.contains_key(&p.set) {
                waiting = true;
                if self.loading.insert(format!("s:{}", p.set)) {
                    let (dir, name, tx) = (self.dir.clone(), p.set.clone(), self.tx.clone());
                    rayon::spawn(move || {
                        let s = MorphSet::load(&dir, &name);
                        let _ = tx.send(Loaded::Set(name, s));
                    });
                }
            }
        }
        if waiting {
            return Err(None);
        }
        let (_, file) = self.files.iter().find(|(name, _)| *name == model).ok_or(None)?;
        let mut verts: HashMap<usize, Vec<u8>> = HashMap::new();
        let mut own = Vec::new();
        for p in &parts {
            let (Some(set), Some(b)) = (self.sets.get(&p.set).and_then(Option::as_ref), file.batches.get(p.batch)) else { continue };
            let v = verts.entry(p.batch).or_insert_with(|| b.vertices.clone());
            let base = face::positions(v, p.first, p.count);
            if base.len() == p.count {
                own.push(Part { batch: p.batch, first: p.first, set: set.clone(), base });
            }
        }
        if own.is_empty() {
            return Err(Some(format!("model {model}: no head part could be set up")));
        }
        let copies: Vec<(usize, &[u8], &[u16])> = verts.iter().map(|(&b, v)| (b, v.as_slice(), file.batches[b].indices.as_slice())).collect();
        if !actors.face_begin(r, actor, &copies) {
            return Err(None);
        }
        Ok((own, verts))
    }

    /// The face of `actor` set up for the line of voice `key`. Err(None): its model is not
    /// uploaded yet; Err(Some(why)): it cannot be shown.
    fn start(&mut self, r: &mut nvv_render::Renderer, actors: &mut nvv_render::actors::ActorSet, actor: usize, key: u64, anim: Arc<LipAnim>, emotion: u8, value: i32) -> Result<Speaking, Option<String>> {
        // Only take over a resting face once its animation is available.
        let (parts, verts) = if let Some(k) = self.idle.iter().position(|f| f.actor == actor) {
            let idle = self.idle.swap_remove(k);
            (idle.parts, idle.verts)
        } else if self.ending.as_ref().is_some_and(|f| f.actor == actor) {
            let ending = self.ending.take().unwrap();
            (ending.parts, ending.verts)
        } else {
            self.setup(r, actors, actor)?
        };
        Ok(Speaking { actor, key, anim, t: self.line_time, out: None, emotion: face::emotion_weight(emotion, value), parts, verts, last: [f32::INFINITY; IDS], scratch: Vec::new() })
    }

    /// The face at its time: the animation's weights and the emotion, eased out at the end.
    fn update(s: &mut Speaking, r: &mut nvv_render::Renderer, actors: &mut nvv_render::actors::ActorSet, dt: f32) {
        s.t += dt;
        if let Some(o) = s.out.as_mut() {
            *o += dt;
        }
        let mut lip = [0f32; CHANNELS];
        s.anim.sample(s.t, &mut lip);
        // BlinkRight and BrowUpRight equal their left channels in every file (lipsync.md
        // §3.1), which the pack keeps alone.
        lip[17] = lip[16];
        lip[23] = lip[22];
        let mut w = [0f32; IDS];
        w[..CHANNELS].copy_from_slice(&lip);
        if let Some((id, full)) = s.emotion {
            w[id] += full * (s.t / EMOTION_IN).min(1.0);
        }
        let k = s.out.map_or(1.0, |o| (1.0 - o / FADE).max(0.0));
        for x in w.iter_mut() {
            *x *= k;
        }
        // The head channels turn the head (radians), eased out with the face.
        actors.nod.insert(s.actor, [lip[30] * k, lip[31] * k, lip[32] * k]);
        // Nothing moved enough since the last write: the copies stay as they are.
        if w.iter().zip(&s.last).all(|(a, b)| (a - b).abs() < 0.004) {
            return;
        }
        s.last = w;
        for p in &s.parts {
            p.set.apply(&p.base, &w, &mut s.scratch);
            if let Some(v) = s.verts.get_mut(&p.batch) {
                face::write_positions(v, p.first, &s.scratch);
            }
        }
        for (&b, v) in &s.verts {
            actors.face_update(r, s.actor, b, v);
        }
    }
}
