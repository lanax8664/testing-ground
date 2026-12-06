//! Hostile people and robots with a gun (`crate::arms`) keep their distance and shoot: they
//! come along the navmesh until the player is in range and in sight, stand, turn and fire
//! at the gun's rate (slowed for aim [hypothesis]), each shot hitting by
//! `arms::hit_chance`.
//!
//! A first fight: the player shoots straight from the crosshair (R), hostile creatures chase
//! and bite. Hostility, health and bite damage come from the records (`nvv_cooked::actors`:
//! AIDT aggression, CREA DATA health and damage); a creature whose aggression is at least
//! Aggressive attacks the player on sight [hypothesis: the game also weighs factions and the
//! aggro radius warning, NVForever `fnv-game::aggro`]. Creatures chase along the cooked
//! navmesh (`crate::nav`: a path to the player every half second, walking its waypoints at
//! the navmesh's height, interiors' floors included); where there is no path (the navmesh
//! not in yet, the player off it) they run straight at the player over the landscape.

use glam::{Vec2, Vec3};
use nvv_cooked::interiors::Place;
use crate::arms::{Arms, Attack, TimedAttack};
use crate::body_spacing::{self, Body};
use crate::creature_attacks::{Catalogue, NaturalAttack, Swing};
use crate::nav::NavWorld;
use nvv_render::actors::{ActorSet, ActorState, Clip};
use std::collections::HashMap;

/// A chasing creature's way to the player and the time to the next path.
struct Chase {
    way: Vec<Vec3>,
    repath: f32,
}

/// A sidestep may not cross solid geometry or leave the actor's walkable floor.
fn adjusted_footing(body: Body, step: Vec2, nav: Option<&NavWorld>, ground: &dyn Fn(Vec3) -> Option<f32>, sight: &mut dyn FnMut(Vec3, Vec3) -> bool) -> Option<Vec3> {
    if step.length_squared() < 1e-6 {
        return None;
    }
    let from = body.feet;
    let mut to = from + step.extend(0.0);
    let probe = Vec3::Z * 40.0;
    let on_nav = nav.is_some_and(|n| n.tri_at(from + probe).is_some());
    to.z = if on_nav {
        nav?.height_at(to + probe)?
    } else {
        ground(to).unwrap_or(from.z)
    };
    let chest = Vec3::Z * (body.height * 0.45).clamp(18.0, 48.0);
    ((to.z - from.z).abs() <= 36.0 && sight(from + chest, to + chest)).then_some(to)
}

fn walk_around(state: &mut ActorState, way: Vec2, dt: f32, slot: usize, bodies: &mut [Option<Body>], nav: Option<&NavWorld>, ground: &dyn Fn(Vec3) -> Option<f32>, sight: &mut dyn FnMut(Vec3, Vec3) -> bool) -> f32 {
    let from = state.pos;
    let step = way.normalize_or_zero() * (CREATURE_SPEED * dt).min(way.length());
    let body = bodies[slot];
    let clipped = body.map_or(step, |body| body_spacing::clip(body, step, bodies));
    let to = if let Some(body) = body.filter(|_| (clipped - step).length_squared() > 1e-5) {
        let mut to = adjusted_footing(body, clipped, nav, ground, sight);
        if clipped.length_squared() < step.length_squared() * 0.5 {
            // Follow the edge of an actor blocking the centre line. Prefer the same
            // side on successive frames, and try the other when there's a wall.
            let side = if body.id & 1 == 0 { step.perp() } else { -step.perp() };
            for turn in [side, -side] {
                let detour = body_spacing::clip(body, step * 0.45 + turn * 0.89, bodies);
                if detour.length_squared() <= clipped.length_squared() {
                    continue;
                }
                if let Some(pos) = adjusted_footing(body, detour, nav, ground, sight) {
                    to = Some(pos);
                    break;
                }
            }
        }
        to.unwrap_or(from)
    } else {
        let mut to = from + step.extend(0.0);
        to.z = nav.and_then(|n| n.height_at(to + Vec3::Z * 40.0)).or_else(|| ground(to)).unwrap_or(from.z);
        to
    };
    state.pos = to;
    if let Some(body) = &mut bodies[slot] {
        body.feet = to;
    }
    let moved = (to - from).truncate();
    if moved.length_squared() > 0.01 {
        state.rot_z = moved.x.atan2(moved.y);
    }
    moved.length()
}

struct WeaponAttack {
    weapon: u32,
    elapsed: f32,
}

impl WeaponAttack {
    fn step(&mut self, dt: f32, attack: TimedAttack) -> bool {
        let before = self.elapsed;
        self.elapsed += dt;
        before < attack.contact && self.elapsed >= attack.contact
    }
}

/// A waypoint counts as reached this near (horizontally).
const REACHED: f32 = 30.0;
/// A gunman stands and fires within this part of its gun's range (and 1,500 units).
const STAND_OFF: f32 = 0.85;
/// Only for a gun whose record the game's rules have not given (`NpcGun::paced`): its
/// time between shots is its gun's times this, plus [`AIM_TIME`] [hypothesis]. A paced gun
/// fires as NVForever's NPCs do: bursts, or the Semi-Automatic Fire Delay after each shot.
const FIRE_SLOWER: f32 = 2.5;
const AIM_TIME: f32 = 0.3;
/// Seconds before a gunman's first shot, after it has the player in sight [hypothesis: it
/// draws its weapon and aims].
const DRAW_TIME: f32 = 1.2;
/// How long a gunman's attack clip shows after a shot, seconds [design].
const ATTACK_SHOWN: f32 = 0.45;
/// Eye height of a gunman, for its line of sight.
const GUNMAN_EYE: f32 = 110.0;

