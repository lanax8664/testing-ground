//! Idle animations on the actors: what NVForever's game asks them to play (a script's
//! `PlayIdle`, a package's begin / end / change idle, a dialogue response's speaker or
//! listener idle: Doc Mitchell's `VCG01DocWhoaThere` and `VCG01DocGiveMirror`), and the
//! talking gestures the idle tree gives the one the player talks with (NVForever
//! `Game::talk_gesture`, docs/spec-notes/idles.md §12). The rules say which idle and why
//! (`Game::idle_requests`); this plays it: its cooked clip (`actors/idles.txt`, made by
//! `nvv-actors --idles`), its loops and its fades, laid over the actor's clip by the
//! renderer (`ActorSet::idle_layer`), and tells the rules what plays
//! (`Game::set_idle_playing`, for `IsIdlePlaying` and `IsLastIdlePlayed`).
//!
//! Playing one idle follows NVForever's `fnv_actor::idle_play` (idles.md §3): loop 255 / 255
//! loops until it is left, 0 / 0 plays once, any other pair a number of passes between
//! them [hypotheses there]; the stretch that repeats is the clip's `StartLoop` to `EndLoop`;
//! the fades are its `Blend` keys. Asked again while it still shows, an idle is not started
//! over (the mirror handed over once).

use fnv_game::idles::{FidgetKind, IdlePicker, IdleSource};
use fnv_sim::FormId;
use nvv_game::idleplay::{normalize, IdleClips, Run};
use std::collections::{HashMap, HashSet};

/// What the actors play and the conversation parts the gestures follow.
pub struct IdleDriver {
    clips: IdleClips,
    /// What each actor plays, and why.
    runs: HashMap<usize, (Run, IdleSource)>,
    /// The actor's part in a conversation when last looked at: (talking, line, response).
    parts: HashMap<FormId, (bool, Option<FormId>, usize)>,
    /// When the tree is next asked for a gesture of an actor it gave none.
    retry: HashMap<FormId, f64>,
    /// Until when an idle is held back for an actor (its replay delay).
    held_until: HashMap<(FormId, FormId), f64>,
    clock: f64,
    seed: u32,
    told_missing: HashSet<String>,
    pub asked: usize,
    pub started: usize,
    pub gestures: usize,
    /// Background life (NVForever engine idles.md notes): each standing actor's package
    /// idle collection being played (its package, the picker, the next idle and its wait,
    /// the seconds before it is tried again), and when each is next looked at for a fidget.
    collections: HashMap<FormId, (FormId, IdlePicker, Option<(FormId, f32)>, f32)>,
    fidget_check: HashMap<FormId, f32>,
    /// The actors near the camera that may idle (refreshed every [`LIFE_EVERY`]).
    life_near: Vec<usize>,
    life_in: f32,
    pub fidgets: usize,
    pub collection_idles: usize,
    /// The crucifixes (furniture whose Editor ID names one) and the hanging loop played on
    /// them (`DynamicIdle_NVCrucifiedIdle`), read once.
    cross: Option<(HashSet<FormId>, Option<FormId>)>,
    /// The idle the player's own activation plays (`activation`).
    player_run: Option<Run>,
    /// Idles the rules asked of the player, for the player's body (`play_player`).
    pub player_asked: Vec<FormId>,
}

/// Seconds between two looks at the idle tree for a standing actor's fidget [NVForever
/// engine `FIDGET_CHECK_SECONDS`].
const FIDGET_CHECK_SECONDS: f32 = 2.0;
/// A collection none of whose idles fits is tried again after this [NVForever engine].
const RETRY_SECONDS: f32 = 5.0;
/// Actors farther than this from the camera play no background idles [design: they are
/// hardly seen, and the Vita's time is short].
const LIFE_DISTANCE: f32 = 2500.0;
/// A package's own idles (the crucified on their crosses in Nipton, a pose held for the
/// package's length) play out to this: seen from afar, an actor dropping out of them stood
/// on the ground and went back up as the player came near (device test 2026-12-01)
/// [design].
const PACKAGE_IDLE_DISTANCE: f32 = 7000.0;
const LIFE_EVERY: f32 = 1.0;

/// The first fidget look: a period after the actor stood still, spread over its second half
/// by the reference for the weapon-away fidgets [NVForever engine `first_check`].
fn first_check(actor: u32, kind: FidgetKind) -> f32 {
    if kind != FidgetKind::WeaponAway {
        return FIDGET_CHECK_SECONDS;
    }
    let spread = (actor.wrapping_mul(0x9E37_79B1) >> 22) as f32 / 1024.0;
    FIDGET_CHECK_SECONDS * (0.5 + 0.5 * spread)
}