/// How far the player's shots reach [hypothesis: the weapon's own range is the AI's].
const SHOT_RANGE: f32 = 6000.0;
/// Creatures notice the player within this (or their aggro radius, if larger).
const NOTICE: f32 = 1500.0;
/// The share of the noticing distance left while the player sneaks [hypothesis: stands in
/// for the game's detection, which weighs light, movement and Sneak skill].
pub const SNEAK_NOTICE: f32 = 0.4;
/// A sneak attack's damage multiplier [hypothesis: the game makes it a critical, whose
/// damage the weapon's critical damage and multiplier set].
pub const SNEAK_ATTACK: f32 = 2.0;
/// They stop chasing past this.
const GIVE_UP: f32 = 4000.0;
const CREATURE_SPEED: f32 = 300.0;
/// Nearby bodies that can still get in the way of an engaged actor.
const BODY_RANGE: f32 = GIVE_UP + 256.0;
/// Bite reach beyond the creature's own bounding radius.
const REACH: f32 = 70.0;
/// How far past its reach a creature's blow still lands on a player moving away at the
/// moment of contact [design: the body's own reach plus a step; the original's attack
/// clips carry the creature forward, ours stand].
const MOVING_LEEWAY: f32 = 1.3;
/// The player's health before the game's rules are read (`crate::xp`).
pub const PLAYER_HEALTH: f32 = 100.0;
/// A dead actor takes this long to fall over.
const FALL_TIME: f32 = 0.6;
/// A fleeing actor runs until it is this far from the player, then cowers; it runs again
/// when the player comes within half of it [hypothesis: NVForever `fnv_ai::goal::flee_distance`
/// gives the game's own distance; this stands in for it while the fight is New Vitas's].
pub const FLEE_DISTANCE: f32 = 1800.0;

/// How near a weapon on the ground an actor going for it stands to pick it up, units
/// [NVForever `fnv_ai::rearm::ARRIVE_WITHIN` is 160 beyond the navmesh; here the item is
/// walked to itself: design].
pub const FETCH_REACH: f32 = 60.0;

pub struct Combat {
    pub health: f32,
    /// The player's maximum health (by level, `crate::xp`).
    pub max_health: f32,
    /// Seconds since the player died (respawn after a few).
    pub dead_for: Option<f32>,
    /// What the crosshair is on: actor index (for the HUD).
    pub target: Option<usize>,
    /// Hit marker time left.
    pub hit_flash: f32,
    /// Actors that took a bite this attack cycle (one bite per cycle).
    bitten: Vec<(usize, u32)>,
    pub kills: u32,
    /// Creatures after the player within [`BATTLE_RADIUS`] this frame (battle music).
    pub engaged: usize,
    /// The player crouched: hostile actors notice from [`SNEAK_NOTICE`] of the distance,
    /// and a shot at one that has not noticed is a sneak attack.
    pub sneaking: bool,
    /// The stealth indicator: 0 hidden, 1 caution (a hostile actor near that has not
    /// noticed), 2 danger (one fights).
    pub danger: u8,
    /// NVForever's detection of the player by each actor near (by reference): 0 hidden,
    /// 1 noticed, 2 detected (`GameLayer::detection_round`), while `detect_live`: then a
    /// hostile actor fights only once it detects the player (or fights already), the
    /// indicator is the highest band any actor has the player in, and a shot at one that
    /// has not detected the player is a sneak attack. Without it, the old distance rule.
    pub detect: HashMap<u32, u8>,
    pub detect_live: bool,
    chases: HashMap<usize, Chase>,
    /// Paths found and not found (for the log).
    pub paths: (u32, u32),
    /// Hostile actors and their guns.
    pub arms: Arms,
    /// A creature's natural damage and centre-to-centre reach, by reference.
    pub natural_attacks: HashMap<u32, NaturalAttack>,
    pub creature_catalogue: Catalogue,
    creature_swings: HashMap<u32, Swing>,
    /// Actors NVForever's rules say would not attack the player (factions, companions,
    /// Sunny Smiles's dog): New Vitas's own rule (aggressive creatures attack) gives way.
    pub peaceful: std::collections::HashSet<u32>,
    /// Actors fleeing from the player (NVForever's rules: a cowardly one, a child; by
    /// reference), and whether each cowers now, far enough off.
    pub fleeing: HashMap<u32, bool>,
    /// Disarmed actors going for a weapon on the ground (by reference): where it lies.
    /// They run there and stand by it, holding their attacks (`World::rearm_frame` picks
    /// it up).
    pub fetch: HashMap<u32, Vec3>,
    /// Actors NVForever has fighting another actor, not the player (by reference): the
    /// one they fight (an index into the actor set) and the weapon they hold, if a gun or
    /// a melee weapon of the arms list. They chase, swing and shoot at it as at the player,
    /// their blows going to [`Events::npc_hits`] [NVForever combat AI: `combat_target_of`].
    pub rivals: HashMap<u32, (usize, Option<u32>)>,
    /// Seconds before each gunman's next shot.
    aim: HashMap<usize, f32>,
    /// Rounds of the burst each gunman with an automatic weapon is firing.
    burst: HashMap<usize, u32>,
    /// Each fighter's combat style's Semi-Auto Firing Delay multipliers (min, max), by
    /// reference (set when it takes up the fight; (1, 1) without).
    pub delay_mult: HashMap<u32, (f32, f32)>,
    /// Seconds since each gunman's last shot (its attack clip shows for a moment).
    since_shot: HashMap<usize, f32>,
    weapon_attacks: HashMap<u32, WeaponAttack>,
    /// Each skeleton's body parts (by its cooked file name): a shot's damage is the part's.
    pub parts: HashMap<String, Vec<crate::vats::Part>>,
    /// VATS and the player's flying projectiles feed their hits into the regular update.
    pub queued_parts: Vec<(f32, PartHit)>,
    /// The directions of this frame's shot's projectiles (the gun's spread, a shotgun's
    /// pellets); empty: one along the view.
    pub pellets: Vec<Vec3>,
    /// The next shot's reach when shorter than a gun's (a melee strike), taken with it.
    pub shot_range: Option<f32>,
    /// The actors of the place within [`NEAR_RADIUS`] of the player, made again every
    /// [`NEAR_EVERY`] seconds or when the player moves on or changes place: the fight
    /// looks only at them (it went through all 5,364 placed actors every frame, 8 ms a
    /// frame on the Vita, 2026-11-28).
    near: Vec<usize>,
    bodies: Vec<Option<Body>>,
    near_age: f32,
    near_key: Option<(Place, Vec3)>,
    rng: u32,
}

/// The fight's near list: its radius (past the farthest a fight goes on, [`GIVE_UP`], and
/// the shots' reach), how often it is made again, and how far the player may move first.
const NEAR_RADIUS: f32 = 9000.0;
const NEAR_EVERY: f32 = 0.5;
const NEAR_MOVE: f32 = 600.0;

/// Fighting this near counts for the battle music (`fCombatMusicNearCombatOuterRadius`).
pub const BATTLE_RADIUS: f32 = 2000.0;

/// One of the player's hits on a body part.
#[derive(Clone, Debug)]
pub struct PartHit {
    pub actor: usize,
    /// The part's name (empty when none was near the line) and its damage multiplier.
    pub part: String,
    pub mult: f32,
    /// Crouched at an actor that had not noticed.
    pub sneak: bool,
    pub unaware: bool,
    pub vats: bool,
    /// Projectiles in the shot (its damage is shared among them).
    pub projectiles: u32,
    /// Projectiles that hit this part together, as with a successful VATS shotgun shot.
    pub landed: u32,
    /// Weapon and ammo at the moment the attack was fired, for deferred hits.
    pub source: Option<(u32, Option<u32>)>,
}

/// What happened this frame (for the log).
#[derive(Default)]
pub struct Events {
    pub shots: u32,
    pub hits: Vec<(String, f32, bool)>,
    pub bites: Vec<(String, f32)>,
    /// The actors hit (index, killed) and those that bit, for their sounds.
    pub hit_actors: Vec<(usize, bool)>,
    /// Each of the player's hits: the actor, the damage dealt, whether on the head (for
    /// NVForever's `Game::hit`, phase 6).
    pub dealt: Vec<(usize, f32, bool)>,
    pub bite_actors: Vec<(usize, Option<&'static str>)>,
    /// Gunmen's shots (actor, hit), for their sounds and the log.
    pub npc_shots: Vec<(usize, bool, f32)>,
    /// A contact or release key was reached by an armed NPC (actor slot, weapon).
    pub npc_attacks: Vec<(usize, u32, Attack)>,
    /// The player's hits by part, for the game's damage formula (`newvitas`
    /// `gamecombat`): what `dealt` holds, with the part and how the hit was made.
    pub part_hits: Vec<PartHit>,
    /// The lines of the player's projectiles that struck no actor (for their impacts on
    /// the world), and where those that did struck (actor, part's bone).
    pub misses: Vec<Vec3>,
    pub struck: Vec<(usize, Option<usize>)>,
    /// The player's shots that struck a corpse (the body, the bone): they may take a part.
    pub corpse_hits: Vec<(usize, Option<usize>)>,
    pub player_died: bool,
    /// Fleeing actors that stopped far enough off this frame (to cower: an idle the game
    /// picks, `Game::flee_idle`).
    pub cower: Vec<usize>,
    /// One actor's blow or shot that reached another ([`Combat::rivals`]), for the game's
    /// rules (`newvitas` deals it through NVForever: health, death, the limb it took).
    pub npc_hits: Vec<NpcHit>,
}

/// An actor's blow on another actor (not the player).
#[derive(Clone, Debug, PartialEq)]
pub struct NpcHit {
    pub attacker: usize,
    pub target: usize,
    /// The weapon (a gun's shot, a melee weapon's strike); none for a creature's bite.
    pub weapon: Option<u32>,
    /// Its raw damage (a bite's, the gun's).
    pub raw: f32,
    /// A gun's shot (its sound), else a blow.
    pub shot: bool,
    /// A power attack (the creature's).
    pub power: bool,
}

impl Combat {
    /// The body part of actor `i` a line from `eye` along `dir` passes nearest, within
    /// 13 units of a head bone or 28 of another [design: about a head's and a limb's
    /// reach from their bones].
    pub fn part_hit(&self, actors: &mut ActorSet, i: usize, eye: Vec3, dir: Vec3) -> Option<&crate::vats::Part> {
        let (skel, bones) = actors.bones_world(i)?;
        let parts = self.parts.get(&skel)?;
        let d = dir.normalize_or_zero();
        let mut best: Option<(f32, &crate::vats::Part)> = None;
        for p in parts {
            let Some(m) = bones.get(p.bone) else { continue };
            let at = m.w_axis.truncate();
            let along = (at - eye).dot(d);
            if along <= 0.0 {
                continue;
            }
            let off = (at - (eye + d * along)).length();
            let reach = if p.head { 13.0 } else { 28.0 };
            if off < reach && best.is_none_or(|b| off / reach < b.0) {
                best = Some((off / reach, p));
            }
        }
        best.map(|b| b.1)
    }

    pub fn new() -> Combat {
        Combat { health: PLAYER_HEALTH, max_health: PLAYER_HEALTH, dead_for: None, target: None, hit_flash: 0.0, bitten: Vec::new(), kills: 0, engaged: 0, sneaking: false, danger: 0, detect: HashMap::new(), detect_live: false, chases: HashMap::new(), paths: (0, 0), arms: Arms::default(), natural_attacks: HashMap::new(), creature_catalogue: Catalogue::default(), creature_swings: HashMap::new(), peaceful: Default::default(), fleeing: HashMap::new(), fetch: HashMap::new(), rivals: HashMap::new(), aim: HashMap::new(), burst: HashMap::new(), delay_mult: HashMap::new(), since_shot: HashMap::new(), weapon_attacks: HashMap::new(), parts: HashMap::new(), queued_parts: Vec::new(), pellets: Vec::new(), shot_range: None, near: Vec::new(), bodies: Vec::new(), near_age: 0.0, near_key: None, rng: 0x2545_f491 }
    }

    pub fn committed_weapon(&self, actor: u32) -> Option<u32> {
        self.weapon_attacks.get(&actor).filter(|a| a.elapsed >= 0.0).map(|a| a.weapon)
    }

    pub fn queue_vats_hit(&mut self, actor: usize, damage: f32, part: &crate::vats::Part, source: (u32, Option<u32>), pellets: u32) {
        let pellets = pellets.max(1);
        self.queued_parts.push((damage * part.mult, PartHit {
            actor, part: part.name.clone(), mult: part.mult, sneak: false, unaware: false,
            vats: true, projectiles: pellets, landed: pellets, source: Some(source),
        }));
    }