impl IdleDriver {
    pub fn new(clips: IdleClips) -> IdleDriver {
        IdleDriver {
            clips,
            runs: HashMap::new(),
            parts: HashMap::new(),
            retry: HashMap::new(),
            held_until: HashMap::new(),
            clock: 0.0,
            seed: 0x9E37_79B9,
            told_missing: HashSet::new(),
            asked: 0,
            started: 0,
            gestures: 0,
            collections: HashMap::new(),
            fidget_check: HashMap::new(),
            life_near: Vec::new(),
            life_in: 0.0,
            fidgets: 0,
            collection_idles: 0,
            cross: None,
            player_run: None,
            player_asked: Vec::new(),
        }
    }

    /// The idle tree's folder of a cooked skeleton (`characters\\_male`).
    pub fn folder_of(&self, skeleton: &str) -> Option<&str> {
        self.clips.folder(skeleton)
    }

    fn random(&mut self) -> u32 {
        // xorshift: the loop counts only (the game's own numbers are left alone).
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.seed = x;
        x
    }

    /// One frame: the idles asked for since the last, the gestures of the conversations
    /// under way, the loops and fades; what plays goes to the renderer. Log lines back.
    pub fn frame(&mut self, g: &mut fnv_game::Game<'static>, actors: &mut nvv_render::actors::ActorSet, index: &HashMap<u32, usize>, place: nvv_cooked::interiors::Place, eye: glam::Vec3, dt: f32) -> Vec<String> {
        let mut log = Vec::new();
        self.clock += dt as f64;
        // Asked by the rules (scripts, packages, dialogue lines). The player's own (the
        // opening) are played by the first-person rig.
        for req in std::mem::take(&mut g.idle_requests) {
            self.asked += 1;
            if req.actor == FormId::PLAYER_REF {
                // The opening's are the first-person rig's; others (the Cannibal's meal) play
                // on the player's body, when it is drawn and the clip is for its skeleton.
                self.player_asked.push(req.idle);
                continue;
            }
            let Some(&i) = index.get(&req.actor.0) else { continue };
            if let Some(l) = self.start(g, actors, i, req.actor, req.idle, req.source) {
                log.push(l);
            }
        }
        // Talking gestures: the one the player talks with, and both sides of conversations
        // between actors; picked when a part starts and whenever its gesture ends.
        let parts = g.talk_parts();
        let now: HashSet<FormId> = parts.iter().map(|p| p.actor).collect();
        for p in &parts {
            let Some(&i) = index.get(&p.actor.0) else { continue };
            let key = (p.talking, p.info, p.response);
            let changed = self.parts.get(&p.actor) != Some(&key);
            if changed {
                self.parts.insert(p.actor, key);
                self.retry.remove(&p.actor);
            }
            match self.runs.get(&i) {
                // Another idle (a line's own, a script's) comes first; a gesture plays on
                // within its part.
                Some((r, why)) if !r.ended() && (*why != IdleSource::Gesture || !changed) => continue,
                _ => {}
            }
            if self.retry.get(&p.actor).is_some_and(|&t| t > self.clock) {
                continue;
            }
            if actors.states.get(i).is_some_and(|s| s.dead || matches!(s.clip, nvv_render::actors::Clip::Walk | nvv_render::actors::Clip::Run)) {
                continue;
            }
            let Some(folder) = actors.placed.get(i).and_then(|pl| self.clips.folder(&pl.skeleton)).map(str::to_string) else { continue };
            let (clock, held) = (self.clock, &self.held_until);
            let actor = p.actor;
            let pick = g.talk_gesture(p.actor, p.partner, &folder, &|id| held.get(&(actor, id)).is_some_and(|&u| clock < u));
            match pick {
                Some((idle, _)) => {
                    self.gestures += 1;
                    if let Some(l) = self.start(g, actors, i, p.actor, idle, IdleSource::Gesture) {
                        log.push(format!("talk gesture: {} {} -> {l}", p.actor, if p.talking { "talks" } else { "listens" }));
                    }
                }
                None => {
                    self.retry.insert(p.actor, self.clock + 1.0);
                }
            }
        }
        // A script's PickIdle: the tree's pick for the actor (`Game::pick_idle`).
        for actor in std::mem::take(&mut g.idle_picks) {
            let Some(&i) = index.get(&actor.0) else { continue };
            let Some(folder) = actors.placed.get(i).and_then(|pl| self.clips.folder(&pl.skeleton)).map(str::to_string) else { continue };
            let (clock, held) = (self.clock, &self.held_until);
            if let Some(idle) = g.pick_idle(actor, &folder, &|id| held.get(&(actor, id)).is_some_and(|&u| clock < u)) {
                if let Some(l) = self.start(g, actors, i, actor, idle, IdleSource::Picked) {
                    log.push(l);
                }
            }
        }
        self.background(g, actors, &now, place, eye, dt, &mut log);
        // A conversation over: its gestures fade.
        let gone: Vec<FormId> = self.parts.keys().copied().filter(|a| !now.contains(a)).collect();
        for a in gone {
            self.parts.remove(&a);
            self.retry.remove(&a);
            if let Some((r, why)) = index.get(&a.0).and_then(|i| self.runs.get_mut(i)) {
                if *why == IdleSource::Gesture {
                    r.stop();
                }
            }
        }
        // Loops and fades; walking off leaves an idle.
        let mut finished = Vec::new();
        for (&i, (r, _)) in self.runs.iter_mut() {
            let walking = actors.states.get(i).is_some_and(|s| s.dead || matches!(s.clip, nvv_render::actors::Clip::Walk | nvv_render::actors::Clip::Run | nvv_render::actors::Clip::Attack));
            if walking {
                r.stop();
            }
            r.advance(dt);
            if r.done() {
                finished.push(i);
            }
        }
        for i in finished {
            self.runs.remove(&i);
            actors.idle_layer.remove(&i);
            if let Some(p) = actors.placed.get(i) {
                g.set_idle_playing(FormId(p.form_id), None);
            }
        }
        for (&i, (r, _)) in &self.runs {
            actors.idle_layer.insert(i, (r.clip.clip.clone(), r.t, r.weight()));
        }
        log
    }

    /// Background life: the actors standing about near the camera play their package's idle
    /// collection (`Game::package_idles`, picked by `IdlePicker`), else now and then a
    /// fidget from the idle tree (`Game::fidget`): with the weapon away (smoking, the
    /// Pip-Boy look, biting nails, drinking while eating), on furniture, or a calm
    /// creature's look about; the tree's own conditions and random percentages decide.
    /// Not while it walks, fights, talks or plays another idle [NVForever engine
    /// idles.rs, idles.md §5, §11.4].
    #[allow(clippy::too_many_arguments)]
    fn background(&mut self, g: &mut fnv_game::Game<'static>, actors: &mut nvv_render::actors::ActorSet, talking: &HashSet<FormId>, place: nvv_cooked::interiors::Place, eye: glam::Vec3, dt: f32, log: &mut Vec<String>) {
        use nvv_render::actors::Clip;
        self.life_in -= dt;
        if self.life_in <= 0.0 {
            self.life_in = LIFE_EVERY;
            self.life_near = (0..actors.placed.len())
                .filter(|&i| actors.placed[i].place == place && !actors.hidden.contains(&i) && !actors.states[i].dead && actors.states[i].pos.distance(eye) < PACKAGE_IDLE_DISTANCE)
                .collect();
            let keep: HashSet<FormId> = self.life_near.iter().map(|&i| FormId(actors.placed[i].form_id)).collect();
            self.collections.retain(|a, _| keep.contains(a));
            self.fidget_check.retain(|a, _| keep.contains(a));
        }
        let near = self.life_near.clone();
        for i in near {
            let (Some(p), Some(st)) = (actors.placed.get(i), actors.states.get(i)) else { continue };
            let id = FormId(p.form_id);
            let seated = st.clip == Clip::Sit;
            // Getting on or off furniture (GetSitting 2 or 4): its clip plays alone.
            let moving = seated && g.furniture_use(id).is_some_and(|u| u.state != 3);
            if st.dead || !(st.clip == Clip::Idle || seated) || moving || talking.contains(&id) || g.awareness.state(id).in_combat() {
                self.fidget_check.remove(&id);
                continue;
            }
            let busy = self.runs.get(&i).is_some_and(|(r, _)| !r.ended());
            let Some(folder) = self.clips.folder(&p.skeleton).map(str::to_string) else { continue };
            // On a cross (its package put it on a crucifix): the hanging loop holds it there
            // whenever nothing else plays; the package's own idles (giving up, a fidget)
            // take turns with it. Without it the crucified stood on the ground between
            // those (device log 2026-12-01: only `specialidle_nvcrucified*` one-shots).
            let (cross_bases, hang_idle) = self.cross.get_or_insert_with(|| {
                let bases = g.data.edids.iter().filter(|(k, _)| k.contains("crucifix")).map(|(_, v)| *v).collect();
                (bases, g.data.by_edid("DynamicIdle_NVCrucifiedIdle"))
            });
            let hang = *hang_idle;
            let on_furniture_cross = g.furniture_use(id).and_then(|u| g.world.placed.get(u.reference)).is_some_and(|r| cross_bases.contains(&r.base));
            // (Or its package's idles are the crucified's own.)
            let cross_idles = || g.package_idles(id).is_some_and(|(_, c)| c.idles.iter().any(|&x| g.idle_animation_path(x).is_some_and(|p| p.to_ascii_lowercase().contains("nvcrucif"))));
            let on_cross = hang.is_some() && (on_furniture_cross || cross_idles());
            if on_cross && !busy {
                if let Some(h) = hang {
                    // The package's next idle, when one is due, goes first (below).
                    let due = self.collections.get(&id).is_some_and(|c| c.3 <= 0.0 && c.2.is_some_and(|(_, w)| w <= dt));
                    if !due {
                        let _ = self.start(g, actors, i, id, h, IdleSource::PackageIdles);
                    }
                }
            }
            let busy = busy && !on_cross;
            // Its package's collection first.
            if let Some((pkg, coll)) = g.package_idles(id) {
                let coll = coll.clone();
                let c = self.collections.entry(id).or_insert_with(|| (pkg, IdlePicker::default(), None, 0.0));
                if c.0 != pkg {
                    *c = (pkg, IdlePicker::default(), None, 0.0);
                }
                c.3 = (c.3 - dt).max(0.0);
                if busy || c.3 > 0.0 {
                    continue;
                }
                if c.2.is_none() {
                    let mut seed = self.seed;
                    for _ in 0..coll.idles.len().max(1) {
                        let roll = |n: usize| {
                            seed ^= seed << 13;
                            seed ^= seed >> 17;
                            seed ^= seed << 5;
                            seed as usize % n.max(1)
                        };
                        let next = c.1.next(&coll, roll);
                        c.2 = next.filter(|(idle, _)| g.idle_allowed(id, *idle));
                        if c.2.is_some() {
                            break;
                        }
                    }
                    self.seed = seed;
                    if c.2.is_none() {
                        c.3 = RETRY_SECONDS.max(coll.timer);
                        continue;
                    }
                }
                let Some((idle, wait)) = c.2.as_mut() else { continue };
                *wait -= dt;
                if *wait <= 0.0 {
                    let idle = *idle;
                    c.2 = None;
                    self.collection_idles += 1;
                    if let Some(l) = self.start(g, actors, i, id, idle, IdleSource::PackageIdles) {
                        log.push(format!("background: {l}"));
                    }
                }
                continue;
            }
            // Else a fidget now and then, near the camera only (not on a cross).
            if on_cross || st.pos.distance(eye) >= LIFE_DISTANCE {
                self.fidget_check.remove(&id);
                continue;
            }
            let creature = folder.split('\\').any(|s| s == "creatures");
            let kind = if creature {
                FidgetKind::Calm
            } else if seated {
                FidgetKind::OnFurniture
            } else {
                FidgetKind::WeaponAway
            };
            let check = self.fidget_check.entry(id).or_insert_with(|| first_check(id.0, kind));
            *check -= dt;
            if *check > 0.0 || busy {
                continue;
            }
            *check = FIDGET_CHECK_SECONDS;
            if (kind == FidgetKind::WeaponAway && (g.draws_weapon(id) || g.fidget_held_off(id))) || (kind == FidgetKind::Calm && g.draws_weapon(id)) {
                continue;
            }
            let (clock, held) = (self.clock, &self.held_until);
            let data = g.data;
            let pick = g.fidget(id, &folder, kind, &|idle| {
                // A calm creature's Idle-section leaves are its standing looks.
                if kind == FidgetKind::Calm && data.idles.get(&idle).is_some_and(|d| d.section == 0) {
                    return true;
                }
                held.get(&(id, idle)).is_some_and(|&u| clock < u)
            });
            if let Some(idle) = pick {
                self.fidgets += 1;
                if let Some(l) = self.start(g, actors, i, id, idle, kind.source()) {
                    log.push(format!("background: {l}"));
                }
            }
        }
    }