    /// One frame. `eye` and `dir` are the camera's; `shot` the damage of a round the
    /// player's weapon fired this frame (`crate::weapon::Gun`); `ground(x, y)` the
    /// landscape's height outside.
    #[allow(clippy::too_many_arguments)]
    pub fn update(&mut self, actors: &mut ActorSet, place: Place, eye: Vec3, dir: Vec3, feet: Vec3, shot: Option<f32>, dt: f32, ground: &dyn Fn(f32, f32) -> Option<f32>, nav: Option<&NavWorld>, sight: &mut dyn FnMut(Vec3, Vec3) -> bool) -> Events {
        let mut ev = Events::default();
        self.hit_flash = (self.hit_flash - dt).max(0.0);
        if let Some(t) = self.dead_for.as_mut() {
            *t += dt;
        }
        let alive = self.dead_for.is_none();
        // The near list.
        self.near_age += dt;
        let stale = match self.near_key {
            Some((p, at)) => p != place || (at - feet).length() > NEAR_MOVE || self.near_age > NEAR_EVERY,
            None => true,
        };
        if stale {
            if self.near_key.is_some_and(|(p, _)| p != place) {
                self.weapon_attacks.clear();
                self.creature_swings.clear();
            }
            self.near.clear();
            for i in 0..actors.placed.len() {
                if actors.placed[i].place == place && (actors.states[i].pos.distance(feet) < NEAR_RADIUS || self.chases.contains_key(&i) || self.aim.contains_key(&i)) {
                    self.near.push(i);
                }
            }
            self.near_age = 0.0;
            self.near_key = Some((place, feet));
        }
        let near = std::mem::take(&mut self.near);
        self.target = actors.hit_in(near.iter().copied(), place, eye, dir, SHOT_RANGE).map(|h| h.0);
        let mut hits: Vec<(usize, f32, String, PartHit)> = Vec::new();
        for (d, ph) in std::mem::take(&mut self.queued_parts) {
            let name = ph.part.clone();
            hits.push((ph.actor, d, name, ph));
        }
        if let (true, Some(damage)) = (alive, shot) {
            ev.shots += 1;
            // Each projectile along its own line (the spread; a shotgun's pellets), the
            // shot's damage shared among them.
            let lines: Vec<Vec3> = if self.pellets.is_empty() { vec![dir] } else { std::mem::take(&mut self.pellets) };
            let n = lines.len() as u32;
            let range = self.shot_range.take().unwrap_or(SHOT_RANGE);
            for d in lines {
                let live = actors.hit_in(near.iter().copied(), place, eye, d, range);
                // A corpse nearer than what the line meets stops it.
                if let Some((ci, t, bone)) = actors.corpse_in(near.iter().copied(), place, eye, d.normalize_or_zero(), range) {
                    if live.is_none_or(|l| t < l.1) {
                        ev.corpse_hits.push((ci, Some(bone)));
                        ev.struck.push((ci, Some(bone)));
                        continue;
                    }
                }
                let Some(i) = live.map(|h| h.0) else {
                    ev.misses.push(d);
                    continue;
                };
                ev.struck.push((i, self.part_hit(actors, i, eye, d).map(|p| p.bone)));
                // The part the shot's line passes nearest (its bone), within its reach: the
                // head doubles a human's damage (BPTD damage multipliers).
                let (mult, part) = match self.part_hit(actors, i, eye, d) {
                    Some(p) => (p.mult, p.name.clone()),
                    None => (1.0, String::new()),
                };
                // Crouched, at one that has not noticed: a sneak attack (with NVForever's
                // detection: one that has not detected the player).
                let undetected = !self.detect_live || self.detect.get(&actors.placed[i].form_id).copied().unwrap_or(0) < 2;
                let unaware = undetected && matches!(actors.states[i].clip, Clip::Idle | Clip::Walk) && !self.chases.contains_key(&i) && !self.aim.contains_key(&i);
                let sneak = self.sneaking && unaware;
                let mut name = part.clone();
                if sneak {
                    name = if name.is_empty() { "sneak attack".into() } else { format!("{name}, sneak attack") };
                }
                let k = if sneak { SNEAK_ATTACK } else { 1.0 };
                hits.push((i, damage / n as f32 * mult * k, name, PartHit { actor: i, part, mult, sneak, unaware, vats: false, projectiles: n, landed: 1, source: None }));
            }
        }
        self.pellets.clear();
        for (i, damage, part, ph) in hits {
            if !alive || actors.states[i].dead {
                continue;
            }
            {
                ev.part_hits.push(ph);
                ev.dealt.push((i, damage, part.contains("Head")));
                let s = &mut actors.states[i];
                s.health -= damage;
                self.hit_flash = 0.15;
                let killed = s.health <= 0.0;
                if killed {
                    s.dead = true;
                    s.clip = Clip::Idle;
                    self.kills += 1;
                } else {
                    // A shot actor turns on the player (NVForever's provocation "Grudge":
                    // "it was attacked"); without a gun it comes to fight up close.
                    self.arms.hostile.entry(actors.placed[i].form_id).or_insert(None);
                    self.peaceful.remove(&actors.placed[i].form_id);
                }
                let label = if part.is_empty() { actors.placed[i].name.clone() } else { format!("{} ({part})", actors.placed[i].name) };
                ev.hits.push((label, s.health.max(0.0), killed));
                ev.hit_actors.push((i, killed));
            }
        }
        // Creatures.
        self.engaged = 0;
        let mut danger = 0u8;
        let mut bodies = std::mem::take(&mut self.bodies);
        bodies.clear();
        bodies.extend(near.iter().map(|&i| {
            let p = &actors.placed[i];
            let s = &actors.states[i];
            if p.place != place || s.dead || s.fall > 0.0 || actors.hidden.contains(&i) || s.pos.distance_squared(feet) > BODY_RANGE * BODY_RANGE {
                return None;
            }
            let (radius, height) = actors.movement_body_size(i);
            Some(Body { id: p.form_id, feet: s.pos, radius, height, movable: false })
        }));
        if alive {
            bodies.push(Some(Body { id: 0x14, feet, radius: nvv_phys::RADIUS, height: nvv_phys::HEIGHT, movable: false }));
        }
        let ground_at = |pos: Vec3| ground(pos.x, pos.y);
        for (slot, &i) in near.iter().enumerate() {
            let form = actors.placed[i].form_id;
            if actors.placed[i].place != place || actors.hidden.contains(&i) {
                actors.full_attack(i, None);
                self.weapon_attacks.remove(&form);
                self.creature_swings.remove(&form);
                continue;
            }
            let st = actors.states[i];
            // Out cold (knocked out, unconscious): lying, out of the fight (the game's
            // knockouts, `World::knockouts_frame`, lay it down and stand it up).
            if !st.dead && st.fall > 0.0 {
                actors.full_attack(i, None);
                self.weapon_attacks.remove(&form);
                self.creature_swings.remove(&form);
                continue;
            }
            if st.dead {
                actors.full_attack(i, None);
                self.weapon_attacks.remove(&form);
                self.creature_swings.remove(&form);
                if st.fall < 1.0 {
                    let s = &mut actors.states[i];
                    s.fall = (s.fall + dt / FALL_TIME).min(1.0);
                }
                continue;
            }
            // A fleeing one runs from the player along the navmesh, and cowers once far off.
            if let Some(&cowering) = self.fleeing.get(&actors.placed[i].form_id) {
                actors.full_attack(i, None);
                self.weapon_attacks.remove(&form);
                self.creature_swings.remove(&form);
                actors.overlay.remove(&i);
                self.aim.remove(&i);
                self.burst.remove(&i);
                let dist = (st.pos - feet).truncate().length();
                let s = &mut actors.states[i];
                if dist >= FLEE_DISTANCE || (cowering && dist >= FLEE_DISTANCE * 0.5) {
                    if !cowering {
                        self.fleeing.insert(actors.placed[i].form_id, true);
                        self.chases.remove(&i);
                        s.clip = Clip::Idle;
                        s.anim_t = 0.0;
                        ev.cower.push(i);
                    }
                    s.anim_t += dt;
                    continue;
                }
                if cowering {
                    self.fleeing.insert(actors.placed[i].form_id, false);
                }
                if let Some(b) = &mut bodies[slot] {
                    b.movable = true;
                }
                if s.clip != Clip::Run {
                    s.clip = Clip::Run;
                    s.anim_t = 0.0;
                }
                // A point a few metres on, away from the player; along the navmesh when
                // there is a way there, else straight.
                let away = (s.pos - feet).truncate().normalize_or(glam::Vec2::X);
                let goal = s.pos + Vec3::new(away.x, away.y, 0.0) * 400.0;
                let mut target = goal;
                if let Some(nav) = nav {
                    let c = self.chases.entry(i).or_insert(Chase { way: Vec::new(), repath: 0.0 });
                    c.repath -= dt;
                    if c.repath <= 0.0 {
                        c.repath = 0.6;
                        c.way = nav.path(s.pos, goal).unwrap_or_default();
                    }
                    while c.way.len() > 1 && c.way[0].truncate().distance(s.pos.truncate()) < REACHED {
                        c.way.remove(0);
                    }
                    if let Some(w) = c.way.first() {
                        target = *w;
                    }
                }
                let way = (target - s.pos).truncate();
                let moved = walk_around(s, way, dt, slot, &mut bodies, nav, &ground_at, sight);
                s.anim_t += (moved / CREATURE_SPEED).min(dt);
                continue;
            }
            // Going for a weapon on the ground: along the navmesh to it, then standing by it.
            if let Some(&goal) = self.fetch.get(&actors.placed[i].form_id) {
                actors.full_attack(i, None);
                self.weapon_attacks.remove(&form);
                self.creature_swings.remove(&form);
                actors.overlay.remove(&i);
                self.aim.remove(&i);
                self.burst.remove(&i);
                let s = &mut actors.states[i];
                let to = (goal - s.pos).truncate();
                if to.length() > 1.0 {
                    s.rot_z = to.x.atan2(to.y);
                }
                if to.length() <= FETCH_REACH {
                    self.chases.remove(&i);
                    if s.clip != Clip::Idle {
                        s.clip = Clip::Idle;
                        s.anim_t = 0.0;
                    }
                    s.anim_t += dt;
                    continue;
                }
                if let Some(b) = &mut bodies[slot] {
                    b.movable = true;
                }
                if s.clip != Clip::Run {
                    s.clip = Clip::Run;
                    s.anim_t = 0.0;
                }
                let mut target = goal;
                if let Some(nav) = nav {
                    let c = self.chases.entry(i).or_insert(Chase { way: Vec::new(), repath: 0.0 });
                    c.repath -= dt;
                    if c.repath <= 0.0 {
                        c.repath = 0.5;
                        c.way = nav.path(s.pos, goal).unwrap_or_default();
                    }
                    while c.way.len() > 1 && c.way[0].truncate().distance(s.pos.truncate()) < REACHED {
                        c.way.remove(0);
                    }
                    if let Some(w) = c.way.first() {
                        target = *w;
                    }
                }
                let way = (target - s.pos).truncate();
                let moved = walk_around(s, way, dt, slot, &mut bodies, nav, &ground_at, sight);
                s.anim_t += (moved / CREATURE_SPEED).min(dt);
                continue;
            }
            // One fighting another actor (NVForever's combat target): that actor's feet
            // stand for the player's below, its blows go to `npc_hits`.
            let rival = self.rivals.get(&form).copied().filter(|&(j, _)| j < actors.placed.len() && j != i && actors.placed[j].place == place && !actors.states[j].dead && !actors.hidden.contains(&j));
            let feet = rival.map_or(feet, |(j, _)| actors.states[j].pos);
            let alive = alive || rival.is_some();
            // Who is not fighting is settled first, cheaply (most of the place's actors).
            let p = &actors.placed[i];
            let form_id = p.form_id;
            let hostile =!self.peaceful.contains(&p.form_id) && ((p.aggression >= 1 && p.attack.is_some()) || self.arms.hostile.contains_key(&p.form_id));
            let dist = (st.pos - feet).truncate().length();
            let full = NOTICE.max(p.aggro_radius as f32);
            let notice = if self.sneaking { full * SNEAK_NOTICE } else { full };
            let band = self.detect.get(&p.form_id).copied();
            if self.detect_live {
                danger = danger.max(band.unwrap_or(0));
            } else if hostile && alive && dist < full && st.clip == Clip::Idle && !self.chases.contains_key(&i) && !self.aim.contains_key(&i) {
                danger = danger.max(1);
            }
            // With NVForever's detection: it fights once it detects the player (a band it
            // was not measured in yet keeps the distance rule), and goes on while it chases.
            let notices = match (self.detect_live, band) {
                (true, Some(b)) => b >= 2,
                _ => dist < notice,
            };
            let fighting = st.clip != Clip::Idle && (self.chases.contains_key(&i) || self.aim.contains_key(&i) || st.clip == Clip::Attack);
            let engaged = match rival {
                Some(_) => dist < GIVE_UP,
                None => hostile && alive && (notices || (fighting && dist < GIVE_UP) || (!self.detect_live && st.clip != Clip::Idle && dist < GIVE_UP)),
            };
            if !engaged {
                actors.full_attack(i, None);
                self.weapon_attacks.remove(&form);
                self.creature_swings.remove(&form);
                actors.overlay.remove(&i);
                // Only what the fight itself set is undone: a walk or a run NVForever's AI
                // gives the actor stays (resetting it each frame froze walkers on their clip's
                // first frame, 2026-11-28).
                if st.clip == Clip::Attack || self.chases.contains_key(&i) || self.aim.contains_key(&i) {
                    self.chases.remove(&i);
                    self.aim.remove(&i);
                    self.burst.remove(&i);
                    let s = &mut actors.states[i];
                    s.clip = Clip::Idle;
                    s.anim_t = 0.0;
                }
                // Idle clips are only seen near the camera.
                if dist < nvv_render::actors::ACTOR_DISTANCE {
                    actors.states[i].anim_t += dt;
                }
                continue;
            }
            if rival.is_none() {
                if dist < BATTLE_RADIUS {
                    self.engaged += 1;
                }
                danger = 2;
            }
            if let Some(b) = &mut bodies[slot] {
                b.movable = st.clip != Clip::Sit;
            }
            let weapon = match rival {
                Some((_, w)) => w,
                None => self.arms.hostile.get(&form).copied().flatten(),
            };
            let gun = match rival {
                Some((_, w)) => w.and_then(|w| self.arms.guns.get(&w)).cloned(),
                None => self.arms.gun_of(p.form_id).cloned(),
            };
            // Against another actor only close-quarters weapon attacks (a thrown one would
            // fly at the player's place).
            let special = weapon.and_then(|w| Some((w, *self.arms.attacks.get(&w)?))).filter(|(_, a)| rival.is_none() || matches!(a.kind, Attack::Melee { .. }));
            let natural = self.natural_attacks.get(&form).copied();
            let (natural_damage, reach) = natural.map_or_else(|| {
                (p.damage as f32, actors.bounds(i).map_or(60.0, |(_, r)| r * 0.6) + REACH)
            }, |a| (a.damage, a.reach));
            let strikes = (weapon.is_none() && natural.is_some()).then(|| self.creature_catalogue.rigs.get(&p.skeleton)).flatten();
            // Allow the actor to finish its current clip when the player dodges, and
            // check the hit only at contact. Test the wall only at start and contact.
            if let (Some(natural), Some(strikes)) = (natural, strikes) {
                let height = bodies[slot].map_or(72.0, |body| body.height);
                let from = st.pos + Vec3::Z * (height * 0.55).clamp(20.0, 96.0);
                let until = (height * 0.65).clamp(36.0, 76.0);
                let in_range = dist <= reach && (feet.z - st.pos.z).abs() <= until;
                let swing = self.creature_swings.entry(form).or_default();
                let s = &mut actors.states[i];
                if swing.active.is_none() && in_range && dt > 0.0 && sight(from, feet + Vec3::Z * 48.0) {
                    self.rng ^= self.rng << 13;
                    self.rng ^= self.rng >> 17;
                    self.rng ^= self.rng << 5;
                    swing.begin(strikes, ((self.rng % 1000) as f32) < natural.power_chance * 1000.0);
                    let to = (feet - st.pos).truncate();
                    if to.length_squared() > 1.0 {
                        s.rot_z = to.x.atan2(to.y);
                    }
                }
                if let Some((index, time, contact)) = swing.step(strikes, dt) {
                    let strike = &strikes[index];
                    s.clip = Clip::Attack;
                    s.anim_t = time;
                    // It keeps after a player who walks off while it swings, as the
                    // original's creatures lunge with their attacks: before, a walk out of
                    // reach for the moment of contact meant no creature ever hit a moving
                    // player (2026-12-02).
                    if dist > reach * 0.6 {
                        walk_around(s, (feet - s.pos).truncate(), dt, slot, &mut bodies, nav, &ground_at, sight);
                    }
                    let dist = (s.pos - feet).truncate().length();
                    let in_range = dist <= reach * MOVING_LEEWAY && (feet.z - s.pos.z).abs() <= until;
                    if contact && in_range {
                        let forward = Vec2::new(s.rot_z.sin(), s.rot_z.cos());
                        let toward = (feet - st.pos).truncate().normalize_or(forward);
                        if forward.dot(toward) >= 0.0 && sight(from, feet + Vec3::Z * 48.0) {
                            match rival {
                                Some((j, _)) => ev.npc_hits.push(NpcHit { attacker: i, target: j, weapon: None, raw: natural.damage, shot: false, power: strike.power }),
                                None => {
                                    self.health -= natural.damage;
                                    ev.bites.push((p.name.clone(), natural.damage));
                                    ev.bite_actors.push((i, strike.power.then_some("AttackPower")));
                                }
                            }
                        }
                    }
                    actors.full_attack(i, Some((&strike.clip, time)));
                    continue;
                }
            } else {
                self.creature_swings.remove(&form);
            }
            let attack_len = actors.clip_length(i, Clip::Attack).unwrap_or(1.0).max(0.3);
            let mut retreat = false;
            if let (Some((weapon, attack)), Some(gun)) = (special, &gun) {
                let (min, max) = match attack.kind {
                    Attack::Melee { reach } => (0.0, reach),
                    Attack::Throw { min, max } => (min, max),
                };
                retreat = dist < min;
                let in_range = (min..=max).contains(&dist)
                    && sight(st.pos + Vec3::Z * GUNMAN_EYE, feet + Vec3::Z * 80.0);
                let committed = self.committed_weapon(form) == Some(weapon);
                if in_range || committed {
                    let attack_state = self.weapon_attacks.entry(form).or_insert(WeaponAttack { weapon, elapsed: -0.3 });
                    if attack_state.weapon != weapon {
                        *attack_state = WeaponAttack { weapon, elapsed: -0.3 };
                    }
                    if attack_state.step(dt, attack) && in_range {
                        match rival {
                            Some((j, _)) => ev.npc_hits.push(NpcHit { attacker: i, target: j, weapon: Some(weapon), raw: gun.damage, shot: false, power: false }),
                            None => {
                                ev.npc_attacks.push((i, weapon, attack.kind));
                                if matches!(attack.kind, Attack::Melee { .. }) {
                                    self.health -= gun.damage;
                                }
                            }
                        }
                    }
                    let elapsed = attack_state.elapsed;
                    let s = &mut actors.states[i];
                    s.clip = Clip::Attack;
                    let to = (feet - s.pos).truncate();
                    if to.length_squared() > 1.0 {
                        s.rot_z = to.x.atan2(to.y);
                    }
                    s.anim_t = elapsed.max(0.0);
                    if elapsed >= attack.duration {
                        self.weapon_attacks.remove(&form);
                    }
                    let clip = if elapsed < 0.0 { &gun.aim_clip } else { &gun.attack_clip };
                    actors.full_attack(i, clip.as_deref().map(|file| (file, elapsed.clamp(0.0, attack.duration - 0.001))));
                    continue;
                }
            }
            self.weapon_attacks.remove(&form);
            actors.full_attack(i, None);
            let gun = gun.filter(|_| special.is_none());
            let s = &mut actors.states[i];
            let mut anim_dt = dt;
            // A gunman stands and fires once in range and in sight (close by, always: a
            // gunman next to the player shoots rather than bites).
            let fire_from = gun.as_ref().map(|g| (g.range * STAND_OFF).min(1500.0));
            let in_sight = match fire_from {
                Some(_) if dist <= reach * 2.0 => true,
                Some(d) if dist <= d => sight(s.pos + Vec3::new(0.0, 0.0, GUNMAN_EYE), feet + Vec3::new(0.0, 0.0, 100.0)),
                _ => false,
            };
            // The gunman's arms: the weapon held out while it aims, its attack clip for a
            // moment after each shot, the run with the weapon (the base clip) while it runs.
            if let (Some(g), true) = (&gun, in_sight) {
                let since = self.since_shot.get(&i).copied().unwrap_or(f32::MAX);
                let over = match (&g.attack_clip, &g.aim_clip) {
                    (Some(a), _) if since < ATTACK_SHOWN => Some((a.clone(), since)),
                    (_, Some(a)) => Some((a.clone(), s.anim_t)),
                    _ => None,
                };
                match over {
                    Some(o) => {
                        actors.overlay.insert(i, o);
                    }
                    None => {
                        actors.overlay.remove(&i);
                    }
                }
            } else {
                actors.overlay.remove(&i);
            }
            if let Some(t) = self.since_shot.get_mut(&i) {
                *t += dt;
            }
            let s = &mut actors.states[i];
            // Face the player: z rotation clockwise from north.
            let to = (feet - s.pos).truncate();
            if to.length() > 1.0 {
                s.rot_z = to.x.atan2(to.y);
            }
            if !in_sight {
                // The trigger let go: the next pull starts a fresh burst.
                self.burst.remove(&i);
            }
            if let (Some(g), true) = (&gun, in_sight) {
                if s.clip != Clip::Idle {
                    s.clip = Clip::Idle;
                    s.anim_t = 0.0;
                }
                let t = self.aim.entry(i).or_insert(DRAW_TIME + (i % 5) as f32 * 0.25);
                *t -= dt;
                if *t <= 0.0 {
                    self.rng ^= self.rng << 13;
                    self.rng ^= self.rng >> 17;
                    self.rng ^= self.rng << 5;
                    let unit = (self.rng % 10_000) as f32 / 10_000.0;
                    let mult = self.delay_mult.get(&form_id).copied().unwrap_or((1.0, 1.0));
                    *t = if !g.paced {
                        g.delay * FIRE_SLOWER + AIM_TIME
                    } else if g.automatic {
                        // A burst of 0.4 s of fire, then a pause [NVForever fnv_combat::burst].
                        let fired = self.burst.entry(i).or_insert(0);
                        *fired += 1;
                        if *fired >= fnv_combat::vats::burst_shots(g.fire_rate) {
                            *fired = 0;
                            g.delay + fnv_combat::burst::pause(mult, unit)
                        } else {
                            g.delay
                        }
                    } else {
                        // The weapon's cycle, then its Semi-Automatic Fire Delay [NVForever
                        // npc_combat: `pull_in`].
                        let (lo, hi) = (g.semi_delay[0] * mult.0, g.semi_delay[1] * mult.1);
                        g.delay + (lo + (hi - lo).max(0.0) * unit).max(0.0)
                    };
                    self.rng ^= self.rng << 13;
                    self.rng ^= self.rng >> 17;
                    self.rng ^= self.rng << 5;
                    let hit = (self.rng % 1000) as f32 / 1000.0 < crate::arms::hit_chance(g, dist);
                    let dmg = g.damage * crate::arms::NPC_DAMAGE;
                    self.since_shot.insert(i, 0.0);
                    match rival {
                        // Every shot is heard; a hit is dealt by the game's rules.
                        Some((j, w)) => ev.npc_hits.push(NpcHit { attacker: i, target: j, weapon: w, raw: if hit { g.damage } else { 0.0 }, shot: true, power: false }),
                        None => {
                            if hit {
                                self.health -= dmg;
                            }
                            ev.npc_shots.push((i, hit, if hit { dmg } else { 0.0 }));
                        }
                    }
                }
            } else if special.is_some() || strikes.is_some() || (dist > reach && !(s.clip == Clip::Attack && dist <= reach * MOVING_LEEWAY * 1.5)) {
                if s.clip != Clip::Run {
                    s.clip = Clip::Run;
                    s.anim_t = 0.0;
                }
                // The next waypoint of the way to the player (straight at the player without one).
                let goal = if retreat {
                    s.pos + (s.pos - feet).with_z(0.0).normalize_or(Vec3::Y) * 320.0
                } else {
                    feet
                };
                let mut target = goal;
                if let Some(nav) = nav {
                    let c = self.chases.entry(i).or_insert(Chase { way: Vec::new(), repath: 0.0 });
                    c.repath -= dt;
                    if c.repath <= 0.0 {
                        c.repath = 0.5 + (i % 7) as f32 * 0.04;
                        match nav.path(s.pos, goal) {
                            Some(w) => {
                                c.way = w;
                                self.paths.0 += 1;
                            }
                            None => {
                                c.way.clear();
                                self.paths.1 += 1;
                            }
                        }
                    }
                    while c.way.len() > 1 && c.way[0].truncate().distance(s.pos.truncate()) < REACHED {
                        c.way.remove(0);
                    }
                    if let Some(w) = c.way.first() {
                        target = *w;
                    }
                }
                let way = (target - s.pos).truncate();
                let moved = walk_around(s, way, dt, slot, &mut bodies, nav, &ground_at, sight);
                anim_dt = (moved / CREATURE_SPEED).min(dt);
            } else {
                if s.clip != Clip::Attack {
                    s.clip = Clip::Attack;
                    s.anim_t = 0.0;
                }
                // Still after the player while it attacks (see the swing's above).
                if dist > reach * 0.6 {
                    walk_around(s, (feet - s.pos).truncate(), dt, slot, &mut bodies, nav, &ground_at, sight);
                }
                let dist = (s.pos - feet).truncate().length();
                // One bite per attack cycle, halfway through it, if the player is in reach then.
                let cycle = (s.anim_t / attack_len) as u32;
                let into = s.anim_t - cycle as f32 * attack_len;
                let done = self.bitten.iter().any(|&(a, c)| a == i && c == cycle);
                if into >= attack_len * 0.5 && !done && dist <= reach * MOVING_LEEWAY {
                    self.bitten.retain(|&(a, _)| a != i);
                    self.bitten.push((i, cycle));
                    match rival {
                        Some((j, w)) => ev.npc_hits.push(NpcHit { attacker: i, target: j, weapon: w.filter(|_| gun.is_none()), raw: natural_damage, shot: false, power: false }),
                        None => {
                            self.health -= natural_damage;
                            ev.bites.push((actors.placed[i].name.clone(), natural_damage));
                            ev.bite_actors.push((i, None));
                        }
                    }
                }
            }
            actors.states[i].anim_t += anim_dt;
        }
        // Resolve actors that were already overlapping, including stationary attackers
        // and enemies restored from an old save. Never move a bystander or the player.
        if dt > 0.0 {
            for (slot, &i) in near.iter().enumerate() {
                let Some(body) = bodies[slot].filter(|b| b.movable) else { continue };
                let shift = body_spacing::correction(body, &bodies, dt);
                let shift = body_spacing::clip(body, shift, &bodies);
                if let Some(pos) = adjusted_footing(body, shift, nav, &ground_at, sight) {
                    actors.states[i].pos = pos;
                    bodies[slot] = Some(Body { feet: pos, ..body });
                }
            }
        }
        self.bodies = bodies;
        self.danger = danger;
        if alive && self.health <= 0.0 {
            self.health = 0.0;
            self.dead_for = Some(0.0);
            ev.player_died = true;
        }
        self.near = near;
        ev
    }

    /// Back to full health after dying (the caller moves the player).
    pub fn respawn(&mut self) {
        self.health = self.max_health;
        self.dead_for = None;
        self.bitten.clear();
        self.chases.clear();
        self.weapon_attacks.clear();
        self.creature_swings.clear();
    }
}

#[cfg(test)]
mod attack_tests {
    use super::*;

    #[test]
    fn a_pursuer_goes_around_a_blocker_on_the_side_the_wall_leaves_open() {
        let mut state = ActorState { pos: Vec3::ZERO, rot_z: 0.0, health: 20.0, max_health: 20.0, clip: Clip::Run, anim_t: 0.0, dead: false, fall: 0.0 };
        let mover = Body { id: 2, feet: state.pos, radius: 20.0, height: 128.0, movable: true };
        let blocker = Body { id: 4, feet: Vec3::X * 40.0, movable: false, ..mover };
        let mut bodies = [Some(mover), Some(blocker)];
        let moved = walk_around(&mut state, Vec2::X * 100.0, 1.0 / 30.0, 0, &mut bodies, None, &|_| Some(0.0), &mut |_, to| to.y <= 0.0);
        assert!(moved > 5.0 && state.pos.y < 0.0);
        assert!(state.pos.distance(blocker.feet) >= 40.0);
        assert_eq!(bodies[0].unwrap().feet, state.pos);
    }

    #[test]
    fn a_throw_only_releases_at_its_clip_key() {
        let attack = TimedAttack::new(Attack::Throw { min: 550.0, max: 1500.0 }, Some(1.833), 2.467);
        let mut state = WeaponAttack { weapon: 0x000BA0F3, elapsed: -0.3 };
        assert!(!state.step(1.65, attack));
        assert!(state.step(0.50, attack));
        assert!(!state.step(0.90, attack));
    }

    #[test]
    fn an_old_cook_without_a_contact_key_still_attacks() {
        let attack = TimedAttack::new(Attack::Melee { reach: 100.0 }, None, 0.6);
        let mut state = WeaponAttack { weapon: 0x00004326, elapsed: 0.0 };
        assert!(!state.step(0.2, attack));
        assert!(state.step(0.2, attack));
        assert!(!state.step(0.2, attack));
    }
}