    /// The player activates something: the idle tree is asked for the animation (drinking from
    /// placeable water, NVForever `Game::activate_idle`) and it plays on the player's body,
    /// which is drawn in the third person only. A log line back.
    pub fn activation(&mut self, g: &mut fnv_game::Game<'static>, actors: &mut nvv_render::actors::ActorSet) -> Option<String> {
        let player = FormId::PLAYER_REF;
        let skeleton = actors.placed.first()?.skeleton.clone();
        let folder = self.clips.folder(&skeleton)?.to_string();
        let (clock, held) = (self.clock, &self.held_until);
        let (idle, _) = g.activate_idle(player, &folder, &|id| held.get(&(player, id)).is_some_and(|&u| clock < u))?;
        self.play_player(g, actors, idle)
    }

    /// `idle` on the player's body (an activation's, a perk's: the Cannibal's meal): its cooked
    /// clip when it is for the body's skeleton. A log line back.
    pub fn play_player(&mut self, g: &mut fnv_game::Game<'static>, actors: &mut nvv_render::actors::ActorSet, idle: FormId) -> Option<String> {
        let player = FormId::PLAYER_REF;
        let skeleton = actors.placed.first()?.skeleton.clone();
        let def = g.idle_def(idle)?;
        let path = normalize(g.idle_animation_path(idle)?);
        let clip = self.clips.by_path.get(&path).cloned()?;
        if clip.skeleton != skeleton {
            return None;
        }
        let passes = match (def.loop_min, def.loop_max) {
            (255, 255) | (0, 0) => Some(1),
            (a, b) => Some(a.max(1) as u32 + self.random() % ((b as u32).max(a.max(1) as u32) - a.max(1) as u32 + 1)),
        };
        self.held_until.insert((player, idle), self.clock + def.replay_delay.max(0) as f64);
        let line = format!("idle: the player plays {} ({:.1} s)", path.rsplit(char::from(92)).next().unwrap_or(&path), clip.len);
        self.player_run = Some(Run::new(idle.0, clip, passes));
        g.set_idle_playing(player, Some(idle));
        Some(line)
    }

    /// The player's activation idle moves on (loops, fades); laid over the player's body.
    pub fn step_player(&mut self, g: &mut fnv_game::Game<'static>, actors: &mut nvv_render::actors::ActorSet, dt: f32) {
        let Some(r) = self.player_run.as_mut() else { return };
        r.advance(dt);
        if r.done() {
            self.player_run = None;
            actors.idle_layer.remove(&0);
            g.set_idle_playing(FormId::PLAYER_REF, None);
            return;
        }
        actors.idle_layer.insert(0, (r.clip.clip.clone(), r.t, r.weight()));
    }

    /// Starts `idle` on actor `i` (reference `actor`); a log line back.
    fn start(&mut self, g: &mut fnv_game::Game<'static>, actors: &nvv_render::actors::ActorSet, i: usize, actor: FormId, idle: FormId, source: IdleSource) -> Option<String> {
        let def = g.idle_def(idle)?;
        let path = normalize(g.idle_animation_path(idle)?);
        let Some(clip) = self.clips.by_path.get(&path).cloned() else {
            if self.told_missing.insert(path.clone()) {
                return Some(format!("idle: {actor} asked for {idle} ({source:?}): {path} not cooked (nvv-actors --idles)"));
            }
            return None;
        };
        if actors.placed.get(i).is_none_or(|p| p.skeleton != clip.skeleton) {
            return Some(format!("idle: {actor} asked for {idle} ({source:?}): {path} is for another skeleton"));
        }
        if let Some((r, _)) = self.runs.get_mut(&i) {
            if r.idle == idle.0 && source != IdleSource::Gesture {
                r.again();
                return Some(format!("idle: {actor} plays {idle} again: not started over ({source:?})"));
            }
        }
        let passes = match (def.loop_min, def.loop_max) {
            (255, 255) => None,
            (0, 0) => Some(1),
            (a, b) => {
                let lo = a.max(1) as u32;
                let hi = (b as u32).max(lo);
                Some(lo + self.random() % (hi - lo + 1))
            }
        };
        let name = path.rsplit('\\').next().unwrap_or(&path).to_string();
        let line = format!("idle: {actor} plays {name} ({:.1} s, loop {}, fades {:.2} / {:.2}) ({source:?})", clip.len, passes.map_or("forever".to_string(), |n| n.to_string()), clip.fade_in, clip.fade_out);
        self.held_until.insert((actor, idle), self.clock + def.replay_delay.max(0) as f64);
        self.runs.insert(i, (Run::new(idle.0, clip, passes), source));
        self.started += 1;
        g.set_idle_playing(actor, Some(idle));
        Some(line)
    }
}
