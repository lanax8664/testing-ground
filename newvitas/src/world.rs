//! First playable view: Goodsprings drawn by the shared renderer (vitaGL through glow), with a
//! player on foot (collision, gravity), or flying with SELECT (L/R down/up). The buttons
//! follow the PlayStation 3 release's layout [design: the owner asked for retail-accurate
//! controls]: left stick moves, right stick looks, CROSS activates (opens the door in
//! front, talks to the NPC in reach, takes an item), CIRCLE opens the Pip-Boy, SQUARE
//! reloads (held: puts the weapon away; with it away: draws it), TRIANGLE jumps, L aims
//! down the sights (the gyroscope fine-aims there), R fires, a finger held on the front
//! screen grabs a loose object, the rear pad's tap is V.A.T.S., START pauses. Flying,
//! TRIANGLE held runs the clock fast and CIRCLE jumps to the next map marker.
//!
//! Prefers cooked cells (`ux0:data/newvitas/cooked`, made on the PC by `nvv-cook`): no NIF
//! decoding and a few draws per cell. Falls back to decoding the game's files on the Vita.

use crate::config::{self, MIB};
use crate::sys;
use glam::{Mat4, Vec3};
use nvv_cooked::interiors::{InteriorData, Place};
use nvv_render::cooked::{draw_world, CookedWorld, Environment, StreamConfig};
use nvv_render::scene::{Scene, Vfs};
use nvv_render::{Lighting, Renderer};
use std::collections::HashMap;
use std::ffi::CString;
use std::path::{Path, PathBuf};

/// The death's sting, SOUN MUSDeath (`fx\mus\mus_death.wav`).
const MUS_DEATH: u32 = 0x0007_8595;
/// The current game's main worldspace (WastelandNV / Wasteland, @GP02).
fn main_world() -> u32 {
    nvv_cooked::game_profile::current().main_world()
}
/// The exterior cell a new game starts around (Goodsprings / outside Vault 101, @GP02).
fn start_grid() -> (i32, i32) {
    nvv_cooked::game_profile::current().start_cell()
}
const SCE_CTRL_LTRIGGER: u32 = 0x0000_0100;
const SCE_CTRL_RTRIGGER: u32 = 0x0000_0200;
const SCE_CTRL_SELECT: u32 = 0x0000_0001;
const SCE_CTRL_TRIANGLE: u32 = 0x0000_1000;
const SCE_CTRL_CIRCLE: u32 = 0x0000_2000;
const SCE_CTRL_CROSS: u32 = 0x0000_4000;
const SCE_CTRL_SQUARE: u32 = 0x0000_8000;
const SCE_CTRL_UP: u32 = 0x0000_0010;
const SCE_CTRL_DOWN: u32 = 0x0000_0040;
const SCE_CTRL_LEFT: u32 = 0x0000_0080;
const SCE_CTRL_RIGHT: u32 = 0x0000_0020;
const SCE_CTRL_START: u32 = 0x0000_0008;
/// The view's pitch limit, up and down [design: 89 degrees, short of straight up].
const PITCH_LIMIT: f32 = 89.0 * std::f32::consts::PI / 180.0;
/// A door can be opened within this many units of the camera.
const DOOR_REACH: f32 = 260.0;
/// Camera height over the arrival point of a door.
const EYE_HEIGHT: f32 = 110.0;
/// Interiors whose cooked file is larger than this make room by freeing the exterior first.
/// Seconds between autosaves.
const SAVE_EVERY: f32 = 60.0;

const BIG_INTERIOR_BYTES: u64 = 12 * 1024 * 1024;

/// The night-vision scopes' image space modifier, `NightScopeISFX` [NVForever
/// weapon-scopes.md §4].
const NIGHT_SCOPE_ISFX: u32 = 0x0008_CD8C;

/// Night-vision scope colour grade, used only when the cooked modifiers lack NightScopeISFX.
const NIGHT_VISION_GRADE: [f32; 12] = [
    0.06, 0.25, 0.04,
    0.22, 1.15, 0.14,
    0.04, 0.28, 0.08,
    0.0, 0.03, 0.0,
];

/// Places CIRCLE jumps between (world x, y, heading): Goodsprings, and Boulder Beach on Lake
/// Mead looking north over the water (cooked separately, `--center 13,9 --radius 5`).
const PLACES: [(&str, f32, f32, f32); 2] = [
    ("Goodsprings", -18.0 * 4096.0 + 2048.0, 300.0, std::f32::consts::FRAC_PI_2),
    ("Lake Mead (Boulder Beach)", 53248.0, 38912.0, std::f32::consts::FRAC_PI_2),
];

enum Loaded {
    /// Near cells, and the game's distant LOD when it was cooked.
    Streamed(CookedWorld, Option<CookedWorld>),
    Live(Scene),
}

impl Loaded {
    fn height_at(&self, x: f32, y: f32) -> Option<f32> {
        match self {
            Loaded::Streamed(s, _) => s.height_at(x, y),
            Loaded::Live(s) => s.height_at(x, y),
        }
    }
}

fn spawn_job(job: Box<dyn FnOnce() + Send>) {
    crate::jobs::spawn(job);
}

/// A touch on the Pip-Boy's map ([`World::map_gesture`]).
#[derive(Clone, Copy, Debug)]
struct MapTouch {
    since: u64,
    start: (f32, f32),
    last: [Option<(f32, f32)>; 2],
    moved: f32,
}

pub struct World {
    renderer: Renderer,
    scene: Loaded,
    eye: Vec3,
    yaw: f32,
    pitch: f32,
    light: Lighting,
    proj: Mat4,
    /// Buttons held last frame, for edge-triggered presses.
    held: u32,
    sky: Option<nvv_render::sky::Sky>,
    /// Game hour, 0..24.
    hour: f32,
    /// The hour last written into the game's clock (GameHour).
    hour_written: Option<f32>,
    /// The weapon whose low condition was told already.
    weapon_warned: Option<u32>,
    /// The Vita's own keyboard while it is up (the name), and whether it was offered for
    /// the name menu open now.
    ime: Option<crate::ime::Ime>,
    ime_offered: bool,
    /// Index of the weather shown last frame (logged when it changes).
    weather: Option<usize>,
    water: Option<nvv_render::water::Water>,
    /// Real seconds since the world loaded (water ripples).
    seconds: f32,
    /// Index into `places` of the last jump.
    place: usize,
    /// Where CIRCLE jumps: the map markers from `places.txt` (name, x, y), else PLACES.
    places: Vec<(String, f32, f32)>,
    interiors: Option<InteriorData>,
    /// The Mojave's climate (sunrise, sunset, weathers) kept while another worldspace's is
    /// in use.
    mojave_climate: Option<((f32, f32), (f32, f32), Vec<nvv_cooked::sky::Choice>)>,
    /// The Pip-Boy's map pictures loaded, by family root.
    maps: std::collections::HashMap<u32, nvv_game::pipboy::WorldMap>,
    /// The worldspace outside: the Mojave, or one its doors lead to (Freeside, The Strip,
    /// ...: `worlds.txt`); the cooked ones.
    world: u32,
    worlds: Vec<nvv_cooked::worlds::WorldInfo>,
    /// The interior the camera is in (streamed in on a worker, uploaded within the budget),
    /// when it was entered, and whether its arrival was logged.
    inside: Option<(u32, CookedWorld, std::time::Instant, bool)>,
    /// Index into `interiors.doors` of the door in reach (logged when it changes).
    door: Option<usize>,
    actors: Option<std::cell::RefCell<nvv_render::actors::ActorSet>>,
    /// On foot (collision, gravity) or flying (debug, SELECT).
    walking: bool,
    body: nvv_phys::Character,
    collision: nvv_phys::CollisionWorld,
    /// After a jump to a place: put the body on the ground once the landscape is in.
    land_on_ground: bool,
    ui: Option<nvv_render::ui::Ui>,
    combat: nvv_game::combat::Combat,
    /// Where the player starts (and comes back after dying).
    start: Vec3,
    /// A name shown for a moment (a place jumped to, a door gone through) and its time left.
    toast: Option<(String, f32)>,
    /// The NPCs with a cooked conversation.
    talkers: std::collections::HashSet<u32>,
    /// The NPC in reach to talk to (index into the actors).
    npc: Option<usize>,
    talk: Option<nvv_game::dialogue::Talk>,
    /// A conversation run by NVForever (phase 3): the NPC's index and reference, its name,
    /// the choice selected.
    live: Option<LiveTalk>,
    /// Every placed NPC (talkable when NVForever runs), and whether each has a greeting
    /// now, as last asked (with the time asked).
    everyone: std::collections::HashSet<u32>,
    talk_ok: std::collections::HashMap<u32, (bool, f32)>,
    /// The subtitle up (a line said outside a conversation): speaker's name, text, its key.
    subtitle: Option<(String, String, u64)>,
    /// NVForever's AI walking the actors of the loaded area (phase 4), each actor's index
    /// by reference, each walker's smoothed speed, and seconds to the next presence check.
    gai: Option<crate::gameai::GameAi>,
    ai_index: std::collections::HashMap<u32, usize>,
    /// The poses designers left corpses in (`actors/poses.txt`, by reference), the ones
    /// laid out so far, and seconds to the next look.
    corpse_poses: HashMap<u32, CorpsePose>,
    corpses_laid: usize,
    pose_check: f32,
    ai_speed: std::collections::HashMap<usize, f32>,
    /// The next actor whose presence and death are checked (a slice a frame), and whether
    /// the first pass over all of them is done (corpses placed dead then just lie).
    status_next: usize,
    status_done: bool,
    /// What lies near the player, refreshed now and then; the per-frame searches look at
    /// these only (every actor, container, activator and seat each frame cost the Vita
    /// milliseconds: device log 2026-11-29 18:34).
    nearby: Nearby,
    /// Where the would-attack checks are in the nearby actors.
    attack_next: usize,
    /// The hostile count `everyone` was last trimmed at.
    everyone_trimmed: usize,
    /// The seats by their reference (an NPC's seat while its package sits it).
    seats_by_ref: HashMap<u32, Vec<usize>>,
    /// The level-up screen while it is up (phase 6), the player's health as last synced
    /// with NVForever, and the held gun's rounds as last synced (gun, rounds).
    level_up: Option<crate::gameitems::LevelUp>,
    /// A character-creation menu on screen (the opening's).
    chargen: Option<crate::gamechargen::Chargen>,
    race_frames: u32,
    /// The control groups the game's scripts turned off this frame (movement, Pip-Boy,
    /// fighting, point of view, looking, using things, sneaking).
    controls_off: [bool; 7],
    /// A new game waiting for the opening to put the player in Doc Mitchell's house: the
    /// loading screen stays up meanwhile (since when).
    opening_wait: Option<std::time::Instant>,
    /// The intro film playing (New Game).
    intro: Option<crate::intro::Intro>,
    credits: Option<nvv_game::credits::Credits>,
    /// The muzzle flash's time left, and the shots' impacts on screen (where, texture,
    /// age, life, size in units, tint); the impact textures read.
    flash_left: f32,
    impacts: Vec<(Vec3, usize, f32, f32, f32, [f32; 3])>,
    impact_tex: HashMap<String, Option<usize>>,
    /// The player's shots in flight and the explosions' fireballs (`nvv_game::projectiles`),
    /// and the shove of a blast on those it kills (their ragdolls start moving with it).
    flights: Vec<nvv_game::projectiles::Flight>,
    fireballs: Vec<nvv_game::projectiles::Fireball>,
    blast_fx: crate::blastfx::BlastFx,
    rag_blast: HashMap<usize, Vec3>,
    /// Impacts to place: an actor struck (where), or a line that missed (from, along).
    impact_queue: Vec<(Vec3, Option<Vec3>)>,
    last_viewproj: Mat4,
    /// The game's image space modifiers (`crate::imods`), the player's hit flash (seconds
    /// since, strength), and what they make of this frame: a grade after the world's and
    /// a colour over the screen; the modifiers seen on screen (for the log).
    imads: crate::imods::Imads,
    blood: Option<crate::imods::ScreenBlood>,
    blood_clears: u32,
    imod_grade: Option<[f32; 12]>,
    imod_fade: [f32; 4],
    imods_seen: Vec<u32>,
    /// Real seconds since the player died (none while alive), and the death camera's
    /// numbers taken then ([`crate::gameterm::DeathShot`]).
    death_clock: Option<f32>,
    death_shot: crate::gameterm::DeathShot,
    /// The weapon put away (held Ready Item, SQUARE), the button's tap and hold
    /// (`nvv_game::controls`), and a reload or a CROSS press waiting a tenth of a second to
    /// become possible.
    holstered: bool,
    ready_button: nvv_game::controls::ReadyButton,
    reload_buffer: nvv_game::controls::Buffered<()>,
    /// The ammunition chosen for each weapon (Ammo Swap), and the type the rounds were last
    /// counted in.
    ammo_sel: std::collections::HashMap<u32, u32>,
    ammo_seen_type: u32,
    /// V.A.T.S. with a melee weapon: the marks spent one swing each, the player brought
    /// beside the target first (NVForever fnv_combat::vats::MeleeRun), and a swing asked of
    /// the melee step this frame.
    vats_melee: Option<fnv_combat::vats::MeleeRun>,
    vats_throw: Option<VatsThrow>,
    vats_swing: bool,
    vats_strike: Option<(usize, nvv_game::vats::Mark)>,
    vats_walk: Option<glam::Vec2>,
    vats_approach: f32,
    /// Actors' weapons read for their flying shots (model, explosion, sounds).
    npc_weapons: std::collections::HashMap<u32, Option<nvv_game::weapon::WeaponDef>>,
    /// A casino game while it is played (blackjack, roulette, a slot machine).
    casino: Option<crate::gamecasino::CasinoSession>,
    /// A Caravan game while it is played (`crate::gamecaravan`).
    caravan: Option<crate::gamecaravan::CaravanSession>,
    /// Mines lying where they came to rest (`crate::gamemines`).
    mines: Vec<crate::gamemines::Mine>,
    /// The mines the plugins placed (PGRE), read once the game runs; the references among
    /// them (what X disarms); the weapons that are mines and charges (what a disarm leaves
    /// lying); the DisableAllMines count acted on; the player's Explosives and Light Step
    /// (time to look again, skill, spared); the shots (mine, shooter) and blasts (where,
    /// radius) since the last frame.
    map_mines: Option<Vec<crate::gamemines::MapMine>>,
    mine_ids: std::collections::HashSet<u32>,
    mine_items: std::collections::HashSet<u32>,
    mines_off_count: u64,
    mine_skill: (f32, f32, bool),
    mine_hits: Vec<(usize, Option<u32>)>,
    blast_points: Vec<(Vec3, f32, f32)>,
    /// Blood on the floor and the walls (`nvv_game::decals`): what is laid, what is asked to be
    /// laid, and whether the mark models are up (None: not tried yet).
    decals: Vec<nvv_game::decals::Decal>,
    decal_casts: Vec<nvv_game::decals::Cast>,
    decal_ready: Option<bool>,
    /// The sound of each limb explosion (`actors/limb_sounds.txt`): its reach and files.
    limb_sounds: Option<HashMap<u32, (f32, f32, Vec<String>)>>,
    /// Destructible objects (`crate::gamedestruct`): the loose objects whose base has
    /// destruction data (as many objects as the list had when read), the damage shots did
    /// (object, amount, attacker, weapon), the hulks' models (`actors/destroyed.txt`), the
    /// objects already drawn as hulks, the objects by reference, and the time to the next
    /// tick of the burning ones and sync of the models.
    dest_refs: Option<(usize, Vec<usize>)>,
    dest_hits: Vec<(usize, f32, Option<u32>, u32)>,
    dest_models: HashMap<String, String>,
    dest_swapped: std::collections::HashSet<u32>,
    dest_by_ref: HashMap<u32, usize>,
    dest_tick: f32,
    /// The choices the player's perks add to activating something, while the list is up
    /// (`crate::gameact`), the target whose default action goes on after it, and the actors
    /// a cell reset brought back (their bodies get up where they were authored).
    act_menu: Option<ActMenu>,
    act_default: Option<u32>,
    respawned: std::collections::HashSet<u32>,
    respawn_pending: Vec<(usize, u32)>,
    /// Dismemberment and gore (`nvv_game::gore`, `crate::gamegore`): the body part data, what
    /// hits and kills may take a part, what is cut from each actor so far, and the pieces
    /// thrown about (their physics, and where they lie).
    gore: nvv_game::gore::GoreData,
    gore_events: Vec<crate::gamegore::GoreEvent>,
    gore_groups: HashMap<usize, Vec<nvv_game::gore::Group>>,
    gore_cut: std::collections::HashSet<usize>,
    gore_phys: nvv_ragdoll::loose::LooseWorld,
    gore_bits: Vec<crate::gamegore::GoreBit>,
    gore_serial: u32,
    gore_next: u32,
    gore_check: f32,
    /// A vendor's repair service while the player is at it (`crate::gamerepair`).
    repair_svc: Option<crate::gamerepair::RepairService>,
    /// The idles the game asks actors to play and the talking gestures (`gameidles`).
    idles: crate::gameidles::IdleDriver,
    /// The objects that move in place: doors that open where they stand, objects scripts
    /// animate (`crate::gameobjects`).
    objects: crate::gameobjects::ObjectDriver,
    /// Its doors were added to the activators.
    objects_listed: bool,
    /// The player's hits that left their victims alive, waiting for NVForever's reaction
    /// (victim, attacker, where the attacker stood): `World::hit_reactions`.
    hits_to_react: Vec<(u32, u32, [f32; 3])>,
    /// Seconds to the next detection round (`World::hit_reactions`).
    detect_in: f32,
    /// The detection round under way: its actors (nearest first, as it began), how many
    /// have measured the player (`GameLayer::detection_measure`), their bands so far, the
    /// shots heard for it, its log lines, and when a round last finished its measures.
    detect_people: Vec<crate::gamecombat::Seen>,
    detect_done: usize,
    detect_bands: Vec<(u32, u8)>,
    detect_shot: f64,
    detect_log: Vec<String>,
    detect_measured_at: f32,
    /// The round has settled (`GameLayer::detection_settle`); a new one may begin.
    detect_settled: bool,
    /// Actors the game created (`crate::gamespawns`): the template each base is cooked as
    /// (its index in the actors), the slot each created reference was given, the slots
    /// free again, seconds to the next look, and the bases with no template (told once).
    spawn_templates: HashMap<u32, usize>,
    /// What the game creates that is only seen (`actors/props.txt`: base -> model, scale),
    /// and those in the world now, drawn with the loose objects.
    props: HashMap<u32, (String, f32)>,
    prop_objects: Vec<nvv_render::actors::SwapObject>,
    spawn_slots: HashMap<u32, usize>,
    spawn_free: Vec<usize>,
    spawn_in: f32,
    spawn_unknown: std::collections::HashSet<u32>,
    /// The RobCo Reflectron (`actors/creator.txt`): what it offers, the menu while open
    /// (the pick and the row), and the player's own look as picked (drawn in layers).
    creator: nvv_game::creator::Creator,
    race_menu: Option<nvv_game::creator::RaceMenu>,
    /// The Reflectron's view: tilt, the whole body (SELECT) or the face, a drag over the
    /// picture, the right stick, a held slider's repeat, the last row changed (a run of steps
    /// is one Undo), and the face to remake (at most every tenth of a second).
    preview_tilt: f32,
    preview_far: bool,
    preview_zoom: f32,
    race_drag: Option<(f32, f32)>,
    race_stick: (u8, u8),
    race_repeat: f32,
    race_last_row: Option<(usize, usize)>,
    race_dirty: bool,
    race_rebuild: f32,
    /// Models morphed to the player's face, by the model they were made from; the modes
    /// read; the face skin's values.
    morphs: HashMap<String, ((Vec<i32>, Option<(String, String)>), String)>,
    morph_serial: u32,
    fgm_cache: HashMap<String, std::rc::Rc<Vec<u8>>>,
    /// The (modes file, model) pairs that do not fit (missing or another vertex count): drawn
    /// unmoved, told once.
    morph_unfit: std::collections::HashSet<(String, String)>,
    face_skin_key: Option<(String, Vec<i32>)>,
    /// The face's skin over the starting face's, laid on the body and hands.
    skin_ratio: [f32; 3],
    /// Where the sticks rest (`nvv_game::sticks`).
    sticks: nvv_game::sticks::Sticks,
    /// The first-person arms model now drawn for the player's pick.
    player_arms: Option<String>,
    /// The face made by the Reflectron's sliders now drawn (the starting face and notches it is
    /// of, and its model's name), and a count for the names.
    face_custom: Option<((u32, Vec<i8>), String)>,
    face_serial: u32,
    player_pick: Option<nvv_game::creator::Pick>,
    /// The layers the player's body was last given (set again only when they change).
    player_layers: Option<nvv_render::actors::Layers>,
    /// The Reflectron's face turned by L/R (radians), and its Done touched.
    preview_turn: f32,
    /// The player on furniture (`actors/player_furniture.txt`, `nvv-actors --opening`): by
    /// marker, the loop the player plays and where getting on leaves the body (x, y against
    /// the entry point) and its turn then and in the loop.
    player_furniture: HashMap<u8, (String, f32, f32, f32, f32)>,
    /// The view the player had before sitting or lying down (third person while on it).
    seat_view: Option<bool>,
    /// The way the body faces on furniture (the view turns on its own meanwhile).
    seat_yaw: f32,
    /// Getting on and off furniture (`on`/`off` lines of `actors/player_furniture.txt`): by
    /// marker and whether it is getting off, the clip and how it carries the body.
    furniture_moves: HashMap<(u8, bool, bool), FurnitureMove>,
    /// The player getting on or off furniture now.
    seat_move: Option<SeatMove>,
    /// NPCs on furniture (by placed index): getting on, on it, getting off.
    npc_seats: HashMap<usize, NpcSeat>,
    /// NPCs the AI has drawn before (one already on furniture when first drawn is put
    /// straight on it).
    npc_seen: HashMap<usize, u32>,
    /// Counts the AI's drawing rounds (for `npc_seen`).
    npc_tick: u32,
    /// Where the third-person body's feet are drawn while on furniture.
    seat_feet: Vec3,
    /// Each actor's last line of sight to the player: from where, to where, clear, and the
    /// rounds since it was cast (NVForever's engine keeps a still pair's answer too).
    sight_kept: HashMap<u32, (Vec3, Vec3, bool, u32)>,
    /// Clothes the game changes (`crate::gameoutfits`).
    outfits: crate::gameoutfits::Outfits,
    /// The holotape playing: its note, its responses, the one said and the seconds into it.
    tape: Option<(u32, Vec<crate::gametapes::Said>, usize, f32)>,
    /// The radio conversations under way: station, line, its responses, the one said and
    /// the seconds into it.
    radio_talks: Vec<(u32, u32, Vec<crate::gametapes::Said>, usize, f32)>,
    /// The script looks' change count last read (`script_alpha_frame`).
    looks_generation: u64,
    /// Actors lying out cold (by index), and whether each is getting up; when the near
    /// ones are next looked at.
    out_cold: HashMap<usize, bool>,
    out_cold_in: f32,
    /// The player went through a load door or fast travelled: the next area the AI takes
    /// up puts its new actors where their packages have them (`GameAi::enter`).
    trip: bool,
    /// The frame's seconds.
    last_dt: f32,
    /// How the player moved this frame (moving, running), for detection.
    move_sense: (bool, bool),
    /// The loudest shot of the player since the last detection round (game sound values).
    shot_noise: f64,
    /// The light at the player, 0 to 100 (detection): the sun's brightest channel outdoors,
    /// the cell's ambient and its lamps indoors, the Pip-Boy light.
    light_level: f64,
    /// The interiors' lamps (`interiors/lights.txt`, `nvv-cook --lights`): by cell, (where,
    /// radius, brightest channel 0-1).
    lamps: HashMap<u32, Vec<(Vec3, f32, f32)>>,
    /// The player's shots that struck a loose object this frame (object, the shot's way,
    /// where): `World::shoot_loose`, from `World::hit_reactions`.
    loose_shots: Vec<(usize, Vec3, Vec3)>,
    /// The player's shots that struck no actor (from, along): an explosive on the line goes
    /// off (`shoot_explosives`, at the next `fly`).
    explosive_shots: Vec<(Vec3, Vec3)>,
    /// Explosions scripts set off, waiting for the next flights' step (explosion, where,
    /// who set it off), and what scripts asked for that New Vitas does not show yet (by
    /// kind, logged as it grows).
    script_blasts: Vec<(u32, Vec3, u32)>,
    unseen: std::collections::BTreeMap<&'static str, usize>,
    unseen_told: usize,
    /// The face of whoever says a line, moving with its voice (`gamelips`).
    lips: crate::gamelips::LipDriver,
    /// The Pip-Boy's selected item and whether it takes mods.
    moddable_for: (Option<u32>, bool),
    /// Actors' flying shots fired this frame, launched by the flights' step.
    npc_launch: Vec<(usize, u32, u32, NpcShot)>,
    /// Whether the actor in reach can be pickpocketed (actor, answer, when asked).
    steal_ok: (u32, bool, f32),
    cross_buffer: nvv_game::controls::Buffered<()>,
    /// The weapon whose draw-cycle clip timing the gun has (`sync_draw_clips`).
    draw_clips_for: Option<u32>,
    /// The device's turn rate (radians a second, set by the main loop each frame) and its
    /// filter for fine aiming down the sights; the view's field of view now (degrees).
    pub gyro_rate: Option<[f32; 3]>,
    gyro: nvv_game::gyro::GyroAim,
    /// Whether gyro aiming applied last frame, and the turn it gave since it began (yaw,
    /// pitch, radians), for the log.
    gyro_was_on: bool,
    gyro_turned: (f32, f32),
    view_fov: f32,
    /// The loose objects (`nvv_game::loose`, `actors/loose.txt`): all of them, those near
    /// the player (drawn as `ActorSet::loose`, in this order), the next look and the place
    /// they were gathered for; the one the crosshair is on in reach (CROSS takes an item);
    /// those in motion (`nvv_ragdoll::loose`), the one a finger holds, and the finger on
    /// the front screen last frame.
    /// The original's HUD, pause screen and wait slider pictures (`ui/hud/`), the held
    /// weapon's condition and ammunition label as last read (once a second).
    hud_art: nvv_game::hud::HudArt,
    /// The scoped weapons' pictures (MOD3, `weapon/scopes/`) and the one last shown.
    scopes: nvv_game::scope::Scopes,
    scope_shown: Option<u32>,
    /// NightScopeISFX is held (a night-vision scope up at night or indoors).
    night_scope_on: bool,
    /// The scope's sway: (seconds up, degrees up, degrees sideways applied to the view).
    scope_sway: Option<(f32, f32, f32)>,
    /// A blast's shake of the view: its amplitude (radians), its time, and the pitch and yaw
    /// it has added.
    blast_shake: (f32, f32, f32, f32),
    /// A blast's flash: where, its light's radius, its time left (seconds).
    blast_light: Option<(Vec3, f32, f32)>,
    /// The player's spread (PSp) for the sway, read every half second while scoped.
    psp: f32,
    psp_in: f32,
    /// Seconds since the player's last shot (attacking: under 0.5).
    since_shot: f32,
    /// The companion wheel while up (a teammate activated), and its pictures (loaded while open).
    wheel: Option<WheelSession>,
    wheel_art: Option<nvv_game::wheel::WheelArt>,
    /// The Settings page's values (`settings.txt`), and whether the game has been given
    /// the difficulty.
    settings: nvv_game::settings::Settings,
    settings_applied: bool,
    /// The Pip-Boy's light, and how long CIRCLE (the Pip-Boy's button) has been held: a tap
    /// opens the Pip-Boy on release, a hold switches the light [the original's: hold the
    /// Pip-Boy button for its light].
    pipboy_light: bool,
    circle_held: Option<f32>,
    /// The HUD's need words, read four times a second.
    hud_needs: [Option<nvv_game::hud::NeedLook>; 5],
    hud_needs_in: f32,
    item_icons: nvv_game::menus::ItemIcons,
    hud_condition: Option<f32>,
    hud_ammo_label: Option<String>,
    hud_check: f32,
    /// Melee (NVForever `fnv_combat::melee`): the swing state, R held this frame, the
    /// swing's clip playing on the arms (pose, seconds), and the strike's damage scale
    /// (a power attack's bonus).
    melee: fnv_combat::melee::Melee,
    trigger_held: bool,
    swing: Option<(nvv_render::firstperson::Pose, f32)>,
    strike_scale: f32,
    /// The unarmed special move the swing under way is (its blow puts on its effect).
    special_move: Option<crate::gamecombat::SpecialMove>,
    /// When (`seconds`) the player's block last stopped a blow (Scribe Counter's window).
    blocked_at: f32,
    /// The Sleep / Wait menu (NVForever wait-menu.md), one asked from the pause menu, the
    /// beds among the seats (`actors/furniture.txt` kind `b`), and the sleep's fade to
    /// black (0..1).
    wait: Option<WaitMenu>,
    wait_asked: bool,
    seat_beds: std::collections::HashSet<u32>,
    sleep_fade: f32,
    loose: nvv_game::loose::LooseSet,
    loose_rx: Option<std::sync::mpsc::Receiver<nvv_game::loose::LooseSet>>,
    loose_near: Vec<usize>,
    loose_check: f32,
    /// Disarmed actors going for a weapon on the ground (by reference; `crate::gamedisarm`).
    fetching: HashMap<u32, Fetching>,
    /// Seconds to the next look for weapons to take up.
    rearm_in: f32,
    /// Weapon references each actor gave up going for in this fight.
    fetch_given_up: std::collections::HashSet<(u32, u32)>,
    /// Rearming's look, kept light (it held a frame 53 ms every second, device 2026-12-02:
    /// every unarmed hostile creature asked NVForever each time): those that never take up
    /// weapons, those whose carried weapons were already looked at (again once disarmed),
    /// and where the round of looks stands.
    rearm_never: std::collections::HashSet<u32>,
    carried_tried: std::collections::HashSet<u32>,
    rearm_cursor: usize,
    /// Bases known to be weapons or not (for the looks).
    weapon_bases: HashMap<u32, bool>,
    loose_place: Option<Place>,
    item: Option<usize>,
    loose_phys: nvv_ragdoll::loose::LooseWorld,
    /// The loose objects near the player as boxes this frame, the triangles of those that
    /// stand in its way, and those it has pushed (logged once each).
    loose_solids: Vec<nvv_game::loose::Solid>,
    loose_walls: Vec<[Vec3; 3]>,
    loose_pushed: std::collections::HashSet<u32>,
    /// Loose objects that came to rest where they were woken, by when (`crate::now_us`):
    /// the player walking into them does not wake them again for a while (two pushed
    /// against a wall rested and woke every 0.4 s for 30 s, device log 2026-12-02).
    loose_stuck: HashMap<u32, u64>,
    holding: Option<Held>,
    loose_finger: Option<(f32, f32)>,
    /// Where the player came into the place last (a door's marker, a script's move).
    entry_point: Option<(Place, Vec3)>,
    /// Where the player stood on ground lately, a mark a second (place, point, when); a fall
    /// through an interior's floor with no door to go back to (the new game starts in Doc
    /// Mitchell's house: a fall by the Vit-o-matic went on for ever, 2026-12-02) goes back
    /// to the older one, not to the gap's edge.
    ground_marks: [Option<(Place, Vec3, f32)>; 2],
    /// The game's loading screens, and a fast travel's loading under way (since when).
    loading_art: LoadingArt,
    travel_loading: Option<std::time::Instant>,
    loading_was: bool,
    /// Down the sights: 0 at the hip, 1 aiming (held L, eased).
    aim: f32,
    /// V.A.T.S.'s shots going off seen from a camera beside the player, and the share of
    /// damage the player takes meanwhile (the game setting, read once).
    cine: bool,
    /// The V.A.T.S. playback's camera: its angle and how long it has stood there.
    vats_cam: Option<VatsCam>,
    /// A weapon asked for, its files being read on a worker: its id, the worker's answer
    /// (files read, microseconds), when it was asked.
    pending_equip: Option<(u32, std::sync::mpsc::Receiver<(usize, u64)>, u64)>,
    /// A thrown explosive lit in the hand: seconds its fuse has burnt; then what it had
    /// burnt when thrown (the projectile starts that old).
    cook: Option<f32>,
    throw_cooked: Option<f32>,
    vats_damage: Option<f32>,
    /// The HUD's corner notices (NVForever's: quests, objectives, items, XP, reputation),
    /// each with its seconds left.
    notices: std::collections::VecDeque<(String, f32)>,
    achievement_notices: std::collections::VecDeque<AchievementToast>,
    /// A menu NVForever has open (a script's message box, a tutorial), with the button
    /// picked.
    nv_menu: Option<(crate::gameitems::MenuView, usize)>,
    health_seen: f32,
    ammo_seen: (u32, u32),
    sound: nvv_game::sound::GameSound,
    music: Option<nvv_game::music::Music>,
    /// The weather system (`nvv_game::weather`): the climate's and the regions' lists,
    /// scripts' weathers, the change under way.
    weather_sys: Option<nvv_game::weather::Weather>,
    /// The weather's rain and lightning, where the game's weather has them (`crate::rain`).
    weather_fx: crate::rain::WeatherFx,
    /// The conversation line whose voice was started, and seconds since its voice ended.
    voice_line: Option<u64>,
    voice_wait: f32,
    /// The player's weapon, its model in hand and the projection it is drawn with.
    gun: nvv_game::weapon::Gun,
    in_hand: Option<nvv_render::actors::ViewModel>,
    /// The first-person arms holding the weapon (the weapon alone without them).
    hands: Option<nvv_render::firstperson::FirstPersonRig>,
    /// The player's body, seen in the third-person view.
    player_body: Option<nvv_render::thirdperson::PlayerBody>,
    body_motion: nvv_render::thirdperson::Locomotion,
    body_legs: nvv_render::thirdperson::Legs,
    /// The camera behind the player (SELECT on foot).
    third_person: bool,
    camera_boom: f32,
    /// The dialogue camera: how far it is onto the speaker (0 to 1) and the field of view
    /// that frames the speaker's head.
    talk_cam: f32,
    /// The face the dialogue camera holds: the speaker, the point, and where the speaker
    /// stood when it was taken (taken again only when the speaker moves on).
    talk_face: Option<(usize, Vec3, Vec3)>,
    /// The compass's quest marks (world positions), looked at twice a second, and the door
    /// graph that leads to targets elsewhere.
    quest_marks: Vec<[f32; 3]>,
    quest_check: f32,
    quest_doors: Option<fnv_game::quest_targets::DoorGraph>,
    /// The enemy's health bar: the actor it shows and the seconds it lingers.
    enemy_bar: Option<(usize, f32)>,
    /// The sneak word, looked at a few times a second.
    sneak_word: nvv_game::hud::SneakWord,
    sneak_check: f32,
    talk_fov: f32,
    /// How long SELECT has been held (held a second: flying and walking).
    select_held: Option<f32>,
    /// The left stick this frame (ahead, right), for the body's legs.
    stick_move: (f32, f32),
    /// The dead fall as ragdolls (`nvv_ragdoll`); the actors lying as one.
    /// Stepped on a worker (a step of one human ragdoll took 3-5 ms on the Vita's main
    /// thread, observed 2026-11-28); read with `try_lock`.
    ragdolls: std::sync::Arc<std::sync::Mutex<nvv_ragdoll::RagdollWorld>>,
    rag_busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
    rag_queue: Vec<nvv_ragdoll::Request>,
    /// A corpse the player drags (its actor and the distance its grip is held ahead), and
    /// where its grip point is wanted.
    holding_body: Option<(usize, f32)>,
    rag_target: Option<Vec3>,
    /// The corpses the player has pushed (told once each).
    rag_pushed: std::collections::HashSet<usize>,
    rag_dt: f32,
    /// Moving ragdolls and the longest step, as last read.
    rag_stats: (usize, f32),
    ragdoll_defs: HashMap<String, Option<std::sync::Arc<nvv_ragdoll::RagdollDef>>>,
    ragdolled: Vec<usize>,
    /// The player's own body falls as a ragdoll once dead (the death camera watches it).
    player_rag: bool,
    /// The Mysterious Stranger or Miss Fortune, come for a V.A.T.S. attack.
    vats_helper: Option<VatsHelper>,
    /// The world's speed for Turbo (1, or 0.5 while it lasts; the player keeps full speed).
    turbo: f32,
    /// How far the death camera has circled.
    death_spin: f32,
    /// Actors killed this frame, whose ragdolls start after the fight.
    pending_rag: Vec<usize>,
    /// The bone each actor's killing hit struck (its part's), for its ragdoll's shove.
    kill_bone: HashMap<usize, usize>,
    /// The weapons carried (id, name), the held one among them, and each one's magazine
    /// while it is not held.
    carried: Vec<(u32, String)>,
    /// The container menu open (a container's or a body's).
    looting: Option<crate::gameloot::LootSession>,
    /// The recipe menu (a workbench's, a campfire's) while open.
    craft: Option<crate::gamecraft::CraftSession>,
    /// Weapons of NVForever's inventory with no cooked file (not looked for again), and
    /// seconds to the next look at the inventory.
    not_cooked: std::collections::HashSet<u32>,
    carried_check: f32,
    mags: HashMap<u32, u32>,
    /// The bodies whose gun was taken.
    loot_taken_guns: Vec<u32>,
    vats_rng: u32,
    /// The cone (half-angle, degrees) of the last shot's spread (for the log and the
    /// crosshair).
    last_cone: f32,
    /// V.A.T.S.'s zoom onto the target (0 to 1, real time), the field of view that frames
    /// it, and the cone its chances are worked from (the player's skill now).
    vats_zoom: f32,
    vats_origin: Option<(f32, f32)>,
    vats_fov: f32,
    vats_cone_now: f32,
    /// Crouched (DOWN on foot): slower, lower, noticed from less far.
    sneaking: bool,
    /// A lock being picked: the container and the mini-game.
    picking: Option<(Pick, fnv_game::lockpick::Picking)>,
    pick_touch: nvv_game::lockpick::Touch,
    pick_material: Option<usize>,
    /// The lock's and the bobby pin's own models (`nvv_game::lockview`), read the first
    /// time a lock is picked (none on a cook without `actors/lockpick.txt`: drawn flat);
    /// whether that was tried.
    lock_view: Option<nvv_game::lockview::LockView>,
    lock_view_tried: bool,
    /// When the lock opened, the pin's clip and when it began (`pick_clock`).
    pick_anim: (f32, nvv_game::lockview::PinClip, f32),
    /// The lock's own clock: real seconds while a lock is picked (`seconds` stands still
    /// then, the game paused: the lock and the pin stayed at the first moment of their
    /// sequences, the pin above the screen, on the Vita 2026-12-02).
    pick_clock: f32,
    pick_rear_armed: bool,
    /// Degrees the bobby pin moved since its last scrape sound.
    pick_moved: f32,
    /// The DualShock's own buttons pressed this frame (`input::DS4_*`; set by the main
    /// loop, none unless Settings > Controls > DualShock 4 Controller is on).
    pub ds4_pressed: u32,
    /// Where a finger is on the front screen and whether one is on the rear pad (set by
    /// the main loop each frame).
    pub touch_held: Option<(f32, f32)>,
    /// The fingers on the front panel now (two at most, screen points).
    pub touch_fingers: [Option<(f32, f32)>; 2],
    /// A touch on the Pip-Boy's map while it lasts: when and where it began (canvas), the
    /// fingers where they were last frame, and how far it has moved.
    map_touch: Option<MapTouch>,
    pub back_held: bool,
    last_touch: Option<(f32, f32)>,
    /// How far down the view is, units (eased towards the crouch's).
    crouch: f32,
    /// V.A.T.S. and the screen rectangles of its labels (part index; usize::MAX the fire
    /// button) for the front taps.
    vats: nvv_game::vats::Vats,
    vats_hits: Vec<([f32; 4], usize)>,
    vats_search_dir: Vec3,
    vats_weapon: u32,
    vats_kills_before: Option<f64>,
    vats_aim: Vec<Option<nvv_game::vats::Odds>>,
    /// Keep whole-body selections stable if a rig becomes available during playback.
    vats_whole_targets: Vec<usize>,
    /// NVForever's game layer (read on its own thread while the world loads, then run each
    /// frame).
    game: crate::gamelayer::GameLayer,
    /// The main menu while it is up (at boot), the save its Continue restores, its art, and
    /// whether Quit was chosen.
    menu: Option<nvv_game::mainmenu::MainMenu>,
    /// The original game's saves the main menu offers to import (`config::IMPORT_DIR`), the
    /// import under way on its thread, and what the menu says of it.
    import_files: Vec<PathBuf>,
    import_job: Option<std::sync::mpsc::Receiver<Result<nvv_fos::Imported, String>>>,
    import_status: Option<String>,
    /// An import picked before the game's data was read: started once it is.
    import_wanted: Option<usize>,
    pending_save: Option<nvv_game::save::SaveGame>,
    /// The saves on the card (`nvv_game::saves`, newest first, as the game started), the one
    /// the game came from (its NVForever game is read from it), seconds played, the pause
    /// menu, and a save to go into at once (the app started again to load it).
    slots: Vec<nvv_game::saves::Slot>,
    pending_slot: Option<nvv_game::saves::Slot>,
    played: f32,
    pause: Option<Pause>,
    resume_at: Option<usize>,
    quit: bool,
    /// The main menu's pictures and title (`ui/menu/`), its theme playing, and credits when opened from it.
    menu_screen: Option<nvv_game::mainmenu::MenuArt>,
    menu_credits: Option<nvv_game::credits::Credits>,
    theme: Option<u32>,
    /// The intro film was shown this run (from New Game): the opening's own call for it
    /// (VCG00 stage 0, `PlayBink "fnvintro.bik"`) is then passed over, as NVForever does.
    intro_shown: bool,
    /// The main menu's choice for NVForever's game (true: the saved one), applied once its
    /// data is read.
    game_choice: Option<bool>,
    quests_logged: bool,
    /// Weapon bloom & camera recoil (`fnv_combat::spread::Kick`) and last stats sync key.
    kick: fnv_combat::spread::Kick,
    gun_synced_for: Option<(u32, u8, bool, bool)>,
    gun_proj: Mat4,
    /// How fast the player walked this frame (units a second), for the weapon's sway.
    speed: f32,
    /// Where the player last was outside (an interior's save comes back out near it).
    outside: Vec3,
    /// Seconds to the next autosave.
    save_timer: f32,
    footsteps: nvv_game::footsteps::Footsteps,
    breath: fnv_game::breath::Breath,
    drowning_damage: f32,
    pipboy: nvv_game::pipboy::PipBoy,
    /// The navmesh around the player, for the creatures' ways.
    nav: nvv_game::nav::NavWorld,
    loot: nvv_game::loot::Loot,
    items: nvv_game::loot::Items,
    healing: nvv_game::loot::Healing,
    /// The dead actor in reach to search.
    corpse: Option<usize>,
    /// The container in reach to search (index into `loot.containers`).
    chest: Option<usize>,
    /// The cooked terminals (`actors/terminals.txt`: reference, place, position, name), the
    /// one in reach, and the one in use (phase 10).
    terminals: Vec<(u32, Place, Vec3, String)>,
    terminal: Option<usize>,
    term: Option<crate::gameterm::TermSession>,
    /// The cooked activators with a name (`actors/activators.txt`, as the terminals) and
    /// the one in reach: CROSS activates it in NVForever's game (the Vit-o-matic).
    activators: Vec<(u32, Place, Vec3, String)>,
    activator: Option<usize>,
    /// Furniture to sit on (`actors/furniture.txt`, seats only, `nvv-actors --furniture`):
    /// reference, place, entry point (feet), heading (clockwise from +y), marker ID, name.
    seats: Vec<(u32, Place, Vec3, f32, u8, String)>,
    seat: Option<usize>,
    /// Sitting: the seat, and where the player stood before.
    seated: Option<(usize, Vec3)>,
    /// The opening's player camera clips (`actors/opening_camera.txt`, `nvv-actors
    /// --opening`): per clip, frames per second and each frame's eye and view direction in
    /// the player's own space (+Y ahead).
    opening_clips: HashMap<String, (f32, Vec<(Vec3, Vec3)>)>,
    /// The opening's camera playing: the player's script package, the clip, seconds into
    /// it, and the player's root (feet) and heading when it began.
    opening_cam: Option<(String, &'static str, f32, Vec3, f32)>,
    /// Objects scripts swap textures on (`actors/swaps.txt`: the psych test's card):
    /// reference, place, world matrix, model; the cooked textures by game path.
    swap_objects: Vec<(u32, Place, Mat4, String)>,
    swap_textures: HashMap<String, String>,
    /// R was taken by a menu and is still held: it does not fire.
    r_blocked: bool,
    /// The Geiger counter: its band (0 quiet, 1 to 3 the A, B, C bursts), the seconds since
    /// its last burst, its three SOUN records [NVForever radiation.md §5].
    geiger: (usize, f32, Option<[Option<u32>; 3]>),
    /// The water the player is in (its WATR editor ID, swimming) as told to the game.
    water_contact: Option<(String, bool)>,
    /// The HUD's radiation meter: the number and the rads, while radiation is taken.
    hud_radiation: Option<(String, f32)>,
    /// In a room with no cooked file (a slide room): the player stays where put.
    still_room: bool,
    /// The cooked trigger volumes (`actors/triggers.txt`: reference, place, centre, turn
    /// about z, half extents) and the (trigger, actor) pairs touching them.
    triggers: Vec<(u32, Place, Vec3, f32, Vec3)>,
    inside_triggers: std::collections::BTreeSet<(u32, u32)>,
    /// Merchants' containers (`actors/vendors.txt`: merchant reference, container) and the
    /// trade under way (phase 9).
    vendors: std::collections::HashMap<u32, u32>,
    barter: Option<crate::gamebarter::BarterSession>,
    radio: nvv_game::radio::Radio,
    /// The Pip-Boy on the arm (3D), when cooked.
    rig: Option<nvv_render::pipboy::PipBoyRig>,
    xp_rules: nvv_game::xp::XpRules,
    progress: nvv_game::xp::Progress,
    /// Longest main-thread time of each system since the last report (ms).
    prof: Vec<(&'static str, f32, f32, u32)>,
    /// This frame's noted time so far (ms), for the untracked rest.
    noted_ms: f32,
    /// Seconds to the next look for map markers nearby.
    discover_in: f32,
    /// Periodic CDRAM / actor model trim timer and last observed unloaded-cell count.
    trim_timer: f32,
    scene_unloaded_seen: usize,
    /// Cached indices in `actors.placed` currently in `self.here()`, invalidated on place or count changes.
    actors_here: Option<(Place, usize, Vec<usize>)>,
    /// Eased melee/unarmed guard (`L` held with melee/fists).
    block: f32,
    /// Player movement/encumbrance/crippled-limb state refreshed from NVForever.
    mobility: crate::gamecombat::PlayerMobility,
    mobility_in: f32,
    was_overencumbered: bool,
    concussion_in: f32,
    concussion_pulse: f32,
    /// The player's hotkeys 1-8 (`nvv_game::hotkeys`; key 2 stays Ammo Swap), kept in step
    /// with NVForever's table, which its save keeps (`GameLayer::hotkeys`); the hotkeys menu
    /// while open (`D-Pad UP`, or ITEMS' START), the last key used, the menu's pictures.
    hotkeys: [Option<u32>; 8],
    hotkey_wheel: Option<nvv_game::hotkeys::HotkeyWheel>,
    hotkey_last: Option<usize>,
    hotkey_art: Option<nvv_game::hotkeys::HotkeyArt>,
    /// Cached ownership + lock state for hovered world references (`(form_id, owned, lock, timestamp)`).
    owner_cache: (u32, bool, Option<u8>, f32),
    bed_owner_cache: (u32, bool, f32),
    /// Last struck actor's DT shield state for the HUD enemy health bar (`(actor_idx, grazed, timer)`).
    last_enemy_dt: Option<(usize, bool, f32)>,
    /// The crosshair's ray meets a living actor hostile to the player: the crosshair is red
    /// [documented: GECK wiki IsCrimeOrEnemy; NVForever reticle.md §6].
    cross_hostile: bool,
}

pub struct FrameInfo {
    pub draws: u32,
    pub triangles: u64,
}

impl World {
    /// Streaming state for the periodic log line (resets the per-window maxima).
    /// Notes a system's main-thread time since `start` (µs from `crate::now_us`).
    fn note(&mut self, name: &'static str, start: u64) {
        let ms = (crate::now_us() - start) as f32 / 1000.0;
        self.noted_ms += ms;
        self.record(name, ms);
    }

    /// The frame's whole main-thread time (`frame` and the stats lines, µs): what no system
    /// noted is kept as "untracked" (a 160 ms frame every 2 s that no system showed while
    /// walking to Primm, 2026-12-01).
    pub fn note_frame(&mut self, total_us: u64) {
        let total = total_us as f32 / 1000.0;
        let rest = (total - self.noted_ms).max(0.0);
        self.noted_ms = 0.0;
        self.record("untracked", rest);
        self.record("frame", total);
    }

    fn record(&mut self, name: &'static str, ms: f32) {
        match self.prof.iter_mut().find(|p| p.0 == name) {
            Some(p) => {
                p.1 = p.1.max(ms);
                p.2 += ms;
                p.3 += 1;
            }
            None => self.prof.push((name, ms, ms, 1)),
        }
    }

    /// The systems' longest times and the audio thread's mixing since the last call.
    pub fn profile_report(&mut self) -> String {
        let mut s = String::from("sys max/avg ms:");
        for (n, ms, sum, k) in self.prof.drain(..) {
            s += &format!(" {n} {ms:.1}/{:.1}", sum / k.max(1) as f32);
        }
        if let Some(a) = crate::audio::take_report() {
            s += &format!(" | {a}");
        }
        let c = &self.combat;
        s += &format!(" | engaged {}, paths {}/{} found", c.engaged, c.paths.0, c.paths.0 + c.paths.1);
        if !self.ragdolled.is_empty() {
            s += &format!(" | ragdolls {} moving, {} lying, step {:.1} ms (on a worker)", self.rag_stats.0, self.ragdolled.len(), self.rag_stats.1);
        }
        s
    }

    pub fn stream_report(&mut self) -> Option<String> {
        let Loaded::Streamed(w, lod) = &mut self.scene else { return None };
        let (upload, read) = w.take_frame_stats();
        let s = &w.stats;
        let mut line = format!(
            "stream: {} cells ({:.1} MiB GPU), loaded {} freed {} queued {}, upload max {upload:.1} ms, read max {read:.0} ms",
            s.resident,
            s.resident_gpu_bytes as f32 / MIB as f32,
            s.loaded,
            s.unloaded,
            s.queued
        );
        if let Some(l) = lod {
            let (lu, lr) = l.take_frame_stats();
            let t = &l.stats;
            line += &format!(
                " | LOD: {} squares ({:.1} MiB GPU), loaded {} freed {}, upload max {lu:.1} ms, read max {lr:.0} ms",
                t.resident,
                t.resident_gpu_bytes as f32 / MIB as f32,
                t.loaded,
                t.unloaded
            );
        }
        if let Some((cell, w, ..)) = &mut self.inside {
            let (up, rd) = w.take_frame_stats();
            let cell = *cell;
            line += &format!(" | inside {} (upload max {up:.1} ms, read {rd:.0} ms)", self.place_name(Place::Interior(cell)));
        }
        line += &format!(
            " | {} at ({:.0}, {:.0}, {:.0}){}, {}k collision tris",
            if self.walking { "on foot" } else { "flying" },
            self.body.pos.x,
            self.body.pos.y,
            self.body.pos.z,
            if self.body.on_ground { " on ground" } else { "" },
            self.collision.triangle_count() / 1000
        );
        if let Some(a) = &self.actors {
            let up = a.borrow_mut().take_upload_ms();
            let s = a.borrow().stats;
            line += &format!(" | actors {} drawn, {}k tris, {} models loaded, upload max {up:.1} ms", s.drawn, s.triangles / 1000, s.models_loaded);
        }
        if let (Some(sky), Some(w)) = (&self.sky, self.weather) {
            let h = self.hour;
            line += &format!(" | sky {:02}:{:02} {}", h as u32, ((h.fract()) * 60.0) as u32, sky.data.weathers[w].name);
        }
        Some(line)
    }
}

fn renderer() -> Option<Renderer> {
    let gl = unsafe {
        glow::Context::from_loader_function(|s| {
            let c = CString::new(s).unwrap();
            sys::vglGetProcAddress(c.as_ptr()) as *const _
        })
    };
    match Renderer::new(gl, true) {
        Ok(r) => Some(r),
        Err(e) => {
            crate::error!("World: renderer failed: {e}");
            None
        }
    }
}

fn load_lod(r: &mut Renderer, start: Vec3) -> Option<CookedWorld> {
    if !Path::new(config::cooked_dir()).join(nvv_cooked::DISTANT_DIR).is_dir() {
        crate::warn!("World: no distant LOD in {}/lod (cook it with nvv-cook --lod)", config::cooked_dir());
        return None;
    }
    let mut l = CookedWorld::new_lod(Path::new(config::cooked_dir()), main_world(), lod_stream());
    let t = crate::now_us();
    while !l.settled(start) {
        l.update(r, start, &spawn_job);
        unsafe { sys::sceKernelDelayThread(1000) };
    }
    let s = &l.stats;
    crate::info!(
        "World (LOD): {} squares of 4x4 cells in {:.0} ms ({} without a file) | {} batches, {} tris, {:.1} MiB read, {:.1} MiB on the GPU",
        s.loaded,
        (crate::now_us() - t) as f32 / 1000.0,
        s.missing,
        s.totals.batches,
        s.totals.triangles,
        s.totals.file_bytes as f32 / MIB as f32,
        s.resident_gpu_bytes as f32 / MIB as f32
    );
    Some(l)
}

/// How the exterior's cells stream.
fn scene_stream() -> StreamConfig {
    StreamConfig { radius: config::SCENE_RADIUS, unload_radius: config::SCENE_RADIUS + 1, upload_budget_ms: config::UPLOAD_BUDGET_MS, max_in_flight: 3 }
}

/// How the distant LOD's squares stream.
fn lod_stream() -> StreamConfig {
    StreamConfig { radius: config::LOD_RADIUS, unload_radius: config::LOD_RADIUS + 1, upload_budget_ms: config::LOD_UPLOAD_BUDGET_MS, max_in_flight: 3 }
}

fn load_streamed(r: &mut Renderer, start: Vec3, world: u32) -> CookedWorld {
    let mut w = CookedWorld::new(Path::new(config::cooked_dir()), world, scene_stream());
    // First block before the first frame (vitaGL's splash stays up until the first swap).
    let t = crate::now_us();
    while !w.settled(start) {
        w.update(r, start, &spawn_job);
        unsafe { sys::sceKernelDelayThread(1000) };
    }
    let t_ms = (crate::now_us() - t) as f32 / 1000.0;
    let tex = r.textures.stats;
    let s = &w.stats;
    crate::info!(
        "World (streamed): first {}x{} cells in {t_ms:.0} ms ({} loaded, {} without a file) | {} batches, {} tris, {:.1} MiB read, {:.1} MiB on the GPU | {} textures ({} full mip chains) {:.1} MiB",
        2 * config::SCENE_RADIUS + 1,
        2 * config::SCENE_RADIUS + 1,
        s.loaded,
        s.missing,
        s.totals.batches,
        s.totals.triangles,
        s.totals.file_bytes as f32 / MIB as f32,
        s.resident_gpu_bytes as f32 / MIB as f32,
        s.totals.textures,
        tex.direct_chains,
        s.totals.texture_bytes as f32 / MIB as f32
    );
    w
}

fn load_live(r: &mut Renderer) -> Option<Scene> {
    let dir = PathBuf::from(config::GAME_DATA_DIR);
    let game = nvv_cooked::game_profile::current();
    let plugins: Vec<&str> = game.load_order().iter().copied().filter(|p| dir.join(p).exists()).collect();
    if plugins.first() != Some(&game.master()) {
        crate::warn!("World: no cooked cells in {} and no {} in {}", config::cooked_dir(), game.master(), config::GAME_DATA_DIR);
        return None;
    }
    let t = crate::now_us();
    let schema = match fnv_nif::schema::Schema::load_dir(Path::new(config::NIF_SCHEMA_DIR)) {
        Ok(s) => s,
        Err(e) => {
            crate::error!("World: NIF schema not loaded from {}: {e}", config::NIF_SCHEMA_DIR);
            return None;
        }
    };
    let (store, cached) = match nvv_esm::Store::open_cached(&dir, &plugins, config::RECORD_CACHE, config::ESM_INDEX_FILE) {
        Ok(s) => s,
        Err(e) => {
            crate::error!("World: record store failed: {e}");
            return None;
        }
    };
    let mut vfs = Vfs::open(&dir, &plugins);
    crate::info!(
        "World (live): schema, store ({}) and {} archives ready in {:.0} ms",
        if cached { "saved index" } else { "scanned" },
        vfs.archive_count(),
        (crate::now_us() - t) as f32 / 1000.0
    );
    let t = crate::now_us();
    let scene = Scene::load_block(r, &store, &mut vfs, &schema, main_world(), start_grid(), config::SCENE_RADIUS, config::SKIP_MIPS);
    let s = &scene.stats;
    let ms = (crate::now_us() - t) as f32 / 1000.0;
    let line = format!(
        "World (live): {} cells, {} instances of {} models ({} failed, {} SpeedTree skipped), {} parts, {} tris | {} textures ({} missing) {:.1} MiB, meshes {:.1} MiB | total {ms:.0} ms",
        s.cells, s.instances, s.models, s.models_failed, s.speedtrees_skipped, s.parts, s.triangles, s.textures, s.textures_missing,
        s.texture_bytes as f32 / MIB as f32, s.mesh_bytes as f32 / MIB as f32
    );
    if ms > 15_000.0 {
        crate::perf!(CpuBound, "{line} (NIF decoding on the Vita: cook the cells on the PC)");
    } else {
        crate::info!("{line}");
    }
    Some(scene)
}

/// Loads the block around Goodsprings; None (reason logged) when nothing can be drawn.
pub fn load() -> Option<World> {
    crate::log::stage("world load");
    // (Reading it beside the boot was tried on the device, 2026-11-30: 45-55 s instead of 13.5 and
    // a later menu, pinned to its own core or not: the card and the allocator are shared. It
    // starts with the main menu again.)
    let game_layer = crate::gamelayer::GameLayer::NotStarted;
    let mut r = renderer()?;
    r.textures.budget_bytes = config::TEXTURE_BUDGET_BYTES;
    let blast_fx = crate::blastfx::BlastFx::load(&mut r, Path::new(config::cooked_dir()));
    // The cook's code page (a translation's: Russian 1251, Chinese 936), before any of its
    // text is read or drawn.
    let page = nvv_cooked::text::from_cooked(Path::new(config::cooked_dir()));
    crate::info!("Text: {page}");
    // The interface first: the loading screen shows from here on (vitaGL's splash ends with
    // the first frame presented).
    let ui = match nvv_render::ui::Ui::load(&mut r, Path::new(config::cooked_dir())) {
        Some(Ok(u)) => {
            crate::info!("UI: {} fonts, {} strings, {} Chinese characters", u.font_count(), u.strings.len(), u.cjk_count());
            Some(u)
        }
        Some(Err(e)) => {
            crate::error!("UI: {e}");
            None
        }
        None => {
            crate::warn!("UI: no cooked/ui folder (nvv-cook --ui)");
            None
        }
    };
    let mut ui = ui;
    let pick_material = std::fs::read(Path::new(config::cooked_dir()).join("ui/lock_material.dds")).ok()
        .and_then(|bytes| r.textures.load_dds(&r.gl, "lock_material", &bytes, 0));
    crate::info!("Lockpick: game material {}", if pick_material.is_some() { "loaded" } else { "unavailable, using solid colours" });
    let hud_art = nvv_game::hud::HudArt::load(&mut r, Path::new(config::cooked_dir()));
    crate::info!("HUD: {} of 16 of the original's pictures (ui/hud)", hud_art.count());
    let item_icons = nvv_game::menus::ItemIcons::load(Path::new(config::cooked_dir()));
    crate::info!("Item pictures: {} items, {} S.P.E.C.I.A.L., skills and perks (ui/icons)", item_icons.len(), item_icons.named_len());
    let menu_art = MenuArt::load(&mut r);
    let mut loading_art = LoadingArt::load(&mut r);
    loading_art.pick(&mut r, (crate::now_us() / 1000) as usize);
    loading_screen(&mut r, ui.as_mut(), &menu_art, &mut loading_art, nvv_cooked::game_profile::current().loading_text(false), 0.05);
    let cx = start_grid().0 as f32 * 4096.0 + 2048.0;
    let cy = start_grid().1 as f32 * 4096.0 + 300.0;
    // The saved game, unless L is held at boot (a new game; the save is kept until the next).
    let mut pad = sys::SceCtrlData::default();
    unsafe { sys::sceCtrlPeekBufferPositive(0, &mut pad, 1) };
    if pad.buttons & sys::SCE_CTRL_INTERCEPTED != 0 {
        pad.buttons = 0;
    }
    // The saves (`nvv_game::saves`): the single save of before taken in as the autosave;
    // a save to load at once when the app was started again for it (`resume.txt`).
    let saves_dir = saves_root();
    // (The plain game's only: a mod profile never had the single save of before.)
    let old_save = if config::active_profile().is_none() { nvv_game::save::SaveGame::read(&Path::new(config::DATA_DIR).join("save.txt")) } else { None };
    if let Some(old) = old_save {
        let meta = nvv_game::saves::Meta { kind: nvv_game::saves::Kind::Auto, name: nvv_cooked::game_profile::current().default_player_name().into(), level: old.xp.map_or(1, |x| x.1), place: String::new(), hour: old.hour, played: 0.0, written: nvv_game::saves::now_secs() };
        if nvv_game::saves::migrate(&saves_dir, Path::new(config::DATA_DIR), meta) {
            crate::info!("Saves: the save of before is now the autosave");
        }
    }
    let slots = nvv_game::saves::list(&saves_dir);
    let marker = Path::new(config::play_data_dir()).join("resume.txt");
    let resume_at = std::fs::read_to_string(&marker).ok().and_then(|name| {
        let _ = std::fs::remove_file(&marker);
        slots.iter().position(|s| s.dir.file_name().and_then(|f| f.to_str()) == Some(name.trim()))
    });
    crate::info!("Saves: {} on the card{}", slots.len(), resume_at.map_or(String::new(), |i| format!("; loading {} now", slots[i].meta.kind.label())));
    let save = if pad.buttons & SCE_CTRL_LTRIGGER != 0 && resume_at.is_none() {
        crate::info!("Save: L held at boot, new game");
        None
    } else {
        slots.get(resume_at.unwrap_or(0)).and_then(|s| nvv_game::save::SaveGame::read(&s.save_file()))
    };
    // The first cells load around where the player comes back (outside).
    // An interior's save comes back out near where the player last was in the Mojave; one
    // in another worldspace, there.
    let cooked_worlds = nvv_cooked::worlds::load(Path::new(config::cooked_dir()));
    let (cx, cy, start_world) = save.as_ref().map_or((cx, cy, main_world()), |s| match s.place {
        Place::Exterior(w) if w != main_world() && cooked_worlds.iter().any(|c| c.id == w) => (s.pos.x, s.pos.y, w),
        Place::Exterior(_) => (s.pos.x, s.pos.y, main_world()),
        Place::Interior(_) => (s.outside.x, s.outside.y, main_world()),
    });
    let scene = if nvv_render::cooked::available(Path::new(config::cooked_dir())) {
        let w = load_streamed(&mut r, Vec3::new(cx, cy, 0.0), start_world);
        if w.stats.resident == 0 {
            Loaded::Live(load_live(&mut r)?)
        } else {
            let lod = if start_world == main_world() { load_lod(&mut r, Vec3::new(cx, cy, 0.0)) } else { None };
            Loaded::Streamed(w, lod)
        }
    } else {
        Loaded::Live(load_live(&mut r)?)
    };
    let sky = match nvv_render::sky::Sky::load(&mut r, Path::new(config::cooked_dir())) {
        Some(Ok(s)) => {
            crate::info!(
                "Sky: {} weathers ({}), climate sunrise {:.1}-{:.1} h, sunset {:.1}-{:.1} h, {} triangles; starts at {:.0}:00, TRIANGLE runs the clock",
                s.data.weathers.len(),
                s.data.weathers.iter().map(|w| w.name.as_str()).collect::<Vec<_>>().join(", "),
                s.data.sunrise.0,
                s.data.sunrise.1,
                s.data.sunset.0,
                s.data.sunset.1,
                s.triangle_count(),
                config::START_HOUR
            );
            Some(s)
        }
        Some(Err(e)) => {
            crate::error!("Sky: {e}");
            None
        }
        None => {
            crate::warn!("Sky: no cooked/sky folder (cook it with nvv-cook --sky); flat sky colour");
            None
        }
    };
    let water = match nvv_render::water::Water::load(&mut r, Path::new(config::cooked_dir())) {
        Some(Ok(w)) => {
            crate::info!(
                "Water: {} types, {} cells above their land in {} blocks of 8x8 cells; CIRCLE jumps to Lake Mead",
                w.data.types.len(),
                w.data.cells.len(),
                w.block_count()
            );
            Some(w)
        }
        Some(Err(e)) => {
            crate::error!("Water: {e}");
            None
        }
        None => {
            crate::warn!("Water: no cooked/water folder (cook it with nvv-cook --water)");
            None
        }
    };
    let interiors = match std::fs::read_to_string(Path::new(config::cooked_dir()).join("interiors").join("interiors.txt")) {
        Ok(text) => match InteriorData::read(&text) {
            Ok(d) => {
                crate::info!("Interiors: {} cooked, {} doors; CROSS opens a door within {DOOR_REACH:.0} units", d.interiors.len(), d.doors.len());
                Some(d)
            }
            Err(e) => {
                crate::error!("Interiors: {e}");
                None
            }
        },
        Err(_) => {
            crate::warn!("Interiors: none cooked (nvv-cook --interiors N)");
            None
        }
    };
    let actors = match nvv_render::actors::ActorSet::load(&mut r, Path::new(config::cooked_dir())) {
        Some(Ok(a)) => {
            crate::info!("Actors: {} placed NPCs and creatures (drawn within {:.0} units)", a.placed.len(), nvv_render::actors::ACTOR_DISTANCE);
            Some(std::cell::RefCell::new(a))
        }
        Some(Err(e)) => {
            crate::error!("Actors: {e}");
            None
        }
        None => {
            crate::warn!("Actors: none cooked (nvv-actors)");
            None
        }
    };
    loading_screen(&mut r, ui.as_mut(), &menu_art, &mut loading_art, nvv_cooked::game_profile::current().loading_text(true), 0.6);
    let ground = scene.height_at(cx, cy).unwrap_or(8400.0);
    let light = Lighting { fog_near: config::FOG_NEAR, fog_far: config::FOG_FAR, ..Lighting::default() };
    let settings = nvv_game::settings::Settings::load(&Path::new(config::DATA_DIR).join("settings.txt"));
    let mixer = nvv_audio::Mixer::shared();
    settings.apply_audio(&mut mixer.lock().unwrap_or_else(|p| p.into_inner()));
    crate::audio::start(mixer.clone());
    let music = nvv_game::music::Music::load(Path::new(config::cooked_dir()), mixer.clone());
    crate::info!("Music: {}", music.as_ref().map_or("no music/music.txt".to_string(), |m| format!("{} markers, {} battle sets", m.marker_count(), m.battle_set_count())));
    // The weapons cooked for the player (`nvv-actors --weapons`): the first, the 9mm pistol,
    // in hand; else the single weapon of before.
    // The game's start weapon when it has one (@GP02 `Game::start_weapon`: Fallout 3's 10mm
    // pistol, not the list's first, the Fat Man). The real FO3 opening (no debug start): empty
    // hands, the baby has no weapon until the game gives one (CG04's start kit, equipped
    // through NVForever).
    let fo3_opening = nvv_cooked::game_profile::current() == nvv_cooked::game_profile::Game::Fo3 && !Path::new(config::DEBUG_START_FILE).exists();
    let first = if fo3_opening { Some(nvv_game::weapon::WeaponDef::fists()) } else { None }.or_else(|| nvv_cooked::game_profile::current().start_weapon().and_then(|id| nvv_game::weapon::WeaponDef::load_id(Path::new(config::cooked_dir()), id))).or_else(|| nvv_game::weapon::WeaponDef::list(Path::new(config::cooked_dir())).first().and_then(|(id, _)| nvv_game::weapon::WeaponDef::load_id(Path::new(config::cooked_dir()), *id)));
    let gun = nvv_game::weapon::Gun::new(first.or_else(|| nvv_game::weapon::WeaponDef::load(Path::new(config::cooked_dir()))).unwrap_or_else(nvv_game::weapon::WeaponDef::fallback));
    let carried0: Vec<(u32, String)> = if gun.def.id != 0 && gun.def.id != nvv_game::weapon::FISTS_ID { vec![(gun.def.id, gun.def.name.clone())] } else { Vec::new() };
    crate::log::stage("first-person rig");
    let t_hands = crate::now_us();
    let hands = match nvv_render::firstperson::FirstPersonRig::load(&mut r, Path::new(config::cooked_dir())) {
        Ok(mut h) => {
            // The weapon in hand's own clips and sights.
            if !gun.def.clips.is_empty() {
                h.set_weapon(&mut r, gun.def.model.as_deref(), &gun.def.clips, gun.def.sighting);
                h.set_muzzle(&mut r, gun.def.muzzle.as_ref().map(|(m, _, t)| (m.clone(), Mat4::from_cols_array(t))));
            }
            crate::info!("Hands: the first-person arms loaded in {:.0} ms (aim {:.2} s, attack {:.2} s, reload {:.2} s, equip {:.2} s)", (crate::now_us() - t_hands) as f32 / 1000.0, h.length(nvv_render::firstperson::Pose::Aim), h.length(nvv_render::firstperson::Pose::Attack), h.length(nvv_render::firstperson::Pose::Reload), h.length(nvv_render::firstperson::Pose::Equip));
            Some(h)
        }
        Err(e) => {
            crate::warn!("Hands: {e} (the weapon is drawn alone)");
            None
        }
    };
    // Only load the standalone ViewModel fallback when the first-person arms rig is absent.
    let held = if hands.is_none() {
        gun.def.model.as_ref().and_then(|m| match nvv_render::actors::ViewModel::load(&mut r, Path::new(config::cooked_dir()), m) {
            Ok(h) => Some(h),
            Err(e) => {
                crate::warn!("Weapon: {e}");
                None
            }
        })
    } else {
        None
    };
    crate::log::stage("third-person body");
    let player_body = match nvv_render::thirdperson::PlayerBody::load(&mut r, Path::new(config::cooked_dir())) {
        Ok(mut b) => {
            // The weapon in hand's own clips (its crouched ones among them).
            if !gun.def.clips.is_empty() {
                crate::log::stage("third-person body: the weapon's clips");
                b.set_weapon(&mut r, gun.def.model.as_deref(), &gun.def.clips);
            }
            Some(b)
        }
        Err(e) => {
            crate::warn!("Third person: {e}");
            None
        }
    };
    crate::info!(
        "Weapon: {} ({} damage, {} rounds, {:.2} s between shots, {:.2} s reload, {} sounds), model {}; R fires, SQUARE reloads (held: away)",
        gun.def.name,
        gun.def.damage,
        gun.def.clip,
        gun.def.delay,
        gun.def.reload,
        gun.def.sounds.len(),
        held.as_ref().map_or("none".to_string(), |h| format!("{} tris", h.triangles))
    );
    let mut w = World {
        renderer: r,
        scene,
        eye: Vec3::new(cx, cy, ground + 180.0),
        yaw: std::f32::consts::FRAC_PI_2, // looking north (+y)
        pitch: -0.03,
        light,
        proj: Mat4::perspective_rh_gl(65f32.to_radians(), 960.0 / 544.0, 10.0, config::FOG_FAR + 2000.0),
        held: 0,
        sky,
        weather_sys: None,
        weather_fx: {
            let w = crate::rain::WeatherFx::load(Path::new(config::cooked_dir()));
            crate::info!("Weather effects: {} weathers rain or flash (sky/weather_fx.txt)", w.len());
            w
        },
        hour: config::START_HOUR,
        hour_written: None,
        weapon_warned: None,
        ime: None,
        ime_offered: false,
        weather: None,
        water,
        seconds: 0.0,
        place: 0,
        places: load_places(),
        maps: std::collections::HashMap::new(),
        mojave_climate: None,
        interiors,
        world: start_world,
        worlds: nvv_cooked::worlds::load(Path::new(config::cooked_dir())),
        inside: None,
        door: None,
        actors,
        ui,
        toast: None,
        talkers: {
            let t = nvv_game::dialogue::scan(Path::new(config::cooked_dir()));
            crate::info!("Dialogue: {} NPCs with a conversation", t.len());
            t
        },
        npc: None,
        talk: None,
        live: None,
        everyone: std::collections::HashSet::new(),
        talk_ok: std::collections::HashMap::new(),
        subtitle: None,
        gai: {
            let g = crate::gameai::GameAi::load(Path::new(config::cooked_dir()));
            match &g {
                Some(g) => crate::info!("NPC AI: {} navmesh pieces (nvv-navpieces)", g.pieces()),
                None => crate::warn!("NPC AI: no cooked/nav/nvf.idx (nvv-navpieces): actors stand"),
            }
            g
        },
        ai_index: std::collections::HashMap::new(),
        corpse_poses: read_corpse_poses(),
        corpses_laid: 0,
        pose_check: 0.0,
        ai_speed: std::collections::HashMap::new(),
        status_next: 0,
        status_done: false,
        nearby: Nearby::default(),
        attack_next: 0,
        everyone_trimmed: usize::MAX,
        seats_by_ref: HashMap::new(),
        level_up: None,
        chargen: None,
        race_frames: 0,
        controls_off: [false; 7],
        opening_wait: None,
        intro: None,
        credits: None,
        flash_left: 0.0,
        impacts: Vec::new(),
        impact_tex: HashMap::new(),
        flights: Vec::new(),
        fireballs: Vec::new(),
        blast_fx,
        rag_blast: HashMap::new(),
        impact_queue: Vec::new(),
        last_viewproj: Mat4::IDENTITY,
        imads: crate::imods::Imads::load(Path::new(config::cooked_dir())),
        blood: None,
        blood_clears: 0,
        imod_grade: None,
        imod_fade: [0.0; 4],
        imods_seen: Vec::new(),
        death_clock: None,
        death_shot: Default::default(),
        holstered: false,
        ready_button: nvv_game::controls::ReadyButton::default(),
        reload_buffer: nvv_game::controls::Buffered::default(),
        ammo_sel: std::collections::HashMap::new(),
        ammo_seen_type: 0,
        vats_melee: None,
        vats_throw: None,
        vats_swing: false,
        vats_strike: None,
        vats_walk: None,
        vats_approach: 0.0,
        npc_weapons: std::collections::HashMap::new(),
        moddable_for: (None, false),
        casino: None,
        caravan: None,
        mines: Vec::new(),
        map_mines: None,
        mine_ids: std::collections::HashSet::new(),
        mine_items: std::collections::HashSet::new(),
        mines_off_count: 0,
        mine_skill: (0.0, 50.0, false),
        mine_hits: Vec::new(),
        blast_points: Vec::new(),
        decals: Vec::new(),
        decal_casts: Vec::new(),
        decal_ready: None,
        limb_sounds: Some(load_limb_sounds(Path::new(config::cooked_dir()))),
        dest_refs: None,
        dest_hits: Vec::new(),
        dest_models: HashMap::new(),
        dest_swapped: std::collections::HashSet::new(),
        dest_by_ref: HashMap::new(),
        dest_tick: 0.0,
        act_menu: None,
        act_default: None,
        respawned: std::collections::HashSet::new(),
        respawn_pending: Vec::new(),
        gore: {
            let g = nvv_game::gore::GoreData::load(Path::new(config::cooked_dir()));
            crate::info!("Gore: {} body part sets, {} actor bases, {} gore models in pieces", g.parts.len(), g.map.len(), g.pieces.len());
            if g.unreadable > 0 {
                crate::warn!("Gore: {} cooked lines this build cannot read (cooked before it): re-cook with nvv-cooker --only gore", g.unreadable);
            }
            g
        },
        gore_events: Vec::new(),
        gore_groups: HashMap::new(),
        gore_cut: std::collections::HashSet::new(),
        gore_phys: nvv_ragdoll::loose::LooseWorld::with_max(14),
        gore_bits: Vec::new(),
        gore_serial: 0,
        gore_next: 0xFD00_0000,
        gore_check: 0.0,
        repair_svc: None,
        objects: {
            let o = crate::gameobjects::ObjectDriver::load(Path::new(config::cooked_dir()));
            crate::info!("Objects that move in place: {} ({} models; actors/objects.txt){}", o.objs.objs.len(), o.objs.models.len(), if o.objs.objs.is_empty() { "; run nvv-actors --objects" } else { "" });
            o
        },
        objects_listed: false,
        idles: {
            let clips = nvv_game::idleplay::IdleClips::load(Path::new(config::cooked_dir()));
            crate::info!("Idles: {} idle tree clips cooked (actors/idles.txt){}", clips.len(), if clips.len() == 0 { "; run nvv-actors --idles" } else { "" });
            crate::gameidles::IdleDriver::new(clips)
        },
        script_blasts: Vec::new(),
        hits_to_react: Vec::new(),
        detect_in: 0.0,
        detect_people: Vec::with_capacity(DETECT_MAX),
        detect_done: 0,
        detect_bands: Vec::with_capacity(DETECT_MAX),
        detect_shot: 0.0,
        detect_log: Vec::new(),
        detect_measured_at: -100.0,
        detect_settled: true,
        spawn_templates: HashMap::new(),
        props: crate::gamespawns::read_props(Path::new(config::cooked_dir())),
        prop_objects: Vec::new(),
        spawn_slots: HashMap::new(),
        spawn_free: Vec::new(),
        spawn_in: 0.0,
        spawn_unknown: std::collections::HashSet::new(),
        creator: {
            let c = nvv_game::creator::Creator::load(Path::new(config::cooked_dir()));
            crate::info!("Reflectron: {} starting faces, {} hair styles, {} beards, {} armour layers (actors/creator.txt)", c.presets.len(), c.hairs.len(), c.beards.len(), c.armour.len());
            c
        },
        race_menu: None,
        preview_tilt: 0.0,
        preview_far: false,
        preview_zoom: 0.0,
        race_drag: None,
        race_stick: (128, 128),
        race_repeat: 0.0,
        race_last_row: None,
        race_dirty: false,
        race_rebuild: 0.0,
        morphs: HashMap::new(),
        morph_serial: 0,
        fgm_cache: HashMap::new(),
        morph_unfit: Default::default(),
        face_skin_key: None,
        skin_ratio: [1.0; 3],
        sticks: nvv_game::sticks::Sticks::default(),
        player_arms: None,
        face_custom: None,
        face_serial: 0,
        player_pick: None,
        player_layers: None,
        preview_turn: 0.0,
        player_furniture: std::fs::read_to_string(Path::new(config::cooked_dir()).join("actors").join("player_furniture.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                if f.len() < 7 || f[0] != "use" {
                    return None;
                }
                Some((f[1].parse().ok()?, (f[2].to_string(), f[3].parse().ok()?, f[4].parse().ok()?, f[5].parse().ok()?, f[6].parse().ok()?)))
            })
            .collect(),
        seat_view: None,
        seat_yaw: 0.0,
        furniture_moves: std::fs::read_to_string(Path::new(config::cooked_dir()).join("actors").join("player_furniture.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(FurnitureMove::parse)
            .collect(),
        seat_move: None,
        npc_seats: HashMap::new(),
        npc_seen: HashMap::new(),
        npc_tick: 0,
        seat_feet: Vec3::ZERO,
        sight_kept: HashMap::new(),
        outfits: {
            let o = crate::gameoutfits::Outfits::load(Path::new(config::cooked_dir()));
            crate::info!("Outfits: {} people whose clothes the game may change (actors/outfits.txt)", o.len());
            o
        },
        tape: None,
        radio_talks: Vec::new(),
        looks_generation: u64::MAX,
        out_cold: HashMap::new(),
        out_cold_in: 0.0,
        trip: false,
        last_dt: 0.0,
        move_sense: (false, false),
        shot_noise: 0.0,
        light_level: 100.0,
        lamps: {
            let mut m: HashMap<u32, Vec<(Vec3, f32, f32)>> = HashMap::new();
            for l in std::fs::read_to_string(Path::new(config::cooked_dir()).join("interiors").join("lights.txt")).unwrap_or_default().lines() {
                let f: Vec<f32> = l.split(' ').skip(1).filter_map(|v| v.parse().ok()).collect();
                let Some(cell) = l.split(' ').next().and_then(|c| u32::from_str_radix(c, 16).ok()) else { continue };
                if f.len() == 5 {
                    m.entry(cell).or_default().push((Vec3::new(f[0], f[1], f[2]), f[3], f[4]));
                }
            }
            crate::info!("Interior lamps (detection light): {} in {} interiors", m.values().map(Vec::len).sum::<usize>(), m.len());
            m
        },
        loose_shots: Vec::new(),
        explosive_shots: Vec::new(),
        unseen: Default::default(),
        unseen_told: 0,
        lips: {
            let l = crate::gamelips::LipDriver::new(Path::new(config::cooked_dir()));
            crate::info!("Lip sync: {}", l.describe());
            l
        },
        npc_launch: Vec::new(),
        steal_ok: (0, false, 0.0),
        cross_buffer: nvv_game::controls::Buffered::default(),
        draw_clips_for: None,
        gyro_rate: None,
        gyro: nvv_game::gyro::GyroAim::new(nvv_game::gyro::GyroParams::default()),
        gyro_was_on: false,
        gyro_turned: (0.0, 0.0),
        view_fov: 65.0,
        hud_art,
        scopes: nvv_game::scope::Scopes::load(Path::new(config::cooked_dir())),
        scope_shown: None,
        night_scope_on: false,
        scope_sway: None,
        blast_shake: (0.0, 0.0, 0.0, 0.0),
        blast_light: None,
        psp: 0.0,
        psp_in: 0.0,
        since_shot: 10.0,
        wheel: None,
        wheel_art: None,
        settings,
        settings_applied: false,
        hud_needs: [None; 5],
        hud_needs_in: 0.0,
        pipboy_light: false,
        circle_held: None,
        item_icons,
        hud_condition: None,
        hud_ammo_label: None,
        hud_check: 0.0,
        melee: fnv_combat::melee::Melee::default(),
        trigger_held: false,
        swing: None,
        strike_scale: 1.0,
        special_move: None,
        blocked_at: -100.0,
        wait: None,
        wait_asked: false,
        seat_beds: std::fs::read_to_string(Path::new(config::cooked_dir()).join("actors").join("furniture.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                (f.len() >= 9 && f[7] == "b").then(|| u32::from_str_radix(f[0], 16).ok()).flatten()
            })
            .collect(),
        sleep_fade: 0.0,
        // Read on a worker (1.1 s on the Vita, 2026-11-29): boot does not wait for it.
        loose: nvv_game::loose::LooseSet::default(),
        loose_rx: {
            let (tx, rx) = std::sync::mpsc::channel();
            crate::jobs::spawn(move || {
                let t = std::time::Instant::now();
                let set = nvv_game::loose::LooseSet::read(Path::new(config::cooked_dir()));
                crate::info!(
                    "Loose objects: {} ({} taken with CROSS, {} that a finger can hold), {} models, read in {:.0} ms on a worker",
                    set.objs.len(),
                    set.objs.iter().filter(|o| o.item).count(),
                    set.objs.iter().filter(|o| o.holdable).count(),
                    set.models.len(),
                    t.elapsed().as_secs_f32() * 1000.0
                );
                let _ = tx.send(set);
            });
            Some(rx)
        },
        loose_near: Vec::new(),
        loose_check: 0.0,
        fetching: HashMap::new(),
        rearm_in: 0.0,
        fetch_given_up: Default::default(),
        rearm_never: Default::default(),
        carried_tried: Default::default(),
        rearm_cursor: 0,
        weapon_bases: HashMap::new(),
        loose_place: None,
        item: None,
        loose_phys: nvv_ragdoll::loose::LooseWorld::new(),
        holding: None,
        loose_solids: Vec::new(),
        loose_walls: Vec::new(),
        loose_pushed: std::collections::HashSet::new(),
        loose_stuck: HashMap::new(),
        loose_finger: None,
        entry_point: None,
        ground_marks: [None, None],
        loading_art: LoadingArt::default(),
        travel_loading: None,
        loading_was: false,
        aim: 0.0,
        cine: false,
        vats_cam: None,
        pending_equip: None,
        cook: None,
        throw_cooked: None,
        vats_damage: None,
        notices: Default::default(),
        achievement_notices: Default::default(),
        nv_menu: None,
        health_seen: -1.0,
        ammo_seen: (u32::MAX, 0),
        music,
        sound: {
            let s = nvv_game::sound::GameSound::load(Path::new(config::cooked_dir()), mixer.clone());
            crate::info!("Sound: {} creatures with sounds, {} footstep sounds, {} sounds scripts play", s.creature_count(), s.footstep_count(), s.scripted_count());
            s
        },
        voice_line: None,
        voice_wait: 0.0,
        gun,
        in_hand: held,
        hands,
        player_body,
        body_motion: nvv_render::thirdperson::Locomotion::default(),
        body_legs: nvv_render::thirdperson::Legs::Idle,
        third_person: false,
        camera_boom: 1.0,
        talk_cam: 0.0,
        talk_face: None,
        quest_marks: Vec::new(),
        quest_check: 0.0,
        quest_doors: None,
        enemy_bar: None,
        sneak_word: nvv_game::hud::SneakWord::Hidden,
        sneak_check: 0.0,
        talk_fov: 65.0,
        select_held: None,
        stick_move: (0.0, 0.0),
        ragdolls: std::sync::Arc::new(std::sync::Mutex::new(nvv_ragdoll::RagdollWorld::new())),
        rag_busy: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        rag_queue: Vec::new(),
        holding_body: None,
        rag_target: None,
        rag_pushed: std::collections::HashSet::new(),
        rag_dt: 0.0,
        rag_stats: (0, 0.0),
        ragdoll_defs: preload_ragdolls(),
        ragdolled: Vec::new(),
        player_rag: false,
        vats_helper: None,
        turbo: 1.0,
        death_spin: 0.0,
        pending_rag: Vec::new(),
        kill_bone: HashMap::new(),
        carried: carried0,
        looting: None,
        craft: None,
        not_cooked: Default::default(),
        carried_check: 0.0,
        mags: HashMap::new(),
        loot_taken_guns: Vec::new(),
        vats: nvv_game::vats::Vats::new(5, nvv_game::vats::Settings::parse(&std::fs::read_to_string(Path::new(config::cooked_dir()).join("weapon").join("vats.txt")).unwrap_or_default())),
        vats_hits: Vec::new(),
        vats_search_dir: Vec3::X,
        vats_weapon: 0,
        vats_kills_before: None,
        vats_aim: Vec::new(),
        vats_whole_targets: Vec::new(),
        game: game_layer,
        menu: None,
        import_files: Vec::new(),
        import_job: None,
        import_status: None,
        import_wanted: None,
        pending_save: None,
        slots: Vec::new(),
        pending_slot: None,
        played: 0.0,
        pause: None,
        resume_at: None,
        quit: false,
        menu_screen: None,
        menu_credits: None,
        theme: None,
        intro_shown: false,
        game_choice: None,
        quests_logged: false,
        vats_rng: 0x1234_5679,
        last_cone: 0.0,
        vats_zoom: 0.0,
        vats_origin: None,
        vats_fov: 65.0,
        vats_cone_now: 1.0,
        sneaking: false,
        crouch: 0.0,
        picking: None,
        pick_touch: Default::default(),
        pick_material,
        lock_view: None,
        lock_view_tried: false,
        pick_anim: (0.0, nvv_game::lockview::PinClip::In, 0.0),
        pick_clock: 0.0,
        pick_rear_armed: false,
        pick_moved: 0.0,
        ds4_pressed: 0,
        touch_held: None,
        touch_fingers: [None; 2],
        map_touch: None,
        back_held: false,
        last_touch: None,
        kick: Default::default(),
        gun_synced_for: None,
        gun_proj: Mat4::perspective_rh_gl(55f32.to_radians(), 960.0 / 544.0, 1.0, 300.0),
        speed: 0.0,
        outside: Vec3::new(cx, cy, ground),
        save_timer: SAVE_EVERY,
        footsteps: Default::default(),
        breath: fnv_game::breath::Breath { left: 0.0, under: false },
        drowning_damage: 0.0,
        pipboy: {
            let mut p = nvv_game::pipboy::PipBoy::new(&load_markers());
            let worlds = nvv_cooked::worlds::load(Path::new(config::cooked_dir()));
            let more: Vec<(String, u32, u32, Vec3, Vec3)> = nvv_cooked::worlds::load_places(Path::new(config::cooked_dir()))
                .into_iter()
                .filter_map(|(w, pos, name)| {
                    let info = worlds.iter().find(|i| i.id == w)?;
                    let (mx, my) = info.to_map(pos[0], pos[1]);
                    Some((name, w, info.root, Vec3::from(pos), Vec3::new(mx, my, pos[2])))
                })
                .collect();
            p.add_markers(&more);
            // Each marker's type, its icon on the map (`nvv-cook --places --worlds-meta`).
            if let Ok(t) = std::fs::read_to_string(Path::new(config::cooked_dir()).join("places_types.txt")) {
                p.set_kinds(&t);
            }
            p
        },
        loot: {
            let l = nvv_game::loot::Loot::load(Path::new(config::cooked_dir()));
            crate::info!("Loot: {} bodies and containers hold something ({} containers); Stimpak heals {:.0}/s for {:.0} s; RIGHT uses one", l.body_count(), l.containers.len(), l.stimpak.heal, l.stimpak.seconds);
            l
        },
        items: nvv_game::loot::Items { stimpaks: nvv_game::loot::START_STIMPAKS, pins: nvv_game::loot::START_PINS, ..Default::default() },
        healing: Default::default(),
        corpse: None,
        chest: None,
        terminals: {
            let t: Vec<(u32, Place, Vec3, String)> = std::fs::read_to_string(Path::new(config::cooked_dir()).join("actors").join("terminals.txt"))
                .unwrap_or_default()
                .lines()
                .filter_map(|l| {
                    let f: Vec<&str> = l.split_whitespace().collect();
                    if f.len() < 6 {
                        return None;
                    }
                    let id = u32::from_str_radix(f[0], 16).ok()?;
                    let place = match f[1].split_at(1) {
                        ("W", h) => Place::Exterior(u32::from_str_radix(h, 16).ok()?),
                        ("I", h) => Place::Interior(u32::from_str_radix(h, 16).ok()?),
                        _ => return None,
                    };
                    let pos = Vec3::new(f[2].parse().ok()?, f[3].parse().ok()?, f[4].parse().ok()?);
                    Some((id, place, pos, f[5..].join(" ").replace('_', " ")))
                })
                .collect();
            crate::info!("Terminals: {} cooked", t.len());
            t
        },
        terminal: None,
        term: None,
        activators: {
            // Trigger volumes with a name are not things to use.
            let a: Vec<(u32, Place, Vec3, String)> = read_placed_list("activators.txt").into_iter().filter(|a| !a.3.to_ascii_lowercase().ends_with("trigger")).collect();
            crate::info!("Activators: {} cooked", a.len());
            a
        },
        activator: None,
        seats: {
            let s: Vec<(u32, Place, Vec3, f32, u8, String)> = std::fs::read_to_string(Path::new(config::cooked_dir()).join("actors").join("furniture.txt"))
                .unwrap_or_default()
                .lines()
                .filter_map(|l| {
                    let f: Vec<&str> = l.split_whitespace().collect();
                    if f.len() < 9 || (f[7] != "s" && f[7] != "b") {
                        return None;
                    }
                    let id = u32::from_str_radix(f[0], 16).ok()?;
                    let place = match f[1].split_at(1) {
                        ("W", h) => Place::Exterior(u32::from_str_radix(h, 16).ok()?),
                        ("I", h) => Place::Interior(u32::from_str_radix(h, 16).ok()?),
                        _ => return None,
                    };
                    let pos = Vec3::new(f[2].parse().ok()?, f[3].parse().ok()?, f[4].parse().ok()?);
                    Some((id, place, pos, f[5].parse().ok()?, f[6].parse().ok()?, f[8..].join(" ").replace('_', " ")))
                })
                .collect();
            crate::info!("Seats: {} entry points cooked", s.len());
            s
        },
        seat: None,
        seated: None,
        opening_clips: read_opening_clips(),
        opening_cam: None,
        swap_objects: Vec::new(),
        swap_textures: HashMap::new(),
        r_blocked: false,
        geiger: (0, 0.0, None),
        water_contact: None,
        hud_radiation: None,
        still_room: false,
        triggers: {
            let t: Vec<(u32, Place, Vec3, f32, Vec3)> = std::fs::read_to_string(Path::new(config::cooked_dir()).join("actors").join("triggers.txt"))
                .unwrap_or_default()
                .lines()
                .filter_map(|l| {
                    let f: Vec<&str> = l.split_whitespace().collect();
                    if f.len() < 9 {
                        return None;
                    }
                    let id = u32::from_str_radix(f[0], 16).ok()?;
                    let place = match f[1].split_at(1) {
                        ("W", h) => Place::Exterior(u32::from_str_radix(h, 16).ok()?),
                        ("I", h) => Place::Interior(u32::from_str_radix(h, 16).ok()?),
                        _ => return None,
                    };
                    let n = |k: usize| f[k].parse::<f32>().ok();
                    Some((id, place, Vec3::new(n(2)?, n(3)?, n(4)?), n(5)?, Vec3::new(n(6)?, n(7)?, n(8)?)))
                })
                .collect();
            crate::info!("Trigger volumes: {} cooked", t.len());
            t
        },
        inside_triggers: Default::default(),
        vendors: {
            let v: std::collections::HashMap<u32, u32> = std::fs::read_to_string(Path::new(config::cooked_dir()).join("actors").join("vendors.txt"))
                .unwrap_or_default()
                .lines()
                .filter_map(|l| {
                    let (a, c) = l.split_once(' ')?;
                    Some((u32::from_str_radix(a, 16).ok()?, u32::from_str_radix(c.trim(), 16).ok()?))
                })
                .collect();
            crate::info!("Merchants: {} with a container", v.len());
            v
        },
        barter: None,
        rig: None,
        radio: {
            let r = nvv_game::radio::Radio::load(Path::new(config::cooked_dir()), mixer.clone());
            crate::info!("Radio: {} stations ({}); the Pip-Boy's RADIO tab tunes", r.stations.len(), r.stations.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", "));
            r
        },
        xp_rules: {
            let r = nvv_game::xp::XpRules::load(Path::new(config::cooked_dir()));
            crate::info!("Experience: health {:.0} (+{:.0} a level), level cap {}, level 2 at {} XP", r.base_health, r.health_per_level, r.cap(), r.total(2));
            r
        },
        progress: Default::default(),
        prof: Vec::new(),
        noted_ms: 0.0,
        nav: {
            let ok = nvv_game::nav::NavWorld::available(Path::new(config::cooked_dir()));
            crate::info!("Navmesh: {}", if ok { "cooked; creatures chase along it" } else { "none (nvv-navcook); creatures run straight" });
            nvv_game::nav::NavWorld::new(Path::new(config::cooked_dir()))
        },
        discover_in: 0.0,
        trim_timer: 0.0,
        scene_unloaded_seen: 0,
        actors_here: None,
        block: 0.0,
        mobility: crate::gamecombat::PlayerMobility::default(),
        mobility_in: 0.0,
        was_overencumbered: false,
        concussion_in: 16.0,
        concussion_pulse: 0.0,
        hotkeys: [None; 8],
        hotkey_wheel: None,
        hotkey_last: None,
        hotkey_art: None,
        owner_cache: (0, false, None, -10.0),
        bed_owner_cache: (0, false, -10.0),
        last_enemy_dt: None,
        cross_hostile: false,
        combat: nvv_game::combat::Combat::new(),
        start: Vec3::new(start_grid().0 as f32 * 4096.0 + 2048.0, start_grid().1 as f32 * 4096.0 + 300.0, 8400.0),
        walking: true,
        body: nvv_phys::Character::new(Vec3::new(cx, cy, ground)),
        collision: nvv_phys::CollisionWorld::new(Path::new(config::cooked_dir()), nvv_phys::Space::Exterior(main_world())),
        land_on_ground: false,
    };
    w.arm_hostiles();
    if w.sky.is_some() {
        let regions = nvv_game::weather::read_regions(Path::new(config::cooked_dir()));
        crate::info!(
            "Weather: {} weathers, the climate lists {}, {} regions with a list ({} overriding it)",
            w.sky.as_ref().map_or(0, |s| s.data.weathers.len()),
            w.sky.as_ref().map_or(0, |s| s.data.climate.len()),
            regions.len(),
            regions.iter().filter(|r| r.overrides()).count()
        );
        w.weather_sys = Some(nvv_game::weather::Weather::new(regions, (crate::now_us() & 0xFFFF_FFFF) as u32));
    }
    if w.world != main_world() {
        let at = w.world;
        w.apply_climate(at);
    }
    w.load_map();
    crate::log::stage("pip-boy rig");
    w.load_pipboy();
    crate::log::stage("audio preload");
    w.preload_sounds();
    w.combat.max_health = w.xp_rules.max_health(1);
    w.combat.health = w.combat.max_health;
    // The saved game waits for the main menu's Continue (or is gone into at once).
    w.pending_save = save;
    w.slots = slots;
    w.resume_at = resume_at;
    let mut menu_art = menu_art;
    menu_art.free(&mut w.renderer);
    crate::log::stage("main menu");
    match resume_at {
        Some(i) => w.take_save(i),
        None => w.open_menu(),
    }
    w.loading_art = loading_art;
    {
        let v: Vec<u64> = nvv_render::actors::SYNC_LOAD_US.iter().map(|a| a.load(std::sync::atomic::Ordering::Relaxed)).collect();
        crate::info!("Boot: the rigs' files read in place: {} files; models read {} ms, uploaded {} ms; clips {} ms", v[3], v[0] / 1000, v[1] / 1000, v[2] / 1000);
    }
    if config::BOOT_SELFTESTS {
        crate::log::stage("selftests");
        w.selftest();
    }
    Some(w)
}

/// Where the V.A.T.S. playback's camera stands: `angle` 0 over the shooter's shoulder, 1
/// the target alone, 2 first person; seconds on it; the attacks fired when it was set;
/// the side it stands on (0: not chosen yet).
#[derive(Clone, Copy, Debug)]
struct VatsCam {
    angle: u8,
    since: f32,
    fired: usize,
    side: f32,
}

struct VatsThrow {
    attack: Option<(usize, u32, nvv_game::vats::Mark)>,
    elapsed: f32,
    release: f32,
    duration: f32,
}

/// How long an explosion is seen: its flash, its fireball and its smoke (seconds).
const EXPLOSION_LIFE: f32 = 2.8;

#[derive(Clone, Copy)]
enum NpcShot {
    Gun { hit: bool, roll: f32 },
    Throw,
}

/// The cooked fire texture of the dynamite's and frag grenade's explosions (`weapon/*.txt`
/// `explosion` lines: 000E397F, 0007EA31), used for an explosion without one of its own.
const FALLBACK_FIREBALL: &str = "0196413e3bf5f63d.dds";

/// The direction to send a shot of `speed` (units/s) from `from` so that it falls on `to`
/// under `gravity` (units/s², 0 for a straight one): the lower of the two arcs, or 45
/// degrees up when it cannot reach.
fn lob_direction(from: Vec3, to: Vec3, speed: f32, gravity: f32) -> Vec3 {
    let d = to - from;
    let flat = Vec3::new(d.x, d.y, 0.0);
    let x = flat.length();
    if gravity <= 1.0 || x < 1.0 || speed <= 1.0 {
        return d.normalize_or(Vec3::Y);
    }
    let (v2, h) = (speed * speed, d.z);
    let root = v2 * v2 - gravity * (gravity * x * x + 2.0 * h * v2);
    let angle = if root >= 0.0 { ((v2 - root.sqrt()) / (gravity * x)).atan() } else { std::f32::consts::FRAC_PI_4 };
    let f = flat / x;
    (f * angle.cos() + Vec3::Z * angle.sin()).normalize_or(Vec3::Y)
}

fn stick(v: u8) -> f32 {
    // A dead zone of a fifth of the travel, the rest scaled back to the whole range (a small
    // push still moves slowly; a worn stick's lean while resting does not).
    const DEAD: f32 = 0.2;
    let x = ((v as f32 - 128.0) / 127.0).clamp(-1.0, 1.0);
    if x.abs() < DEAD { 0.0 } else { x.signum() * (x.abs() - DEAD) / (1.0 - DEAD) }
}

impl World {
    pub fn frame(&mut self, pad: &sys::SceCtrlData, touch: Option<(f32, f32)>, back_tap: bool, dt: f32) -> FrameInfo {
        // The sticks about where they rest (a worn stick off the middle turned the view by itself).
        let before = self.sticks.centres();
        let [lx, ly, rx, ry] = self.sticks.feed([pad.lx, pad.ly, pad.rx, pad.ry], dt);
        let after = self.sticks.centres();
        if (0..4).any(|k| (after[k] - before[k]).abs() > 1.0) {
            crate::info!("Sticks: rest at {:.0}, {:.0} (left) and {:.0}, {:.0} (right)", after[0], after[1], after[2], after[3]);
        }
        let pad = &sys::SceCtrlData { time_stamp: pad.time_stamp, buttons: pad.buttons, lx, ly, rx, ry, pressure: pad.pressure, reserved: pad.reserved };
        self.race_stick = (rx, ry);
        let pressed = pad.buttons & !self.held;
        self.held = pad.buttons;
        self.last_dt = dt;
        if self.intro.is_some() {
            return self.intro_frame(pressed);
        }
        if self.credits.is_some() {
            return self.credits_frame(pressed, dt);
        }
        if self.menu.is_some() {
            return self.menu_frame(pressed, touch, dt);
        }
        // Under a loading screen (the new game's wait for the opening, a door, a fast travel)
        // the controls do nothing: behind the new game's wait the player crouched and went
        // into V.A.T.S. on a raven in Goodsprings (device log 2026-11-29 05:44).
        let t_frame = crate::now_us();
        let restoring_sim = self.waiting_for_saved_game();
        let loading = restoring_sim || self.opening_wait.is_some() || self.travel_loading.is_some() || self.inside.as_ref().is_some_and(|i| !i.3);
        let idle_pad = sys::SceCtrlData { lx: 128, ly: 128, rx: 128, ry: 128, ..Default::default() };
        let (pad, pressed, touch, back_tap) = if loading { (&idle_pad, 0, None, false) } else { (pad, pressed, touch, back_tap) };
        if let Some(r) = self.rig.as_mut() {
            r.update(dt);
        }
        // V.A.T.S. takes the rear pad, the front taps and the buttons while it is on.
        let pressed = self.vats_input(pressed, touch, back_tap);
        let pressed = self.pause_frame(pressed, touch);
        let touch = if self.vats.mode == nvv_game::vats::Mode::Off && self.pause.is_none() { touch } else { None };
        // The map pages take drags and pinches (a phone's map); their taps count as the
        // finger lifts, so a drag picks nothing.
        let on_map = self.map_gesture();
        if let (Some((x, y)), false) = (touch, on_map) {
            self.pipboy_touch(x, y);
        }
        // The HUD's weapon condition and ammunition label (once a second).
        self.hud_check -= dt;
        if self.hud_check <= 0.0 {
            self.hud_check = 1.0;
            self.sync_gun_if_needed();
            let id = self.gun.def.id;
            self.hud_condition = if self.game.running() { self.game.player_weapon_condition(id).or_else(|| self.game.weapon_condition(id)) } else { None };
            self.hud_ammo_label = self.ammo_pool().first().and_then(|a| crate::gamecombat::ammo_label(*a));
            if self.game.running() {
                self.gun.reload_rate = self.game.player_reload_rate(id);
                self.gun.attack_rate = self.game.player_attack_rate(id);
                if let Some(cond) = self.hud_condition {
                    self.gun.condition = cond;
                    self.gun.broken = cond <= 0.0001;
                }
            }
        }
        // Corpses placed dead lie in the pose they were placed in (once a second).
        self.pose_check -= dt;
        if self.pose_check <= 0.0 {
            self.pose_check = 1.0;
            self.pose_corpses();
        }
        // The carried weapons follow the game's inventory (once a second, and as the Pip-Boy
        // is up).
        self.carried_check -= dt;
        if self.carried_check <= 0.0 || (self.pipboy.open && self.carried_check < 0.9) {
            self.carried_check = 1.0;
            self.refresh_carried();
        }
        // The Pip-Boy takes the buttons while open, and the game waits.
        if self.pipboy.open {
            let fam = self.family();
            self.show_map_of(fam);
            let heard = self.radio_listed();
            self.pipboy.radio = heard.iter().map(|&i| (self.radio.stations[i].name.clone(), self.radio.tuned == Some(i))).collect();
            self.pipboy.weapons = self.carried.iter().map(|(id, n)| (n.clone(), *id == self.gun.def.id)).collect();
            self.pipboy.quests = self.game.quests().into_iter().map(|q| (q.name, q.objectives, q.completed)).collect();
            let on_quests = self.pipboy.page() == (nvv_game::pipboy::Tab::Data, 2);
            if on_quests && !self.quests_logged {
                crate::info!("Pip-Boy Quests: {} shown{}", self.pipboy.quests.len(), self.pipboy.quests.first().map_or(String::new(), |q| format!(" (first: {}, {} objectives)", q.0, q.1.len())));
            }
            self.quests_logged = on_quests;
        }
        let square_in = pressed & SCE_CTRL_SQUARE;
        let pressed_in = pressed;
        let pressed = if self.hotkey_wheel.is_some() { self.hotkey_frame(pressed, pad, touch, dt) } else { pressed };
        // The companion wheel takes every press while up (the Pip-Boy does not open over it).
        let pressed = self.wheel_frame(pressed, pad, touch, dt);
        let pressed = self.casino_frame(pressed);
        let pressed = self.caravan_frame(pressed, dt);
        let pressed = self.repair_service_frame(pressed, touch);
        let pressed = self.act_menu_frame(pressed, touch);
        let pressed = self.pipboy_button(pressed, pad.buttons & SCE_CTRL_CIRCLE != 0, dt);
        let pressed = self.pipboy_input(pressed);
        let real_dt = dt;
        let pressed = self.wait_frame(pressed, touch, real_dt);
        let pressed = self.lockpick_frame(pad, pressed, real_dt);
        let pressed = self.level_up_frame(pressed, touch);
        let pressed = self.chargen_frame(pressed, touch);
        let pressed = self.nv_menu_frame(pressed, touch);
        let pressed = self.term_frame(pressed, touch);
        let pressed = self.activator_frame(pressed);
        let pressed = self.barter_frame(pressed, touch);
        let pressed = self.loot_frame(pressed, touch);
        let pressed = self.craft_frame(pressed, touch);
        if self.hotkey_wheel.is_none()
            && pressed & SCE_CTRL_UP != 0
            && self.walking
            && self.wheel.is_none()
            && self.casino.is_none()
            && self.caravan.is_none()
            && self.repair_svc.is_none()
            && self.act_menu.is_none()
            && self.wait.is_none()
            && self.pause.is_none()
            && self.barter.is_none()
            && self.looting.is_none()
            && self.craft.is_none()
            && self.term.is_none()
            && !self.pipboy.open
            && !self.rig.as_ref().is_some_and(|r| r.visible())
            && self.vats.mode == nvv_game::vats::Mode::Off
            && self.picking.is_none()
            && self.level_up.is_none()
            && self.nv_menu.is_none()
            && self.chargen.is_none()
            && self.race_menu.is_none()
            && self.talk.is_none()
            && self.live.is_none()
            && self.seated.is_none()
            && self.combat.dead_for.is_none()
            && !self.controls_off[1]
        {
            self.hotkeys_pull();
            self.hotkey_wheel = Some(nvv_game::hotkeys::HotkeyWheel::quick(self.hotkey_last));
            self.sound.player("menu_ok", 1, 0.5);
        }
        if square_in != 0 && pressed & SCE_CTRL_SQUARE == 0 {
            // A menu took this press (Take All, Accept): its release is not a reload.
            self.ready_button.swallow();
        }
        let paused = self.hotkey_wheel.is_some() || self.wheel.is_some() || self.casino.is_some() || self.caravan.is_some() || self.repair_svc.is_some() || self.act_menu.is_some() || self.wait.is_some() || self.pause.is_some() || self.barter.is_some() || self.looting.is_some() || self.craft.is_some() || self.term.is_some() || self.pipboy.open || self.rig.as_ref().is_some_and(|r| r.visible()) || self.vats.mode == nvv_game::vats::Mode::Aiming || self.picking.is_some() || self.level_up.is_some() || self.nv_menu.is_some() || self.game.script_answer_pending() || self.chargen.is_some() || self.race_menu.is_some();
        let paused = paused || restoring_sim;
        // R held in a menu (the Pip-Boy's next tab, a page turn) does not fire: the trigger
        // counts again once it has been let go with no menu up.
        if paused || pressed_in & SCE_CTRL_RTRIGGER != 0 && pressed & SCE_CTRL_RTRIGGER == 0 {
            self.r_blocked = true;
        } else if pad.buttons & SCE_CTRL_RTRIGGER == 0 {
            self.r_blocked = false;
        }
        let turbo = if self.vats.mode == nvv_game::vats::Mode::Firing { 1.0 } else { self.game.turbo_scale().clamp(0.1, 1.0) };
        if (turbo < 1.0) != (self.turbo < 1.0) {
            crate::info!("Turbo: {}", if turbo < 1.0 { "the world slows to half speed" } else { "worn off" });
        }
        self.turbo = turbo;
        // The death, as the original's: its camera shot slows the world (and so its sounds)
        // by the shot's time multiplier while it plays, the music stops and its sting plays,
        // the shot's image space modifier is on, and the last save loads after
        // fPlayerDeathReloadTime real seconds, the picture going black before
        // (PlayerDeathDefault in FalloutNV.esm: ×0.5 for 2.5 s, VATScamNoDOF; reload 5 s).
        match (self.combat.dead_for.is_some(), self.death_clock) {
            (true, None) => {
                self.death_clock = Some(0.0);
                self.death_shot = self.game.death_shot();
                if let Some(m) = self.music.as_mut() {
                    m.hushed = true;
                }
                if !self.sound.sting(MUS_DEATH, 1.0) {
                    crate::info!("Player died: MUSDeath is not cooked (nvv-cooker --only soun)");
                }
                if let Some(i) = self.death_shot.imod {
                    self.game.apply_imod(i);
                }
                crate::info!("Player died: the world at x{} for {} s, the last save in {} s", self.death_shot.time, self.death_shot.seconds, self.death_shot.reload);
            }
            (true, Some(t)) if !paused => self.death_clock = Some(t + dt),
            (false, Some(_)) => {
                self.death_clock = None;
                if let Some(m) = self.music.as_mut() {
                    m.hushed = false;
                }
            }
            _ => {}
        }
        let frame_dt = dt;
        let dt = if paused {
            0.0
        } else if self.vats.mode == nvv_game::vats::Mode::Firing {
            dt * nvv_game::vats::SLOW
        } else if self.turbo < 1.0 {
            // Turbo: the world at half speed; the player's own steps and weapon at full
            // (their `dt / self.turbo`).
            dt * self.turbo
        } else if let Some(t) = self.death_clock {
            if t < self.death_shot.seconds { dt * self.death_shot.time } else { dt }
        } else {
            dt
        };
        // The world's sounds slow and drop with its time, as the original's slow motion
        // (V.A.T.S., the death camera, Turbo); the music and the radio keep theirs.
        if !paused && frame_dt > 0.0 {
            self.sound.set_speed(dt / frame_dt);
        }
        self.vats_frame(real_dt, !paused && self.live.is_none() && self.talk.is_none());
        if !paused && self.game.running() {
            self.played += real_dt;
        }
        // NVForever's game: started once read, then one of its frames (not while paused).
        self.note("input", t_frame);
        let t_nvf = crate::now_us();
        // NVForever's game starts once its data is read and the menu was left: the saved
        // one on Continue, else a new one.
        if let (Some(cont), true) = (self.game_choice, self.game.ready() || matches!(self.game, crate::gamelayer::GameLayer::Loading { .. })) {
            if let Some(l) = self.game.frame(false, false) {
                crate::info!("{l}");
            }
            let save = self.pending_slot.as_ref().map(|s| s.game_file());
            if let Some(l) = self.game.begin(if cont { save.as_deref() } else { None }) {
                crate::info!("{l}");
                self.settings_applied = false;
                self.hotkeys_adopt();
                for (marker, found) in self.pipboy.markers.iter().zip(&self.pipboy.found) {
                    if *found {
                        self.game.discover_marker(marker.world, marker.pos);
                    }
                }
                let (running, shown) = self.game.quest_counts();
                crate::info!("Game layer: {running} quests running, {shown} with an objective shown (the Pip-Boy's Quests page)");
                self.game_choice = None;
            }
        }
        // The difficulty of the Settings page, once the game runs.
        // The HUD's colour (the settings' HUD Color), kept in the UI's one place for it.
        nvv_render::ui::set_hud_color(self.settings.hud_rgb());
        if !self.settings_applied && self.game.running() {
            self.settings_applied = true;
            if let Some(l) = self.game.set_difficulty(self.settings.difficulty) {
                crate::info!("Settings: {l}");
            }
        }
        // The player where New Vitas has them (its cell loads there: scripts, actors' AI).
        let interior = self.inside.as_ref().map(|i| i.0);
        let (line, moved) = self.game.sync_player(interior, self.world, self.body.pos, self.yaw);
        if let Some(l) = line {
            crate::info!("{l}");
        }
        if let Some(m) = moved {
            self.opening_wait = None;
            let to = match m.interior {
                Some(c) => Place::Interior(c),
                None => Place::Exterior(m.world),
            };
            if matches!(to, Place::Exterior(w) if !self.world_cooked(w)) {
                crate::warn!("Game layer: the player was moved to worldspace {:08X}, not cooked", m.world);
            } else {
                // Leaving the open air: where, for the map, the radio, the weather.
                if self.inside.is_none() {
                    self.outside = self.to_mojave(self.world, self.body.pos);
                }
                self.enter(to, m.feet, m.rot_z);
            }
        }
        // While travelling, the loading-menu blocks run and GameMode waits. The opening
        // still needs its normal frame to place the player before that cell starts loading.
        let hold = self.travel_loading.is_some() || self.inside.as_ref().is_some_and(|i| !i.3);
        if !paused && !hold && self.talk.is_none() && self.game.game_mut().is_some_and(|g| !g.paused()) {
            self.trigger_frame();
        }
        // The Sleep / Wait menu holds the world, but the game's scripts run their MenuMode
        // blocks under it (a bed's script needs IsPCSleeping there); so do they under the
        // Reflectron (the opening's MenuMode 1036 block moves VCG01 on from stage 36).
        let tick = hold || !paused || self.wait.is_some() || self.race_menu.is_some();
        if let Some(l) = self.game.frame(tick, hold) {
            crate::info!("{l}");
            let (running, shown) = self.game.quest_counts();
            crate::info!("Game layer: {running} quests running, {shown} with an objective shown (the Pip-Boy's Quests page)");
        }
        if self.game.take_exit_game() {
            self.sound.stop_voice();
            self.credits = self.ui.as_ref().and_then(|ui| {
                nvv_game::credits::Credits::load(&mut self.renderer, ui, Path::new(config::cooked_dir()))
            });
            if self.credits.is_some() {
                crate::info!("Quest ending: ExitGame requested the credits");
                return self.credits_frame(0, 0.0);
            }
            crate::warn!("Quest ending: cooked credits unavailable, returning to the main menu");
            self.relaunch(None);
            return FrameInfo { draws: 0, triangles: 0 };
        }
        {
            // A slow tick says where its time went (NVForever's own marks).
            let ms = (crate::now_us() - t_nvf) as f32 / 1000.0;
            if ms > 20.0 {
                let v: Vec<u32> = fnv_game::game::TICK_US.iter().map(|a| a.load(std::sync::atomic::Ordering::Relaxed)).collect();
                // Each section's share (NVForever's marks, `TICK_US`), those over a millisecond.
                const SECTIONS: [(usize, &str); 10] = [(0, "before the quest scripts"), (1, "quest scripts"), (2, "references' scripts"), (5, "carried items"), (6, "side menu"), (7, "actors' effects"), (8, "effects and needs"), (9, "dialogue"), (10, "packages"), (11, "image modifiers")];
                let mut prev = 0u32;
                let mut parts = Vec::new();
                for (k, name) in SECTIONS {
                    let at = v.get(k).copied().filter(|&x| x != 0).unwrap_or(prev).max(prev);
                    let d = at - prev;
                    prev = at;
                    if d >= 1000 {
                        parts.push(format!("{name} {:.1}", d as f32 / 1000.0));
                    }
                }
                let outside = ms - prev as f32 / 1000.0;
                crate::info!("Slow: nvforever {ms:.0} ms ({} quests ran): {}; outside the tick {outside:.1}", v[4], parts.join(", "));
            }
        }
        self.note("nvforever", t_nvf);
        let off = self.game.controls_off();
        if off != self.controls_off {
            crate::info!("Player controls off (movement, Pip-Boy, fighting, view, looking, using, sneaking): {off:?}");
            self.controls_off = off;
        }
        // @VA05 The player's size: the race's height (the younger race under SetPCYoung) times
        // the reference's scale (FO3's baby: SetScale 0.4); eye, capsule and pace follow it.
        let size = self.game.player_size_parts().map_or(1.0, |(race, female, young, scale)| self.creator.race_size(race, female, young) * scale).clamp(0.1, 4.0);
        if (size - self.body.scale).abs() > 1e-3 {
            crate::info!("Player size: {size:.2} (eye {:.0}, radius {:.0})", nvv_phys::EYE * size, nvv_phys::RADIUS * size);
            self.body.scale = size;
        }
        // The explosions scripts set off (and the other requests counted and dropped).
        let mut fires = Vec::new();
        let mut dismembers = Vec::new();
        let mut detonators = Vec::new();
        for (x, at, by) in self.game.take_explosions(&mut self.unseen, &mut fires, &mut dismembers, &mut detonators) {
            crate::info!("Script explosion {x:08X} at ({:.0}, {:.0}, {:.0}){}", at[0], at[1], at[2], by.map_or(String::new(), |b| format!(" set off by {b:08X}")));
            self.script_blasts.push((x, Vec3::from(at), by.unwrap_or(0)));
        }
        // Explosives the player planted in pockets, going off where their victims stand.
        for (x, at, line) in self.game.planted_blasts() {
            crate::info!("{line}");
            self.script_blasts.push((x, Vec3::from(at) + Vec3::Z * 60.0, 0x14));
        }
        for (from, weapon, muzzle) in fires {
            self.script_fire(from, weapon, muzzle);
        }
        // The detonator: the charges (C-4) the actor laid go off.
        for who in detonators {
            let mut n = 0;
            for m in self.mines.iter_mut().filter(|m| m.charge() && m.laid_by(who)) {
                m.blow();
                n += 1;
            }
            crate::info!("DetonatePlacedExplosives by {who:08X}: {n} charge(s) go off");
        }
        // What the game tells and New Vitas used to drop: cells reset (the dead that respawn),
        // races and sexes changed, notes given, the lines for the log, the player's idle.
        for c in self.game.take_cell_resets() {
            crate::info!("Cell reset: {:08X} after {:.0} h away: {} actors back alive, {} containers refilled", c.cell, c.hours, c.respawned.len(), c.containers);
            self.respawned.extend(c.respawned);
        }
        for (actor, reset) in self.game.take_appearance_changes() {
            self.appearance_changed(actor, reset);
        }
        for line in self.game.take_note_notices() {
            self.notices.push_back((line, NOTICE_TIME));
        }
        for l in self.game.take_world_news() {
            crate::info!("{l}");
        }
        if !self.game.take_activate_idles().is_empty() {
            if let (Some(b), Some(g)) = (self.player_body.as_mut(), self.game.game_mut()) {
                if let Some(l) = self.idles.activation(g, b.set_mut()) {
                    crate::info!("{l}");
                }
            }
        }
        // Parts a script takes (KillActor's limb, DismemberLimb).
        for (r, location, explode) in dismembers {
            if let Some(&i) = self.ai_index.get(&r) {
                self.gore_events.push(crate::gamegore::GoreEvent { actor: i, part: None, bone: None, corpse: true, on_hit: fnv_combat::dismember::OnHit::Normal, dir: Vec3::Z, scripted: Some((location, explode)), by_player: false });
            }
        }
        let unseen: usize = self.unseen.values().sum();
        if unseen >= self.unseen_told + 20 || (unseen > 0 && self.unseen_told == 0) {
            self.unseen_told = unseen;
            crate::info!("Scripts asked for, not shown by New Vitas yet: {:?}", self.unseen);
        }
        // The radiation the player takes: the HUD's meter ("+n RAD/SEC", whole rads at least
        // 1) and the Geiger counter's bursts, one a second, A under 5 rads a second, B under
        // 10, C above, a new band at once [NVForever radiation.md §5, §6].
        {
            let (level, resisted, rate) = self.game.radiation_now().unwrap_or_default();
            self.hud_radiation = (rate > 0.0).then(|| {
                let rads = self.game.actor_value(0x14, 54).unwrap_or(0.0);
                (format!("+{}", resisted.round().max(1.0) as i64), rads)
            });
            let band = if paused || level <= 0.0 { 0 } else if level < 5.0 { 1 } else if level < 10.0 { 2 } else { 3 };
            if band != self.geiger.0 {
                if band > 0 {
                    crate::info!("geiger: band {band} (level {level:.1})");
                } else {
                    crate::info!("geiger: quiet");
                }
                self.geiger.0 = band;
                self.geiger.1 = 1.0;
            }
            if band > 0 {
                self.geiger.1 += real_dt;
                if self.geiger.1 >= 1.0 {
                    self.geiger.1 = 0.0;
                    if self.geiger.2.is_none() {
                        self.geiger.2 = Some(["UIPipBoyRadiationA", "UIPipBoyRadiationB", "UIPipBoyRadiationC"].map(|e| self.game.form_by_edid(e)));
                    }
                    if let Some(id) = self.geiger.2.and_then(|ids| ids[band - 1]) {
                        if !self.sound.scripted(id, None, self.eye, Vec3::X) {
                            crate::warn!("geiger: its sound is not cooked (nvv-actors --soun)");
                            self.geiger.2 = Some([None; 3]);
                        }
                    }
                }
            }
        }
        // The sounds scripts play.
        let reqs = self.game.take_sound_requests();
        if !reqs.is_empty() {
            let forward = Vec3::new(self.yaw.cos(), self.yaw.sin(), 0.0);
            for (soun, at) in reqs {
                let played = self.sound.scripted(soun, at.map(Vec3::from), self.eye, forward);
                crate::info!("Script sound {soun:08X}{}{}", at.map_or(String::new(), |p| format!(" at ({:.0}, {:.0}, {:.0})", p[0], p[1], p[2])), if played { "" } else { ": not cooked (nvv-actors --soun)" });
            }
        }
        for n in self.game.take_notices() {
            crate::info!("Notice: {n}");
            // One the same as the last waiting is left out; at most 64 wait [NVForever
            // corner-messages.md §5].
            if self.notices.back().is_some_and(|b| b.0 == n) || self.notices.len() >= 64 {
                continue;
            }
            self.notices.push_back((n, NOTICE_TIME));
        }
        for notice in self.game.take_achievement_notices() {
            self.achievement_notices.push_back(AchievementToast {
                notice, left: NOTICE_TIME, drawn: false, logged: false,
            });
        }
        // One at a time, each for its own time; the clock stands still while a menu or a
        // conversation hides the HUD [NVForever corner-messages.md §5].
        let hud_hidden = paused || self.live.is_some() || self.talk.is_some();
        if let Some(achievement) = self.achievement_notices.front_mut() {
            // Count time only after the artwork had a chance to draw in the HUD.
            if std::mem::take(&mut achievement.drawn) && !hud_hidden {
                achievement.left -= real_dt;
            }
            if achievement.left <= 0.0 {
                self.achievement_notices.pop_front();
            }
        } else if !hud_hidden {
            if let Some(n) = self.notices.front_mut() {
                n.1 -= real_dt;
            }
        }
        if self.notices.front().is_some_and(|n| n.1 <= 0.0) {
            self.notices.pop_front();
        }
        // A conversation NVForever started itself (an NPC walking up to the player to talk,
        // a Dialogue package): the box comes up as for the player's own (2026-11-28: Sunny
        // Smiles's greeting was left running unseen, holding NVForever's game).
        if self.live.is_none() && self.talk.is_none() {
            if let Some((r, nv_name)) = self.game.talk_actor() {
                let i = self.ai_index.get(&r).copied();
                let name = i.and_then(|i| Some(self.actors.as_ref()?.borrow().placed[i].name.clone())).filter(|n| !n.is_empty()).unwrap_or(nv_name);
                crate::info!("{name} talks to the player (NVForever started it)");
                if let (Some(i), Some(a)) = (i, &self.actors) {
                    let mut a = a.borrow_mut();
                    let to = self.body.pos - a.states[i].pos;
                    a.states[i].rot_z = to.x.atan2(to.y);
                }
                self.live = Some(LiveTalk { actor: i.unwrap_or(usize::MAX), npc: r, name, sel: 0, said: String::new(), hits: Vec::new(), offered: 0 });
            }
        }
        let t_near = crate::now_us();
        self.refresh_nearby(real_dt);
        self.note("nearby", t_near);
        let t_ai = crate::now_us();
        let t = crate::now_us();
        self.npc_ai(dt, paused);
        let t = slow_step("npc AI", t);
        self.idles_frame(dt);
        self.script_alpha_frame();
        let t = slow_step("idles", t);
        self.spawns_frame(dt);
        let t = slow_step("spawns", t);
        self.knockouts_frame(dt);
        let t = slow_step("knockouts, outfits, weapons", t);
        self.disarm_frame(dt);
        let t = slow_step("disarms and rearming", t);
        self.tapes_frame(real_dt);
        let t = slow_step("tapes and radio", t);
        self.objects_frame(dt);
        let t = slow_step("objects that move", t);
        self.lips_frame(real_dt);
        let t = slow_step("faces", t);
        self.look_targets();
        self.swap_objects_frame();
        slow_step("looks", t);
        self.note("npc_ai", t_ai);
        let t_mid = crate::now_us();
        // Down the sights while L is held on foot (not in V.A.T.S. or a menu): the view
        // narrows (65 to 40 degrees), the look and the walk slow down.
        // The dialogue camera, as the original's (NVForever dialogue-play.md §8.5, captures of
        // the original): in a conversation the view eases onto the speaker in about 0.6 s,
        // framing the head (crown to chin 0.30 of the view's height, the face's centre 0.32
        // from the top, centred) from any distance; closing, it is back in about 0.3 s. The
        // psych test looked past Doc Mitchell and his card (2026-11-29).
        let talk_before = self.talk_cam;
        // Not while the opening's animated camera holds the view (waking, sitting up).
        // The face is taken once and held: following the head's bone every frame turned the
        // view with the speaker's idle (Victor's screen swaying, 2026-11-29); it is taken
        // again only when the speaker has moved on.
        let speaker = if self.live.is_some() && !self.third_person && self.walking && self.opening_cam.is_none() { self.live.as_ref().map(|l| l.actor) } else { None };
        let face = match speaker {
            Some(i) => {
                let at = self.actors.as_ref().and_then(|a| a.borrow().states.get(i).map(|s| s.pos));
                match (self.talk_face, at) {
                    (Some((j, f, stood)), Some(p)) if j == i && stood.distance(p) < 40.0 => Some(f),
                    (_, Some(p)) => {
                        let f = self.speaker_face(i);
                        self.talk_face = f.map(|f| (i, f, p));
                        f
                    }
                    _ => None,
                }
            }
            None => {
                self.talk_face = None;
                None
            }
        };
        self.talk_cam = if face.is_some() { (self.talk_cam + real_dt / 0.6).min(1.0) } else { (self.talk_cam - real_dt / 0.3).max(0.0) };
        if let Some(face) = face {
            // Crown to chin of a person, units [hypothesis: about 26 for the human head].
            const HEAD: f32 = 26.0;
            let tall = HEAD / 0.30;
            let dist = (face - self.eye).length().max(20.0);
            self.talk_fov = (2.0 * (tall * 0.5 / dist).atan()).to_degrees().clamp(10.0, 65.0);
            let aim = face - Vec3::Z * (0.5 - 0.32) * tall - self.eye;
            let (yaw_t, pitch_t) = (aim.y.atan2(aim.x), (aim.z / aim.length().max(1e-3)).clamp(-1.0, 1.0).asin());
            let k = (real_dt * 7.0).min(1.0);
            let dy = (yaw_t - self.yaw + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
            self.yaw += dy * k;
            self.pitch += (pitch_t - self.pitch) * k;
        }
        // Refresh player mobility, encumbrance, and crippled-limb penalties from NVForever.
        self.mobility_in -= real_dt;
        if self.game.running() && self.mobility_in <= 0.0 {
            self.mobility_in = 0.25;
            let mob = self.game.player_mobility();
            if mob.overencumbered && !self.was_overencumbered && self.opening_wait.is_none() {
                crate::info!("Encumbrance: over-encumbered (walk only, no jump/fast travel)");
                self.notices.push_back(("You are over-encumbered and cannot run!".to_string(), NOTICE_TIME));
            }
            self.was_overencumbered = mob.overencumbered;
            self.mobility = mob;
        }
        // Not while the weapon is still coming out or going away. L zooms ranged weapons and
        // raises a guard block when holding melee/unarmed weapons.
        let is_melee = self.gun.def.melee.is_some() || self.gun.def.id == nvv_game::weapon::FISTS_ID;
        let l_ready = self.walking && pad.buttons & SCE_CTRL_LTRIGGER != 0 && !self.pipboy.open && self.hotkey_wheel.is_none() && self.live.is_none() && self.picking.is_none() && self.vats.mode == nvv_game::vats::Mode::Off && self.combat.dead_for.is_none() && self.gun.ready() && !self.holstered;
        let want_aim = l_ready && !is_melee;
        let want_block = l_ready && is_melee && self.swing.is_none() && !self.trigger_held;
        let aim_before = self.aim;
        self.aim += ((if want_aim { 1.0 } else { 0.0 }) - self.aim) * (real_dt * 12.0).min(1.0);
        self.block += ((if want_block { 1.0 } else { 0.0 }) - self.block) * (real_dt * 12.0).min(1.0);
        // V.A.T.S.: while targets are chosen the view narrows to frame the target whole at
        // 0.6 of the view's height, easing in and out over half a second of real time
        // [NVForever docs/design/vats-classic.md §5].
        let zoom_before = self.vats_zoom;
        let choosing = self.vats.mode == nvv_game::vats::Mode::Aiming;
        self.vats_zoom = if choosing { (self.vats_zoom + real_dt / 0.5).min(1.0) } else { (self.vats_zoom - real_dt / 0.5).max(0.0) };
        if choosing {
            if let Some(goal) = self.vats_goal_fov() {
                self.vats_fov = goal;
            }
        }
        if (self.aim - aim_before).abs() > 1e-4 || self.vats_zoom > 0.0 || zoom_before > 0.0 || self.talk_cam > 0.0 || talk_before > 0.0 {
            // Down the sights the view narrows as the game's does: by the weapon's Sight FOV
            // against the default world FOV (both 4:3 horizontal, `fDefaultWorldFOV` 75),
            // applied to the Vita's own view.
            let sight = if self.gun.def.sight_fov > 0.0 { self.gun.def.sight_fov } else { 55.0 };
            let ratio = ((sight * 0.5).to_radians().tan() / (75.0f32 * 0.5).to_radians().tan()).clamp(0.2, 1.0);
            let aimed = 2.0 * ((65.0f32 * 0.5).to_radians().tan() * ratio).atan().to_degrees();
            let fov = 65.0 + (aimed - 65.0) * self.aim;
            let z = self.vats_zoom.clamp(0.0, 1.0);
            let k = z * z * z * (z * (z * 6.0 - 15.0) + 10.0);
            let fov = fov + (self.vats_fov.min(fov) - fov) * k;
            let z = self.talk_cam.clamp(0.0, 1.0);
            let k = z * z * (3.0 - 2.0 * z);
            let fov = fov + (self.talk_fov.min(fov) - fov) * k;
            self.proj = Mat4::perspective_rh_gl(fov.to_radians(), 960.0 / 544.0, 10.0, config::FOG_FAR + 2000.0);
            self.view_fov = fov;
        }
        let look = 1.0 - 0.55 * self.aim;
        // The view is the dialogue camera's while it frames the speaker.
        let look = if self.controls_off[4] || face.is_some() || self.vats.mode != nvv_game::vats::Mode::Off || self.vats_origin.is_some() { 0.0 } else { look };
        let (turn, flip) = (self.settings.look_scale(), if self.settings.invert_y { -1.0 } else { 1.0 });
        self.yaw -= stick(pad.rx) * 1.6 * dt * look * turn;
        self.pitch = (self.pitch - flip * stick(pad.ry) * 1.2 * dt * look * turn).clamp(-PITCH_LIMIT, PITCH_LIMIT);
        // Fine aiming with the gyroscope, added to the stick: only down the sights in live
        // first-person play (not in a menu, V.A.T.S., the dialogue camera, nor while the
        // weapon comes out, goes away or reloads), scaled by how far the view has narrowed.
        let gyro_on = want_aim
            && self.settings.gyro
            && self.aim > 0.5
            && !self.third_person
            && !paused
            && look > 0.0
            && !self.gun.changing()
            && !self.gun.reloading()
            && self.opening_cam.is_none();
        let (scoped, _) = self.game.is_scoped_weapon(self.gun.def.id);
        let scoped = scoped || (!self.game.running() && self.gun.def.sight_fov > 0.0 && self.gun.def.sight_fov < 30.0);
        let (gy, gp) = self.gyro.step(self.gyro_rate, gyro_on, real_dt, self.view_fov / 65.0, scoped);
        if gy != 0.0 || gp != 0.0 {
            self.yaw += gy;
            self.pitch = (self.pitch + gp).clamp(-PITCH_LIMIT, PITCH_LIMIT);
            self.gyro_turned.0 += gy;
            self.gyro_turned.1 += gp;
        }
        if gyro_on && !self.gyro_was_on {
            self.gyro_turned = (0.0, 0.0);
        } else if !gyro_on && self.gyro_was_on {
            crate::info!(
                "Gyro: down the sights it turned the view {:+.1} deg left, {:+.1} deg up (sensor {})",
                self.gyro_turned.0.to_degrees(),
                self.gyro_turned.1.to_degrees(),
                if self.gyro_rate.is_some() { "reading" } else { "silent" }
            );
        }
        self.gyro_was_on = gyro_on;
        // Crippled arm aim sway down the sights and periodic concussion pulse on crippled head.
        if want_aim && self.aim > 0.3 && !paused && look > 0.0 && (self.mobility.left_arm_crippled || self.mobility.right_arm_crippled) {
            let two_handed = self.gun.def.prefix.starts_with("2h");
            let arm_loss = if two_handed {
                0.5 * (self.mobility.left_arm_crippled as u8 + self.mobility.right_arm_crippled as u8) as f32
            } else if self.mobility.right_arm_crippled {
                1.0
            } else {
                0.0
            };
            if arm_loss > 0.0 {
                let s = arm_loss * 0.28 * real_dt;
                self.yaw += (self.seconds * 2.3).sin() * s;
                self.pitch = (self.pitch + (self.seconds * 1.7).cos() * s * 0.7).clamp(-PITCH_LIMIT, PITCH_LIMIT);
            }
        }
        if self.mobility.head_crippled && self.walking && !paused && self.live.is_none() && self.vats.mode == nvv_game::vats::Mode::Off && self.combat.dead_for.is_none() {
            self.concussion_in -= real_dt;
            if self.concussion_in <= 0.0 {
                self.concussion_in = 18.0;
                self.concussion_pulse = 1.1;
            }
        } else {
            self.concussion_pulse = 0.0;
        }
        if self.concussion_pulse > 0.0 {
            self.concussion_pulse = (self.concussion_pulse - real_dt).max(0.0);
            let k = (self.concussion_pulse * std::f32::consts::PI / 1.1).sin();
            self.yaw += (self.seconds * 11.0).sin() * 0.12 * k * real_dt;
            self.pitch = (self.pitch + (self.seconds * 9.0).cos() * 0.08 * k * real_dt).clamp(-PITCH_LIMIT, PITCH_LIMIT);
        }
        // The scope's sway: the view (and so the shots) follows the game's wobble curves,
        // as wide as the player's spread says, half as wide while not attacking (no shot
        // in the last 0.5 s); taken back off when the scope goes down [NVForever
        // weapon-scopes.md §5].
        self.since_shot += real_dt;
        if self.active_scope().is_some() && !paused {
            self.psp_in -= real_dt;
            if self.psp_in <= 0.0 {
                self.psp_in = 0.5;
                let (moving, running) = (self.speed > 20.0, self.speed > 0.7 * nvv_phys::RUN_SPEED && !self.mobility.overencumbered);
                if let Some(p) = self.game.player_psp(self.gun.def.id, moving, running, self.sneaking, !self.body.on_ground) {
                    if self.scope_sway.is_none() {
                        crate::info!("scope sway: PSp {p:.3}, radius {:.2} deg", p * 5.955 * 0.5);
                    }
                    self.psp = p;
                }
            }
            let (t, was_up, was_side) = self.scope_sway.unwrap_or((0.0, 0.0, 0.0));
            let t = t + real_dt;
            let (up, side) = nvv_game::scope::sway(t, self.psp, self.since_shot < 0.5);
            self.pitch = (self.pitch + (up - was_up).to_radians()).clamp(-PITCH_LIMIT, PITCH_LIMIT);
            self.yaw += (side - was_side).to_radians();
            self.scope_sway = Some((t, up, side));
        } else if let Some((_, up, side)) = self.scope_sway.take() {
            self.pitch = (self.pitch - up.to_radians()).clamp(-PITCH_LIMIT, PITCH_LIMIT);
            self.yaw -= side.to_radians();
            self.psp_in = 0.0;
        }
        // A blast's shake: a quick jitter of the view, stronger for a nearer and bigger
        // blast, dying away in about half a second, taken back off as it goes [design].
        let (amp, t, was_up, was_side) = self.blast_shake;
        if amp > 0.0 || was_up != 0.0 || was_side != 0.0 {
            let amp = if paused { amp } else { amp * (-6.0 * real_dt).exp() };
            let t = t + real_dt;
            let live = amp > 0.0005;
            let (up, side) = if live { (amp * (t * 41.0).sin(), amp * 0.7 * (t * 33.0 + 1.3).sin()) } else { (0.0, 0.0) };
            self.pitch = (self.pitch + up - was_up).clamp(-PITCH_LIMIT, PITCH_LIMIT);
            self.yaw += side - was_side;
            self.blast_shake = if live { (amp, t, up, side) } else { (0.0, 0.0, 0.0, 0.0) };
        }
        let forward = Vec3::new(self.yaw.cos(), self.yaw.sin(), 0.0);
        let right = Vec3::new(forward.y, -forward.x, 0.0);
        // SELECT, as the PlayStation 3 release's: a tap opens the Wait menu; held half a
        // second it changes the view (first or third person: the Vita has no R3 to click).
        // (The 2.5 s hold that changed to flying, for testing, is gone: the owner's wish,
        // 2026-12-02; a long hold left the player flying, where the Wait menu does not open.)
        let select_down = pad.buttons & SCE_CTRL_SELECT != 0 && !paused;
        match (self.select_held, select_down) {
            (None, true) => self.select_held = Some(0.0),
            (Some(t), true) => {
                let t2 = t + real_dt;
                if t < 0.5 && t2 >= 0.5 && self.walking && !self.pipboy.open && !self.controls_off[3] {
                    self.third_person = !self.third_person;
                    crate::info!("View: {} (SELECT held)", if self.third_person { "third person" } else { "first person" });
                }
                self.select_held = Some(t2);
            }
            (Some(t), false) => {
                self.select_held = None;
                if t < 0.5 && self.walking && self.talk.is_none() && self.live.is_none() && self.combat.dead_for.is_none() {
                    self.wait_asked = true;
                }
            }
            (None, false) => {}
        }
        // A DualShock's R3 changes the view at once, as the consoles' click of the stick.
        if self.ds4_pressed & crate::input::DS4_R3 != 0 && !paused && self.walking && !self.pipboy.open && !self.controls_off[3] {
            self.third_person = !self.third_person;
            crate::info!("View: {} (R3)", if self.third_person { "third person" } else { "first person" });
        }
        let dead = self.combat.dead_for.is_some();
        let t = crate::now_us();
        let talking = self.converse(pressed, touch);
        let t = slow_step("conversation", t);
        self.talk_voice(dt);
        slow_step("voice", t);
        if self.walking {
            // Seated, or lying in Doc Mitchell's bed in the opening: held there, the view at
            // the posture's height.
            let posture = self.posture(dt);
            self.stick_move = (-stick(pad.ly), stick(pad.lx));
            // Holding something heavy, the player walks [NVForever grab.md §3].
            let carry = if self.holding.as_ref().is_some_and(|h| h.heavy) { 0.5 } else { 1.0 };
            let want = (forward * -stick(pad.ly) + right * stick(pad.lx)).truncate() * (1.0 - 0.5 * self.aim) * carry;
            let manual = !dead && !talking && !paused && !self.controls_off[0] && posture.is_none()
                && self.vats.mode == nvv_game::vats::Mode::Off;
            let want = if manual { want } else { glam::Vec2::ZERO };
            // DOWN, or a DualShock's L3 (the consoles' click of the left stick).
            let sneak_asked = pressed & SCE_CTRL_DOWN != 0 || self.ds4_pressed & crate::input::DS4_L3 != 0;
            if sneak_asked && manual && !self.body.swimming && !self.controls_off[6] {
                self.sneaking = !self.sneaking;
                crate::info!("Sneak: {}", if self.sneaking { "crouched" } else { "standing" });
            }
            self.combat.sneaking = self.sneaking;
            // Crouched, backwards, drawn weapon, armor class, crippled legs, and encumbrance speeds.
            let pace = if self.sneaking { nvv_phys::SNEAK_FRACTION } else { 1.0 };
            let (fwd, side) = (-stick(pad.ly), stick(pad.lx));
            let back = (-fwd).max(0.0) / (fwd * fwd + side * side).sqrt().max(1e-3);
            let drawn_mult = if self.holstered || self.gun.def.id == nvv_game::weapon::FISTS_ID {
                1.0
            } else if self.gun.def.prefix.starts_with("2h") {
                0.88
            } else {
                0.94
            };
            let enc_mult = if self.mobility.overencumbered { 0.42 } else { 1.0 };
            let block_mult = 1.0 - 0.45 * self.block;
            let pace = pace
                * (1.0 - (1.0 - nvv_phys::BACK_FRACTION) * back.min(1.0))
                * self.mobility.move_mult
                * drawn_mult
                * enc_mult
                * block_mult;
            // For detection: moving with the stick held, running when pushed far (never running when over-encumbered).
            self.move_sense = (want.length() > 0.15, want.length() > 0.75 && !self.mobility.overencumbered);
            // CHOICE: a smaller player (@VA05) moves slower in step with its size.
            let want = if want.length() > 1.0 { want.normalize() } else { want } * nvv_phys::RUN_SPEED * pace * self.body.scale;
            let want = self.vats_walk.unwrap_or(want);
            self.note("player", t_mid);
            let t_walk = crate::now_us();
            self.collision.update(self.body.pos, &spawn_job);
            if self.land_on_ground {
                if let Some(g) = self.scene.height_at(self.body.pos.x, self.body.pos.y) {
                    self.body.pos.z = g + 40.0;
                    self.land_on_ground = false;
                }
            }
            // The loose objects near the feet (barrels, crates): the bigger ones stand in the
            // way, as the original's Havok objects do for its character.
            let mut solids = std::mem::take(&mut self.loose_solids);
            let mut walls = std::mem::take(&mut self.loose_walls);
            {
                let phys = &self.loose_phys;
                let held = self.holding.as_ref().and_then(|h| self.loose.objs.get(h.k)).map(|o| o.form_id);
                self.loose.solids_near(&self.loose_near, self.body.pos, &|o| phys.pose(o.form_id).unwrap_or_else(|| o.pose()), held, &mut solids);
                walls.clear();
                for b in solids.iter().filter(|b| b.solid) {
                    nvv_phys::box_triangles(b.centre, b.axes, &mut walls);
                }
            }
            // The doors that open in place and the other objects that move: their collision
            // as they stand now.
            if let Some(a) = self.actors.as_ref() {
                self.objects.walls(&mut a.borrow_mut(), self.body.pos, &mut walls);
            }
            let scene = &self.scene;
            let before = self.body.pos;
            let was_on_ground = self.body.on_ground;
            let was_swimming = self.body.swimming;
            let mut jump = pressed & SCE_CTRL_TRIANGLE != 0 && manual;
            if jump && self.mobility.overencumbered && !self.body.swimming {
                jump = false;
                self.toast = Some(("You are over-encumbered and cannot jump.".to_string(), 2.0));
            }
            // Held where it stands until the collision around it is read (an interior's
            // comes on a worker after the door: falling meanwhile went through its floor
            // into the void, 2026-11-28); inside, the Mojave's land is no ground.
            let inside = self.inside.is_some();
            let water = self.water.as_ref().filter(|_| !inside && self.world == main_world());
            let mut surface = None;
            // (Not for ever: 8 s after the door it walks whatever came in.)
            let ready = !self.still_room && ((self.collision.ready(self.body.pos) && self.inside.as_ref().is_none_or(|i| i.3)) || self.inside.as_ref().is_some_and(|i| i.2.elapsed().as_secs_f32() > 8.0));
            if ready && posture.is_none() {
                let swim = if manual {
                    let direction = forward * (fwd * self.pitch.cos()) + right * side + Vec3::Z * (fwd * self.pitch.sin());
                    nvv_phys::SwimInput {
                        velocity: direction.clamp_length_max(1.0) * nvv_phys::SWIM_SPEED,
                        ascend: pad.buttons & SCE_CTRL_TRIANGLE != 0,
                    }
                } else {
                    nvv_phys::SwimInput::default()
                };
                let move_dt = if self.vats_walk.is_some() && dt > 0.0 { real_dt } else { dt / self.turbo };
                let step = self.body.step_with_water(&mut self.collision, &walls, &|x, y| if inside { None } else { scene.height_at(x, y) },
                    &|x, y| water.and_then(|w| w.surface_at(x, y)), want, jump, swim, move_dt);
                // Pushed into a wall and put back (`nvv_phys::StepInfo::walled`): what was
                // pushing, for the log (the loose boxes about it and the moving objects' walls).
                if let Some((from, to)) = step.walled {
                    let near: Vec<String> = solids
                        .iter()
                        .filter(|b| b.solid && b.centre.distance(from) < 150.0)
                        .map(|b| format!("{} ({:.0} kg, {:.0} away)", self.loose.name(b.k), b.mass, b.centre.distance(from)))
                        .collect();
                    crate::info!(
                        "Walk: pushed into a wall at ({:.0}, {:.0}, {:.0}) from ({:.0}, {:.0}, {:.0}), put back; wanted ({:.0}, {:.0}); loose boxes near: {}; {} moving-object triangles",
                        to.x, to.y, to.z, from.x, from.y, from.z, want.x, want.y,
                        if near.is_empty() { "none".to_string() } else { near.join(", ") },
                        walls.len()
                    );
                }
                surface = water.and_then(|w| w.surface_at(self.body.pos.x, self.body.pos.y));
                self.loose_push(&solids, want);
                self.ragdoll_push(want);
            } else {
                self.body.vel = Vec3::ZERO;
            }
            self.loose_solids = solids;
            self.loose_walls = walls;
            // A guard: fallen far below where the player came in (through a gap in an
            // interior's collision), back to the door.
            let here = self.here();
            if ready && self.body.on_ground && !self.body.swimming && self.ground_marks[0].is_none_or(|m| m.0 != here || self.seconds - m.2 >= 1.0) {
                self.ground_marks = [Some((here, self.body.pos, self.seconds)), self.ground_marks[0].filter(|m| m.0 == here)];
            }
            let door = self.entry_point.filter(|e| e.0 == here).map(|e| (e.1, "where the player came in"));
            let stood = self.ground_marks[1].or(self.ground_marks[0]).filter(|m| m.0 == here).map(|m| (m.1, "where the player last stood"));
            if let Some((at, what)) = door.or(stood) {
                let lowest = door.map_or(at.z, |d| d.0.z).min(stood.map_or(at.z, |s| s.0.z));
                if inside && self.body.pos.z < lowest - 2000.0 {
                    let from = self.body.pos;
                    let mark = self.ground_marks[0].map(|m| m.1);
                    crate::warn!("Fell out of the interior at ({:.0}, {:.0}, {:.0}) (last on ground at {mark:?}); back to {what} ({:.0}, {:.0}, {:.0})", from.x, from.y, from.z, at.x, at.y, at.z);
                    self.body = nvv_phys::Character::new(at + Vec3::new(0.0, 0.0, 4.0));
                    self.ground_marks = [None, None];
                }
            }
            let moved = (self.body.pos - before).truncate().length();
            let movement_dt = if self.vats_walk.is_some() && dt > 0.0 { real_dt } else { dt };
            self.speed = moved / movement_dt.max(0.001);
            if self.body.swimming && !was_swimming {
                self.sneaking = false;
                self.combat.sneaking = false;
                self.crouch = 0.0;
                self.aim = 0.0;
                crate::info!("Swimming: entered water");
            } else if was_swimming && !self.body.swimming {
                crate::info!("Swimming: left water");
            }
            // The water the player is in, for its rads: swimming, or the feet under its
            // surface (wading) [NVForever radiation.md §3].
            let contact = surface.filter(|h| self.body.swimming || self.body.pos.z < *h).and_then(|_| {
                self.water.as_ref().filter(|_| !inside).and_then(|w| w.type_name_at(self.body.pos.x, self.body.pos.y)).map(|n| (n.to_string(), self.body.swimming))
            });
            if contact != self.water_contact {
                match &contact {
                    Some((n, sw)) => crate::info!("radiation: the player is {} in water {n}", if *sw { "swimming" } else { "wading" }),
                    None => crate::info!("radiation: the player is out of the water"),
                }
                self.game.set_player_water(contact.as_ref().map(|(n, sw)| (n.as_str(), *sw)));
                self.water_contact = contact;
            }
            if ready && posture.is_none() && !dead && movement_dt > 0.0 {
                let velocity = (self.body.pos - before).truncate() / movement_dt;
                self.body_legs = self.body_motion.step(
                    [velocity.dot(forward.truncate()), velocity.dot(right.truncate())],
                    self.body.on_ground, self.body.swimming, self.sneaking, nvv_phys::RUN_SPEED * 0.7, movement_dt,
                );
            }
            // Crouched, the view 40 units lower [design], eased.
            let goal = if self.sneaking { 40.0 } else { 0.0 };
            self.crouch += (goal - self.crouch) * (dt * 8.0).min(1.0);
            self.eye = self.body.eye() - Vec3::Z * self.crouch;
            if let Some((eye, dir)) = posture {
                self.eye = eye;
                // The opening's animated camera holds the view ("turn off the animated cam so
                // the player can look around", VCG01 stage 50); a seat leaves it free.
                if let Some(d) = dir {
                    self.yaw = d.y.atan2(d.x);
                    self.pitch = d.z.clamp(-1.0, 1.0).asin().clamp(-PITCH_LIMIT, PITCH_LIMIT);
                }
            }
            self.note("walk", t_walk);
            if ready && posture.is_none() && !dead && !talking && dt > 0.0 {
                self.step_breath(surface.is_some_and(|z| self.eye.z < z), dt);
            }
            let jumped = jump && was_on_ground && !self.body.on_ground;
            if let Some(kind) = self.footsteps.update(if want.length() > 1.0 && !self.body.swimming { moved } else { 0.0 }, self.body.on_ground && !self.body.swimming, jumped && !self.body.swimming, self.speed, dt) {
                let interior = self.inside.is_some();
                let landscape = !interior && self.scene.height_at(self.body.pos.x, self.body.pos.y).is_some_and(|g| self.body.pos.z - g < 6.0);
                self.sound.footstep(nvv_game::footsteps::material(interior, landscape), kind);
            }
        } else {
            let speed = 900.0 * dt;
            self.eye += forward * (-stick(pad.ly) * speed) + right * (stick(pad.lx) * speed);
            if pad.buttons & SCE_CTRL_RTRIGGER != 0 {
                self.eye.z += speed;
            }
            if pad.buttons & SCE_CTRL_LTRIGGER != 0 {
                self.eye.z -= speed;
            }
        }
        let pressed = if talking { 0 } else { pressed };
        self.find_npc();
        self.find_corpse();
        self.find_loose();
        let cross_now = pressed & SCE_CTRL_CROSS != 0;
        if cross_now {
            self.cross_buffer.press(());
        }
        // A press with nothing in reach waits a tenth of a second for something to come
        // into reach (a frame or two of turning onto it).
        let item = self.item.filter(|&k| self.loose.objs[k].item && self.holding.is_none());
        let in_reach = self.npc.is_some() || self.corpse.is_some() || self.chest.is_some() || item.is_some();
        let buffered = self.cross_buffer.take_if(real_dt, |_| in_reach).is_some();
        let mut cross = cross_now || buffered || self.act_default.is_some();
        if cross {
            cross = self.activate_gate(item.is_some());
        }
        if let (None, Some(k), true) = (self.npc, item, cross) {
            self.take_loose(k);
        } else if let (None, Some(i), true) = (self.npc, self.corpse, cross) {
            self.search(i);
        } else if let (None, None, Some(k), true, true) = (self.npc, self.corpse, self.chest, cross, self.game.running()) {
            // The game's lock (NVForever's rules: the Lockpick skill, its bobby pins, a
            // key the player carries opens it at once).
            let c = self.loot.containers[k].clone();
            match self.game.lock_opening(c.id) {
                Ok(Some((level, pins))) => {
                    self.start_lockpick(Pick::Container(k), level, pins);
                }
                Ok(None) => self.open_loot(c.id, &c.name),
                Err(why) => {
                    crate::info!("Lockpick: {}: {why}", c.name);
                    self.toast = Some((why, 2.5));
                }
            }
        } else if let (None, None, Some(k), true, Some(level)) = (self.npc, self.corpse, self.chest, cross, self.chest.and_then(|k| self.loot.containers[k].lock)) {
            // Locked: picked with the Lockpick skill at the lock's level or more.
            let skill = self.xp_rules.skills.iter().find(|s| s.0 == "Lockpick").map_or(0, |s| s.1);
            let name = fnv_game::lockpick::Level::of(level).name();
            if (skill as u8) < level {
                self.toast = Some((format!("{name} lock: Lockpick {level} needed ({skill})"), 2.5));
            } else if self.items.pins == 0 {
                self.toast = Some(("No bobby pins".to_string(), 2.0));
            } else {
                self.start_lockpick(Pick::Container(k), level, self.items.pins as i32);
            }
        } else if let (None, None, Some(k), true) = (self.npc, self.corpse, self.chest, cross) {
            let c = self.loot.containers[k].clone();
            let got = self.loot.take(c.id, &self.gun.def.ammo, &mut self.gun.reserve, &mut self.items);
            let msg = nvv_game::loot::Loot::describe(&got);
            crate::info!("Searched {}: {msg}", c.name);
            self.toast = Some((msg, 2.5));
        }
        if pressed & SCE_CTRL_RIGHT != 0 {
            self.use_stimpak();
        }
        if pressed & SCE_CTRL_LEFT != 0 && self.walking && !self.pipboy.open && self.live.is_none() {
            self.ammo_swap();
        }
        let heal = if self.game.running() { 0.0 } else { self.healing.step(dt) };
        if heal > 0.0 && self.combat.dead_for.is_none() {
            self.combat.health = (self.combat.health + heal).min(self.combat.max_health);
        }
        self.check_doors(self.npc.is_none() && self.corpse.is_none() && self.chest.is_none() && item.is_none() && cross);
        if let (Some(i), true) = (self.npc, cross) {
            self.start_talk(i);
        }
        // The debug jump between map markers: only while flying (on foot there is fast travel,
        // and CIRCLE closes the Pip-Boy).
        if pressed & SCE_CTRL_CIRCLE != 0 && self.inside.is_none() && !self.walking {
            self.place = (self.place + 1) % self.places.len();
            let (name, x, y) = self.places[self.place].clone();
            self.eye = Vec3::new(x, y, 9000.0);
            self.pitch = -0.15;
            self.body = nvv_phys::Character::new(Vec3::new(x, y, 9000.0));
            self.land_on_ground = true;
            crate::info!("Jump {}/{}: {name} ({x:.0}, {y:.0}); cells stream in around it", self.place + 1, self.places.len());
            self.toast = Some((name, 2.5));
        }
        self.seconds += dt;
        if self.inside.is_none() && !self.walking {
            if let Some(g) = self.scene.height_at(self.eye.x, self.eye.y) {
                self.eye.z = self.eye.z.max(g + 60.0);
            }
        }
        let dir = Vec3::new(self.yaw.cos() * self.pitch.cos(), self.yaw.sin() * self.pitch.cos(), self.pitch.sin());
        let third = self.third_person && self.walking && self.player_body.is_some() && self.vats.mode == nvv_game::vats::Mode::Off;
        let eye = if self.walking && self.opening_cam.is_none() && self.seated.is_none() {
            self.eye + self.body.draw_offset()
        } else {
            self.eye
        };
        // V.A.T.S.'s shots going off: seen from beside and behind the player, toward the
        // target, as the game's camera does.
        let target_at = self.vats.target.filter(|_| self.vats.mode == nvv_game::vats::Mode::Firing).and_then(|i| {
            let a = self.actors.as_ref()?.borrow();
            Some(a.bounds(i).map_or(a.states[i].pos + Vec3::Z * 60.0, |b| b.0))
        });
        // The playback's cinematic camera [NVForever vats-classic.md §8, "where an attack's
        // camera stands"]: each attack starts on the next of three angles, held at least
        // 1.2 s (behind the shooter's shoulder with both in the frame; the target alone,
        // the camera circling it slowly; first person), on the side with more room and in
        // front of walls, slowly pushing in through the shot.
        let shot = match target_at.filter(|_| self.player_body.is_some()) {
            Some(t) => {
                let fired = self.vats.fired;
                let cam = self.vats_cam.get_or_insert(VatsCam { angle: 0, since: 0.0, fired, side: 0.0 });
                if fired != cam.fired {
                    cam.fired = fired;
                    if cam.since > 1.2 {
                        cam.angle = (cam.angle + 1) % 3;
                        cam.since = 0.0;
                        cam.side = 0.0;
                    }
                }
                cam.since += real_dt;
                Some((t, *cam))
            }
            None => {
                self.vats_cam = None;
                None
            }
        };
        self.cine = shot.is_some_and(|(_, c)| c.angle != 2);
        let shot = match shot {
            Some((t, mut c)) if c.side == 0.0 => {
                // The side with more room, chosen once a stay.
                let flat = Vec3::new(t.x - eye.x, t.y - eye.y, 0.0).normalize_or(Vec3::X);
                let across = Vec3::new(flat.y, -flat.x, 0.0);
                let room = |w: &mut Self, s: f32| match c.angle {
                    0 => w.camera_clearance(eye, eye - flat * 120.0 + across * s * 55.0),
                    _ => w.camera_clearance(t, t - flat * 150.0 + across * s * 170.0),
                };
                c.side = if room(self, 1.0) >= room(self, -1.0) { 1.0 } else { -1.0 };
                if let Some(v) = self.vats_cam.as_mut() {
                    v.side = c.side;
                }
                Some((t, c))
            }
            s => s,
        };
        let (cam, view_dir) = match shot {
            Some((t, c)) if c.angle == 0 => {
                // Over the shoulder, both in the frame.
                let flat = Vec3::new(t.x - eye.x, t.y - eye.y, 0.0).normalize_or(Vec3::X);
                let across = Vec3::new(flat.y, -flat.x, 0.0);
                let push = (c.since / 2.5).min(1.0);
                let want = eye - flat * (125.0 - 35.0 * push) + across * c.side * 55.0 + Vec3::Z * 12.0;
                let cam = eye.lerp(want, self.camera_clearance(eye, want));
                (cam, (t - cam).normalize_or_zero())
            }
            Some((t, c)) if c.angle == 1 => {
                // The target alone, from its side toward the player, circling slowly.
                let back = Vec3::new(eye.x - t.x, eye.y - t.y, 0.0).normalize_or(Vec3::X);
                let across = back.cross(Vec3::Z);
                let a = c.side * (0.75 + 0.10 * c.since);
                let reach = 230.0 - 50.0 * (c.since / 2.5).min(1.0);
                let want = t + (back * a.cos() + across * a.sin()) * reach + Vec3::Z * 25.0;
                let cam = t.lerp(want, self.camera_clearance(t, want).max(0.35));
                (cam, (t - cam).normalize_or_zero())
            }
            Some((t, _)) => (eye, (t - eye).normalize_or(dir)),
            _ if dead && self.player_rag => self.death_view(eye, real_dt),
            _ if third => {
                // Its rays (the boom and a 960-unit sight line) gather collision every frame:
                // measured so the log shows what the third-person view costs on the Vita.
                let t_cam = crate::now_us();
                let view = self.third_person_view(eye, dir, real_dt);
                self.note("third-person camera", t_cam);
                view
            }
            _ => {
                self.camera_boom = 1.0;
                (eye, dir)
            }
        };
        let viewproj = self.proj * Mat4::look_at_rh(cam, cam + view_dir, Vec3::Z);
        self.last_viewproj = viewproj;
        // Loose objects: a finger on one holds it (not in a menu, V.A.T.S., a
        // conversation, nor with "using things" turned off by a script); R throws it.
        let loose_live = self.walking && !talking && !paused && !dead && self.vats.mode == nvv_game::vats::Mode::Off && !self.controls_off[5] && self.opening_cam.is_none();
        let loose_busy = self.loose_frame(dir, if paused { 0.0 } else { real_dt }, loose_live, pressed & SCE_CTRL_RTRIGGER != 0);
        // Ready Item (SQUARE, the PlayStation 3 release's reload button): with the weapon
        // away a press draws it; out, a tap reloads and a hold of 0.4 s puts it away
        // (`nvv_game::controls`); the trigger draws a weapon put away. A reload asked for
        // while the weapon cannot reload yet (still coming out, mid-shot) waits 0.1 s.
        use nvv_game::controls::Ready;
        let live = self.walking && !talking && !paused && !dead && !self.controls_off[2];
        if live {
            match self.ready_button.update(pad.buttons & SCE_CTRL_SQUARE != 0, !self.holstered, real_dt) {
                Some(Ready::Draw) => {
                    self.holstered = false;
                    self.game.set_player_weapon_out(true);
                    crate::info!("Weapon drawn (SQUARE)");
                }
                Some(Ready::Holster) => {
                    self.holstered = true;
                    self.reload_buffer.clear();
                    self.game.set_player_weapon_out(false);
                    crate::info!("Weapon put away (SQUARE held)");
                }
                Some(Ready::Reload) => self.reload_buffer.press(()),
                None => {}
            }
        } else {
            self.ready_button.cancel();
            self.reload_buffer.clear();
        }
        let can_reload = self.gun.ready()
            && !self.gun.reloading()
            && !self.holstered
            && !self.gun.broken
            && self.gun.regen_rate <= 0.0
            && self.gun.ammo_use > 0;
        let reload = self.reload_buffer.take_if(real_dt, |_| can_reload).is_some();
        let t = crate::now_us();
        // Raw trigger state goes to `Gun::update`, which enforces semi-auto rising edges,
        // automatic hold fire, rotary spin-up, and round-by-round reload interruption.
        let vats_active = self.vats.mode != nvv_game::vats::Mode::Off;
        let r_down = pad.buttons & SCE_CTRL_RTRIGGER != 0 && !self.r_blocked;
        let mut pull = r_down && !loose_busy && !vats_active && !restoring_sim;
        self.trigger_held = r_down && !loose_busy && !self.holstered && !vats_active;
        if self.holstered && pressed & SCE_CTRL_RTRIGGER != 0 && !self.r_blocked && self.walking && !talking && !loose_busy && !vats_active && !restoring_sim {
            self.holstered = false;
            self.game.set_player_weapon_out(true);
            crate::info!("Weapon drawn (R)");
            pull = false;
        }
        // The draw cycle's clips are this weapon's (lengths, Attach and Detach keys).
        self.sync_draw_clips();
        let armed = self.walking && !self.body.swimming && !talking && self.talk.is_none() && !self.holstered && !self.controls_off[2];
        self.fight(dir, armed, pull, reload && !vats_active && !restoring_sim, dt);
        self.note("fight", t);
        self.ragdoll_frame(dir, dt);
        let t_gore = crate::now_us();
        self.gore_frame(dt);
        self.note("gore", t_gore);
        let t = crate::now_us();
        self.autosave(dt);
        self.note("save", t);
        let t_music = crate::now_us();
        // Scripts' music (PlayMusic: the Goodsprings stinger, 1NoMusic).
        for id in self.game.take_music() {
            if let Some(m) = self.music.as_mut() {
                let l = m.play_script(id, &spawn_job);
                crate::info!("Music: a script's {l}");
            }
        }
        let place = self.here();
        if let Some(m) = self.music.as_mut() {
            m.radio_on = self.radio.on();
            let fighting = self.combat.engaged > 0 && self.combat.dead_for.is_none();
            if let Some(l) = m.update(place, self.eye, self.hour, fighting, real_dt, &spawn_job) {
                crate::info!("{l}");
            }
        }
        if self.game.running() {
            self.pipboy_script_radio();
        }
        let outside = self.inside.is_none();
        let rpos = self.radio_pos();
        // With the game running each station's next line is the game's pick as the last one
        // ends: the news follows the story (2026-12-02).
        let running = self.game.running();
        let game = &mut self.game;
        let mut next = |station: u32, after: Option<u32>| {
            let (info, song, said) = game.radio_live_next(station, after)?;
            Some(nvv_game::radio::LiveLine { info, song, parts: said.into_iter().map(|s| (s.voice, s.seconds, 1.0)).collect() })
        };
        let next: Option<nvv_game::radio::NextLine> = if running { Some(&mut next) } else { None };
        let was_tuned = self.radio.tuned;
        if let Some(l) = self.radio.update(real_dt, rpos, outside, &spawn_job, next) {
            crate::info!("{l}");
        }
        if self.radio.tuned != was_tuned {
            // Lost out of range: the game's Pip-Boy radio goes off too.
            self.game.pipboy_tuned(None);
        }
        self.note("music", t_music);
        let t_sky = crate::now_us();
        // TRIANGLE runs the clock while flying (on foot it opens the Pip-Boy).
        let rate = if !self.walking && pad.buttons & SCE_CTRL_TRIANGLE != 0 { config::FAST_HOURS_PER_SECOND } else { config::TIMESCALE / 3600.0 };
        self.discover(dt);
        // The game's clock and New Vitas's are one: a script that set GameHour (the
        // opening's 23:00, VCG00 stage 0; 8:00 as Doc Mitchell says goodbye, VCG01 stage
        // 200) moves the sky's; New Vitas's passing day is written back, so the scripts and
        // the people's schedules read the time of day (the game layer kept noon).
        if let Some(h) = self.game.game_hour() {
            // The first time, the game's own (a new game's opening sets it before New Vitas
            // writes; a save brings its own).
            if self.hour_written.is_none_or(|w| (h - w).abs() > 0.01) {
                crate::info!("Clock: the game's hour is {h:.2} (New Vitas had {:.2})", self.hour);
                self.hour = h.rem_euclid(24.0);
            }
        }
        self.hour = (self.hour + rate * dt).rem_euclid(24.0);
        if self.game.running() {
            self.game.set_game_hour(self.hour);
            self.hour_written = Some(self.hour);
        }
        // The image space modifiers on screen (the scripts', the player's hit).
        {
            let active = self.game.active_imods();
            for (id, _) in &active {
                if !self.imods_seen.contains(id) {
                    crate::info!("Image space modifier on: {}", self.imads.name(*id));
                }
            }
            self.imods_seen = active.iter().map(|a| a.0).collect();
            let mut e = self.imads.effect(&active);
            // A night-vision scope up in an interior or at night: the game's NightScopeISFX
            // held at its first keys (brightness, the green tint, a little blur) while it
            // is up [NVForever weapon-scopes.md §4].
            let night_scope = self.active_scope() == Some(true) && (self.inside.is_some() || !(5.5..19.5).contains(&self.hour));
            if night_scope != self.night_scope_on {
                crate::info!("scope: night vision NightScopeISFX {}", if night_scope { "on" } else { "off" });
                self.night_scope_on = night_scope;
            }
            if night_scope {
                if let Some(n) = self.imads.effect_of(NIGHT_SCOPE_ISFX, 0.0) {
                    e.add(&n);
                }
            }
            // The Display page's Brightness, on top of the scripts' modifiers.
            e.brightness *= self.settings.brightness_scale();
            // The blood on the screen: read at the first frame, the scripts' calls, its age.
            if self.blood.is_none() {
                self.blood = Some(crate::imods::ScreenBlood::load(&mut self.renderer, Path::new(config::cooked_dir())));
            }
            let (calls, clears) = self.game.take_splatter();
            if let Some(b) = self.blood.as_mut() {
                if clears != self.blood_clears {
                    b.clear();
                    self.blood_clears = clears;
                }
                for (count, duration, size, opacity) in calls {
                    b.add(count, duration, size, opacity);
                }
                b.update(real_dt);
            }
            self.imod_fade = e.fade;
            if self.concussion_pulse > 0.0 {
                let a = 0.22 * (self.concussion_pulse * std::f32::consts::PI / 1.1).sin();
                if self.imod_fade[3] < a {
                    self.imod_fade = [0.28, 0.18, 0.04, a];
                }
            }
            // Dead: the picture goes black over the last 1.5 s before the reload.
            if let Some(t) = self.death_clock {
                let a = ((t - (self.death_shot.reload - 1.5)) / 1.5).clamp(0.0, 1.0);
                if a > self.imod_fade[3] {
                    self.imod_fade = [0.0, 0.0, 0.0, a];
                }
            }
            self.imod_grade = (!e.is_none()).then(|| e.affine());
            if let Some(ui) = self.ui.as_mut() {
                ui.screen_effect(nvv_render::ui::ScreenFx { blur: e.blur, double: e.double, time: self.played });
            }
            // The films the scripts ask for (PlayBink): of the masters' four only the intro
            // is shipped (NVForever bink-films.md); shown from New it is not shown twice.
            for f in self.game.take_films() {
                if f.ends_with("fnvintro.bik") && !self.intro_shown && crate::intro::Intro::available(Path::new(config::cooked_dir())) {
                    crate::info!("Film: {f} (a script's PlayBink)");
                    self.play_intro();
                } else {
                    crate::info!("Film: {f} passed over ({})", if f.ends_with("fnvintro.bik") { "already shown" } else { "not in the install" });
                }
            }
        }
        // The weather: the climate's or the region's list, a script's weather, the change
        // under way (outside; inside it waits, but scripts' requests are taken).
        let (request, release) = self.game.take_weather();
        let mojave_at = self.mojave_pos();
        let mojave_family = self.family() == main_world();
        if let (Some(ws), Some(sky)) = (self.weather_sys.as_mut(), self.sky.as_ref()) {
            if self.inside.is_none() || request.is_some() || release {
                let hour = self.hour;
                let game = &self.game;
                // A gate the game does not give (no game yet): VNight's hours [observed by
                // NVForever: NightQuestScript sets it from 21:00 to 4:18].
                let global = |id: u32| game.global_value(id).or_else(|| Some(if (4.3..21.0).contains(&hour.rem_euclid(24.0)) { 0.0 } else { 1.0 }));
                let trans = |id: u32| sky.data.index_of(id).map(|i| sky.data.weathers[i].transition).filter(|t| *t > 0.0).unwrap_or(30.0);
                let at = if mojave_family { mojave_at } else { Vec3::new(1.0e9, 1.0e9, 0.0) };
                let before = ws.current;
                if let Some(l) = ws.update(at.x, at.y, &sky.data.climate, &global, request, release, &trans, real_dt) {
                    let name = sky.data.index_of(ws.current).map_or("?".to_string(), |i| sky.data.weathers[i].name.clone());
                    crate::info!("Weather: {name} ({l})");
                }
                if ws.current != before && ws.current != 0 {
                    let w = ws.current;
                    self.game.report_weather(w);
                }
            }
        }
        let sky_frame = self.sky.as_ref().and_then(|s| {
            let chosen = self.weather_sys.as_ref().and_then(|ws| Some((s.data.index_of(ws.current)?, ws.previous.and_then(|p| Some((s.data.index_of(p)?, ws.fade))))));
            match chosen {
                Some((i, prev)) => Some(s.frame_of(self.hour, &self.light, i, prev)),
                None => s.frame(self.hour, &self.light),
            }
        });
        // The weather's rain and lightning (only a Rainy weather of the game's rains).
        if let Some(ws) = self.weather_sys.as_ref() {
            let (cur, prev, fade) = (ws.current, ws.previous, ws.fade);
            let outdoors = self.inside.is_none();
            let (thunder, line) = self.weather_fx.frame(cur, prev, fade, outdoors, real_dt);
            if let Some(l) = line {
                crate::info!("{l}");
            }
            let (ear, fwd) = self.view_ray();
            for s in thunder {
                self.sound.scripted(s, None, ear, fwd);
            }
        }
        if let (Some(sky), Some(f)) = (&self.sky, &sky_frame) {
            if self.weather != Some(f.weather) {
                crate::info!("Sky: {} at {:02}:{:02}", sky.weather_name(f), self.hour as u32, (self.hour.fract() * 60.0) as u32);
                self.weather = Some(f.weather);
            }
        }
        // The hand-made green only without the game's NightScopeISFX (applied with the modifiers).
        let nv_scope = self.active_scope() == Some(true) && self.imads.effect_of(NIGHT_SCOPE_ISFX, 0.0).is_none();
        if let Some((cell, w, since, logged)) = &mut self.inside {
            w.update(&mut self.renderer, self.eye, &spawn_job);
            if !*logged && w.settled(self.eye) {
                *logged = true;
                let s = &w.stats;
                let name = self.interiors.as_ref().and_then(|d| d.interior(*cell)).map_or(String::new(), |i| i.name.clone());
                crate::info!(
                    "Entered {name}: in {:.0} ms ({:.1} MiB read on a worker in {:.0} ms, {} batches, {}k tris, {:.1} MiB on the GPU)",
                    since.elapsed().as_secs_f32() * 1000.0,
                    s.totals.file_bytes as f32 / MIB as f32,
                    s.read_ms_max,
                    s.totals.batches,
                    s.totals.triangles / 1000,
                    s.resident_gpu_bytes as f32 / MIB as f32
                );
            }
            if let Some(i) = self.interiors.as_ref().and_then(|d| d.interior(*cell)) {
                let imod = self.imod_grade;
                let graded = |mut l: nvv_render::Lighting| {
                    if let Some(g) = imod {
                        l.grade = crate::imods::compose(&g, &l.grade);
                    }
                    if nv_scope {
                        l.grade = crate::imods::compose(&NIGHT_VISION_GRADE, &l.grade);
                    }
                    l
                };
                // The light at the player for detection: the cell's ambient, its lamps
                // (1 - (d/r)^2 of their brightest channel), the Pip-Boy light; at most 100.
                {
                    let feet = self.body.pos;
                    let ambient = i.ambient.iter().copied().max().unwrap_or(0) as f64 / 255.0 * 100.0;
                    let lamps: f64 = self.lamps.get(cell).map_or(0.0, |ls| {
                        ls.iter().map(|&(at, r, c)| {
                            let d = (at - feet).truncate().length();
                            if d < r { c as f64 * 100.0 * (1.0 - (d / r).powi(2)) as f64 } else { 0.0 }
                        }).sum()
                    });
                    self.light_level = (ambient + lamps + if self.pipboy_light { PIPBOY_DETECT_LIGHT } else { 0.0 }).min(100.0);
                }
                let (light, clear) = nvv_render::sky::interior_light(i);
                let light = pipboy_lit(self.pipboy_light, self.eye, self.blast_light, graded(light));
                w.draw(&mut self.renderer, &viewproj, cam, &light, clear, config::SMALL_DISTANCE);
                if let Some(a) = &self.actors {
                    let planes = nvv_render::cooked::frustum_planes(&viewproj);
                    let al = pipboy_lit(self.pipboy_light, self.eye, self.blast_light, graded(nvv_render::sky::interior_actor_light(i)));
                    a.borrow_mut().draw(&mut self.renderer, Place::Interior(*cell), &viewproj, &planes, cam, &al, self.seconds, &spawn_job);
                    self.renderer.end();
                }
                let al = pipboy_lit(self.pipboy_light, self.eye, self.blast_light, graded(nvv_render::sky::interior_actor_light(i)));
                self.draw_body(&viewproj, cam, &al, dt);
                self.blast_fx.draw(&mut self.renderer, &viewproj, self.proj.y_axis.y * 272.0);
                self.draw_gun(dir, &al);
                self.draw_vats(&viewproj);
                self.hud(dt);
                self.draw_lockpick_now();
                return FrameInfo { draws: self.renderer.stats.draws, triangles: self.renderer.stats.triangles };
            }
        }
        let (mut light, mut clear) = match &sky_frame {
            Some(f) => (f.light, f.clear),
            None => (self.light, [0.62, 0.70, 0.80, 1.0]),
        };
        if let Some(g) = self.imod_grade {
            light.grade = crate::imods::compose(&g, &light.grade);
        }
        if nv_scope && !(5.5..19.5).contains(&self.hour) {
            light.grade = crate::imods::compose(&NIGHT_VISION_GRADE, &light.grade);
        }
        // The light at the player for detection: 100 x the brightest channel of the
        // weather's sunlight, day and night (NVForever detection.md §3, fitted to the
        // original), plus the Pip-Boy light.
        self.light_level = (light.sun_col.max_element() as f64 * 100.0 + if self.pipboy_light { PIPBOY_DETECT_LIGHT } else { 0.0 }).clamp(0.0, 100.0);
        let underwater = self.water.as_ref().filter(|_| self.world == main_world())
            .and_then(|w| w.look_under(cam)).map(|look| look.deep);
        if let Some(deep) = underwater {
            let colour = Vec3::from_array(deep.map(|v| v as f32 / 255.0));
            light.fog_col = colour * 0.58 + Vec3::new(0.02, 0.04, 0.05);
            light.fog_near = 90.0;
            light.fog_far = 1350.0;
            light.sun_col *= 0.45;
            clear = light.fog_col.extend(1.0).to_array();
        }
        let light = self.weather_fx.lit(self.with_pipboy_light(light));
        self.note("sky", t_sky);
        let t_stream = crate::now_us();
        let mut cells_freed = false;
        if let Loaded::Streamed(w, lod) = &mut self.scene {
            w.update(&mut self.renderer, self.eye, &spawn_job);
            if let Some(l) = lod {
                l.update(&mut self.renderer, self.eye, &spawn_job);
            }
            if w.stats.unloaded > self.scene_unloaded_seen {
                self.scene_unloaded_seen = w.stats.unloaded;
                cells_freed = true;
            }
        }
        self.trim_timer += real_dt;
        if (cells_freed && self.inside.is_none()) || self.trim_timer >= 15.0 {
            self.trim_timer = 0.0;
            let here = self.here();
            if let Some(a) = &self.actors {
                a.borrow_mut().trim_away(&mut self.renderer, here, self.eye);
            }
            let budget = self.renderer.textures.budget_bytes;
            let pruned = self.renderer.textures.prune(&self.renderer.gl, budget);
            let vram_free = crate::mem::vram_free();
            if vram_free > 0 && vram_free < 10 * 1024 * 1024 {
                let extra = self.renderer.textures.prune_unused(&self.renderer.gl);
                if pruned + extra > 0 {
                    crate::info!("VMEM relief ({:.1} MiB free): pruned {} + {} unused textures", vram_free as f32 / MIB as f32, pruned, extra);
                }
            }
        }
        self.note("stream", t_stream);
        let t_draw = crate::now_us();
        match &self.scene {
            Loaded::Streamed(w, lod) => draw_world(
                &mut self.renderer,
                w,
                lod.as_ref(),
                &viewproj,
                cam,
                &light,
                clear,
                config::SMALL_DISTANCE,
                config::OBJECT_FAR,
                &Environment {
                    sky: self.sky.as_ref().zip(sky_frame.as_ref()).filter(|_| underwater.is_none()),
                    water: self.water.as_ref().filter(|_| self.world == main_world()),
                    actors: self.actors.as_ref().map(|a| (a, Place::Exterior(self.world))),
                    spawn: Some(&spawn_job),
                    seconds: self.seconds,
                },
            ),
            Loaded::Live(s) => s.draw(&mut self.renderer, &viewproj, cam, &self.light, clear),
        }
        self.note("draw", t_draw);
        let t_body = crate::now_us();
        self.draw_body(&viewproj, cam, &light, dt);
        self.blast_fx.draw(&mut self.renderer, &viewproj, self.proj.y_axis.y * 272.0);
        self.draw_gun(dir, &light);
        self.draw_vats(&viewproj);
        self.note("body", t_body);
        let t_hud = crate::now_us();
        self.hud(dt);
        self.draw_lockpick_now();
        self.note("hud", t_hud);
        FrameInfo { draws: self.renderer.stats.draws, triangles: self.renderer.stats.triangles }
    }

    /// The conversation under way, if any: up/down move the choice, CROSS goes on, CIRCLE
    /// leaves. True while talking (the frame's other buttons are then ignored).
    fn converse(&mut self, pressed: u32, touch: Option<(f32, f32)>) -> bool {
        if self.live.is_some() {
            return self.converse_live(pressed, touch);
        }
        let Some(talk) = self.talk.as_mut() else { return false };
        if pressed & SCE_CTRL_UP != 0 {
            talk.select(-1);
        }
        if pressed & SCE_CTRL_DOWN != 0 {
            talk.select(1);
        }
        let over = pressed & SCE_CTRL_CIRCLE != 0 || (pressed & SCE_CTRL_CROSS != 0 && !talk.advance());
        if over {
            crate::info!("Conversation with {} over", talk.conv.name);
            self.talk = None;
        }
        true
    }

    /// Plays the voice of the conversation's line shown, and goes on to the next line a
    /// moment after a voice ends (CROSS goes on sooner).
    fn talk_voice(&mut self, dt: f32) {
        if self.talk.is_none() {
            // NVForever's lines: the conversation's, else the subtitle's.
            let line = match self.game.talk_view() {
                Some(crate::gametalk::TalkView::Line { voice, key, .. }) => Some((voice, key)),
                Some(_) => None,
                None => {
                    let sub = if self.walking { self.game.subtitle(1200.0) } else { None };
                    // General Subtitles off: the line is still said, its text not shown.
                    let shown = self.settings.subtitles;
                    self.subtitle = sub.as_ref().filter(|_| shown).map(|s| (self.actor_name(s.speaker.0), s.text.clone(), s.key));
                    sub.map(|s| (s.voice, s.key))
                }
            };
            match line {
                Some((voice, key)) if self.voice_line != Some(key) => {
                    self.voice_line = Some(key);
                    if self.live.is_some() {
                        crate::info!("Voice: {}", voice.as_deref().unwrap_or("none for this line (text only)"));
                    }
                    match voice {
                        Some(v) => self.sound.voice(&v, &spawn_job),
                        None => self.sound.stop_voice(),
                    }
                }
                Some(_) => {}
                None => {
                    if self.voice_line.take().is_some() && self.live.is_none() {
                        self.sound.stop_voice();
                    }
                }
            }
            return;
        }
        let Some(talk) = self.talk.as_mut() else {
            if self.voice_line.take().is_some() {
                self.sound.stop_voice();
            }
            return;
        };
        let (voice, key) = talk.voice();
        let key = key as u64;
        let voice = voice.map(str::to_string);
        if self.voice_line != Some(key) {
            self.voice_line = Some(key);
            self.voice_wait = 0.0;
            match &voice {
                Some(v) => self.sound.voice(v, &spawn_job),
                None => self.sound.stop_voice(),
            }
        }
        let on_line = matches!(talk.view(), Some(nvv_game::dialogue::View::Line(_)));
        if voice.is_some() && on_line && self.sound.voice_done() {
            self.voice_wait += dt;
            if self.voice_wait > 0.6 && !talk.advance() {
                crate::info!("Conversation with {} over", talk.conv.name);
                self.talk = None;
            }
        }
    }

    /// NVForever's conversation: UP/DOWN choose, CROSS skips the line or takes the choice,
    /// CIRCLE leaves. Over when NVForever closes it.
    fn converse_live(&mut self, pressed: u32, touch: Option<(f32, f32)>) -> bool {
        use crate::gametalk::TalkView;
        let Some(lt) = self.live.as_mut() else { return false };
        let view = self.game.talk_view();
        if let Some(TalkView::Line { text, .. }) = &view {
            lt.said = text.clone();
        }
        // The choices offered, once each time they change (2026-11-28: none was ever
        // chosen on the Vita; this shows what was there).
        let offered = match &view {
            Some(TalkView::Choices(cs)) => cs.len(),
            _ => 0,
        };
        if offered != lt.offered {
            lt.offered = offered;
            if let Some(TalkView::Choices(cs)) = &view {
                crate::info!("Dialogue: {} choices: {:?}", cs.len(), cs.iter().map(|c| c.text.as_str()).collect::<Vec<_>>());
            }
        }
        // A tap: on a line, the next; on a choice, picks it, and on the picked one, takes it.
        let tapped = touch.map(|(x, y)| lt.hits.iter().find(|(r, _)| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]).map(|h| h.1));
        let mut pressed = pressed;
        match (&view, tapped) {
            (Some(TalkView::Line { .. }), Some(_)) => pressed |= SCE_CTRL_CROSS,
            (Some(TalkView::Choices(_)), Some(Some(k))) => {
                if lt.sel == k {
                    pressed |= SCE_CTRL_CROSS;
                } else {
                    lt.sel = k;
                }
            }
            _ => {}
        }
        match &view {
            Some(TalkView::Choices(cs)) => {
                let n = cs.len().max(1);
                if pressed & SCE_CTRL_UP != 0 {
                    lt.sel = (lt.sel + n - 1) % n;
                }
                if pressed & SCE_CTRL_DOWN != 0 {
                    lt.sel = (lt.sel + 1) % n;
                }
                lt.sel = lt.sel.min(n - 1);
                if pressed & SCE_CTRL_CROSS != 0 {
                    let sel = lt.sel;
                    lt.sel = 0;
                    if let Some(l) = self.game.talk_choose(sel) {
                        crate::info!("{l}");
                    }
                }
            }
            Some(TalkView::Line { .. }) => {
                if pressed & SCE_CTRL_CROSS != 0 {
                    self.game.talk_skip();
                }
            }
            _ => {}
        }
        if pressed & SCE_CTRL_CIRCLE != 0 {
            crate::info!("Dialogue: O, the player leaves");
            self.game.talk_end();
        }
        if !self.game.talking() {
            if let Some(lt) = self.live.take() {
                crate::info!("Conversation with {} over (NVForever)", lt.name);
            }
            self.talk_ok.clear();
        }
        true
    }

    /// Phase 4: NVForever decides who is in the world (enabled by its scripts), who is dead,
    /// and where the peaceful actors of the loaded area walk (its AI over its navmeshes);
    /// New Vitas draws them there. Fights stay New Vitas's (hostile actors, and any it is
    /// fighting): those actors are handed back to the AI where the fight leaves them.
    /// The player's teammates are drawn where NVForever has them: through a load door they
    /// come along into the interior or the other worldspace (and stay where one was told to
    /// wait).
    fn follow_teammates(&mut self) {
        let Some(actors) = self.actors.as_ref() else { return };
        let mates = self.game.teammate_places();
        if mates.is_empty() {
            return;
        }
        let mut moved = false;
        {
            let mut a = actors.borrow_mut();
            for (r, place, feet) in mates {
                let Some(&i) = self.ai_index.get(&r) else { continue };
                if a.placed[i].place == place {
                    continue;
                }
                crate::info!("{} is now in {:?} at ({:.0}, {:.0}, {:.0})", a.placed[i].name, place, feet[0], feet[1], feet[2]);
                a.placed[i].place = place;
                a.states[i].pos = Vec3::from(feet);
                moved = true;
                // Its walk starts again in the area it is now in.
                if let Some(ai) = self.gai.as_mut() {
                    ai.drop_actor(r);
                }
            }
        }
        if moved {
            self.actors_here = None;
        }
    }

    /// The actors' see-through look by script (`SetActorAlpha`: Dead Money's holograms,
    /// Elijah and Dean, Lonesome Road's Marked Men): read when the game's count of changes
    /// moves, handed to the drawn actors as their opacity.
    fn script_alpha_frame(&mut self) {
        let Some(actors) = self.actors.as_ref() else { return };
        let Some((generation, alpha)) = self.game.script_alpha(self.looks_generation) else { return };
        if self.ai_index.is_empty() {
            self.ai_index = actors.borrow().placed.iter().enumerate().map(|(i, p)| (p.form_id, i)).collect();
        }
        self.looks_generation = generation;
        let opacity: HashMap<usize, f32> = alpha.iter().filter_map(|(r, a)| self.ai_index.get(r).map(|&i| (i, *a))).collect();
        let mut set = actors.borrow_mut();
        if set.opacity != opacity {
            crate::info!("Actors see-through by script: {} ({} placed here)", alpha.len(), opacity.len());
            set.opacity = opacity;
        }
    }

    /// The idles NVForever's game asks its actors to play and the talking gestures
    /// (`crate::gameidles`), after the AI has moved them.
    fn idles_frame(&mut self, dt: f32) {
        let (place, eye) = (self.here(), self.eye);
        let (Some(actors), Some(g)) = (self.actors.as_ref(), self.game.game_mut()) else { return };
        if self.ai_index.is_empty() {
            self.ai_index = actors.borrow().placed.iter().enumerate().map(|(i, p)| (p.form_id, i)).collect();
        }
        for l in self.idles.frame(g, &mut actors.borrow_mut(), &self.ai_index, place, eye, dt) {
            crate::info!("{l}");
        }
        if let Some(b) = self.player_body.as_mut() {
            for idle in std::mem::take(&mut self.idles.player_asked) {
                if let Some(l) = self.idles.play_player(g, b.set_mut(), idle) {
                    crate::info!("{l}");
                }
            }
            self.idles.step_player(g, b.set_mut(), dt);
        } else {
            self.idles.player_asked.clear();
        }
    }

    /// The RobCo Reflectron (the race and face menu, 1036) [NVForever character-creator.md
    /// §4-§6]: six tabs (L/R or a touch), UP/DOWN pick a row, LEFT/RIGHT change it (held, a
    /// slider keeps moving; a touch on its bar sets it), the right stick or a drag over the
    /// picture turns and tilts the face, SELECT frames the face or the whole body, SQUARE
    /// randomises, CIRCLE undoes, START resets, TRIANGLE is Done: "are you sure?" (CROSS yes,
    /// CIRCLE no), then the look goes into the game and the menu closes.
    fn race_menu_frame(&mut self, pressed: u32, touch: Option<(f32, f32)>) -> u32 {
        use nvv_game::creator::{RaceMenu, TABS};
        let b = |m: u32| pressed & m != 0;
        if self.race_menu.is_none() {
            // From the player's look, else the first starting face (the player's record
            // matches CGPresetCaucasianM01, character-creator.md §2.3).
            let pick = self.current_pick().or_else(|| {
                let female = self.game.player_is_female();
                let races = self.creator.races_of(female);
                let ri = races.iter().position(|r| r.0 == 0x19).unwrap_or(0);
                self.creator.pick_of(female, ri, 0)
            });
            let Some(pick) = pick else {
                self.game.close_menu_now();
                return pressed;
            };
            let limit = self.game.race_menu_limit();
            crate::info!("Reflectron: open ({:?}, {:?}); {} controls", limit, pick, self.creator.fsliders[pick.female as usize].len());
            self.race_frames = 0;
            let mut m = RaceMenu { limit, ..RaceMenu::new(pick) };
            m.tab = self.creator.menu_tabs(&m)[0];
            self.race_menu = Some(m);
            self.preview_turn = 0.0;
            self.preview_tilt = 0.0;
            self.preview_far = false;
            self.race_repeat = 0.0;
            self.race_drag = None;
            self.refresh_player_layers(true);
        }
        let Some(mut m) = self.race_menu.clone() else { return 0 };
        let dt = 1.0 / 30.0;
        self.race_frames += 1;
        let before = m.pick.clone();
        let fresh_touch = touch.filter(|_| self.last_touch.is_none());
        // The confirmation: CROSS (or its box) finishes, CIRCLE (or its box) goes back.
        if m.confirm {
            if b(SCE_CTRL_LEFT) || b(SCE_CTRL_RIGHT) {
                m.yes = !m.yes;
            }
            let mut answer = b(SCE_CTRL_CROSS).then_some(m.yes);
            if b(SCE_CTRL_CIRCLE) {
                answer = Some(false);
            }
            if let Some((x, y)) = fresh_touch {
                if (RACE_CONFIRM_Y + 70.0..RACE_CONFIRM_Y + 110.0).contains(&y) {
                    if (330.0..470.0).contains(&x) {
                        answer = Some(true);
                    } else if (490.0..630.0).contains(&x) {
                        answer = Some(false);
                    }
                }
            }
            self.last_touch = touch;
            match answer {
                Some(true) => {
                    self.race_finish(m.pick);
                    return 0;
                }
                Some(false) => m.confirm = false,
                None => {}
            }
            self.race_menu = Some(m);
            return 0;
        }
        // Tabs (those the menu's limit leaves).
        let tabs = self.creator.menu_tabs(&m);
        let mut tab = tabs.iter().position(|&t| t == m.tab).unwrap_or(0) as i32;
        if b(SCE_CTRL_LTRIGGER) {
            tab -= 1;
        }
        if b(SCE_CTRL_RTRIGGER) {
            tab += 1;
        }
        let rows = self.creator.tab_rows(&m);
        let n = rows.len().max(1);
        let mut row = m.row.min(n - 1);
        if b(SCE_CTRL_UP) {
            row = (row + n - 1) % n;
        }
        if b(SCE_CTRL_DOWN) {
            row = (row + 1) % n;
        }
        let mut step = 0;
        if b(SCE_CTRL_LEFT) {
            step = -1;
            self.race_repeat = 0.35;
        }
        if b(SCE_CTRL_RIGHT) {
            step = 1;
            self.race_repeat = 0.35;
        }
        // Held on a slider: it keeps moving, 15 steps a second.
        let slider_row = matches!(rows.get(row), Some(nvv_game::creator::Row::Slider(_) | nvv_game::creator::Row::Channel(_)));
        let held_dir = if self.held & SCE_CTRL_LEFT != 0 { -1 } else if self.held & SCE_CTRL_RIGHT != 0 { 1 } else { 0 };
        if step == 0 && held_dir != 0 && slider_row {
            self.race_repeat -= dt;
            if self.race_repeat <= 0.0 {
                self.race_repeat = 1.0 / 15.0;
                step = held_dir;
            }
        }
        let mut action: Option<&str> = None;
        let mut bar_at: Option<(usize, f32)> = None;
        if let Some((x, y)) = fresh_touch {
            if x >= RACE_PANEL_X {
                if (RACE_TABS_Y..RACE_TABS_Y + 30.0).contains(&y) {
                    let k = (((x - RACE_PANEL_X) / (RACE_PANEL_W / TABS.len() as f32)) as usize).min(TABS.len() - 1);
                    if let Some(p) = tabs.iter().position(|&t| t == k) {
                        tab = p as i32;
                    }
                } else if (RACE_BUTTONS_Y..RACE_BUTTONS_Y + 36.0).contains(&y) {
                    let k = (((x - RACE_PANEL_X) / (RACE_PANEL_W / 4.0)) as usize).min(3);
                    action = Some(["random", "undo", "reset", "done"][k]);
                } else {
                    let first = race_window(row, n);
                    for k in first..(first + RACE_VISIBLE).min(n) {
                        let ry = RACE_ROW_TOP + (k - first) as f32 * RACE_ROW_H;
                        if y >= ry && y < ry + RACE_ROW_H {
                            row = k;
                            let bar = matches!(rows.get(k), Some(nvv_game::creator::Row::Slider(_) | nvv_game::creator::Row::Channel(_)));
                            if bar && x >= RACE_BAR_X - 10.0 && x <= RACE_BAR_X + RACE_BAR_W + 10.0 {
                                bar_at = Some((k, ((x - RACE_BAR_X) / RACE_BAR_W).clamp(0.0, 1.0)));
                            } else if !bar {
                                step = if x < RACE_PANEL_X + RACE_PANEL_W * 0.5 { -1 } else { 1 };
                            }
                        }
                    }
                }
            } else {
                self.race_drag = Some((x, y));
            }
        }
        // A drag over the picture turns and tilts the face.
        match (touch, self.race_drag) {
            (Some((x, y)), Some((px, py))) if x < RACE_PANEL_X || fresh_touch.is_none() => {
                self.preview_turn += (x - px) * 0.012;
                self.preview_tilt = (self.preview_tilt + (y - py) * 0.004).clamp(-0.35, 0.6);
                self.race_drag = Some((x, y));
            }
            (None, _) => self.race_drag = None,
            _ => {}
        }
        // A touch dragged along a slider's bar keeps setting it.
        if let (Some((x, y)), None, true) = (touch, bar_at, fresh_touch.is_none() && self.race_drag.is_none()) {
            let first = race_window(row, n);
            let ry = RACE_ROW_TOP + (row - first.min(row)) as f32 * RACE_ROW_H;
            let bar = matches!(rows.get(row), Some(nvv_game::creator::Row::Slider(_) | nvv_game::creator::Row::Channel(_)));
            if bar && x >= RACE_PANEL_X && y >= ry && y < ry + RACE_ROW_H {
                bar_at = Some((row, ((x - RACE_BAR_X) / RACE_BAR_W).clamp(0.0, 1.0)));
            }
        }
        self.last_touch = touch;
        // The right stick turns and tilts; SELECT frames the face or the body.
        let stick = |v: u8| {
            let f = (f32::from(v) - 128.0) / 127.0;
            if f.abs() < 0.2 { 0.0 } else { f }
        };
        self.preview_turn += stick(self.race_stick.0) * 2.2 * dt;
        self.preview_tilt = (self.preview_tilt + stick(self.race_stick.1) * 1.2 * dt).clamp(-0.35, 0.6);
        if b(SCE_CTRL_SELECT) {
            self.preview_far = !self.preview_far;
        }
        if b(SCE_CTRL_SQUARE) {
            action = Some("random");
        }
        if b(SCE_CTRL_CIRCLE) {
            action = Some("undo");
        }
        if b(SCE_CTRL_START) {
            action = Some("reset");
        }
        if b(SCE_CTRL_TRIANGLE) {
            action = Some("done");
        }
        let tab = tabs[tab.rem_euclid(tabs.len() as i32) as usize];
        if tab != m.tab {
            m.tab = tab;
            row = 0;
            self.sound.player("vats_part", 1, 0.3);
        }
        m.row = row;
        let rows = self.creator.tab_rows(&m);
        let same_run = self.race_last_row == Some((m.tab, row)) && action.is_none();
        if let Some(r) = rows.get(m.row).copied() {
            if let Some((k, f)) = bar_at {
                if let Some(r) = rows.get(k).copied() {
                    self.creator.set_row_fraction(&mut m, r, f);
                }
            } else if step != 0 {
                self.creator.change(&mut m, r, step);
            }
        }
        match action {
            Some("random") => {
                let mut seed = self.race_frames.wrapping_mul(2_654_435_761) ^ (crate::now_us() as u32);
                let mut rnd = move || {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    (seed >> 8) as f32 / 16_777_216.0
                };
                m.pick = m.limit.keep(&m.pick, self.creator.randomize(&m.pick, &mut rnd));
            }
            Some("undo") => {
                if let Some(p) = m.undo.pop() {
                    m.pick = p;
                    self.race_menu = Some(m.clone());
                    self.refresh_player_layers(true);
                }
            }
            Some("reset") => m.pick = m.start.clone(),
            // Open half a second at least, so the opening's MenuMode 1036 block runs.
            Some("done") if self.race_frames > 15 => {
                m.confirm = true;
                m.yes = true;
            }
            _ => {}
        }
        if m.pick != before {
            if action != Some("undo") {
                m.remember(&before, same_run);
            }
            self.race_last_row = Some((m.tab, m.row));
            self.sound.player("vats_part", 1, 0.4);
        } else if action.is_some() {
            self.race_last_row = None;
        }
        let changed = m.pick != before;
        self.race_menu = Some(m);
        if changed {
            self.race_dirty = true;
        }
        // The face is remade at most every tenth of a second while a slider moves.
        self.race_rebuild -= dt;
        if self.race_dirty && self.race_rebuild <= 0.0 {
            self.race_dirty = false;
            self.race_rebuild = 0.1;
            self.refresh_player_layers(true);
        }
        0
    }

    /// The Reflectron's Done: the look goes into the game (race, sex, hair, colour, eyes,
    /// head parts and the three FaceGen arrays: saves keep them), the menu closes and the
    /// player's body is drawn in it.
    fn race_finish(&mut self, pick: nvv_game::creator::Pick) {
        if let Some(look) = self.creator.look(&pick) {
            crate::info!(
                "Reflectron: done: race {:08X}, {}, hair {:?}, colour {:?}, eyes {:?}, parts {:?}; FaceGen {} + {} + {} values",
                look.0,
                if look.1 { "female" } else { "male" },
                look.2,
                look.3,
                look.4,
                look.5,
                look.6[0].len(),
                look.6[1].len(),
                look.6[2].len()
            );
            self.game.apply_player_look(look);
        }
        self.player_pick = Some(pick);
        self.race_menu = None;
        self.race_frames = 0;
        self.game.close_menu_now();
        self.refresh_player_layers(true);
    }

    /// The player's look as a Reflectron pick: the one made, else the game's look (its
    /// FaceGen values whole).
    fn current_pick(&self) -> Option<nvv_game::creator::Pick> {
        if let Some(m) = &self.race_menu {
            return Some(m.pick.clone());
        }
        if let Some(p) = &self.player_pick {
            return Some(p.clone());
        }
        let (race, female, hair, colour, eyes, parts, fggs) = self.game.player_look()?;
        let mut p = self.creator.pick_for(race, female, hair, colour, eyes, &parts, &fggs)?;
        if self.creator.full_menu() {
            if let Some([s, a, t]) = self.game.player_look_fg() {
                p.own = Some(nvv_game::creator::Fg { fggs: s, fgga: a, fgts: t }.full());
                p.tweak.clear();
            }
        }
        Some(p)
    }

    /// The player's third-person body drawn from its look's layers and the armour it
    /// wears (`force`: looked at now, else when it changed); without a look of its own,
    /// its cooked model.
    fn refresh_player_layers(&mut self, force: bool) {
        let _ = force;
        let mut pick = self.current_pick();
        // SetPCYoung: the race's own hair, no beard.
        if self.game.player_young() {
            if let Some(p) = pick.as_mut() {
                p.beard = None;
                p.hair = self.creator.races_of(p.female).get(p.race).and_then(|r| r.2);
            }
        }
        let armour = self.game.equipped_armour(0x14);
        // The first-person arms take the skin of the face picked (the race's hands, its sleeves).
        let arms = pick.as_ref().and_then(|p| self.creator.arms_of(p)).map(str::to_string);
        if arms != self.player_arms {
            if let (Some(name), Some(h)) = (arms.as_deref(), self.hands.as_mut()) {
                h.set_arms(&mut self.renderer, name);
                crate::info!("Player: first-person arms {name}");
            }
            self.player_arms = arms;
        }
        let mut drawn = pick.as_ref().and_then(|p| self.creator.layers(p, &armour));
        if let (Some(p), Some(models)) = (pick.as_ref(), drawn.as_ref().map(|d| d.models.clone())) {
            for (base, custom) in self.custom_models(p, &models) {
                if let Some(d) = drawn.as_mut() {
                    d.models.iter_mut().filter(|m| **m == base).for_each(|m| *m = custom.clone());
                }
            }
            // The body and hands in the face's tone.
            let r = self.skin_ratio;
            if p.own.is_some() && r.iter().any(|v| (v - 1.0).abs() > 0.01) {
                if let (Some(d), Some(pre)) = (drawn.as_mut(), self.creator.preset(p)) {
                    for (k, m) in d.models.iter().enumerate() {
                        if Some(m) == pre.body.as_ref() || Some(m) == pre.hands.as_ref() {
                            d.tints[k] = Some(r);
                        }
                    }
                }
            }
        }
        let layers = drawn.map(|d| nvv_render::actors::Layers { models: d.models, body: d.body, hands: d.hands, tints: d.tints });
        if layers != self.player_layers {
            if let Some(b) = self.player_body.as_mut() {
                // The layers' models not in yet are read by the workers at once, then uploaded.
                if let Some(l) = &layers {
                    use rayon::prelude::*;
                    let (dir, missing) = b.set_mut().missing_models(&l.models);
                    if !missing.is_empty() {
                        let t = crate::now_us();
                        let before: Vec<u64> = nvv_render::actors::MODEL_READ_US.iter().map(|a| a.load(std::sync::atomic::Ordering::Relaxed)).collect();
                        let loads: Vec<(String, nvv_render::actors::ModelRead)> = missing.par_iter().map(|n| (n.clone(), nvv_render::actors::ActorSet::read_model_file(&dir, n))).collect();
                        let read_ms = (crate::now_us() - t) as f32 / 1000.0;
                        for (n, load) in loads {
                            b.set_mut().take_model(&mut self.renderer, &n, load);
                        }
                        let d: Vec<u64> = nvv_render::actors::MODEL_READ_US.iter().zip(&before).map(|(a, b)| a.load(std::sync::atomic::Ordering::Relaxed) - b).collect();
                        crate::info!("Player: {} layer models: read on the workers in {read_ms:.0} ms (summed over them: files {} ms, unpacking {} ms, textures {} ms, {} KiB), uploaded in {:.0} ms", missing.len(), d[0] / 1000, d[1] / 1000, d[2] / 1000, d[3], (crate::now_us() - t) as f32 / 1000.0 - read_ms);
                    }
                }
                b.set_layers(layers.clone());
            }
            if let Some(l) = &layers {
                crate::info!("Player: drawn in {} layers ({} armour worn)", l.models.len(), armour.len());
            }
            self.player_layers = layers;
        }
    }

    /// The models the pick is drawn from, morphed to its face on the Vita [NVForever
    /// character-creator.md §5, live preview]: the starting face and its eyes moved by the
    /// face's own values less the starting face's along the 80 cooked FaceGen modes
    /// (`actors/creator_face/<npc>.fgm`, `<npc>e.fgm`), the hair and beard (cooked
    /// unfitted) by the race's and the face's own (`<model>.fgm`), the normals made again;
    /// the face's skin from the race's head texture and FaceGen's texture modes (the
    /// `.egt`), one texture remade in place. Each base model with the model to draw instead.
    fn custom_models(&mut self, p: &nvv_game::creator::Pick, drawn: &[String]) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let Some(pre) = self.creator.preset(p).cloned() else { return out };
        if p.own.is_none() {
            // A starting face as cooked (or moved by the old notches).
            if let Some(pair) = self.custom_face(p) {
                out.push(pair);
            }
            return out;
        }
        let face_steps = self.creator.face_steps(p).unwrap_or_default();
        let part_steps = self.creator.part_steps(p);
        // The skin: remade when its values change.
        let skin_tex = self.face_skin(p, &pre);
        for m in drawn {
            let (fgm, steps, tex) = if *m == pre.face {
                (format!("{:08X}.fgm", pre.npc), &face_steps, skin_tex.clone())
            } else if p.eyes.and_then(|e| self.creator.eyes.get(&(pre.npc, e))) == Some(m) {
                (format!("{:08X}e.fgm", pre.npc), &face_steps, None)
            } else if self.creator.hairs.iter().any(|h| h.model == *m || h.hat.as_deref() == Some(m.as_str())) || self.creator.beards.iter().any(|b| b.1 == *m) {
                (format!("{m}.fgm"), &part_steps, None)
            } else {
                continue;
            };
            if let Some(name) = self.morphed(m, &fgm, steps, tex) {
                out.push((m.clone(), name));
            }
        }
        // The morphs of models no longer drawn (another face, hair or beard) let go.
        let stale: Vec<String> = self.morphs.keys().filter(|k| !out.iter().any(|(b, _)| b == *k)).cloned().collect();
        for k in stale {
            if let (Some((_, name)), Some(body)) = (self.morphs.remove(&k), self.player_body.as_mut()) {
                body.set_mut().drop_model(&mut self.renderer, &name);
            }
        }
        out
    }

    /// Model `base` moved by `steps` along its cooked modes (`fgm`) with its normals made
    /// again, and (`tex`) its face texture `(cooked name, texture to use)` swapped: made once
    /// for the same steps. None when nothing moves or the modes are not cooked.
    fn morphed(&mut self, base: &str, fgm: &str, steps: &[f32], tex: Option<(String, String)>) -> Option<String> {
        let key: Vec<i32> = steps.iter().map(|x| (x * 200.0).round() as i32).collect();
        if key.iter().all(|&k| k == 0) && tex.is_none() {
            return None;
        }
        let unfit = (fgm.to_string(), base.to_string());
        if tex.is_none() && self.morph_unfit.contains(&unfit) {
            return None;
        }
        let full_key = (key, tex.clone());
        if let Some((k, name)) = self.morphs.get(base) {
            if *k == full_key {
                return Some(name.clone());
            }
        }
        let cooked = Path::new(config::cooked_dir());
        let deltas = match self.fgm_cache.get(fgm) {
            Some(d) => d.clone(),
            None => {
                let d = std::rc::Rc::new(std::fs::read(cooked.join("actors").join("creator_face").join(fgm)).unwrap_or_default());
                self.fgm_cache.insert(fgm.to_string(), d.clone());
                d
            }
        };
        let mut mf = nvv_cooked::actors::ModelFile::from_bytes(&nvv_cooked::texpak::read_actor_file(cooked, "models", base)?).ok()?;
        if steps.iter().any(|&s| s.abs() > 1e-4) && !self.morph_unfit.contains(&unfit) {
            if nvv_game::creator::apply_face_deltas(&mut mf, &deltas, steps) {
                nvv_game::creator::recompute_normals(&mut mf);
            } else {
                crate::info!("Reflectron: {fgm} does not fit {base} (drawn unmoved)");
                self.morph_unfit.insert(unfit);
                if tex.is_none() {
                    return None;
                }
            }
        }
        if let Some((from, to)) = &tex {
            for t in mf.textures.iter_mut().filter(|t| *t == from) {
                *t = to.clone();
            }
        }
        let body = self.player_body.as_mut()?;
        self.morph_serial += 1;
        let name = format!("morph_{}", self.morph_serial);
        // The base model first: it brings in the textures this one names.
        body.set_mut().preload_model(&mut self.renderer, base);
        body.set_mut().add_model(&mut self.renderer, &name, &mf);
        if let Some((_, old)) = self.morphs.insert(base.to_string(), (full_key, name.clone())) {
            body.set_mut().drop_model(&mut self.renderer, &old);
        }
        Some(name)
    }

    /// The face's skin for the pick: the race's head texture before FaceGen with FaceGen's
    /// texture modes at the face's values (own and race), as one texture kept and remade in
    /// place (`player_face_skin`): (the cooked face texture it replaces, its name). None
    /// while the values are the starting face's own (its cooked texture is right).
    fn face_skin(&mut self, p: &nvv_game::creator::Pick, pre: &nvv_game::creator::Preset) -> Option<(String, String)> {
        let own = self.creator.own_of(p);
        let mut base = pre.fgts.clone();
        base.resize(50, 0.0);
        if own.fgts.iter().zip(&base).all(|(a, b)| (a - b).abs() < 1e-3) {
            self.skin_ratio = [1.0; 3];
            return None;
        }
        let (tex, egt_key, cooked_face) = self.creator.facetex.get(&pre.npc)?.clone();
        let fgts = self.creator.skin_fgts(p);
        let key: Vec<i32> = fgts.iter().map(|x| (x * 200.0).round() as i32).collect();
        const NAME: &str = "player_face_skin";
        if self.face_skin_key.as_ref() == Some(&(tex.clone(), key.clone())) {
            return Some((cooked_face, NAME.to_string()));
        }
        let cooked = Path::new(config::cooked_dir());
        let t = crate::now_us();
        // The last skin made, kept on the card (`skin.bin`: its key's hash, the body tone, the
        // size, the texels): a load into the same face reads 256 KiB instead of the 9.4 MiB
        // modes file and its mixing (1.3 s on the Vita, device log 2026-12-02).
        let hash = {
            let mut h: u64 = 0xcbf29ce484222325;
            for b in tex.bytes().chain(key.iter().flat_map(|k| k.to_le_bytes())) {
                h = (h ^ u64::from(b)).wrapping_mul(0x100000001b3);
            }
            h
        };
        let kept = Path::new(config::play_data_dir()).join("cache").join("skin.bin");
        if let Ok(b) = std::fs::read(&kept) {
            let f = |at: usize| f32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
            let u = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
            if b.len() >= 28 && u64::from_le_bytes(b[0..8].try_into().unwrap_or_default()) == hash {
                let (w, h) = (u(20), u(24));
                if let Some(texels) = b.get(28..28 + (w * h * 4) as usize) {
                    self.skin_ratio = [f(8), f(12), f(16)];
                    let gl = &self.renderer.gl;
                    self.renderer.textures.load_rgba(gl, NAME, w, h, texels)?;
                    crate::info!("Reflectron: skin read from the card ({w} x {h}) in {} ms", (crate::now_us() - t) / 1000);
                    self.face_skin_key = Some((tex, key));
                    return Some((cooked_face, NAME.to_string()));
                }
            }
        }
        let egt = match self.fgm_cache.get(&egt_key) {
            Some(d) => d.clone(),
            None => {
                let d = std::rc::Rc::new(std::fs::read(cooked.join("actors").join("creator_face").join(format!("{egt_key}.egt"))).ok()?);
                self.fgm_cache.insert(egt_key.clone(), d.clone());
                d
            }
        };
        let (w, h, mut rgba) = nvv_render::texture::decode_dds_rgba(&nvv_cooked::read_texture(cooked, &tex)?)?;
        if !nvv_game::creator::egt_face(&mut rgba, w as usize, h as usize, &egt, &fgts) {
            return None;
        }
        // The body's and hands' skin follow the face's: the new face's mean colour over the
        // starting face's (their textures are cooked in that face's tone).
        let mean = |px: &[u8]| {
            let mut m = [0.0f64; 3];
            for c in px.chunks_exact(4) {
                for k in 0..3 {
                    m[k] += f64::from(c[k]);
                }
            }
            let n = (px.len() / 4).max(1) as f64;
            m.map(|v| (v / n) as f32)
        };
        let now = mean(&rgba);
        if let Some((_, _, was)) = nvv_cooked::read_texture(cooked, &cooked_face).and_then(|b| nvv_render::texture::decode_dds_rgba(&b)) {
            let was = mean(&was);
            self.skin_ratio = std::array::from_fn(|k| (now[k] / was[k].max(1.0)).clamp(0.4, 2.0));
        }
        let gl = &self.renderer.gl;
        self.renderer.textures.load_rgba(gl, NAME, w, h, &rgba)?;
        let mut file = Vec::with_capacity(28 + rgba.len());
        file.extend(hash.to_le_bytes());
        for v in self.skin_ratio {
            file.extend(v.to_le_bytes());
        }
        file.extend(w.to_le_bytes());
        file.extend(h.to_le_bytes());
        file.extend(&rgba);
        if let Some(dir) = kept.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Not while the face is being made (a write each change of a slider): the next load
        // makes it once more and keeps it.
        if self.race_menu.is_none() {
            if let Err(e) = std::fs::write(&kept, &file) {
                crate::warn!("Reflectron: the skin not kept on the card: {e}");
            }
        }
        crate::info!("Reflectron: skin remade ({w} x {h}) in {} ms; body tone x{:.2} {:.2} {:.2}", (crate::now_us() - t) / 1000, self.skin_ratio[0], self.skin_ratio[1], self.skin_ratio[2]);
        self.face_skin_key = Some((tex, key));
        Some((cooked_face, NAME.to_string()))
    }

    /// The face the sliders make of the starting face picked: its model with each vertex moved by
    /// the notches' share of the cooked deltas (`actors/creator_face/<npc>.nvd`), made once for
    /// the same notches. The starting face's model name and the new one's; None when no slider
    /// is moved (or the deltas are not cooked).
    fn custom_face(&mut self, p: &nvv_game::creator::Pick) -> Option<(String, String)> {
        if p.tweak.iter().all(|&t| t == 0) {
            return None;
        }
        let (npc, face) = {
            let pre = self.creator.preset(p)?;
            (pre.npc, pre.face.clone())
        };
        let key = (npc, p.tweak.clone());
        if let Some((k, name)) = &self.face_custom {
            if *k == key {
                return Some((face, name.clone()));
            }
        }
        let steps: Vec<f32> = self.creator.sliders[p.female as usize].iter().enumerate().map(|(j, s)| f32::from(self.creator.notches(p, j)) * s.notch()).collect();
        let dir = Path::new(config::cooked_dir()).join("actors");
        let deltas = std::fs::read(dir.join("creator_face").join(format!("{npc:08X}.nvd"))).ok()?;
        let mut mf = nvv_cooked::actors::ModelFile::from_bytes(&nvv_cooked::texpak::read_actor_file(Path::new(config::cooked_dir()), "models", &face)?).ok()?;
        if !nvv_game::creator::apply_face_deltas(&mut mf, &deltas, &steps) {
            return None;
        }
        let body = self.player_body.as_mut()?;
        self.face_serial += 1;
        let name = format!("face_custom_{}", self.face_serial);
        // The starting face's own model first: it brings in the textures this one names.
        body.set_mut().preload_model(&mut self.renderer, &face);
        body.set_mut().add_model(&mut self.renderer, &name, &mf);
        if let Some((_, old)) = self.face_custom.take() {
            body.set_mut().drop_model(&mut self.renderer, &old);
        }
        self.face_custom = Some((key, name.clone()));
        Some((face, name))
    }

    /// The Reflectron's picture: the player's body in its pick, facing the camera, framed on
    /// the face (or, SELECT, the whole body) left of the panel [NVForever character-creator.md
    /// §5: the face at 42 units turned 0.15, the body at 175; the point looked at follows],
    /// turned and tilted by the right stick or a drag, lit by a warm key above and to the
    /// left and a cool fill to the right.
    fn draw_race_preview(&mut self, dt: f32) {
        let Some(b) = self.player_body.as_mut() else { return };
        use nvv_render::thirdperson::{Arms, Legs};
        let yaw = std::f32::consts::FRAC_PI_2 + self.preview_turn;
        b.update(Vec3::ZERO, yaw, Legs::Idle, Arms::None, dt);
        // Ease between the two framings.
        let want = if self.preview_far { 1.0 } else { 0.0 };
        self.preview_zoom += (want - self.preview_zoom) * (dt * 8.0).min(1.0);
        let z = self.preview_zoom;
        let dist = 42.0 + (175.0 - 42.0) * z;
        let look_z = 120.0 - 2.0 - 56.0 * z;
        let tilt = self.preview_tilt + 0.05;
        let turn = 0.15 * (1.0 - z);
        let at = Vec3::new(0.0, 0.0, look_z);
        let eye = at + Vec3::new(turn.sin() * dist * tilt.cos(), turn.cos() * dist * tilt.cos(), dist * tilt.sin());
        // The picture left of the panel: the projection's centre moved left.
        let proj = Mat4::from_translation(Vec3::new(-0.42, 0.0, 0.0)) * Mat4::perspective_rh_gl(38f32.to_radians(), 960.0 / 544.0, 1.0, 2000.0);
        let vp = proj * Mat4::look_at_rh(eye, at, Vec3::Z);
        let key = (Vec3::new(-0.6, 0.9, 0.7)).normalize();
        let light = nvv_render::Lighting { sun_dir: key, sun_col: Vec3::new(0.95, 0.85, 0.7), ambient: Vec3::new(0.38, 0.42, 0.5), fog_near: 100000.0, fog_far: 200000.0, ..nvv_render::Lighting::default() };
        self.renderer.begin_overlay();
        let planes = [glam::Vec4::ZERO; 6];
        b.draw(&mut self.renderer, &vp, &planes, eye, &light);
        self.renderer.end();
    }

    /// Holotapes and radio conversations (`crate::gametapes`): each response in turn for
    /// its length, its voice played when the player hears it, the lines' result scripts
    /// run as they begin and end.
    fn tapes_frame(&mut self, dt: f32) {
        if !self.game.running() {
            return;
        }
        for (station, topic) in self.game.take_radio_conversations() {
            // A call while the station is still in a conversation is not taken (the NCR
            // Emergency Radio's quest asks every ten seconds; NVForever radio.md §5).
            if self.radio_talks.iter().any(|t| t.0 == station) {
                continue;
            }
            match self.game.radio_begin(station, topic) {
                Some((info, lines)) => {
                    crate::info!("Radio: station {station:08X} starts a conversation (line {info:08X}, {} responses)", lines.len());
                    self.radio_talks.push((station, info, lines, usize::MAX, 0.0));
                }
                None => crate::info!("Radio: station {station:08X} has nothing to say for {topic:?}"),
            }
        }
        // A conversation with the player, or a voice line said near, comes first.
        let busy = self.talk.is_some() || self.live.is_some();
        // The tape.
        if let Some((note, lines, k, t)) = self.tape.as_mut() {
            *t += dt;
            let start = *k == usize::MAX;
            if start || lines.get(*k).is_none_or(|l| *t >= l.seconds) {
                *k = if start { 0 } else { *k + 1 };
                *t = 0.0;
                match lines.get(*k).cloned() {
                    Some(l) => {
                        if let Some(v) = &l.voice {
                            self.sound.voice(v, &spawn_job);
                        }
                        self.toast = Some((l.text.clone(), l.seconds));
                    }
                    None => {
                        let note = *note;
                        self.tape = None;
                        self.game.tape_end(note);
                        crate::info!("Holotape {note:08X} over");
                    }
                }
            }
        }
        // The radio's conversations.
        let mut i = 0;
        while i < self.radio_talks.len() {
            let (station, _, _, _, _) = self.radio_talks[i];
            let heard = !busy && self.tape.is_none() && self.game.hears_station(station, RADIO_HEARD);
            let (_, info, lines, k, t) = &mut self.radio_talks[i];
            *t += dt;
            let start = *k == usize::MAX;
            if start || lines.get(*k).is_none_or(|l| *t >= l.seconds) {
                *k = if start { 0 } else { *k + 1 };
                *t = 0.0;
                if let Some(l) = lines.get(*k).cloned() {
                    // Heard, never subtitled: a station's talk is not (NVForever radio.md §6,
                    // owner's list 5 item 27; the NCR Emergency Radio's "Bravo, come in" every
                    // ten seconds filled the screen, 2026-12-02).
                    if heard {
                        if let Some(v) = &l.voice {
                            self.sound.voice(v, &spawn_job);
                        }
                    }
                } else {
                    let line = *info;
                    match self.game.radio_after(station, line) {
                        Some((next, lines)) => {
                            self.radio_talks[i] = (station, next, lines, usize::MAX, 0.0);
                        }
                        None => {
                            crate::info!("Radio: station {station:08X}'s conversation is over");
                            self.radio_talks.remove(i);
                            continue;
                        }
                    }
                }
            }
            i += 1;
        }
        // Their stations' programmes wait while they are said.
        let held: Vec<u32> = self.radio_talks.iter().map(|t| t.0).collect();
        self.radio.set_held(&held);
    }

    /// The note picked in the Pip-Boy's Notes: a holotape plays (a Voice note's line in its
    /// speaker's voice, a Sound note's sound).
    fn play_note(&mut self, sel: usize) {
        let Some(&note) = self.game.note_ids().get(sel) else { return };
        match self.game.tape_start(note) {
            Some(crate::gametapes::TapeKind::Voice { speaker, lines }) => {
                crate::info!("Holotape {note:08X}: {speaker} ({} responses)", lines.len());
                self.tape = Some((note, lines, usize::MAX, 0.0));
            }
            Some(crate::gametapes::TapeKind::Sound(s)) => {
                let (ear, fwd) = self.view_ray();
                let played = self.sound.scripted(s, None, ear, fwd);
                crate::info!("Holotape {note:08X}: sound {s:08X}{}", if played { "" } else { " (not cooked)" });
            }
            None => {}
        }
    }

    /// The actors the game creates (`crate::gamespawns`): every second, each created
    /// reference in the world that has no drawn actor yet is made one, a copy of its base's
    /// cooked template where the game put it (the peaceful or hostile as the game says);
    /// those gone (deleted, disabled) give their slot back.
    fn spawns_frame(&mut self, dt: f32) {
        use crate::gamespawns::{MAX_BORN, TEMPLATE_CELL};
        self.spawn_in -= dt;
        if self.spawn_in > 0.0 || !self.game.running() {
            return;
        }
        self.spawn_in = 1.0;
        let Some(actors) = self.actors.as_ref() else { return };
        // The things the game made that are only seen (ash piles, mines).
        if !self.props.is_empty() {
            let objs: Vec<nvv_render::actors::SwapObject> = self
                .game
                .created_props(&self.props)
                .into_iter()
                .filter_map(|p| {
                    let (model, s) = self.props.get(&p.base)?;
                    Some(nvv_render::actors::SwapObject { place: p.place, world: nvv_game::loose::placement(p.pos, p.rot, p.scale * s), model: model.clone(), texture: None, shown: true })
                })
                .collect();
            if objs.len() != self.prop_objects.len() {
                crate::info!("Spawns: {} things the game created are drawn (ash piles, mines...)", objs.len());
                let mut a = actors.borrow_mut();
                a.loose.retain(|o| !self.prop_objects.iter().any(|q| q.model == o.model && q.world == o.world));
                a.loose.extend(objs.iter().cloned());
            }
            self.prop_objects = objs;
        }
        if self.spawn_templates.is_empty() {
            let a = actors.borrow();
            self.spawn_templates = a.placed.iter().enumerate().filter(|(_, p)| p.place == nvv_cooked::interiors::Place::Interior(TEMPLATE_CELL)).map(|(i, p)| (p.form_id, i)).collect();
            if self.spawn_templates.is_empty() {
                // Nothing cooked to copy: the next looks only count the props.
                return;
            }
            crate::info!("Spawns: {} actor bases the game's scripts create are cooked as templates", self.spawn_templates.len());
        }
        let born = self.game.created_actors();
        if born.is_empty() && self.spawn_slots.is_empty() {
            return;
        }
        if self.ai_index.is_empty() {
            self.ai_index = actors.borrow().placed.iter().enumerate().map(|(i, p)| (p.form_id, i)).collect();
        }
        let mut a = actors.borrow_mut();
        // Gone: out of the game's world (deleted, disabled, culled).
        let alive: std::collections::HashSet<u32> = born.iter().map(|b| b.r).collect();
        let gone: Vec<u32> = self.spawn_slots.keys().filter(|r| !alive.contains(r)).copied().collect();
        for r in gone {
            if let Some(i) = self.spawn_slots.remove(&r) {
                crate::info!("Spawns: {} ({r:08X}) is gone from the game's world", a.placed[i].name);
                a.hidden.insert(i);
                a.states[i].dead = false;
                a.ragdoll.remove(&i);
                a.placed[i].form_id = 0;
                a.placed[i].place = nvv_cooked::interiors::Place::Interior(TEMPLATE_CELL);
                self.actors_here = None;
                self.ai_index.remove(&r);
                self.everyone.remove(&r);
                self.combat.peaceful.remove(&r);
                if let Some(gai) = self.gai.as_mut() {
                    gai.drop_actor(r);
                }
                self.spawn_free.push(i);
            }
        }
        for b in born {
            if self.spawn_slots.contains_key(&b.r) || self.ai_index.contains_key(&b.r) {
                continue;
            }
            let Some(&t) = self.spawn_templates.get(&b.base) else {
                if self.spawn_unknown.insert(b.base) {
                    crate::warn!("Spawns: the game created an actor of base {:08X} (reference {:08X}) with no cooked template: not drawn", b.base, b.r);
                }
                continue;
            };
            if self.spawn_slots.len() >= MAX_BORN {
                break;
            }
            let mut p = a.placed[t].clone();
            p.form_id = b.r;
            p.place = b.place;
            p.pos = b.pos;
            p.rot = [0.0, 0.0, b.rot_z];
            let st = nvv_render::actors::ActorState { pos: Vec3::from(b.pos), rot_z: b.rot_z, health: p.health.max(1) as f32, max_health: p.health.max(1) as f32, clip: nvv_render::actors::Clip::Idle, anim_t: (b.r % 997) as f32 * 0.37, dead: false, fall: 0.0 };
            let walk = a.walk.get(t).cloned().flatten();
            let no_walk = p.run.is_none() && walk.is_none();
            let (name, aggression) = (p.name.clone(), p.aggression);
            let i = match self.spawn_free.pop() {
                Some(i) => {
                    a.placed[i] = p;
                    a.states[i] = st;
                    a.walk[i] = walk;
                    a.hidden.remove(&i);
                    self.actors_here = None;
                    i
                }
                None => {
                    a.placed.push(p);
                    a.states.push(st);
                    a.walk.push(walk);
                    a.placed.len() - 1
                }
            };
            self.spawn_slots.insert(b.r, i);
            self.ai_index.insert(b.r, i);
            // Its script's see-through look, set before it was placed, read again.
            self.looks_generation = u64::MAX;
            if !self.everyone.is_empty() {
                self.everyone.insert(b.r);
            }
            self.sound.alias_creature(b.r, b.base);
            // As the game has it with the player: a friend stays peaceful, a foe fights.
            if self.game.would_attack_player(b.r) {
                self.combat.peaceful.remove(&b.r);
            } else {
                self.combat.peaceful.insert(b.r);
            }
            let mut walks = false;
            if let (Some(gai), Some(g)) = (self.gai.as_mut(), self.game.game_mut()) {
                if no_walk {
                    gai.cannot_walk.insert(b.r);
                }
                if aggression == 0 {
                    walks = gai.add_actor(g, b.r);
                }
            }
            crate::info!("Spawns: {name} ({:08X}, base {:08X}) appears in {:?} at ({:.0}, {:.0}, {:.0}){}", b.r, b.base, b.place, b.pos[0], b.pos[1], b.pos[2], if walks { ", walking" } else { "" });
        }
    }

    /// The game's knockouts (NVForever unconscious.md): an actor knocked out or set
    /// unconscious by a script lies down (as a body falls) and stays there out of the
    /// fight and the AI; when the game stands it up it rises over a second and the game is
    /// told it is up (`Game::finish_getting_up`).
    /// Weapons knocked from hands and taken up again (`crate::gamedisarm`): the disarms the
    /// frame's hits caused (the weapon falls in front of the actor, drawn and takeable as a
    /// loose item), and the disarmed actors' re-arming: the best weapon they carry, else
    /// (once a second) the nearest weapon lying within reach, run to, stood at for the
    /// pick-up and taken [NVForever `fnv_ai::rearm`: LOOK_SECONDS 1, UNARMED_REACH 4096,
    /// REACH_HEIGHT 256, PICKUP_SECONDS 0.6, FETCH_SECONDS 20].
    fn disarm_frame(&mut self, dt: f32) {
        const UNARMED_REACH: f32 = 4096.0;
        const REACH_HEIGHT: f32 = 256.0;
        const PICKUP_SECONDS: f32 = 0.6;
        const FETCH_SECONDS: f32 = 20.0;
        let disarms = crate::gamedisarm::take_disarms();
        if self.actors.is_none() || !self.game.running() {
            return;
        }
        if self.ai_index.is_empty() {
            self.ai_index = self.actors.as_ref().unwrap().borrow().placed.iter().enumerate().map(|(i, p)| (p.form_id, i)).collect();
        }
        for r in disarms {
            if let Some(&i) = self.ai_index.get(&r.0) {
                self.disarm_actor(i, r.0, r.1);
            }
        }
        // The fetches under way.
        let ids: Vec<u32> = self.fetching.keys().copied().collect();
        for r in ids {
            let Some(&i) = self.ai_index.get(&r) else { continue };
            let (gone, pos, name) = {
                let a = self.actors.as_ref().unwrap().borrow();
                (a.states[i].dead || a.hidden.contains(&i) || a.states[i].fall > 0.0, a.states[i].pos, a.placed[i].name.clone())
            };
            let Some(f) = self.fetching.get_mut(&r) else { continue };
            f.since += dt;
            let (wr, base, at, k) = (f.r, f.base, f.at, f.k);
            let lies = self.game.weapon_lies(r, wr, base, at.to_array()) && !self.loose.objs.get(k).is_some_and(|o| o.taken);
            if gone || !self.combat.arms.hostile.contains_key(&r) || f.since > FETCH_SECONDS || !lies {
                crate::info!("Rearm: {name} gives up going for {wr:08X}");
                self.fetching.remove(&r);
                self.combat.fetch.remove(&r);
                self.fetch_given_up.insert((r, wr));
                continue;
            }
            if (pos - at).truncate().length() <= nvv_game::combat::FETCH_REACH + 10.0 {
                f.standing += dt;
                if f.standing >= PICKUP_SECONDS {
                    self.fetching.remove(&r);
                    self.combat.fetch.remove(&r);
                    if self.game.pick_up_weapon(r, wr, base, at.to_array()) {
                        if let Some(o) = self.loose.objs.get_mut(k) {
                            o.taken = true;
                        }
                        self.loose_phys.remove(wr);
                        self.loose_check = 0.0;
                        // The fight's gear look puts it in the hand.
                        self.combat.arms.hostile.insert(r, None);
                        crate::info!("Rearm: {name} picks up {} ({wr:08X})", self.loose.name(k));
                    } else {
                        self.fetch_given_up.insert((r, wr));
                        crate::info!("Rearm: {name} could not pick up {wr:08X}");
                    }
                }
            }
        }
        self.rearm_in -= dt;
        if self.rearm_in > 0.0 {
            return;
        }
        // A few actors a look, a look every third of a second: each comes round about once
        // a second in a small fight.
        const LOOKS: usize = 3;
        self.rearm_in = 0.33;
        // Those fighting with nothing in the hand (not those known never to take one up).
        let mut unarmed: Vec<u32> = self.combat.arms.hostile.iter().filter(|(r, g)| g.is_none() && !self.fetching.contains_key(r) && !self.rearm_never.contains(r)).map(|(r, _)| *r).collect();
        unarmed.sort_unstable();
        let n = unarmed.len();
        let start = if n == 0 { 0 } else { self.rearm_cursor % n };
        self.rearm_cursor = self.rearm_cursor.wrapping_add(LOOKS);
        let unarmed: Vec<u32> = (0..n.min(LOOKS)).map(|j| unarmed[(start + j) % n]).collect();
        for r in unarmed {
            let Some(&i) = self.ai_index.get(&r) else { continue };
            let (skip, pos, place, held, name) = {
                let a = self.actors.as_ref().unwrap().borrow();
                (a.states[i].dead || a.hidden.contains(&i) || a.states[i].fall > 0.0, a.states[i].pos, a.placed[i].place, a.held.contains_key(&i), a.placed[i].name.clone())
            };
            if skip || held {
                continue;
            }
            if !self.game.rearms(r) {
                self.rearm_never.insert(r);
                continue;
            }
            // What it carries: looked at once (again after the next disarm).
            if self.carried_tried.insert(r) {
                if let Some(w) = self.game.take_up_best_carried(r) {
                    crate::info!("Rearm: {name} takes up its {w:08X}");
                    continue;
                }
            }
            let mut near = Vec::new();
            self.loose.near(place, pos, UNARMED_REACH, &mut near);
            let claimed: Vec<u32> = self.fetching.values().map(|f| f.r).collect();
            let mut best: Option<(usize, f32)> = None;
            for k in near {
                let o = &self.loose.objs[k];
                if o.taken || o.disabled || !o.item || (o.pos.z - pos.z).abs() > REACH_HEIGHT || claimed.contains(&o.form_id) || self.fetch_given_up.contains(&(r, o.form_id)) {
                    continue;
                }
                let base = o.base;
                let weapon = match self.weapon_bases.get(&base) {
                    Some(w) => *w,
                    None => {
                        let w = self.game.is_weapon_item(base);
                        self.weapon_bases.insert(base, w);
                        w
                    }
                };
                if !weapon || self.game.ref_shown(o.form_id) == Some(false) || !self.game.may_take(r, o.form_id) {
                    continue;
                }
                let d = (o.pos - pos).truncate().length();
                if best.is_none_or(|b| d < b.1) {
                    best = Some((k, d));
                }
            }
            let Some((k, d)) = best else { continue };
            let o = &self.loose.objs[k];
            let at = self.loose_phys.pose(o.form_id).map_or(o.pos, |m| m.w_axis.truncate());
            crate::info!("Rearm: {name} goes for {} ({:08X}), {d:.0} units off", self.loose.name(k), o.form_id);
            self.fetching.insert(r, Fetching { k, r: o.form_id, base: o.base, at, since: 0.0, standing: 0.0 });
            self.combat.fetch.insert(r, at);
        }
        // A fight over: what was given up may be gone for again.
        if self.combat.arms.hostile.is_empty() {
            self.fetch_given_up.clear();
            self.carried_tried.clear();
        }
    }

    /// Actor `i` (reference `r`) drops the weapon in its hand (`why` for the log): it falls
    /// in front of it, a loose item from now on.
    fn disarm_actor(&mut self, i: usize, r: u32, why: &str) {
        let Some(actors) = self.actors.as_ref() else { return };
        let (held, place, name) = {
            let a = actors.borrow();
            (a.held.contains_key(&i), a.placed[i].place, a.placed[i].name.clone())
        };
        let weapon = self.combat.arms.hostile.get(&r).copied().flatten().or_else(|| self.game.equipped_gun(r, &self.combat.arms.guns));
        let Some(w) = weapon.filter(|_| held) else { return };
        let Some(d) = self.game.npc_drop_weapon(r, w) else { return };
        if let Some(actors) = self.actors.as_ref() {
            let mut a = actors.borrow_mut();
            a.held.remove(&i);
            a.overlay.remove(&i);
            a.full_attack(i, None);
        }
        if self.combat.arms.hostile.contains_key(&r) {
            self.combat.arms.hostile.insert(r, None);
        }
        // Disarmed: what it carries is looked at again.
        self.carried_tried.remove(&r);
        let like = self.loose.objs.iter().position(|o| o.base == d.base);
        let model = like.map(|k| self.loose.model(k).to_string()).or_else(|| self.combat.arms.guns.get(&w).map(|g| g.model.clone()));
        if let Some(model) = model {
            self.loose.add(d.reference, d.base, place, Vec3::from(d.pos), d.rot, &model, &d.name, like);
            self.loose_check = 0.0;
        }
        crate::info!("Disarm: {name} ({why}) drops its {} ({w:08X}): reference {:08X}", d.name, d.reference);
    }

    fn knockouts_frame(&mut self, dt: f32) {
        if !self.game.running() || self.actors.is_none() {
            return;
        }
        if self.out_cold_in - dt <= 0.0 {
            // The player's own look and armour, every half second.
            self.refresh_player_layers(false);
        }
        let Some(actors) = self.actors.as_ref() else { return };
        self.out_cold_in -= dt;
        if self.out_cold_in <= 0.0 {
            self.out_cold_in = 0.5;
            let here = self.here();
            let eye = self.eye;
            let near: Vec<(usize, u32)> = {
                let a = actors.borrow();
                self.nearby.actors.iter().copied().filter(|&i| i < a.placed.len() && a.placed[i].place == here && !a.states[i].dead && !a.hidden.contains(&i) && a.states[i].pos.distance(eye) < 6000.0).map(|i| (i, a.placed[i].form_id)).collect()
            };
            // Clothes the game changed: drawn in layers.
            for &(i, r) in &near {
                if !self.outfits.has(r) {
                    continue;
                }
                let armour = self.game.equipped_armour(r);
                if let Some((layers, changed)) = self.outfits.dress(r, &armour) {
                    let mut a = actors.borrow_mut();
                    if changed {
                        crate::info!("Outfit: {} wears {:?}{}", a.placed[i].name, armour.iter().map(|x| format!("{x:08X}")).collect::<Vec<_>>(), if layers.is_some() { " (drawn in layers)" } else { " (as cooked)" });
                    }
                    match layers {
                        Some(l) => {
                            a.layers.insert(i, l);
                        }
                        None => {
                            a.layers.remove(&i);
                        }
                    }
                }
            }
            // The weapon in hand follows the game: one a script gave or equipped
            // (EquipItem, a quest's new gun) shows when New Vitas cooked it.
            for &(i, r) in &near {
                if self.combat.arms.hostile.contains_key(&r) {
                    continue;
                }
                let Some(g) = self.game.equipped_gun(r, &self.combat.arms.guns) else { continue };
                let model = self.combat.arms.guns.get(&g).map(|x| x.model.clone());
                let mut a = actors.borrow_mut();
                if let Some(m) = model.filter(|m| a.held.get(&i) != Some(m)) {
                    crate::info!("Weapon: {} now holds {g:08X} (the game's)", a.placed[i].name);
                    a.held.insert(i, m);
                }
            }
            for (i, r) in near {
                let (lying, rising) = self.game.out_cold(r);
                let was = self.out_cold.get(&i).copied();
                // Alive, not out cold in the game, yet part-fallen: stood up again (the fight
                // leaves a fallen living actor alone, so it would stay frozen).
                if !lying && !rising && was.is_none() {
                    let mut a = actors.borrow_mut();
                    if !a.states[i].dead && a.states[i].fall > 0.0 {
                        crate::info!("NPCs: {} was part-fallen but alive and awake: stood up", a.placed[i].name);
                        a.states[i].fall = 0.0;
                    }
                }
                if lying && was != Some(false) {
                    if was.is_none() {
                        crate::info!("Knockout: {} is out cold", actors.borrow().placed[i].name);
                        if let Some(ai) = self.gai.as_mut() {
                            ai.drop_actor(r);
                        }
                    }
                    self.out_cold.insert(i, false);
                } else if (rising || (!lying && was == Some(false))) && was.is_some() {
                    if was == Some(false) {
                        crate::info!("Knockout: {} gets up", actors.borrow().placed[i].name);
                    }
                    self.out_cold.insert(i, true);
                }
            }
        }
        // Down over 0.6 s, up over 1 s.
        let mut a = actors.borrow_mut();
        let mut up = Vec::new();
        for (&i, &rising) in self.out_cold.iter() {
            let Some(s) = a.states.get_mut(i) else { continue };
            if s.dead {
                up.push((i, None));
                continue;
            }
            if rising {
                s.fall = (s.fall - dt).max(0.0);
                if s.fall <= 0.0 {
                    up.push((i, Some(a.placed[i].form_id)));
                }
            } else {
                s.fall = (s.fall.max(0.001) + dt / 0.6).min(1.0);
            }
        }
        drop(a);
        for (i, r) in up {
            self.out_cold.remove(&i);
            if let Some(r) = r {
                self.game.finish_getting_up(r);
                // Back to its packages.
                if let (Some(gai), Some(g)) = (self.gai.as_mut(), self.game.game_mut()) {
                    let _ = gai.ai.add(g, fnv_sim::FormId(r));
                }
            }
        }
    }

    /// The objects that move in place (`crate::gameobjects`): the groups scripts ask for,
    /// the doors' swings, their sounds and what the renderer draws.
    fn objects_frame(&mut self, dt: f32) {
        // The doors that open in place join the things CROSS uses (once).
        if !self.objects_listed {
            self.objects_listed = true;
            let doors = self.objects.doors();
            crate::info!("Doors that open in place: {}", doors.len());
            self.activators.extend(doors);
        }
        let Some(actors) = self.actors.as_ref() else { return };
        let place = self.here();
        let (ear, fwd) = self.view_ray();
        for l in self.objects.frame(&mut self.game, place, dt, &mut actors.borrow_mut(), &mut self.sound, ear, fwd) {
            crate::info!("{l}");
        }
    }

    /// The face of whoever says a line now (`crate::gamelips`), by the voice's time.
    fn lips_frame(&mut self, dt: f32) {
        let line = self.game.lip_line(1200.0);
        let Some(actors) = self.actors.as_ref() else { return };
        let line = line.and_then(|l| Some((*self.ai_index.get(&l.speaker.0)?, l.key, l.emotion, l.value)));
        let waiting = self.sound.voice_decoding();
        let near: Vec<usize> = {
            let a = actors.borrow();
            let here = self.here();
            let eye = self.eye;
            let mut v: Vec<(f32, usize)> = self
                .nearby
                .actors
                .iter()
                .copied()
                .filter(|&i| i < a.placed.len() && a.placed[i].place == here && !a.states[i].dead && !a.hidden.contains(&i))
                .map(|i| (a.states[i].pos.distance(eye), i))
                .filter(|(d, _)| *d < crate::gamelips::IDLE_REACH)
                .collect();
            v.sort_by(|x, y| x.0.total_cmp(&y.0));
            v.into_iter().map(|(_, i)| i).collect()
        };
        if let Some(l) = self.lips.frame(&mut self.renderer, &mut actors.borrow_mut(), line, waiting, &near, dt) {
            crate::info!("{l}");
        }
    }

    fn npc_ai(&mut self, dt: f32, paused: bool) {
        use crate::gameai::Area;
        if !self.game.running() {
            return;
        }
        if self.ai_index.is_empty() {
            if let Some(a) = &self.actors {
                self.ai_index = a.borrow().placed.iter().enumerate().map(|(i, p)| (p.form_id, i)).collect();
            }
        }
        // Who has no walk or run clip stays where it is (`GameAi::cannot_walk`).
        if let (Some(gai), Some(a)) = (self.gai.as_mut(), &self.actors) {
            if gai.cannot_walk.is_empty() {
                let a = a.borrow();
                gai.cannot_walk = a.placed.iter().enumerate().filter(|(i, p)| p.run.is_none() && a.walk.get(*i).is_none_or(|w| w.is_none())).map(|(_, p)| p.form_id).collect();
                crate::info!("NPC AI: {} placed actors have no walk or run clip and stay put (ravens, turrets...)", gai.cannot_walk.len());
            }
        }
        self.follow_teammates();
        let Some(actors) = self.actors.as_ref() else { return };
        let here = self.here();
        if self.ai_index.is_empty() {
            self.ai_index = actors.borrow().placed.iter().enumerate().map(|(i, p)| (p.form_id, i)).collect();
        }
        let talking_to = self.live.as_ref().map(|l| l.actor);
        if self.seats_by_ref.is_empty() && !self.seats.is_empty() {
            for (k, s) in self.seats.iter().enumerate() {
                self.seats_by_ref.entry(s.0).or_default().push(k);
            }
        }
        let Some(g) = self.game.game_mut() else { return };
        // Who is in the world and who is dead: all of them once, then STATUS_BATCH actors a
        // frame (all of them every second or two; checking all at once took 30 ms on the
        // Vita, 2026-11-28).
        {
            let mut a = actors.borrow_mut();
            let n = a.placed.len().max(1);
            let first = !self.status_done;
            let count = if first { n } else { STATUS_BATCH.min(n) };
            let feet = self.body.pos;
            let (mut shown, mut gone, mut died) = (Vec::new(), Vec::new(), Vec::new());
            let mut raised: Vec<(usize, String)> = Vec::new();
            let mut turned: Vec<(usize, u32)> = Vec::new();
            let mut lying = 0;
            for _ in 0..count {
                let i = self.status_next % n;
                self.status_next = (i + 1) % n;
                if i >= a.placed.len() || a.placed[i].place != here {
                    continue;
                }
                let id = fnv_sim::FormId(a.placed[i].form_id);
                let present = g.present(id) && !g.culled(id);
                let was = !a.hidden.contains(&i);
                if present && !was {
                    a.hidden.remove(&i);
                    shown.push(a.placed[i].name.clone());
                } else if !present && was {
                    a.hidden.insert(i);
                    gone.push(a.placed[i].name.clone());
                }
                // NVForever's rule for whether it would attack the player: every one at the
                // start; after it the nearby ones a few a frame (below: the check reads
                // factions and crimes, 5 µs on the PC, about 100 on the Vita).
                if first && present && !a.states[i].dead && a.states[i].pos.distance(feet) < 8000.0 {
                    if g.would_attack(id, fnv_sim::FormId::PLAYER_REF) {
                        self.combat.peaceful.remove(&id.0);
                    } else if !self.combat.arms.hostile.contains_key(&id.0) || first {
                        self.combat.peaceful.insert(id.0);
                    }
                }
                // NVForever has it fighting the player: New Vitas's fight takes it (its AI
                // walked such actors up to the player, who never attacked: 2026-11-28).
                if present && !a.states[i].dead && !self.combat.arms.hostile.contains_key(&id.0) && g.awareness.actors.get(&id).is_some_and(|w| w.state.in_combat() && w.targets.contains_key(&fnv_sim::FormId::PLAYER_REF)) {
                    turned.push((i, id.0));
                }
                // Alive again in the game (a script's ResurrectActor: 76 quests use it): up
                // from where it lay, out of its ragdoll [NVForever resurrect.rs].
                if present && !g.is_dead(id) && a.states[i].dead {
                    let s = &mut a.states[i];
                    s.dead = false;
                    s.fall = 0.0;
                    s.health = s.max_health.max(1.0);
                    s.clip = nvv_render::actors::Clip::Idle;
                    a.ragdoll.remove(&i);
                    raised.push((i, a.placed[i].name.clone()));
                }
                if present && g.is_dead(id) && !a.states[i].dead {
                    let near = a.states[i].pos.distance(feet) < 3000.0;
                    let s = &mut a.states[i];
                    s.dead = true;
                    s.health = 0.0;
                    if first || !near {
                        // A corpse as placed (or a death out of sight): it lies, no ragdoll
                        // (440 at once fell through unloaded ground, 2026-11-28).
                        s.fall = 1.0;
                        lying += 1;
                    } else {
                        died.push((i, a.placed[i].name.clone()));
                    }
                }
            }
            if !first {
                let near = &self.nearby.actors;
                let m = near.len();
                let mut budget = ATTACK_CHECKS;
                let mut looked = 0;
                while budget > 0 && looked < m {
                    let i = near[self.attack_next % m];
                    self.attack_next = self.attack_next.wrapping_add(1);
                    looked += 1;
                    if i >= a.placed.len() || a.states[i].dead || a.hidden.contains(&i) || a.states[i].pos.distance(feet) > ATTACK_RANGE {
                        continue;
                    }
                    budget -= 1;
                    let id = fnv_sim::FormId(a.placed[i].form_id);
                    if g.would_attack(id, fnv_sim::FormId::PLAYER_REF) {
                        self.combat.peaceful.remove(&id.0);
                    } else if !self.combat.arms.hostile.contains_key(&id.0) {
                        self.combat.peaceful.insert(id.0);
                    }
                }
            }
            // Who fights whom among the actors near, as NVForever's combat AI has it (not the
            // player: that fight is above): New Vitas's fight moves them and lands their
            // blows (`Combat::rivals`).
            {
                let old = std::mem::take(&mut self.combat.rivals);
                for &i in &self.nearby.actors {
                    if i >= a.placed.len() || a.states[i].dead || a.hidden.contains(&i) || a.placed[i].place != here {
                        continue;
                    }
                    let id = fnv_sim::FormId(a.placed[i].form_id);
                    if self.combat.arms.hostile.contains_key(&id.0) || self.combat.fleeing.contains_key(&id.0) {
                        continue;
                    }
                    let Some(t) = g.combat_target_of(id).filter(|t| *t != fnv_sim::FormId::PLAYER_REF) else { continue };
                    let Some(&j) = self.ai_index.get(&t.0) else { continue };
                    if j >= a.placed.len() || a.states[j].dead || a.placed[j].place != here {
                        continue;
                    }
                    let weapon = match old.get(&id.0) {
                        Some(&(_, w)) => w,
                        None => {
                            let w = g
                                .world
                                .peek(id)
                                .and_then(|s| s.inventory.as_ref())
                                .and_then(|inv| inv.equipped().into_iter().find(|w| self.combat.arms.guns.contains_key(&w.0) || self.combat.arms.attacks.contains_key(&w.0)))
                                .map(|w| w.0);
                            crate::info!("NPC fight: {} fights {} (NVForever), {}", a.placed[i].name, a.placed[j].name, if w.is_some() { "armed" } else { "up close" });
                            w
                        }
                    };
                    self.combat.rivals.insert(id.0, (j, weapon));
                }
            }
            for &(i, r) in &turned {
                let gun = g
                    .world
                    .peek(fnv_sim::FormId(r))
                    .and_then(|s| s.inventory.as_ref())
                    .and_then(|inv| inv.equipped().into_iter().find(|w| self.combat.arms.guns.contains_key(&w.0)))
                    .map(|w| w.0);
                self.combat.arms.hostile.insert(r, gun);
                self.combat.peaceful.remove(&r);
                crate::info!("NPCs: {} fights the player (NVForever), {}", a.placed[i].name, if gun.is_some() { "with a gun" } else { "up close" });
            }
            drop(a);
            if first {
                self.status_done = true;
                crate::info!("NPCs: {lying} lie dead as NVForever has them (corpses placed dead)");
            }
            if !shown.is_empty() || !gone.is_empty() {
                crate::info!("NPCs: {} enabled by the game {:?}, {} disabled {:?}", shown.len(), shown.iter().take(6).collect::<Vec<_>>(), gone.len(), gone.iter().take(6).collect::<Vec<_>>());
            }
            for (i, name) in raised {
                let id = actors.borrow().placed[i].form_id;
                if let Ok(mut r) = self.ragdolls.lock() {
                    r.remove(id);
                }
                self.pending_rag.retain(|&k| k != i);
                crate::info!("NPCs: {name} is alive again in NVForever's game (resurrected)");
                if self.respawned.remove(&id) {
                    self.respawn_pending.push((i, id));
                }
            }
            for (i, name) in died {
                crate::info!("NPCs: {name} died in NVForever's game");
                self.pending_rag.push(i);
                // The kill goes by the same odds of taking a part as the player's, and leaves
                // blood where it fell.
                let (pos, away) = {
                    let a = actors.borrow();
                    (a.states[i].pos, a.states[i].pos - self.body.pos)
                };
                let dir = Vec3::new(away.x, away.y, 0.0).normalize_or_zero();
                // The blow that killed it, as the game recorded it (another actor's shot, a
                // script's hit): its weapon's On Hit and the part it struck, so a kill not
                // the player's takes a limb by the same rule [NVForever dismemberment.md §2].
                let rf = actors.borrow().placed[i].form_id;
                let (on_hit, part, by_player) = match self.game.last_hit(rf) {
                    Some((weapon, loc, by_player)) => {
                        let part = (loc > 0)
                            .then(|| self.game.ref_base(rf).and_then(|b| self.gore.of_base(b)).and_then(|d| d.parts.iter().find(|p| p.location() == loc)).and_then(|p| p.name.clone()))
                            .flatten();
                        (if weapon != 0 { crate::gamegore::weapon_on_hit(weapon) } else { fnv_combat::dismember::OnHit::Normal }, part, by_player)
                    }
                    None => (fnv_combat::dismember::OnHit::Normal, None, false),
                };
                self.gore_events.push(crate::gamegore::GoreEvent { actor: i, part, bone: None, corpse: false, on_hit, dir, scripted: None, by_player });
                self.decal_casts.push(nvv_game::decals::Cast { at: pos, dir: Vec3::ZERO, marks: 1, size: 90.0 });
                if let Some(ai) = self.gai.as_mut() {
                    ai.drop_actor(actors.borrow().placed[i].form_id);
                }
            }
        }
        let Some(gai) = self.gai.as_mut() else { return };
        let Some(g) = self.game.game_mut() else { return };
        // The loaded area: the interior, or the 5 x 5 cells around the player's.
        // The loaded area: the interior, or the 5 x 5 cells around the player's; it moves
        // only once the player is more than a cell from its centre (walking along a cell's
        // edge rebuilt it, and moved its walkers, again and again).
        let area = match &self.inside {
            Some((cell, ..)) => Area::Int(*cell),
            None => {
                let (x, y) = ((self.body.pos.x / 4096.0).floor() as i32, (self.body.pos.y / 4096.0).floor() as i32);
                match gai.area {
                    Some(Area::Ext(w, cx, cy)) if w == self.world && (x - cx).abs() <= 1 && (y - cy).abs() <= 1 => Area::Ext(w, cx, cy),
                    _ => Area::Ext(self.world, x, y),
                }
            }
        };
        if gai.want(area) {
            let linked = gai.linked_for(area);
            let list: Vec<(u32, [f32; 3], bool)> = {
                let a = actors.borrow();
                (0..a.placed.len())
                    .filter_map(|i| {
                        let pos = a.states[i].pos.to_array();
                        // Here, or behind one of the area's doors (low process).
                        let behind = a.placed[i].place != here && crate::gameai::GameAi::in_linked(&linked, a.placed[i].place, pos);
                        // The unaggressive, and the player's teammates whatever their
                        // aggression (Rex): NVForever's packages walk them (a companion's Follow).
                        let ok = (a.placed[i].place == here || behind) && !a.states[i].dead && !a.hidden.contains(&i) && (a.placed[i].aggression == 0 || g.is_teammate(fnv_sim::FormId(a.placed[i].form_id))) && !self.combat.arms.hostile.contains_key(&a.placed[i].form_id) && !self.combat.fleeing.contains_key(&a.placed[i].form_id);
                        ok.then_some((a.placed[i].form_id, pos, behind))
                    })
                    .collect()
            };
            if let Some(l) = gai.enter(g, &list, self.trip) {
                self.trip = false;
                crate::info!("{l}");
            }
        }
        if !paused && g.dialogue.is_none() && talking_to.is_none() {
            for l in gai.step(g, dt) {
                crate::info!("{l}");
            }
        }
        // Drawn where the AI has them; a fight (New Vitas's) takes an actor over.
        let mut a = actors.borrow_mut();
        let walkers: Vec<u32> = gai.ai.agents.keys().map(|k| k.0).collect();
        let mut npc_sounds: Vec<(String, Vec3)> = Vec::new();
        self.npc_tick = self.npc_tick.wrapping_add(1);
        for r in walkers {
            let Some(&i) = self.ai_index.get(&r) else { continue };
            if a.states[i].dead || a.hidden.contains(&i) {
                gai.drop_actor(r);
                continue;
            }
            if self.combat.arms.hostile.contains_key(&r) || self.combat.fleeing.contains_key(&r) {
                let s = a.states[i];
                gai.hand_back(g, r, s.pos.to_array(), s.rot_z);
                continue;
            }
            let Some((feet, heading)) = gai.feet(r) else { continue };
            // Through a door (its walk, or its low process behind one): drawn in the place
            // it is now in.
            if let Some(p) = gai.place_of(r).filter(|p| *p != a.placed[i].place) {
                crate::info!("{} goes through a door into {:?} at ({:.0}, {:.0}, {:.0})", a.placed[i].name, p, feet[0], feet[1], feet[2]);
                a.placed[i].place = p;
                a.states[i].pos = Vec3::from(feet);
                self.actors_here = None;
            }
            if talking_to == Some(i) {
                // Still drawn (one seated stays seated while it talks).
                self.npc_seen.insert(i, self.npc_tick);
                // The one the player talks to stands where it is, idle.
                let s = &mut a.states[i];
                if s.clip == nvv_render::actors::Clip::Walk || s.clip == nvv_render::actors::Clip::Run {
                    s.clip = nvv_render::actors::Clip::Idle;
                    s.anim_t = 0.0;
                }
                continue;
            }
            let s = &mut a.states[i];
            let new = Vec3::from(feet);
            let moved = (new - s.pos).truncate().length();
            // A jump (a door, a script's MoveTo) is no walk.
            let speed = if moved > 400.0 { 0.0 } else { moved / dt.max(1e-3) };
            let v = self.ai_speed.entry(i).or_insert(0.0);
            *v += (speed - *v) * (dt * 6.0).min(1.0);
            s.pos = new;
            if talking_to != Some(i) {
                s.rot_z = heading;
            }
            // On furniture (its package sat it down: Doc Mitchell in his chair for the psych
            // test; NVForever furniture.md §3-4, §7): it gets on by the entry point nearest
            // it with its getting-on clip, plays the marker's loop on the seat facing out of
            // it, and gets off with its getting-off clip, held there meanwhile, to stand at
            // the entry point with its back to the furniture. An actor drawn anew already on
            // it is put straight into the loop. Clips: the human skeleton's (a woman's where
            // the IDLE tree gives her one); others play their skeleton's seated loop.
            let using = gai.ai.agents.get(&fnv_sim::FormId(r)).and_then(|ag| ag.using).map(|f| f.0);
            let fresh = self.npc_seen.insert(i, self.npc_tick) != Some(self.npc_tick.wrapping_sub(1));
            if self.npc_seats.get(&i).is_some_and(|n| using.is_some_and(|u| u != n.r)) {
                self.npc_seats.remove(&i);
                a.set_seat_clip(i, None);
            }
            if let (Some(fr), false) = (using, self.npc_seats.contains_key(&i)) {
                let near = self.seats_by_ref.get(&fr).and_then(|ks| ks.iter().copied().min_by(|&p, &q| self.seats[p].2.distance_squared(new).total_cmp(&self.seats[q].2.distance_squared(new))));
                if let Some(k) = near {
                    let human = a.sit.contains_key(&a.placed[i].skeleton);
                    let female = human && g.actor_female(fnv_sim::FormId(r));
                    let marker = self.seats[k].4;
                    let on = human.then(|| pick_move(&self.furniture_moves, marker, false, female)).flatten();
                    let phase = if on.is_some() && !fresh { SeatPhase::On } else { SeatPhase::Loop };
                    self.npc_seats.insert(i, NpcSeat { r: fr, k, phase, t: 0.0, female, human, sounds: 0 });
                    g.set_furniture_use(fnv_sim::FormId(r), Some(fnv_game::game::FurnitureUse { reference: fnv_sim::FormId(fr), marker_id: marker, state: if phase == SeatPhase::On { crate::gameterm::GETTING_ON } else { 3 } }));
                    let s = &mut a.states[i];
                    s.clip = nvv_render::actors::Clip::Sit;
                    s.anim_t = 0.0;
                }
            }
            if using.is_none() && self.npc_seats.get(&i).is_some_and(|n| n.phase != SeatPhase::Off) {
                let n = self.npc_seats.get_mut(&i).unwrap();
                let marker = self.seats[n.k].4;
                if n.human && pick_move(&self.furniture_moves, marker, true, n.female).is_some() {
                    n.phase = SeatPhase::Off;
                    n.t = 0.0;
                    n.sounds = 0;
                    a.states[i].anim_t = 0.0;
                    gai.held.insert(r, (feet, heading));
                    g.set_furniture_use(fnv_sim::FormId(r), Some(fnv_game::game::FurnitureUse { reference: fnv_sim::FormId(n.r), marker_id: marker, state: crate::gameterm::GETTING_OFF }));
                } else {
                    self.npc_seats.remove(&i);
                    a.set_seat_clip(i, None);
                    a.states[i].clip = nvv_render::actors::Clip::Idle;
                }
            }
            if let Some(n) = self.npc_seats.get_mut(&i) {
                let (entry, seat_heading, marker) = (self.seats[n.k].2, self.seats[n.k].3, self.seats[n.k].4);
                let (sn, cs) = seat_heading.sin_cos();
                let turn = |v: [f32; 2]| Vec3::new(v[0] * cs + v[1] * sn, -v[0] * sn + v[1] * cs, 0.0);
                let moving = match n.phase {
                    SeatPhase::On => pick_move(&self.furniture_moves, marker, false, n.female),
                    SeatPhase::Off => pick_move(&self.furniture_moves, marker, true, n.female),
                    SeatPhase::Loop => None,
                };
                let s = &mut a.states[i];
                s.clip = nvv_render::actors::Clip::Sit;
                match moving {
                    Some(mv) => {
                        // Getting on or off: the root follows the clip's `Bip01` from the
                        // entry point, turned the entry's way.
                        n.t += dt;
                        let t = n.t.min(mv.len);
                        let bip = mv.at(t);
                        let first = mv.at(0.0);
                        s.pos = entry + turn([bip[0] - first[0] - mv.start[0], bip[1] - first[1] - mv.start[1]]);
                        s.rot_z = seat_heading;
                        s.anim_t = t.min((mv.len - 0.02).max(0.0));
                        while let Some((at, name)) = mv.sounds.get(n.sounds) {
                            if *at > t {
                                break;
                            }
                            n.sounds += 1;
                            npc_sounds.push((name.clone(), entry + turn(bip) + Vec3::Z * 40.0));
                        }
                        let clip = mv.clip.clone();
                        if n.t < mv.len {
                            a.set_seat_clip(i, Some(&clip));
                        } else if n.phase == SeatPhase::On {
                            n.phase = SeatPhase::Loop;
                            n.t = 0.0;
                            a.states[i].anim_t = 0.0;
                            g.set_furniture_use(fnv_sim::FormId(r), Some(fnv_game::game::FurnitureUse { reference: fnv_sim::FormId(n.r), marker_id: marker, state: 3 }));
                        } else {
                            // Off: standing at the entry point, back to the furniture.
                            let start_turn = pick_move(&self.furniture_moves, marker, false, n.female).map_or(mv.turns.1, |m| m.turns.0);
                            let facing = (seat_heading - (mv.turns.1 - start_turn)).rem_euclid(std::f32::consts::TAU);
                            let stand = entry + turn(mv.at(mv.len));
                            gai.held.remove(&r);
                            gai.release_at(r, [stand.x, stand.y, feet[2]], facing);
                            g.set_furniture_use(fnv_sim::FormId(r), None);
                            self.npc_seats.remove(&i);
                            a.set_seat_clip(i, None);
                            let s = &mut a.states[i];
                            s.pos = Vec3::new(stand.x, stand.y, feet[2]);
                            s.rot_z = facing;
                            s.clip = nvv_render::actors::Clip::Idle;
                            s.anim_t = 0.0;
                            a.cut(i);
                            continue;
                        }
                    }
                    None => {}
                }
                if let Some(n) = self.npc_seats.get(&i).filter(|n| n.phase == SeatPhase::Loop) {
                    // The loop: the marker's own (cooked for the human skeleton) where the
                    // getting-on clip leaves the body, else the skeleton's seated loop.
                    let own = n.human.then(|| self.player_furniture.get(&marker)).flatten();
                    let (at, facing) = match own {
                        Some((_, x, y, stop, looped)) => (entry + turn([*x, *y]), (seat_heading - (stop - looped)).rem_euclid(std::f32::consts::TAU)),
                        None => seat_frame(entry, seat_heading, marker),
                    };
                    let clip = own.map(|o| o.0.clone());
                    a.set_seat_clip(i, clip.as_deref());
                    let s = &mut a.states[i];
                    s.pos = at;
                    s.rot_z = facing;
                }
                continue;
            }
            let s = &mut a.states[i];
            if s.clip != nvv_render::actors::Clip::Attack {
                use nvv_render::actors::Clip;
                // With a margin each way, so a speed near a threshold does not switch clips
                // (each switch starts the clip again).
                let clip = if talking_to == Some(i) {
                    Clip::Idle
                } else {
                    match s.clip {
                        Clip::Run if *v > 170.0 => Clip::Run,
                        Clip::Walk if *v > 230.0 => Clip::Run,
                        Clip::Walk if *v > 10.0 => Clip::Walk,
                        _ if *v > 230.0 => Clip::Run,
                        _ if *v > 30.0 => Clip::Walk,
                        Clip::Run if *v > 10.0 => Clip::Walk,
                        _ => Clip::Idle,
                    }
                };
                if s.clip != clip {
                    s.clip = clip;
                    s.anim_t = 0.0;
                }
                // The clip played at the pace of the walk (the fight's update adds one dt; this
                // adds the rest): a walk at NVForever's NPC_WALK and a run at NPC_RUN are the
                // clips' own paces [hypothesis: the clips were made for those speeds].
                let natural = match clip {
                    Clip::Walk => Some(fnv_ai::NPC_WALK),
                    Clip::Run => Some(fnv_ai::NPC_RUN),
                    _ => None,
                };
                if let Some(n) = natural {
                    let rate = (*v / n).clamp(0.6, 1.8);
                    s.anim_t += dt * (rate - 1.0);
                }
            }
        }
        // One no longer drawn here gives its furniture up (drawn again on it, it is put
        // straight back in the loop).
        let tick = self.npc_tick;
        let gone: Vec<usize> = self.npc_seats.keys().copied().filter(|i| self.npc_seen.get(i) != Some(&tick)).collect();
        for i in gone {
            self.npc_seats.remove(&i);
            a.set_seat_clip(i, None);
            gai.held.remove(&a.placed[i].form_id);
        }
        drop(a);
        // The furniture clips' sounds, where the body is.
        for (name, at) in npc_sounds {
            if let Some(id) = self.game.form_by_edid(&name) {
                let (ear, fwd) = self.view_ray();
                self.sound.scripted(id, Some(at), ear, fwd);
            }
        }
    }

    /// What was taken from a body or a container (NVForever's inventory): logged, shown,
    /// and a gun New Vitas has cooked joins the carried ones.
    fn after_taking(&mut self, from: &str, got: Vec<(String, i32)>) {
        let msg = if got.is_empty() {
            "Empty".to_string()
        } else {
            got.iter().map(|(n, k)| if *k > 1 { format!("{n} ({k})") } else { n.clone() }).collect::<Vec<_>>().join(", ")
        };
        crate::info!("Searched {from}: {msg} (NVForever's inventory)");
        self.toast = Some((msg, 2.5));
        self.refresh_carried();
    }

    /// Lays every dead actor with a stored pose (`actors/poses.txt`) that is not lying in
    /// one yet in that pose (`ActorSet::set_stored_pose`); a ragdoll of the game's own (a
    /// death during play) is left alone.
    fn pose_corpses(&mut self) {
        if self.corpse_poses.is_empty() {
            return;
        }
        let Some(actors) = self.actors.as_ref() else { return };
        let mut a = actors.borrow_mut();
        if self.ai_index.is_empty() {
            self.ai_index = a.placed.iter().enumerate().map(|(i, p)| (p.form_id, i)).collect();
        }
        let mut laid = 0;
        for (r, pose) in &self.corpse_poses {
            let Some(&i) = self.ai_index.get(r) else { continue };
            if !a.states[i].dead || a.ragdoll.contains_key(&i) || self.ragdolled.contains(&i) {
                continue;
            }
            if a.set_stored_pose(i, pose.0, pose.1, pose.2, &pose.3) {
                laid += 1;
            }
        }
        if laid > 0 {
            self.corpses_laid += laid;
            crate::info!("Corpses: {laid} laid out in their placed pose ({} in all, {} with a pose cooked)", self.corpses_laid, self.corpse_poses.len());
        }
    }

    /// The weapons New Vitas can hold follow NVForever's inventory: each weapon there with
    /// a cooked file joins the carried ones (those a script gives: the pre-order packs' at
    /// the opening were missing from the Pip-Boy until a container was searched,
    /// 2026-11-29); one no longer there leaves (not the one in hand).
    fn refresh_carried(&mut self) {
        if !self.game.running() {
            return;
        }
        let dir = Path::new(config::cooked_dir());
        let have: Vec<u32> = self.game.inventory().into_iter().filter(|r| r.tab == 0).map(|r| r.id).collect();
        let held = self.gun.def.id;
        self.carried.retain(|c| c.0 == held || have.contains(&c.0));
        for id in have {
            if self.carried.iter().any(|c| c.0 == id) || self.not_cooked.contains(&id) {
                continue;
            }
            match nvv_game::weapon::WeaponDef::load_id(dir, id) {
                Some(def) => {
                    crate::info!("Carried: {} ({id:08X})", def.name);
                    self.carried.push((id, def.name));
                }
                None => {
                    self.not_cooked.insert(id);
                }
            }
        }
    }

    /// The held gun's rounds follow NVForever's inventory when the player has that gun
    /// there: the shots fired since the last sync are taken from it, then the magazine and
    /// the reserve are what it holds. A gun only New Vitas knows keeps its own count.
    /// The ammunition the held gun fires now: the type chosen for it (Ammo Swap) while
    /// carried, else the first of its types carried, else all of them (none carried).
    fn ammo_pool(&self) -> Vec<u32> {
        let ids = &self.gun.def.ammo_ids;
        if ids.len() <= 1 || !self.game.running() {
            return ids.clone();
        }
        let carried = |a: u32| self.game.item_count(a) > 0;
        match self.ammo_sel.get(&self.gun.def.id).copied().filter(|&a| ids.contains(&a) && carried(a)) {
            Some(a) => vec![a],
            None => ids.iter().copied().find(|&a| carried(a)).map_or_else(|| ids.clone(), |a| vec![a]),
        }
    }

    /// Ammo Swap (LEFT on the pad): the next type of the held gun's ammunition the player
    /// carries, then a reload [NVForever combat.rs: "Ammo Swap moves down the ammo list and
    /// reloads"; controls.md: the second hotkey]. The rounds in the magazine go back.
    fn ammo_swap(&mut self) {
        let ids = self.gun.def.ammo_ids.clone();
        if ids.len() <= 1 || !self.game.running() || self.holstered || !self.gun.ready() || self.gun.reloading() {
            return;
        }
        let now = self.ammo_pool().first().copied();
        let start = now.and_then(|a| ids.iter().position(|&x| x == a)).unwrap_or(0);
        let next = (1..ids.len()).map(|k| ids[(start + k) % ids.len()]).find(|&a| self.game.item_count(a) > 0);
        let Some(next) = next else {
            self.toast = Some(("No other ammunition".to_string(), 1.5));
            return;
        };
        self.ammo_sel.insert(self.gun.def.id, next);
        let name = crate::gamecombat::ammo_name(next).unwrap_or_else(|| format!("{next:08X}"));
        crate::info!("Ammo Swap: {} now fires {name}", self.gun.def.name);
        self.notices.push_back((name, NOTICE_TIME));
        // The magazine's rounds stay in the inventory; the new type is loaded.
        self.gun.mag = 0;
        self.ammo_seen = (u32::MAX, 0);
        self.sync_ammo();
        self.reload_buffer.press(());
        self.hud_check = 0.0;
    }

    fn sync_ammo(&mut self) {
        let id = self.gun.def.id;
        if id == nvv_game::weapon::FISTS_ID || self.gun.def.melee.is_some() {
            self.gun.mag = 0;
            self.gun.reserve = 0;
            self.ammo_seen = (u32::MAX, 0);
            return;
        }
        if self.gun.regen_rate > 0.0 || self.gun.ammo_use == 0 {
            self.gun.reserve = 0;
            self.ammo_seen = (u32::MAX, 0);
            return;
        }
        let ids = self.ammo_pool();
        // Another type than the one counted (Ammo Swap, or the last of a type gone): the
        // count starts again on it.
        let kind = ids.first().copied().unwrap_or(0);
        if kind != self.ammo_seen_type {
            self.ammo_seen_type = kind;
            if self.ammo_seen.0 == id && ids.len() == 1 {
                self.ammo_seen = (u32::MAX, 0);
            }
        }
        if self.gun.def.thrown && self.game.running() && self.ammo_seen.0 == id && self.game.item_count(id) <= 0 && self.gun.mag == 0 {
            // The last one thrown: another carried weapon comes to hand.
            crate::info!("No more {}", self.gun.def.name);
            self.toast = Some((format!("No more {}", self.gun.def.name), 2.0));
            self.ammo_seen = (u32::MAX, 0);
            let next = self.carried.iter().map(|c| c.0).find(|&c| c != id && self.game.item_count(c) > 0);
            if let Some(next) = next {
                self.equip(next);
            }
            return;
        }
        if !self.game.running() || ids.is_empty() || self.game.item_count(id) <= 0 {
            self.ammo_seen = (u32::MAX, 0);
            return;
        }
        let have = self.gun.mag + self.gun.reserve;
        if self.ammo_seen.0 == id && self.ammo_seen.1 > have {
            self.game.spend_ammo(&ids, (self.ammo_seen.1 - have) as i32);
        }
        let total = self.game.ammo_count(&ids).max(0) as u32;
        // A weapon just come to hand with nothing in it is loaded at once, without a reload,
        // as the original's equip fills the magazine from the carried rounds (switching
        // weapons gave a full clip in Fallout 3 and New Vegas).
        if self.ammo_seen.0 != id && self.gun.mag == 0 && !self.gun.def.thrown && !self.gun.reloading() {
            self.gun.mag = total.min(self.gun.def.clip.max(1));
            if self.gun.mag > 0 {
                crate::info!("Weapon: {} loaded on equip ({}/{})", self.gun.def.name, self.gun.mag, self.gun.def.clip);
            }
        }
        if total < self.gun.mag {
            self.gun.mag = total;
            self.gun.reserve = 0;
        } else {
            self.gun.reserve = total - self.gun.mag;
        }
        // A thrown weapon has the next one in the hand at once (no reload between throws:
        // its attack's length paces them).
        if self.gun.def.thrown && self.gun.mag == 0 && self.gun.reserve > 0 && !self.gun.reloading() {
            self.gun.mag = 1;
            self.gun.reserve -= 1;
        }
        self.ammo_seen = (id, self.gun.mag + self.gun.reserve);
        // An empty magazine with rounds to spare (a weapon taken up, a save brought from
        // the original) is loaded at once, as the original reloads an empty gun.
        if self.gun.mag == 0 && self.gun.reserve > 0 && !self.holstered && self.gun.ready() && !self.gun.reloading() {
            self.reload_buffer.press(());
        }
    }

    /// The level-up screen (phase 6): opened when NVForever has a level due (on foot, no
    /// menu up); UP/DOWN pick, RIGHT/LEFT spend or take back a skill point, CROSS goes on
    /// (to the perks every other level), CROSS on a perk takes it; done, NVForever applies
    /// it all. Returns the buttons left for the rest of the frame.
    fn level_up_frame(&mut self, pressed: u32, touch: Option<(f32, f32)>) -> u32 {
        if self.level_up.is_none() {
            let free = self.walking && !self.pipboy.open && self.live.is_none() && self.picking.is_none() && self.combat.dead_for.is_none() && self.combat.engaged == 0;
            if free && self.game.level_view().is_some_and(|l| l.due) {
                self.level_up = self.game.begin_level_up();
                if let Some(lu) = &self.level_up {
                    crate::info!("Level up: level {} ({} skill points, perk {})", lu.level, lu.skills.points, if lu.perks.is_some() { "this level" } else { "next level" });
                }
            }
            return pressed;
        }
        let Some(lu) = self.level_up.as_mut() else { return pressed };
        let n = if lu.on_perks { lu.perk_names.len() } else { lu.skill_names.len() }.max(1);
        if pressed & SCE_CTRL_UP != 0 {
            lu.sel = (lu.sel + n - 1) % n;
        }
        if pressed & SCE_CTRL_DOWN != 0 {
            lu.sel = (lu.sel + 1) % n;
        }
        lu.sel = lu.sel.min(n - 1);
        let mut touch_confirm = false;
        let mut touch_back = false;
        let mut touch_raise = false;
        let mut touch_lower = false;
        if let Some((tx, ty)) = touch {
            let rows_from = 100.0;
            let row_h = 26.0;
            if !lu.on_perks {
                if (150.0..=810.0).contains(&tx) && ty >= rows_from - 2.0 {
                    let row = ((ty - (rows_from - 2.0)) / row_h) as usize;
                    if row < lu.skill_names.len() {
                        if tx >= 768.0 {
                            lu.sel = row;
                            touch_raise = true;
                        } else if tx >= 728.0 {
                            lu.sel = row;
                            touch_lower = true;
                        } else if lu.sel == row {
                            touch_raise = true;
                        } else {
                            lu.sel = row;
                        }
                    }
                }
                if lu.skills.complete() && (640.0..=820.0).contains(&tx) && (468.0..=508.0).contains(&ty) {
                    touch_confirm = true;
                }
            } else if let Some(p) = &lu.perks {
                let fit = 15usize;
                let start = lu.sel.saturating_sub(fit - 1);
                if (150.0..=810.0).contains(&tx) && ty >= rows_from - 2.0 {
                    let k = ((ty - (rows_from - 2.0)) / row_h) as usize;
                    if k < fit && start + k < p.perks.len() {
                        let i = start + k;
                        if lu.sel == i {
                            touch_confirm = true;
                        } else {
                            lu.sel = i;
                        }
                    }
                }
                if (150.0..=340.0).contains(&tx) && (468.0..=508.0).contains(&ty) {
                    touch_back = true;
                }
            }
        }
        let mut done = false;
        if !lu.on_perks {
            if pressed & SCE_CTRL_RIGHT != 0 || touch_raise {
                lu.skills.raise(lu.sel);
            }
            if pressed & SCE_CTRL_LEFT != 0 || touch_lower {
                lu.skills.lower(lu.sel);
            }
            if (pressed & SCE_CTRL_CROSS != 0 || touch_confirm) && lu.skills.complete() {
                match &lu.perks {
                    Some(p) if !p.perks.is_empty() => {
                        lu.on_perks = true;
                        lu.sel = 0;
                    }
                    _ => done = true,
                }
            }
        } else {
            if pressed & SCE_CTRL_CIRCLE != 0 || touch_back {
                lu.on_perks = false;
                lu.sel = 0;
            }
            if pressed & SCE_CTRL_CROSS != 0 || touch_confirm {
                if let Some(p) = lu.perks.as_mut() {
                    if let Some(&id) = p.perks.get(lu.sel) {
                        p.toggle(id);
                    }
                    done = p.complete();
                }
            }
        }
        if done {
            if let Some(lu) = self.level_up.take() {
                let l = self.game.finish_level_up(&lu);
                crate::info!("{l}");
                self.toast = Some((format!("Level {}", lu.level), 2.0));
                self.health_seen = -1.0;
            }
        }
        0
    }

    /// A trade (ShowBarterMenu from a merchant's dialogue): LEFT/RIGHT pick the side (the
    /// merchant's wares or the player's), UP/DOWN the ware, CROSS buys or sells one, CIRCLE
    /// ends it. Returns the buttons left.
    /// Opens the container menu on `container` (a container or a body).
    fn open_loot(&mut self, container: u32, name: &str) {
        crate::info!("Container menu: {name} ({container:08X})");
        self.sound.player("menu_ok", 1, 0.6);
        self.looting = Some(crate::gameloot::LootSession::new(container, name));
    }

    /// The container menu, as the original's on a pad: LEFT and RIGHT the player's half
    /// and the container's, UP/DOWN the row, L/R the half's category, CROSS moves the stack
    /// (taken, or put in), SQUARE takes everything (Take All), CIRCLE closes (Exit).
    /// Returns the buttons left.
    fn loot_frame(&mut self, pressed: u32, touch: Option<(f32, f32)>) -> u32 {
        use nvv_game::menus::ItemTouch;
        let Some(mut s) = self.looting.take() else { return pressed };
        let close = |w: &mut Self, s: crate::gameloot::LootSession| {
            if !s.moved.is_empty() {
                let what: Vec<String> = s.moved.iter().map(|(n, k)| if *k > 1 { format!("{n} ({k})") } else { n.clone() }).collect();
                crate::info!("Container menu: {} closed; moved {}", s.name, what.join(", "));
            }
            w.refresh_carried();
            w.mobility_in = 0.0;
        };
        let touch_hit = touch.and_then(|(tx, ty)| {
            let v = self.game.loot_view(s.container, s.steal);
            self.ui.as_mut().and_then(|ui| crate::gameloot::touch(ui, &s, &v, tx, ty))
        });
        let mut touch_cross = false;
        let mut touch_square = false;
        let mut touch_circle = false;
        match touch_hit {
            Some(ItemTouch::Button(1)) => touch_circle = true,
            Some(ItemTouch::Button(0)) => touch_square = true,
            Some(ItemTouch::Header(vis_side)) => {
                let side = 1 - vis_side;
                s.side = side;
                let n = nvv_game::menus::CATEGORIES.len();
                s.cat[s.side] = (s.cat[s.side] + 1) % n;
                s.sel = 0;
                self.sound.player("menu_focus", 1, 0.4);
            }
            Some(ItemTouch::Row { side: vis_side, row }) => {
                let side = 1 - vis_side;
                if s.side != side {
                    s.side = side;
                    s.sel = row;
                    self.sound.player("menu_focus", 1, 0.4);
                } else if s.sel == row {
                    touch_cross = true;
                } else {
                    s.sel = row;
                    self.sound.player("menu_focus", 1, 0.4);
                }
            }
            Some(ItemTouch::Button(_)) | None => {}
        }
        if pressed & SCE_CTRL_CIRCLE != 0 || touch_circle {
            self.sound.player("menu_cancel", 1, 0.6);
            close(self, s);
            return 0;
        }
        if pressed & (SCE_CTRL_LEFT | SCE_CTRL_RIGHT | SCE_CTRL_UP | SCE_CTRL_DOWN | SCE_CTRL_LTRIGGER | SCE_CTRL_RTRIGGER) != 0 {
            self.sound.player("menu_focus", 1, 0.4);
        }
        if pressed & SCE_CTRL_LEFT != 0 && s.side != 1 {
            s.side = 1;
            s.sel = 0;
        }
        if pressed & SCE_CTRL_RIGHT != 0 && s.side != 0 {
            s.side = 0;
            s.sel = 0;
        }
        if pressed & (SCE_CTRL_LTRIGGER | SCE_CTRL_RTRIGGER) != 0 {
            let n = nvv_game::menus::CATEGORIES.len();
            let c = &mut s.cat[s.side];
            *c = if pressed & SCE_CTRL_LTRIGGER != 0 { (*c + n - 1) % n } else { (*c + 1) % n };
            s.sel = 0;
        }
        let v = self.game.loot_view(s.container, s.steal);
        let rows: Vec<crate::gameloot::Row> = v.rows(s.side, s.cat[s.side]).into_iter().cloned().collect();
        let n = rows.len().max(1);
        if pressed & SCE_CTRL_UP != 0 {
            s.sel = (s.sel + n - 1) % n;
        }
        if pressed & SCE_CTRL_DOWN != 0 {
            s.sel = (s.sel + 1) % n;
        }
        s.sel = s.sel.min(n - 1);
        let me = 0x14;
        if s.steal && (pressed & SCE_CTRL_CROSS != 0 || touch_cross) {
            // A pickpocket try: taken (or placed) at its chance, else caught and the menu
            // closes [NVForever pickpocket.md].
            if let Some(r) = rows.get(s.sel).cloned() {
                let roll = self.roll();
                match self.game.steal(s.container, r.id, r.count, s.side == 0, roll) {
                    crate::gamesteal::Steal::Done(k) => {
                        s.msg = format!("{} {}{}", if s.side == 0 { "Stole" } else { "Placed" }, r.name, if k > 1 { format!(" ({k})") } else { String::new() });
                        s.moved.push((r.name.clone(), if s.side == 0 { k } else { -k }));
                        self.mobility_in = 0.0;
                        self.sound.player("menu_ok", 1, 0.5);
                    }
                    crate::gamesteal::Steal::Caught(line) => {
                        crate::info!("Pickpocket: {line} ({})", r.name);
                        self.sound.player("menu_cancel", 1, 0.7);
                        self.notices.push_back((line, NOTICE_TIME));
                        close(self, s);
                        return 0;
                    }
                    crate::gamesteal::Steal::Failed => s.msg = format!("{} cannot be moved", r.name),
                }
            }
            self.looting = Some(s);
            return 0;
        }
        if s.steal && (pressed & SCE_CTRL_SQUARE != 0 || touch_square) {
            self.looting = Some(s);
            return 0;
        }
        if pressed & SCE_CTRL_SQUARE != 0 || touch_square {
            // Take All: everything, and the menu closes [NVForever barter-menu.md §8].
            let mut got = 0;
            for r in &v.container {
                let k = self.game.loot_move(s.container, me, r.id, r.count);
                if k > 0 {
                    got += 1;
                    s.moved.push((r.name.clone(), k));
                }
            }
            if got > 0 {
                self.sound.player("menu_ok", 1, 0.6);
            }
            close(self, s);
            return 0;
        }
        if pressed & SCE_CTRL_CROSS != 0 || touch_cross {
            if let Some(r) = rows.get(s.sel).cloned() {
                let (from, to) = if s.side == 0 { (s.container, me) } else { (me, s.container) };
                let k = self.game.loot_move(from, to, r.id, r.count);
                if k > 0 {
                    s.msg = format!("{} {}{}", if s.side == 0 { "Took" } else { "Put in" }, r.name, if k > 1 { format!(" ({k})") } else { String::new() });
                    s.moved.push((r.name.clone(), if s.side == 0 { k } else { -k }));
                    self.mobility_in = 0.0;
                    self.sound.player("menu_ok", 1, 0.5);
                }
            }
        }
        self.looting = Some(s);
        0
    }

    /// The recipe menu (ShowRecipeMenu from a workbench, a campfire, a reloading bench):
    /// UP/DOWN the recipe, L/R the subcategory, CROSS or SQUARE makes it (once, or as many
    /// as the quantity prompt asks when more than one can be made), CIRCLE leaves. Also
    /// opens a teammate's inventory a script asked for (OpenTeammateContainer) in the
    /// container menu. Returns the buttons left.
    /// The companion wheel while up: the stick or the pad picks a button, CROSS (or a second
    /// touch) uses it, CIRCLE or the hub's Exit closes it [NVForever companion-wheel.md].
    fn wheel_frame(&mut self, pressed: u32, pad: &sys::SceCtrlData, touch: Option<(f32, f32)>, dt: f32) -> u32 {
        use nvv_game::wheel::{navigate, slice_at, touched, Spot};
        let Some(mut w) = self.wheel.take() else { return pressed };
        if !self.game.wheel_up() {
            // The game closed it (Talk began the conversation).
            self.free_wheel_art();
            return pressed;
        }
        w.refresh -= dt;
        if w.refresh <= 0.0 {
            w.refresh = 0.25;
            w.buttons = self.game.wheel_view();
        }
        let before = (w.sel, w.exit);
        // The stick points at a slice (the original's on a pad).
        let (sx, sy) = (stick(pad.lx), stick(pad.ly));
        if sx * sx + sy * sy > 0.36 {
            if let Some(k) = slice_at(sx, sy) {
                w.sel = Some(k);
                w.exit = false;
            }
        }
        let (up, down, left, right) = (pressed & SCE_CTRL_UP != 0, pressed & SCE_CTRL_DOWN != 0, pressed & SCE_CTRL_LEFT != 0, pressed & SCE_CTRL_RIGHT != 0);
        if up || down || left || right {
            w.sel = navigate(w.sel, up, down, left, right);
            w.exit = false;
        }
        let mut use_now = pressed & SCE_CTRL_CROSS != 0;
        let mut close = pressed & SCE_CTRL_CIRCLE != 0;
        if let Some((x, y)) = touch {
            match touched(x, y) {
                Spot::Slice(k) if w.sel == Some(k) && !w.exit => use_now = true,
                Spot::Slice(k) => {
                    w.sel = Some(k);
                    w.exit = false;
                }
                Spot::Hub => close = true,
                Spot::None => {}
            }
        }
        if (w.sel, w.exit) != before {
            w.msg.clear();
            self.sound.player("menu_focus", 1, 0.4);
        }
        if use_now && w.exit {
            close = true;
        }
        if close {
            self.game.close_wheel();
            self.free_wheel_art();
            self.sound.player("menu_cancel", 1, 0.6);
            crate::info!("Companion wheel: closed");
            return 0;
        }
        if use_now {
            if let Some(k) = w.sel {
                match self.game.wheel_pick(k) {
                    crate::gamewheel::WheelResult::Stays(l) => {
                        crate::info!("Companion wheel: {l}");
                        self.sound.player("menu_ok", 1, 0.6);
                        w.buttons = self.game.wheel_view();
                        w.msg.clear();
                        self.refresh_carried();
                    }
                    crate::gamewheel::WheelResult::Closed(l) => {
                        crate::info!("Companion wheel: {l}");
                        self.free_wheel_art();
                        self.sound.player("menu_ok", 1, 0.6);
                        return 0;
                    }
                    crate::gamewheel::WheelResult::Refused(why) => {
                        crate::info!("Companion wheel: refused ({why})");
                        self.sound.player("menu_cancel", 1, 0.6);
                        w.msg = why;
                    }
                }
            }
        }
        self.free_wheel_art();
        self.wheel = Some(w);
        0
    }

    /// Cached `(owned_by_other, lock_level)` for HUD target prompts (refreshed every 0.25 s).
    fn hover_owner_lock(&mut self, fid: u32) -> (bool, Option<u8>) {
        if self.owner_cache.0 == fid && (self.seconds - self.owner_cache.3).abs() < 0.25 {
            return (self.owner_cache.1, self.owner_cache.2);
        }
        let owned = self.game.is_owned_by_other(fid);
        let lock = self.game.lock_prompt(fid);
        self.owner_cache = (fid, owned, lock, self.seconds);
        (owned, lock)
    }

    /// Cached bed ownership check for HUD sleep prompt (refreshed every 1 s).
    fn hover_bed_owned(&mut self, fid: u32) -> bool {
        if self.bed_owner_cache.0 == fid && (self.seconds - self.bed_owner_cache.2).abs() < 1.0 {
            return self.bed_owner_cache.1;
        }
        let owned = self.game.bed_owner(fid).is_some();
        self.bed_owner_cache = (fid, owned, self.seconds);
        owned
    }

    /// The eight keys as the hotkeys menu shows them (key 2: Ammo Swap for the gun in hand).
    fn hotkey_slots(&self) -> [nvv_game::hotkeys::SlotView; nvv_game::hotkeys::SLOTS] {
        use nvv_game::hotkeys::{Icon, SlotView, AMMO_SWAP};
        let running = self.game.running();
        std::array::from_fn(|k| {
            if k == AMMO_SWAP {
                let kinds: Vec<u32> = self.gun.def.ammo_ids.iter().copied().filter(|&a| running && self.game.item_count(a) > 0).collect();
                let now = self.ammo_pool().first().copied().filter(|a| kinds.contains(a));
                let name = now.and_then(|a| self.game.item_name(a));
                let count = now.map_or(0, |a| self.game.item_count(a));
                let mut info = vec!["AMMO SWAP".to_string()];
                if let Some(n) = &name {
                    info.push(n.clone());
                    info.push(format!("Carried: {count}"));
                }
                info.push(match kinds.len() {
                    0 | 1 => "No other ammunition".to_string(),
                    n => format!("{n} kinds for this weapon"),
                });
                return SlotView {
                    id: now,
                    label: "Ammo Swap".into(),
                    sub: name.unwrap_or_else(|| "No ammunition".into()),
                    equipped: false,
                    enabled: kinds.len() > 1,
                    icon: Icon::AmmoSwap,
                    badge: if now.is_some() { count.to_string() } else { String::new() },
                    info,
                };
            }
            let Some(id) = self.hotkeys[k] else {
                return SlotView { info: vec![format!("HOTKEY {} IS EMPTY", k + 1), "X) or []) Assign".into(), "or START) on a Pip-Boy item".into()], ..SlotView::default() };
            };
            let count = if running { self.game.item_count(id) } else { 0 };
            let carried = self.carried.iter().find(|c| c.0 == id);
            let label = carried.map(|c| c.1.clone()).or_else(|| self.game.item_name(id)).unwrap_or_else(|| format!("{id:08X}"));
            let enabled = if running { count > 0 } else { carried.is_some() };
            let equipped = id == self.gun.def.id || (running && self.game.is_equipped(id));
            let held_gun = id == self.gun.def.id && self.gun.def.melee.is_none() && id != nvv_game::weapon::FISTS_ID;
            let icon = if running { self.game.hotkey_icon(id) } else { Icon::SmallGuns };
            let (sub, badge) = if !enabled {
                ("None carried".to_string(), "0".to_string())
            } else if held_gun {
                (format!("{} / {} rounds", self.gun.mag, self.gun.reserve), format!("{}/{}", self.gun.mag, self.gun.reserve))
            } else if count > 1 {
                (if equipped { format!("Equipped, x{count}") } else { format!("x{count}") }, count.to_string())
            } else if equipped {
                ("Equipped".to_string(), String::new())
            } else {
                (String::new(), String::new())
            };
            let mut info = vec![format!("HOTKEY {}", k + 1)];
            if running {
                info.push(format!("Carried: {}", count.max(0)));
            }
            if equipped {
                info.push(if held_gun { format!("In hand: {} / {}", self.gun.mag, self.gun.reserve) } else { "Equipped".into() });
            }
            info.push(if enabled { "X) Use   /\\) Clear".into() } else { "/\\) Clear".into() });
            SlotView { id: Some(id), label, sub, equipped, enabled, icon, badge, info }
        })
    }

    /// NVForever's hotkeys table, taken as the menu opens (scripts' SetHotkeyItem and
    /// ClearHotkey change it); key 2 stays Ammo Swap.
    fn hotkeys_pull(&mut self) {
        if let Some(keys) = self.game.hotkeys() {
            self.hotkeys = keys;
            if nvv_game::hotkeys::free_ammo_swap(&mut self.hotkeys) {
                self.hotkeys_push();
            }
        }
    }

    /// The hotkeys into NVForever's table (its save keeps them; scripts read them).
    fn hotkeys_push(&mut self) {
        self.game.set_hotkeys(&self.hotkeys);
    }

    /// NVForever's game begun: a save that kept hotkeys in its game gives them; an older
    /// one (only New Vitas's `save.txt` had them) gets New Vitas's.
    fn hotkeys_adopt(&mut self) {
        match self.game.hotkeys() {
            Some(keys) if keys.iter().any(Option::is_some) => self.hotkeys = keys,
            Some(_) => {}
            None => return,
        }
        nvv_game::hotkeys::free_ammo_swap(&mut self.hotkeys);
        self.hotkeys_push();
        crate::info!("Hotkeys: {} of 8 keys hold an item", self.hotkeys.iter().flatten().count());
    }

    /// Fills the empty keys (not key 2) with the weapons carried and the common aid items.
    fn auto_fill_hotkeys(&mut self) -> usize {
        use nvv_game::hotkeys::{AMMO_SWAP, SLOTS};
        let mut candidates: Vec<u32> = self.carried.iter().map(|c| c.0).filter(|&id| id != nvv_game::weapon::FISTS_ID).collect();
        for aid in [STIMPAK, 0x0001_516A, 0x0001_5168, 0x000C_B546] {
            if self.game.item_count(aid) > 0 && !candidates.contains(&aid) {
                candidates.push(aid);
            }
        }
        let mut added = 0;
        for id in candidates {
            if self.hotkeys.contains(&Some(id)) {
                continue;
            }
            match (0..SLOTS).find(|&k| k != AMMO_SWAP && self.hotkeys[k].is_none()) {
                Some(k) => {
                    self.hotkeys[k] = Some(id);
                    added += 1;
                }
                None => break,
            }
        }
        added
    }

    /// What can go in a key, for the menu's list.
    fn hotkey_list(&self) -> Vec<nvv_game::hotkeys::PickRow> {
        if self.game.running() {
            return self.game.hotkey_candidates(&self.hotkeys);
        }
        self.carried
            .iter()
            .filter(|c| c.0 != nvv_game::weapon::FISTS_ID)
            .map(|(id, name)| nvv_game::hotkeys::PickRow { id: *id, name: name.clone(), count: 1, icon: nvv_game::hotkeys::Icon::SmallGuns, key: self.hotkeys.iter().position(|s| *s == Some(*id)) })
            .collect()
    }

    /// The Pip-Boy picture beside the menu: the list's row, else the selected key's item,
    /// else the item being assigned.
    fn hotkey_picture(&mut self, w: Option<&nvv_game::hotkeys::HotkeyWheel>, slots: Option<&[nvv_game::hotkeys::SlotView; nvv_game::hotkeys::SLOTS]>) -> Option<usize> {
        let (w, slots) = (w?, slots?);
        let id = match &w.picker {
            Some(p) => p.rows.get(p.sel).map(|r| r.id),
            None => slots[w.sel].id.or(w.binding.as_ref().map(|b| b.0)),
        }?;
        self.item_icons.show(&mut self.renderer, id)
    }

    /// Uses key `k`'s item: a weapon drawn, apparel put on or taken off, aid used, a book read.
    fn use_hotkey(&mut self, k: usize) -> Result<(), String> {
        let Some(id) = self.hotkeys[k] else { return Err(format!("Hotkey {} is empty", k + 1)) };
        let have = if self.game.running() { self.game.item_count(id) > 0 } else { self.carried.iter().any(|c| c.0 == id) };
        if !have {
            return Err("None left".into());
        }
        let name = self.game.item_name(id).or_else(|| self.carried.iter().find(|c| c.0 == id).map(|c| c.1.clone())).unwrap_or_default();
        if nvv_game::weapon::WeaponDef::load_id(Path::new(config::cooked_dir()), id).is_some() {
            self.equip(id);
            self.holstered = false;
            self.game.set_player_weapon_out(true);
            self.toast = Some((format!("{}) {name}", k + 1), 1.2));
        } else {
            if let Some(msg) = self.game.use_item(id) {
                self.toast = Some((msg, 1.5));
            }
            self.refresh_player_layers(false);
            self.mobility_in = 0.0;
        }
        crate::info!("Hotkey {}: {name} ({id:08X})", k + 1);
        self.sound.player("menu_ok", 1, 0.6);
        Ok(())
    }

    /// The hotkeys menu while open: buttons, both sticks, the front screen's taps and drags
    /// (`nvv_game::hotkeys::HotkeyWheel::input`), then what they ask.
    fn hotkey_frame(&mut self, pressed: u32, pad: &sys::SceCtrlData, touch: Option<(f32, f32)>, dt: f32) -> u32 {
        use nvv_game::hotkeys::{Command, Input, Picker, AMMO_SWAP};
        let Some(mut w) = self.hotkey_wheel.take() else { return pressed };
        let slots = self.hotkey_slots();
        let b = |m: u32| pressed & m != 0;
        let input = Input {
            up: b(SCE_CTRL_UP),
            down: b(SCE_CTRL_DOWN),
            left: b(SCE_CTRL_LEFT),
            right: b(SCE_CTRL_RIGHT),
            cross: b(SCE_CTRL_CROSS),
            circle: b(SCE_CTRL_CIRCLE),
            square: b(SCE_CTRL_SQUARE),
            triangle: b(SCE_CTRL_TRIANGLE),
            select: b(SCE_CTRL_SELECT),
            start: b(SCE_CTRL_START),
            sticks: [(stick(pad.lx), stick(pad.ly)), (stick(pad.rx), stick(pad.ry))],
            open_held: pad.buttons & SCE_CTRL_UP != 0,
            tap: touch,
            finger: self.touch_held,
            dt,
        };
        let (cmd, moved) = w.input(&input, &slots);
        if moved {
            self.sound.player("menu_focus", 1, 0.4);
        }
        let finish = |world: &mut Self, w: &nvv_game::hotkeys::HotkeyWheel| {
            if w.reopen_pipboy {
                world.pipboy.open = true;
                if let Some(r) = world.rig.as_mut() {
                    r.open();
                }
            }
        };
        match cmd {
            Command::None => {}
            Command::Close => {
                self.sound.player("menu_cancel", 1, 0.5);
                finish(self, &w);
                return 0;
            }
            Command::Back => self.sound.player("menu_cancel", 1, 0.4),
            Command::Refused(why) => {
                w.msg = why.into();
                self.sound.player("menu_cancel", 1, 0.5);
            }
            Command::Use(k) => {
                self.hotkey_last = Some(k);
                match self.use_hotkey(k) {
                    Ok(()) => return 0,
                    Err(why) => {
                        w.msg = why;
                        self.sound.player("menu_cancel", 1, 0.5);
                    }
                }
            }
            Command::AmmoSwap => {
                self.hotkey_last = Some(AMMO_SWAP);
                self.ammo_swap();
                self.sound.player("menu_ok", 1, 0.6);
                return 0;
            }
            Command::Assign(k) => {
                if let Some((id, name, _)) = w.binding.clone() {
                    nvv_game::hotkeys::put(&mut self.hotkeys, k, id);
                    self.hotkeys_push();
                    self.hotkey_last = Some(k);
                    crate::info!("Hotkeys: assigned {name} ({id:08X}) to key {}", k + 1);
                    self.toast = Some((format!("Hotkey {}: {name}", k + 1), 1.8));
                    self.sound.player("menu_ok", 1, 0.7);
                    finish(self, &w);
                    return 0;
                }
            }
            Command::Put(k, id) => {
                nvv_game::hotkeys::put(&mut self.hotkeys, k, id);
                self.hotkeys_push();
                let name = w.picker.as_ref().and_then(|p| p.rows.iter().find(|r| r.id == id)).map_or_else(String::new, |r| r.name.clone());
                crate::info!("Hotkeys: put {name} ({id:08X}) in key {}", k + 1);
                w.picker = None;
                w.sel = k;
                w.lit(k);
                w.msg = format!("Hotkey {}: {name}", k + 1);
                self.sound.player("menu_ok", 1, 0.7);
            }
            Command::Clear(k) => {
                self.hotkeys[k] = None;
                self.hotkeys_push();
                w.lit(k);
                w.msg = format!("Hotkey {} cleared", k + 1);
                self.sound.player("menu_prevnext", 1, 0.6);
            }
            Command::Swap(a, c) => {
                self.hotkeys.swap(a, c);
                self.hotkeys_push();
                w.lit(c);
                w.msg = format!("Hotkeys {} and {} swapped", a + 1, c + 1);
                self.sound.player("menu_prevnext", 1, 0.6);
            }
            Command::AutoFill => {
                let n = self.auto_fill_hotkeys();
                self.hotkeys_push();
                w.msg = if n > 0 { format!("{n} hotkey(s) filled") } else { "Nothing more to put in".into() };
                self.sound.player(if n > 0 { "menu_ok" } else { "menu_cancel" }, 1, 0.5);
            }
            Command::List(k) => {
                let rows = self.hotkey_list();
                let sel = rows.iter().position(|r| Some(r.id) == self.hotkeys[k]).unwrap_or(0);
                let mut p = Picker { key: k, rows, sel, top: 0 };
                p.keep_in_view();
                w.picker = Some(p);
                self.sound.player("menu_ok", 1, 0.5);
            }
        }
        self.hotkey_wheel = Some(w);
        0
    }

    /// Frees companion-wheel GPU textures once the wheel is closed.
    fn free_wheel_art(&mut self) {
        if let Some(mut art) = self.wheel_art.take() {
            art.free(&mut self.renderer);
        }
    }

    /// A casino game a table's or a machine's script asked for: opened (or the casino's
    /// refusal shown), then it takes every press until the player leaves (NVForever's
    /// blackjack, roulette and slots rules, `crate::gamecasino`).
    fn casino_frame(&mut self, pressed: u32) -> u32 {
        if self.casino.is_none() {
            match self.game.take_casino() {
                Some(Ok(s)) => {
                    crate::info!("Casino: {} at {} ({} chips)", s.title(), s.name, self.game.casino_chips(&s));
                    self.sound.player("menu_ok", 1, 0.6);
                    self.casino = Some(s);
                    return 0;
                }
                Some(Err(line)) => {
                    crate::info!("Casino: {line}");
                    self.notices.push_back((line, NOTICE_TIME));
                }
                None => {}
            }
            return pressed;
        }
        let Some(mut s) = self.casino.take() else { return pressed };
        let b = |m: u32| pressed & m != 0;
        if pressed & (SCE_CTRL_UP | SCE_CTRL_DOWN | SCE_CTRL_LEFT | SCE_CTRL_RIGHT | SCE_CTRL_LTRIGGER | SCE_CTRL_RTRIGGER) != 0 {
            self.sound.player("menu_focus", 1, 0.4);
        }
        let step = self.game.casino_input(
            &mut s,
            b(SCE_CTRL_UP),
            b(SCE_CTRL_DOWN),
            b(SCE_CTRL_LEFT),
            b(SCE_CTRL_RIGHT),
            b(SCE_CTRL_CROSS),
            b(SCE_CTRL_SQUARE),
            b(SCE_CTRL_TRIANGLE),
            b(SCE_CTRL_LTRIGGER),
            b(SCE_CTRL_RTRIGGER),
            b(SCE_CTRL_CIRCLE),
        );
        match step {
            crate::gamecasino::Step::Stay => {
                if pressed & (SCE_CTRL_CROSS | SCE_CTRL_SQUARE | SCE_CTRL_TRIANGLE) != 0 {
                    self.sound.player("menu_ok", 1, 0.5);
                    if !s.msg.is_empty() {
                        crate::info!("Casino: {}", s.msg);
                    }
                }
                self.casino = Some(s);
            }
            crate::gamecasino::Step::Leave(line) => {
                crate::info!("Casino: {line}");
                self.sound.player("menu_cancel", 1, 0.6);
                self.notices.push_back((line, NOTICE_TIME));
                self.refresh_carried();
            }
        }
        0
    }

    /// A Caravan game a dialogue asked for (ShowCaravanMenu): opened, played at the table
    /// with the pad (`crate::gamecaravan`), and closed when the player leaves.
    fn caravan_frame(&mut self, pressed: u32, dt: f32) -> u32 {
        if self.caravan.is_none() {
            // The request waits while the player is in another game.
            if self.casino.is_some() {
                return pressed;
            }
            match self.game.take_caravan() {
                Some(Ok(s)) => {
                    self.sound.player("menu_ok", 1, 0.6);
                    self.caravan = Some(s);
                    return 0;
                }
                Some(Err(line)) => {
                    crate::info!("Caravan: {line}");
                    self.notices.push_back((line, NOTICE_TIME));
                }
                None => {}
            }
            return pressed;
        }
        let Some(mut s) = self.caravan.take() else { return pressed };
        let b = |m: u32| pressed & m != 0;
        if pressed & (SCE_CTRL_LEFT | SCE_CTRL_RIGHT | SCE_CTRL_UP | SCE_CTRL_DOWN) != 0 {
            self.sound.player("menu_focus", 1, 0.4);
        }
        if pressed & (SCE_CTRL_CROSS | SCE_CTRL_SQUARE | SCE_CTRL_TRIANGLE) != 0 {
            self.sound.player("menu_ok", 1, 0.5);
        }
        let leave = self.game.caravan_input(&mut s, dt.min(0.1), [b(SCE_CTRL_LEFT), b(SCE_CTRL_RIGHT), b(SCE_CTRL_UP), b(SCE_CTRL_DOWN)], b(SCE_CTRL_CROSS), b(SCE_CTRL_SQUARE), b(SCE_CTRL_TRIANGLE), b(SCE_CTRL_CIRCLE));
        if leave {
            self.game.caravan_close(&mut s);
            self.sound.player("menu_cancel", 1, 0.6);
            self.refresh_carried();
        } else {
            self.caravan = Some(s);
        }
        0
    }

    /// A vendor's repair service a dialogue asked for (ShowRepairMenu): the player's worn gear
    /// with the vendor's prices, UP/DOWN to choose, X to pay, O to leave.
    fn repair_service_frame(&mut self, pressed: u32, touch: Option<(f32, f32)>) -> u32 {
        if self.repair_svc.is_none() {
            if self.casino.is_some() || self.caravan.is_some() {
                return pressed;
            }
            if let Some(s) = self.game.take_repair_service() {
                self.sound.player("menu_ok", 1, 0.6);
                self.repair_svc = Some(s);
                return 0;
            }
            return pressed;
        }
        let Some(mut s) = self.repair_svc.take() else { return pressed };
        let b = |m: u32| pressed & m != 0;
        if b(SCE_CTRL_UP) && !s.rows.is_empty() {
            s.sel = (s.sel + s.rows.len() - 1) % s.rows.len();
            s.msg.clear();
            self.sound.player("menu_focus", 1, 0.4);
        }
        if b(SCE_CTRL_DOWN) && !s.rows.is_empty() {
            s.sel = (s.sel + 1) % s.rows.len();
            s.msg.clear();
            self.sound.player("menu_focus", 1, 0.4);
        }
        let mut touch_pay = false;
        let mut touch_close = false;
        if let Some((tx, ty)) = touch {
            if ty >= 492.0 && tx >= 560.0 {
                touch_close = true;
            } else if (30.0..=930.0).contains(&tx) && !s.rows.is_empty() {
                let per = 12usize;
                let first = s.sel.saturating_sub(per - 1).min(s.rows.len().saturating_sub(per));
                for (k, j) in (first..s.rows.len()).take(per).enumerate() {
                    let y = 70.0 + k as f32 * 32.0;
                    if (y - 4.0..=y + 26.0).contains(&ty) {
                        if s.sel == j {
                            touch_pay = true;
                        } else {
                            s.sel = j;
                            s.msg.clear();
                            self.sound.player("menu_focus", 1, 0.4);
                        }
                        break;
                    }
                }
            }
        }
        if b(SCE_CTRL_CROSS) || touch_pay {
            self.game.repair_service_pay(&mut s);
            self.sound.player("menu_ok", 1, 0.5);
        }
        if b(SCE_CTRL_CIRCLE) || touch_close {
            self.game.repair_service_close();
            self.sound.player("menu_cancel", 1, 0.6);
            self.refresh_carried();
        } else {
            self.repair_svc = Some(s);
        }
        0
    }

    fn craft_frame(&mut self, pressed: u32, touch: Option<(f32, f32)>) -> u32 {
        use nvv_game::menus::{QuantityTouch, RecipeTouch};
        if self.looting.is_none() && self.craft.is_none() {
            if let Some(a) = self.game.take_teammate_container() {
                let name = self.game.ref_name(a);
                self.open_loot(a, &name);
                return pressed;
            }
        }
        if self.craft.is_none() {
            let Some((station, category)) = self.game.take_recipe_menu() else { return pressed };
            let view = self.game.craft_view(category);
            crate::info!("Crafting: {} ({} recipes, {} can be made now; station {:08X})", view.made_at, view.rows.len(), view.rows.iter().filter(|r| r.can).count(), station.unwrap_or(0));
            self.sound.player("menu_ok", 1, 0.6);
            self.craft = Some(crate::gamecraft::CraftSession::new(station, category, view));
            return pressed;
        }
        let Some(mut s) = self.craft.take() else { return pressed };
        let make = |w: &mut Self, s: &mut crate::gamecraft::CraftSession, form: u32, times: u32| match w.game.craft(form, times) {
            Ok(lines) => {
                crate::info!("Crafting: made {form:08X} x{times}: {}", lines.join(", "));
                w.sound.player("menu_ok", 1, 0.7);
                for l in lines {
                    w.notices.push_back((l, NOTICE_TIME));
                }
                s.msg.clear();
                s.view = w.game.craft_view(s.category);
                w.refresh_carried();
                w.mobility_in = 0.0;
            }
            Err(e) => {
                crate::info!("Crafting: {form:08X} not made: {e}");
                w.sound.player("menu_cancel", 1, 0.6);
                s.msg = e;
            }
        };
        // The quantity prompt takes every key while up: LEFT/RIGHT one, L/R ten, CROSS
        // makes that many, CIRCLE goes back to the list.
        if let Some((form, mut amount, most)) = s.quantity.take() {
            if pressed & (SCE_CTRL_LEFT | SCE_CTRL_RIGHT | SCE_CTRL_LTRIGGER | SCE_CTRL_RTRIGGER) != 0 {
                self.sound.player("menu_focus", 1, 0.4);
            }
            let step = |p: u32, less: u32, more: u32, k: i32| if p & less != 0 { -k } else if p & more != 0 { k } else { 0 };
            amount = (amount + step(pressed, SCE_CTRL_LEFT, SCE_CTRL_RIGHT, 1) + step(pressed, SCE_CTRL_LTRIGGER, SCE_CTRL_RTRIGGER, 10)).clamp(1, most.max(1));
            let mut touch_ok = false;
            let mut touch_cancel = false;
            match touch.and_then(|(tx, ty)| nvv_game::menus::quantity_touch(tx, ty)) {
                Some(QuantityTouch::Fraction(f)) => {
                    amount = ((f * most.max(1) as f32).round() as i32).clamp(1, most.max(1));
                    self.sound.player("menu_focus", 1, 0.4);
                }
                Some(QuantityTouch::Step(d)) => {
                    amount = (amount + d).clamp(1, most.max(1));
                    self.sound.player("menu_focus", 1, 0.4);
                }
                Some(QuantityTouch::Ok) => touch_ok = true,
                Some(QuantityTouch::Cancel) => touch_cancel = true,
                None => {}
            }
            if pressed & (SCE_CTRL_CROSS | SCE_CTRL_SQUARE) != 0 || touch_ok {
                make(self, &mut s, form, amount as u32);
            } else if pressed & SCE_CTRL_CIRCLE != 0 || touch_cancel {
                self.sound.player("menu_cancel", 1, 0.6);
            } else {
                s.quantity = Some((form, amount, most));
            }
            self.craft = Some(s);
            return 0;
        }
        let touch_hit = touch.and_then(|(tx, ty)| {
            let ui = self.ui.as_ref()?;
            let shown = s.view.shown(s.filter);
            let rows: Vec<nvv_game::menus::Row> = shown.iter().map(|r| nvv_game::menus::Row { name: r.label.clone(), count: 1, dim: !r.can, ..Default::default() }).collect();
            let title = match s.view.filter_name(s.filter) {
                Some(sub) => sub.to_uppercase(),
                None => {
                    let w = ui.string("sRecipes").trim();
                    if w.is_empty() || w == "sRecipes" { "RECIPES".to_string() } else { w.to_uppercase() }
                }
            };
            let m = nvv_game::menus::RecipeMenu {
                title: &title,
                rows: &rows,
                sel: (!rows.is_empty()).then_some(s.sel.min(rows.len().saturating_sub(1))),
                scroll: &s.scroll,
                made_at: "",
                skill_word: "",
                ingredients_word: "",
                skill: None,
                ingredients: &[],
                card: None,
                buttons: [("Accept", nvv_game::menus::Pad::Cross, true), ("Exit", nvv_game::menus::Pad::Circle, true)],
                subtitle: "",
            };
            nvv_game::menus::recipe_menu_touch(ui, &m, tx, ty)
        });
        let mut touch_cross = false;
        let mut touch_circle = false;
        match touch_hit {
            Some(RecipeTouch::Button(1)) => touch_circle = true,
            Some(RecipeTouch::Button(0)) => touch_cross = true,
            Some(RecipeTouch::Filter) => {
                let n = s.view.subcategories.len() + 1;
                s.filter = (s.filter + 1) % n;
                s.sel = 0;
                self.sound.player("menu_focus", 1, 0.4);
            }
            Some(RecipeTouch::Row(r)) => {
                if s.sel == r {
                    touch_cross = true;
                } else {
                    s.sel = r;
                    self.sound.player("menu_focus", 1, 0.4);
                }
            }
            Some(RecipeTouch::Button(_)) | None => {}
        }
        if pressed & SCE_CTRL_CIRCLE != 0 || touch_circle {
            crate::info!("Crafting: {} closed", s.view.made_at);
            self.sound.player("menu_cancel", 1, 0.6);
            self.game.craft_close();
            return 0;
        }
        if pressed & (SCE_CTRL_UP | SCE_CTRL_DOWN | SCE_CTRL_LTRIGGER | SCE_CTRL_RTRIGGER) != 0 {
            self.sound.player("menu_focus", 1, 0.4);
        }
        if pressed & (SCE_CTRL_LTRIGGER | SCE_CTRL_RTRIGGER) != 0 {
            let n = s.view.subcategories.len() + 1;
            s.filter = if pressed & SCE_CTRL_LTRIGGER != 0 { (s.filter + n - 1) % n } else { (s.filter + 1) % n };
            s.sel = 0;
        }
        let (n, picked) = {
            let shown = s.view.shown(s.filter);
            let n = shown.len().max(1);
            (n, shown.get(s.sel.min(n - 1)).map(|r| (r.form, r.can, r.times, r.label.clone())))
        };
        if pressed & SCE_CTRL_UP != 0 {
            s.sel = (s.sel + n - 1) % n;
        }
        if pressed & SCE_CTRL_DOWN != 0 {
            s.sel = (s.sel + 1) % n;
        }
        s.sel = s.sel.min(n - 1);
        if pressed & (SCE_CTRL_CROSS | SCE_CTRL_SQUARE) != 0 || touch_cross {
            if let Some((form, can, times, label)) = picked {
                if !can {
                    self.sound.player("menu_cancel", 1, 0.6);
                    crate::info!("Crafting: {label} cannot be made now");
                } else if times > 1 {
                    s.quantity = Some((form, 1, times as i32));
                    self.sound.player("menu_ok", 1, 0.5);
                } else {
                    make(self, &mut s, form, 1);
                }
            }
        }
        self.craft = Some(s);
        0
    }

    /// A trade (ShowBarterMenu from a merchant's dialogue), as the original's barter menu
    /// on a pad: LEFT and RIGHT the player's half and the merchant's, UP/DOWN the row, L/R
    /// the half's category, CROSS offers the row (or takes an offer back; more than five
    /// ask how many), SQUARE accepts the trade, CIRCLE leaves it. Returns the buttons left.
    fn barter_frame(&mut self, pressed: u32, touch: Option<(f32, f32)>) -> u32 {
        use nvv_game::menus::{ItemTouch, QuantityTouch};
        if self.barter.is_none() {
            // The request, else (a failsafe) NVForever's barter menu left open with no
            // request, while talking: the trade is with the one spoken to.
            let asked = self.game.take_barter().or_else(|| {
                let npc = self.live.as_ref().map(|l| l.npc)?;
                self.game.barter_menu_open().then(|| {
                    crate::info!("Barter: the menu is open with no request; with the one spoken to");
                    (npc, 0)
                })
            });
            let Some((merchant, discount)) = asked else { return pressed };
            let name = self.game.ref_name(merchant);
            // The goods: NVForever's merchant container (SetMerchantContainer, else XMRC),
            // else the cooked one (actors/vendors.txt), else the merchant's own inventory, so
            // the trade always opens (2026-12-03: "Can do." went back to the choices).
            let (container, from) = match (self.game.merchant_container(merchant), self.vendors.get(&merchant)) {
                (Some(c), _) => (c, "NVForever's container"),
                (None, Some(&c)) => (c, "cooked container"),
                (None, None) => (merchant, "own inventory"),
            };
            crate::info!("Barter: {name} ({from} {container:08X}, discount {discount})");
            self.sound.player("menu_ok", 1, 0.6);
            self.barter = Some(crate::gamebarter::BarterSession::new(merchant, name, container, discount));
            return pressed;
        }
        let Some(mut s) = self.barter.take() else { return pressed };
        // The quantity prompt takes every key while it is up: LEFT/RIGHT one, L/R ten,
        // CROSS OK, CIRCLE Cancel [NVForever barter-menu.md §7].
        if let Some(mut q) = s.quantity.take() {
            if pressed & (SCE_CTRL_LEFT | SCE_CTRL_RIGHT | SCE_CTRL_LTRIGGER | SCE_CTRL_RTRIGGER) != 0 {
                self.sound.player("menu_focus", 1, 0.4);
            }
            let step = |p: u32, less: u32, more: u32, k: i32| if p & less != 0 { -k } else if p & more != 0 { k } else { 0 };
            q.amount = (q.amount + step(pressed, SCE_CTRL_LEFT, SCE_CTRL_RIGHT, 1) + step(pressed, SCE_CTRL_LTRIGGER, SCE_CTRL_RTRIGGER, 10)).clamp(1, q.most.max(1));
            let mut touch_ok = false;
            let mut touch_cancel = false;
            match touch.and_then(|(tx, ty)| nvv_game::menus::quantity_touch(tx, ty)) {
                Some(QuantityTouch::Fraction(f)) => {
                    q.amount = ((f * q.most.max(1) as f32).round() as i32).clamp(1, q.most.max(1));
                    self.sound.player("menu_focus", 1, 0.4);
                }
                Some(QuantityTouch::Step(d)) => {
                    q.amount = (q.amount + d).clamp(1, q.most.max(1));
                    self.sound.player("menu_focus", 1, 0.4);
                }
                Some(QuantityTouch::Ok) => touch_ok = true,
                Some(QuantityTouch::Cancel) => touch_cancel = true,
                None => {}
            }
            if pressed & SCE_CTRL_CROSS != 0 || touch_ok {
                s.offer(q.id, q.from_player, if q.back { -q.amount } else { q.amount });
                self.sound.player("menu_ok", 1, 0.5);
            } else if pressed & SCE_CTRL_CIRCLE != 0 || touch_cancel {
                self.sound.player("menu_cancel", 1, 0.6);
            } else {
                s.quantity = Some(q);
            }
            self.barter = Some(s);
            return 0;
        }
        let touch_hit = touch.and_then(|(tx, ty)| {
            let ui = self.ui.as_ref()?;
            let v = self.game.barter_view(&s);
            let rows_for = |side: usize| -> Vec<nvv_game::menus::Row> {
                v.shown(&s.offers, side, s.cat[side])
                    .into_iter()
                    .map(|r| nvv_game::menus::Row { name: r.ware.name, count: r.ware.count, price: Some(crate::gamebarter::price_text(r.ware.price)), equipped: false, offered: r.offered, dim: false })
                    .collect()
            };
            let (player, merchant) = (rows_for(1), rows_for(0));
            let m = nvv_game::menus::ItemMenu {
                barter: true,
                left: nvv_game::menus::Half { title: "", figure: "", rows: &player, sel: (s.side == 1).then_some(s.sel), scroll: &s.scroll[1] },
                right: nvv_game::menus::Half { title: "", figure: "", rows: &merchant, sel: (s.side == 0).then_some(s.sel), scroll: &s.scroll[0] },
                focus: if s.side == 1 { 0 } else { 1 },
                card: None,
                flow: nvv_game::menus::Flow::None,
                buttons: [("Accept", nvv_game::menus::Pad::Square, !s.offers.is_empty()), ("Exit", nvv_game::menus::Pad::Circle, true)],
                subtitle: "",
            };
            nvv_game::menus::item_menu_touch(ui, &m, tx, ty)
        });
        let mut touch_cross = false;
        let mut touch_square = false;
        let mut touch_circle = false;
        match touch_hit {
            Some(ItemTouch::Button(1)) => touch_circle = true,
            Some(ItemTouch::Button(0)) => touch_square = true,
            Some(ItemTouch::Header(vis_side)) => {
                let side = 1 - vis_side;
                s.side = side;
                let n = nvv_game::menus::CATEGORIES.len();
                s.cat[s.side] = (s.cat[s.side] + 1) % n;
                s.sel = 0;
                self.sound.player("menu_focus", 1, 0.4);
            }
            Some(ItemTouch::Row { side: vis_side, row }) => {
                let side = 1 - vis_side;
                if s.side != side {
                    s.side = side;
                    s.sel = row;
                    self.sound.player("menu_focus", 1, 0.4);
                } else if s.sel == row {
                    touch_cross = true;
                } else {
                    s.sel = row;
                    self.sound.player("menu_focus", 1, 0.4);
                }
            }
            Some(ItemTouch::Button(_)) | None => {}
        }
        if pressed & SCE_CTRL_CIRCLE != 0 || touch_circle {
            crate::info!("Barter: {} over{}", s.name, if s.offers.is_empty() { String::new() } else { format!(" ({} offers dropped)", s.offers.len()) });
            self.sound.player("menu_cancel", 1, 0.6);
            self.game.barter_close();
            return 0;
        }
        if pressed & (SCE_CTRL_LEFT | SCE_CTRL_RIGHT | SCE_CTRL_UP | SCE_CTRL_DOWN | SCE_CTRL_LTRIGGER | SCE_CTRL_RTRIGGER) != 0 {
            self.sound.player("menu_focus", 1, 0.4);
        }
        if pressed & SCE_CTRL_LEFT != 0 && s.side != 1 {
            s.side = 1;
            s.sel = 0;
        }
        if pressed & SCE_CTRL_RIGHT != 0 && s.side != 0 {
            s.side = 0;
            s.sel = 0;
        }
        if pressed & (SCE_CTRL_LTRIGGER | SCE_CTRL_RTRIGGER) != 0 {
            let n = nvv_game::menus::CATEGORIES.len();
            let c = &mut s.cat[s.side];
            *c = if pressed & SCE_CTRL_LTRIGGER != 0 { (*c + n - 1) % n } else { (*c + 1) % n };
            s.sel = 0;
        }
        let v = self.game.barter_view(&s);
        let rows = v.shown(&s.offers, s.side, s.cat[s.side]);
        let n = rows.len().max(1);
        if pressed & SCE_CTRL_UP != 0 {
            s.sel = (s.sel + n - 1) % n;
        }
        if pressed & SCE_CTRL_DOWN != 0 {
            s.sel = (s.sel + 1) % n;
        }
        s.sel = s.sel.min(n - 1);
        if pressed & SCE_CTRL_CROSS != 0 || touch_cross {
            if let Some(r) = rows.get(s.sel) {
                // A row of the player's half is the player's own, or an offer from the
                // merchant; the merchant's half the other way round.
                let from_player = (s.side == 1) != r.offered;
                s.msg.clear();
                if r.ware.count > crate::gamebarter::ASK_OVER {
                    s.quantity = Some(crate::gamebarter::Quantity { id: r.ware.id, from_player, back: r.offered, most: r.ware.count, amount: r.ware.count });
                } else {
                    s.offer(r.ware.id, from_player, if r.offered { -1 } else { 1 });
                    self.sound.player("menu_ok", 1, 0.5);
                }
            }
        }
        if (pressed & SCE_CTRL_SQUARE != 0 || touch_square) && !s.offers.is_empty() {
            match self.game.barter_accept(&s) {
                Ok(l) => {
                    crate::info!("Barter: {}: {l}", s.name);
                    self.sound.player("menu_ok", 1, 0.7);
                    s.offers.clear();
                    s.msg.clear();
                    self.refresh_carried();
                    self.mobility_in = 0.0;
                }
                Err(e) => {
                    crate::info!("Barter: {}: refused: {e}", s.name);
                    self.sound.player("menu_cancel", 1, 0.6);
                    s.msg = e;
                }
            }
        }
        self.barter = Some(s);
        0
    }

    /// The trigger volumes: the player walking into one, staying, or out of it runs its
    /// script's blocks in NVForever's game (the opening's walk to the Vit-o-matic).
    fn trigger_frame(&mut self) {
        if !self.game.running() || !self.walking {
            return;
        }
        let here = self.here();
        let p = self.body.pos + Vec3::Z * 60.0;
        let player = fnv_sim::FormId::PLAYER_REF.0;
        let mut now = std::collections::BTreeSet::new();
        for (id, place, c, rz, h) in &self.triggers {
            if *place != here || (p - *c).length() > h.length() + 200.0 || !self.game.ref_enabled(*id) {
                continue;
            }
            // Into the box's own frame (placements turn clockwise about z).
            let d = p - *c;
            let (s, co) = rz.sin_cos();
            let local = Vec3::new(d.x * co - d.y * s, d.x * s + d.y * co, d.z);
            if local.x.abs() <= h.x && local.y.abs() <= h.y && local.z.abs() <= h.z {
                now.insert((*id, player));
            }
        }
        // The other actors in the triggers near the player (a script's `OnTrigger <actor>`
        // block: VCG01DocMitchellChairTriggerSCRIPT waits for Doc Mitchell in his chair
        // before the psych test).
        if let Some(a) = &self.actors {
            let a = a.borrow();
            for (id, place, c, rz, h) in &self.triggers {
                if *place != here || (p - *c).length() > 3000.0 || !self.game.ref_enabled(*id) {
                    continue;
                }
                let (s, co) = rz.sin_cos();
                for &i in &self.nearby.actors {
                    let Some(st) = a.states.get(i) else { continue };
                    if st.dead || a.hidden.contains(&i) || a.placed[i].place != here {
                        continue;
                    }
                    let d = st.pos + Vec3::Z * 60.0 - *c;
                    if d.length() > h.length() + 60.0 {
                        continue;
                    }
                    let local = Vec3::new(d.x * co - d.y * s, d.x * s + d.y * co, d.z);
                    if local.x.abs() <= h.x && local.y.abs() <= h.y && local.z.abs() <= h.z {
                        now.insert((*id, a.placed[i].form_id));
                    }
                }
            }
        }
        for &(t, who) in now.difference(&self.inside_triggers) {
            let ok = self.game.trigger_event_by(t, 0, who, false);
            crate::info!("Trigger {t:08X}: {who:08X} walked in (answered: {ok})");
        }
        // Like NVForever, dispatch Enter, then OnTrigger (including entering actors),
        // then Leave. Only the first OnTrigger for each volume advances its script clock.
        let mut last = None;
        for &(t, who) in &now {
            self.game.trigger_event_by(t, 1, who, last != Some(t));
            last = Some(t);
        }
        for &(t, who) in self.inside_triggers.difference(&now) {
            if self.game.trigger_leaves(t, who) {
                self.game.trigger_event_by(t, 2, who, false);
            }
        }
        self.inside_triggers = now;
    }

    /// Ensures `self.actors_here` lists the `actors.placed` indices currently in `self.here()`,
    /// rebuilding only when the current `Place` or total placed actor count changes.
    fn sync_actors_here(&mut self) {
        let here = self.here();
        let Some(actors) = self.actors.as_ref() else {
            self.actors_here = None;
            return;
        };
        let len = actors.borrow().placed.len();
        if self.actors_here.as_ref().is_some_and(|(p, l, _)| *p == here && *l == len) {
            return;
        }
        let indices: Vec<usize> = {
            let a = actors.borrow();
            (0..len).filter(|&i| a.placed[i].place == here).collect()
        };
        self.actors_here = Some((here, len, indices));
    }

    /// The near lists: the actors within [`NEAR_ACTORS`] of the player (every
    /// [`NEAR_ACTORS_EVERY`] seconds), the containers, activators, seats and terminals within
    /// [`NEAR_OBJECTS`] (when the player has gone [`NEAR_MOVE`] or changed place).
    fn refresh_nearby(&mut self, dt: f32) {
        let here = self.here();
        let feet = self.body.pos;
        let changed = self.nearby.place != Some(here) || (feet - self.nearby.at).truncate().length() > NEAR_MOVE;
        let need_actors = changed || self.nearby.age + dt >= NEAR_ACTORS_EVERY;
        if need_actors {
            self.sync_actors_here();
        }
        let here_list = self.actors_here.as_ref().map_or(&[][..], |h| h.2.as_slice());
        let n = &mut self.nearby;
        n.age += dt;
        if changed {
            let near = |p: Vec3| (p - feet).truncate().length() < NEAR_OBJECTS;
            n.containers = self.loot.containers.iter().enumerate().filter(|(_, c)| c.place == here && near(c.pos)).map(|(i, _)| i).collect();
            n.activators = self.activators.iter().enumerate().filter(|(_, t)| t.1 == here && near(t.2)).map(|(i, _)| i).collect();
            n.seats = self.seats.iter().enumerate().filter(|(_, t)| t.1 == here && near(t.2)).map(|(i, _)| i).collect();
            n.terminals = self.terminals.iter().enumerate().filter(|(_, t)| t.1 == here && near(t.2)).map(|(i, _)| i).collect();
            n.at = feet;
        }
        if need_actors {
            n.age = 0.0;
            if let Some(a) = &self.actors {
                let a = a.borrow();
                n.actors = here_list.iter().copied().filter(|&i| a.placed[i].place == here && (a.states[i].pos - feet).truncate().length() < NEAR_ACTORS).collect();
            }
        }
        n.place = Some(here);
    }

    /// Where the people near the player look (`ActorSet::look_at`): the player while they
    /// talk with the player, while a script's Look holds them on the player, or when the
    /// player is close [design: the original's head tracking; its rules are not known]; a
    /// script's Look at someone else, at that one.
    fn look_targets(&mut self) {
        let Some(actors) = self.actors.as_ref() else { return };
        let here = self.here();
        let talking_to = self.live.as_ref().map(|l| l.actor);
        let eye = self.eye;
        let running = self.game.running();
        let mut a = actors.borrow_mut();
        a.look_at.clear();
        if !running {
            return;
        }
        let near: Vec<usize> = self.nearby.actors.iter().copied().filter(|&i| i < a.placed.len() && a.placed[i].place == here && !a.states[i].dead && a.states[i].pos.distance(eye) < 700.0 && !a.hidden.contains(&i)).collect();
        for i in near {
            let id = a.placed[i].form_id;
            if self.combat.arms.hostile.contains_key(&id) {
                continue;
            }
            let target = match self.game.script_look(id) {
                Some(0x14) => Some(eye),
                Some(t) => self.ai_index.get(&t).map(|&j| a.states[j].pos + Vec3::Z * 110.0),
                None if talking_to == Some(i) => Some(eye),
                None if a.states[i].pos.distance(eye) < 350.0 => Some(eye),
                None => None,
            };
            if let Some(t) = target {
                a.look_at.insert(i, t);
            }
        }
    }

    /// The objects scripts swap textures on (the psych test's card): drawn while the game
    /// has them in the world, with the texture the last SwapTexture named.
    fn swap_objects_frame(&mut self) {
        if self.swap_objects.is_empty() {
            let text = std::fs::read_to_string(Path::new(config::cooked_dir()).join("actors").join("swaps.txt")).unwrap_or_default();
            for l in text.lines() {
                let f: Vec<&str> = l.split_whitespace().collect();
                if f.first() == Some(&"tex") && f.len() == 3 {
                    self.swap_textures.insert(f[1].to_ascii_lowercase(), f[2].to_string());
                    continue;
                }
                if f.len() < 10 {
                    continue;
                }
                let (Ok(r), Some(place)) = (u32::from_str_radix(f[0], 16), parse_place(f[1])) else { continue };
                let n: Vec<f32> = f[2..9].iter().filter_map(|x| x.parse().ok()).collect();
                if n.len() != 7 {
                    continue;
                }
                let m = placement_of([n[0], n[1], n[2]], [n[3], n[4], n[5]], n[6]);
                self.swap_objects.push((r, place, m, f[9].to_string()));
            }
            if self.swap_objects.is_empty() {
                // Nothing cooked: an empty entry so the file is read once.
                self.swap_objects.push((0, Place::Interior(0), Mat4::IDENTITY, String::new()));
            }
        }
        let Some(actors) = self.actors.as_ref() else { return };
        let here = self.here();
        let mut objects = Vec::new();
        for (r, place, m, model) in self.swap_objects.clone() {
            if r == 0 || place != here || !self.game.ref_enabled(r) {
                continue;
            }
            let texture = self.game.swapped_texture(r).and_then(|t| self.swap_textures.get(&t.to_ascii_lowercase()).cloned()).and_then(|name| {
                let id = match self.renderer.textures.lookup(&name) {
                    Some(id) => id,
                    None => {
                        let bytes = nvv_cooked::read_texture(Path::new(config::cooked_dir()), &name)?;
                        let gl = &self.renderer.gl;
                        self.renderer.textures.load_dds(gl, &name, &bytes, 0)
                    }
                }?;
                Some(self.renderer.textures.get(id))
            });
            objects.push(nvv_render::actors::SwapObject { place, world: m, model, texture, shown: true });
        }
        actors.borrow_mut().objects = objects;
    }

    /// Where the view is while the player sits or, in the opening, while a script package
    /// plays the player's idles: the eye, and the view's direction when the camera is
    /// animated (None: the player looks around). The opening's packages
    /// [observed: their PACK records]: `VCG01PlayerSection0` (stage 0) lies in the bed
    /// (`SpecialIdle_NVCG01PlayerWakeup`, a loop), `VCG01PlayerSection1` (stage 5, "player
    /// tries to get up") sits up (`...SitUp`) and stays sitting on the bed (`...Bedsit`, a
    /// loop), `VCG01PlayerSection2` (a line of Doc's) stands up (`...StandUp`, 11 s); stage
    /// 50 removes the package ("turn off the animated cam so the player can look around").
    /// The camera follows the clips' `Camera1st` node from where the player was put
    /// (VCG01PlayerStartMarkerREF).
    /// Where actor `i`'s face is, as drawn now: its head part's bone (the skeleton's body
    /// parts), a little above it; else near the top of its bounds.
    fn speaker_face(&mut self, i: usize) -> Option<Vec3> {
        let actors = self.actors.as_ref()?;
        let mut a = actors.borrow_mut();
        let (skel, bones) = a.bones_world(i)?;
        let head = self.combat.parts.get(&skel).and_then(|ps| ps.iter().find(|p| p.head)).and_then(|p| bones.get(p.bone)).map(|m| m.w_axis.truncate());
        let at = match head {
            Some(p) => p,
            None => {
                let (c, r) = a.bounds(i)?;
                c + Vec3::Z * r * 0.75
            }
        };
        Some(at + Vec3::Z * 6.0)
    }

    fn posture(&mut self, dt: f32) -> Option<(Vec3, Option<Vec3>)> {
        // Seated: the seated eye [hypothesis: the seated loop lowers the body 30 units,
        // NVForever furniture.md §4: 118 - 30].
        const SEATED_EYE: f32 = 88.0;
        if self.seat_move.is_some() {
            return Some(self.seat_move_frame(dt));
        }
        if self.seated.is_some() {
            return Some((self.body.pos + Vec3::Z * SEATED_EYE, None));
        }
        let pkg = if self.inside.is_some() { self.game.player_script_package() } else { None };
        let first: Option<&'static str> = match pkg.as_deref() {
            Some("VCG01PlayerSection0") => Some("wakeup"),
            Some("VCG01PlayerSection1") => Some("situp"),
            Some("VCG01PlayerSection2") => Some("standup"),
            _ => None,
        };
        match (first, self.opening_cam.take()) {
            (Some(clip), Some((was, c, t, root, heading))) if pkg.as_deref() == Some(was.as_str()) => {
                self.opening_cam = Some((was, c, t + dt, root, heading));
                let _ = clip;
            }
            (Some(clip), old) => {
                // A new package: its clip from the start, from where the player was put.
                let (root, heading) = match old {
                    Some((_, _, _, r, h)) => (r, h),
                    None => (self.body.pos, self.game.player_rot_z().unwrap_or(0.0)),
                };
                crate::info!("Opening: {} plays {clip}", pkg.clone().unwrap_or_default());
                self.opening_cam = Some((pkg.clone().unwrap_or_default(), clip, 0.0, root, heading));
            }
            (None, Some((was, c, t, root, heading))) => {
                // The package was taken off: the camera is the player's again, looking where
                // the clip left it (a stand-up under way first ends).
                let len = self.opening_clips.get(c).map_or(0.0, |(fps, f)| f.len().saturating_sub(1) as f32 / fps);
                if c == "standup" && t < len {
                    self.opening_cam = Some((was, c, t + dt, root, heading));
                } else {
                    crate::info!("Opening: the camera is the player's");
                    self.body = nvv_phys::Character::new(root + Vec3::new(0.0, 0.0, 4.0));
                    return None;
                }
            }
            (None, None) => return None,
        }
        let (_, clip, t, root, heading) = self.opening_cam.clone()?;
        // Each clip plays once and holds its last frame (the player saw waking up repeat,
        // 2026-11-29): lying awake after waking, sitting on the bed after sitting up (the
        // bed-sit loop starts 6 units off where sitting up ends, and would jump), standing
        // after standing up.
        let Some((fps, frames)) = self.opening_clips.get(clip) else {
            // Without the cooked clips: the eye low on the bed, the view free.
            return Some((root + Vec3::Z * if clip == "wakeup" { 55.0 } else { 86.0 }, None));
        };
        let n = frames.len();
        if n == 0 {
            return None;
        }
        let f = t * fps;
        let f = f.min((n - 1) as f32);
        let (k0, u) = (f.floor() as usize, f.fract());
        let k1 = (k0 + 1).min(n - 1);
        let (p0, d0) = frames[k0.min(n - 1)];
        let (p1, d1) = frames[k1];
        let (pos, dir) = (p0.lerp(p1, u), d0.lerp(d1, u).normalize_or(Vec3::Y));
        // The player's space to the world: headings turn clockwise from +Y.
        let (sn, cs) = heading.sin_cos();
        let turn = |v: Vec3| Vec3::new(v.x * cs + v.y * sn, -v.x * sn + v.y * cs, v.z);
        Some((root + turn(pos), Some(turn(dir))))
    }

    /// The clip that gets on (`off` false) or off furniture by entry point `marker`: a
    /// woman's where the IDLE tree gives her one, else the plain one.
    fn furniture_move(&self, marker: u8, off: bool, female: bool) -> Option<FurnitureMove> {
        pick_move(&self.furniture_moves, marker, off, female)
    }

    /// Starts getting off seat `k` with the cooked clip; false without one (the player then
    /// stands up at once).
    fn begin_getting_off(&mut self, k: usize) -> bool {
        let (r, entry, heading, marker) = (self.seats[k].0, self.seats[k].2, self.seats[k].3, self.seats[k].4);
        let female = self.game.actor_female(u32::MAX);
        let Some(mv) = self.furniture_move(marker, true, female).filter(|_| self.seat_view.is_some()) else { return false };
        let start_turn = self.furniture_move(marker, false, female).map_or(mv.turns.1, |m| m.turns.0);
        let Some(b) = self.player_body.as_mut() else { return false };
        b.set_furniture(Some(&mv.clip));
        self.seat_yaw = std::f32::consts::FRAC_PI_2 - heading;
        let facing = (heading - (mv.turns.1 - start_turn)).rem_euclid(std::f32::consts::TAU);
        self.seat_move = Some(SeatMove { off: true, t: 0.0, entry, heading, marker, sounds: 0, facing, start_turn, female });
        self.game.set_player_furniture_state(Some((r, marker)), crate::gameterm::GETTING_OFF);
        true
    }

    /// Getting on or off furniture moves on by `dt` (NVForever furniture.md §4): the body
    /// follows the clip's `Bip01` from the entry point, the clip's sounds play, and at its
    /// end the loop starts (on) or the player stands at the entry point with the back to
    /// the furniture (off). The eye: the `Bip01` place, between standing and seated height.
    fn seat_move_frame(&mut self, dt: f32) -> (Vec3, Option<Vec3>) {
        const STAND_EYE: f32 = 118.0;
        const SEATED_EYE: f32 = 88.0;
        let Some(mut m) = self.seat_move.take() else { return (self.body.pos + Vec3::Z * SEATED_EYE, None) };
        let Some(mv) = self.furniture_move(m.marker, m.off, m.female) else {
            return (self.body.pos + Vec3::Z * SEATED_EYE, None);
        };
        m.t += dt;
        let (sn, cs) = m.heading.sin_cos();
        let turn = |v: [f32; 2]| Vec3::new(v[0] * cs + v[1] * sn, -v[0] * sn + v[1] * cs, 0.0);
        let t = m.t.min(mv.len);
        let bip = mv.at(t);
        let first = mv.at(0.0);
        // The body's place (what the camera follows) and where its feet are drawn: the
        // drawn clip keeps its first `Bip01` key, so the feet go back by that much.
        let pos = m.entry + turn(bip);
        self.body.pos = pos;
        self.seat_feet = m.entry + turn([bip[0] - first[0] - mv.start[0], bip[1] - first[1] - mv.start[1]]);
        while let Some((at, name)) = mv.sounds.get(m.sounds) {
            if *at > t {
                break;
            }
            m.sounds += 1;
            if let Some(id) = self.game.form_by_edid(name) {
                let (ear, fwd) = self.view_ray();
                self.sound.scripted(id, Some(pos + Vec3::Z * 40.0), ear, fwd);
            }
        }
        let u = (t / mv.len.max(0.01)).clamp(0.0, 1.0);
        let eye = if m.off { SEATED_EYE + (STAND_EYE - SEATED_EYE) * u } else { STAND_EYE + (SEATED_EYE - STAND_EYE) * u };
        if let Some(b) = self.player_body.as_mut() {
            b.hold_time(Some((t).min((mv.len - 0.02).max(0.0))));
        }
        if m.t < mv.len {
            self.seat_move = Some(m);
            return (pos + Vec3::Z * eye, None);
        }
        if let Some(b) = self.player_body.as_mut() {
            b.hold_time(None);
        }
        let Some((k, _)) = self.seated else { return (pos + Vec3::Z * eye, None) };
        let r = self.seats[k].0;
        if !m.off {
            // On: the loop, the body turned the way it needs.
            if let (Some((clip, ..)), Some(b)) = (self.player_furniture.get(&m.marker), self.player_body.as_mut()) {
                b.set_furniture(Some(clip));
            }
            self.seat_yaw = std::f32::consts::FRAC_PI_2 - m.facing;
            self.seat_feet = pos;
            self.game.set_player_furniture(Some((r, m.marker)));
            crate::info!("Sat on {} ({r:08X}, entry point {})", self.seats[k].5, m.marker);
            if self.seat_beds.contains(&r) {
                self.open_wait(true, Some(r), true);
            }
            return (pos + Vec3::Z * SEATED_EYE, None);
        }
        // Off: standing at the entry point, the back to the furniture.
        self.seated = None;
        self.body = nvv_phys::Character::new(pos + Vec3::new(0.0, 0.0, 4.0));
        self.eye = self.body.eye();
        self.yaw = std::f32::consts::FRAC_PI_2 - m.facing;
        self.game.set_player_furniture(None);
        if let Some(v) = self.seat_view.take() {
            self.third_person = v;
        }
        if let Some(b) = self.player_body.as_mut() {
            b.set_furniture(None);
        }
        crate::info!("Got up from {}", self.seats[k].5);
        (pos + Vec3::Z * STAND_EYE, None)
    }

    /// An activator in reach: CROSS activates it in NVForever's game (its script runs); a
    /// seat in reach: CROSS sits on it, CROSS or the stick gets up.
    fn activator_frame(&mut self, pressed: u32) -> u32 {
        let free = self.walking && self.term.is_none() && !self.pipboy.open && self.live.is_none() && self.npc.is_none() && self.corpse.is_none() && self.chest.is_none() && self.terminal.is_none();
        // Seated: CROSS or a push of the stick gets up, when the game lets the player move
        // (NVForever furniture.md §4: a movement control or activating again).
        if let Some((k, stood)) = self.seated {
            let push = self.stick_move.0.abs().max(self.stick_move.1.abs()) > 0.6;
            // Getting on or off plays out first (the clip holds the body meanwhile).
            if self.seat_move.is_some() {
                return if self.live.is_none() { pressed & !SCE_CTRL_CROSS } else { pressed };
            }
            if !self.controls_off[0] && self.live.is_none() && (pressed & SCE_CTRL_CROSS != 0 || push) && self.begin_getting_off(k) {
                crate::info!("Getting up from {}", self.seats[k].5);
            } else if !self.controls_off[0] && self.live.is_none() && (pressed & SCE_CTRL_CROSS != 0 || push) {
                self.seated = None;
                self.body = nvv_phys::Character::new(stood + Vec3::new(0.0, 0.0, 4.0));
                self.eye = self.body.eye();
                self.game.set_player_furniture(None);
                if let Some(v) = self.seat_view.take() {
                    self.third_person = v;
                }
                if let Some(b) = self.player_body.as_mut() {
                    b.set_furniture(None);
                }
                crate::info!("Got up from {}", self.seats[k].5);
            }
            return if self.live.is_none() { pressed & !SCE_CTRL_CROSS } else { pressed };
        }
        if let Some(k) = self.seat.filter(|_| free && self.activator.is_none() && pressed & SCE_CTRL_CROSS != 0) {
            let (r, entry, heading, marker, name) = (self.seats[k].0, self.seats[k].2, self.seats[k].3, self.seats[k].4, self.seats[k].5.clone());
            self.seated = Some((k, self.body.pos));
            // Where getting on leaves the body and how it turns (the player's own clips,
            // cooked; else the chairs' table), and the loop on the third-person body, seen
            // in the third person while on it (the original shows the player's body sit).
            let furniture = self.player_furniture.get(&marker).cloned();
            let (at, facing) = match &furniture {
                Some((_, x, y, stop, looped)) => {
                    let (sn, cs) = heading.sin_cos();
                    (entry + Vec3::new(x * cs + y * sn, -x * sn + y * cs, 0.0), (heading - (stop - looped)).rem_euclid(std::f32::consts::TAU))
                }
                None => seat_frame(entry, heading, marker),
            };
            if let (Some((clip, ..)), Some(b)) = (&furniture, self.player_body.as_mut()) {
                b.set_furniture(Some(clip));
                if self.seat_view.is_none() {
                    self.seat_view = Some(self.third_person);
                }
                self.third_person = true;
            }
            self.body = nvv_phys::Character::new(at);
            self.seat_feet = at;
            // Facing out of the seat (headings turn clockwise from +y).
            self.yaw = std::f32::consts::FRAC_PI_2 - facing;
            self.seat_yaw = self.yaw;
            self.pitch = 0.0;
            self.sneaking = false;
            // Getting on first, when its clip was cooked (NVForever furniture.md §4): the
            // body stands at the entry point facing along it and the clip carries it on.
            let female = self.game.actor_female(u32::MAX);
            let on = self.furniture_move(marker, false, female).filter(|_| furniture.is_some() && self.seat_view.is_some());
            if let (Some(mv), Some(b)) = (on, self.player_body.as_mut()) {
                b.set_furniture(Some(&mv.clip));
                self.seat_yaw = std::f32::consts::FRAC_PI_2 - heading;
                self.seat_move = Some(SeatMove { off: false, t: 0.0, entry, heading, marker, sounds: 0, facing, start_turn: mv.turns.0, female });
                self.body = nvv_phys::Character::new(entry);
                self.seat_feet = entry;
                self.game.set_player_furniture_state(Some((r, marker)), crate::gameterm::GETTING_ON);
                crate::info!("Getting on {name} ({r:08X}, entry point {marker}, {:.2} s)", mv.len);
                return pressed & !SCE_CTRL_CROSS;
            }
            self.game.set_player_furniture(Some((r, marker)));
            crate::info!("Sat on {name} ({r:08X}, entry point {marker})");
            // A bed: the Sleep menu opens once the player lies on it (NVForever
            // wait-menu.md §8, the owner's order there).
            if self.seat_beds.contains(&r) {
                self.open_wait(true, Some(r), true);
            }
            return pressed & !SCE_CTRL_CROSS;
        }
        let Some(k) = self.activator.filter(|_| free && pressed & SCE_CTRL_CROSS != 0) else { return pressed };
        let (id, name) = (self.activators[k].0, self.activators[k].3.clone());
        match self.game.activate_ref(id) {
            Ok(r) if r.contains("\"locked\"") => {
                // Locked without its key: the lock to pick (a door that opens in place).
                crate::info!("{name} ({id:08X}) is locked: {}", r.chars().take(120).collect::<String>());
                match self.game.lock_opening(id) {
                    Ok(Some((level, pins))) => {
                        self.start_lockpick(Pick::Ref(id, name), level, pins);
                    }
                    Ok(None) => self.toast = Some(("Locked".to_string(), 2.0)),
                    Err(why) => self.toast = Some((why, 2.5)),
                }
            }
            Ok(r) => {
                crate::info!("Activated {name} ({id:08X}): {}", r.chars().take(160).collect::<String>());
                if self.mine_ids.contains(&id) && !self.game.mine_present(id) {
                    self.mine_disarmed(id);
                }
            }
            Err(e) => {
                crate::info!("Activate {name}: {e}");
                self.toast = Some((e, 2.0));
            }
        }
        pressed & !SCE_CTRL_CROSS
    }

    /// A terminal: CROSS on one in reach opens it (NVForever decides); while in use UP/DOWN
    /// pick an item, CROSS chooses it (a note shown closes with CROSS or CIRCLE), CIRCLE goes
    /// back a menu or leaves. Returns the buttons left.
    fn term_frame(&mut self, pressed: u32, touch: Option<(f32, f32)>) -> u32 {
        if self.term.is_none() {
            let free = self.walking && !self.pipboy.open && self.live.is_none() && self.npc.is_none() && self.corpse.is_none() && self.chest.is_none();
            if let (Some(k), true, true) = (self.terminal, free, pressed & SCE_CTRL_CROSS != 0) {
                let (id, name) = (self.terminals[k].0, self.terminals[k].3.clone());
                match self.game.term_open(id, &name) {
                    Ok(s) => {
                        crate::info!("Terminal: {name} open");
                        self.term = Some(s);
                    }
                    Err(e) => {
                        crate::info!("Terminal: {name}: {e}");
                        self.toast = Some((e, 3.0));
                    }
                }
                return pressed & !SCE_CTRL_CROSS;
            }
            return pressed;
        }
        let Some(mut s) = self.term.take() else { return pressed };
        // The hacking game (a locked terminal): the D-pad moves over the dump (LEFT/RIGHT a
        // word or symbol at a time, UP/DOWN a row, L/R the other column), a tap puts the
        // cursor there (a second tap picks), CROSS picks, CIRCLE leaves.
        if let Some(h) = s.hack.as_mut() {
            use fnv_game::hacking::{DUMP_CHARS, ROWS, ROW_CHARS};
            if let Some(t) = h.granted_for.as_mut() {
                *t += 1.0 / 30.0;
                if *t > 1.5 {
                    s.hack = None;
                    s.sel = 0;
                }
                self.term = Some(s);
                return 0;
            }
            if pressed & SCE_CTRL_CIRCLE != 0 || touch.is_some_and(|(tx, ty)| tx >= 740.0 && ty >= 492.0) {
                crate::info!("Terminal: {} left while hacking", s.name);
                return 0;
            }
            let col_chars = ROWS * ROW_CHARS;
            let cursor_was = h.cursor;
            let span = h.puzzle.span(h.puzzle.target(h.cursor));
            if pressed & SCE_CTRL_RIGHT != 0 {
                h.cursor = span.end.min(DUMP_CHARS - 1);
            }
            if pressed & SCE_CTRL_LEFT != 0 && span.start > 0 {
                let c = span.start - 1;
                h.cursor = h.puzzle.span(h.puzzle.target(c)).start;
            }
            if pressed & SCE_CTRL_UP != 0 && h.cursor % col_chars >= ROW_CHARS {
                h.cursor -= ROW_CHARS;
            }
            if pressed & SCE_CTRL_DOWN != 0 && h.cursor % col_chars + ROW_CHARS < col_chars {
                h.cursor += ROW_CHARS;
            }
            if pressed & (SCE_CTRL_LTRIGGER | SCE_CTRL_RTRIGGER) != 0 {
                let column = h.cursor / col_chars;
                h.cursor = (1 - column.min(1)) * col_chars + h.cursor % col_chars;
            }
            let mut pick = pressed & SCE_CTRL_CROSS != 0;
            if let Some(i) = touch.and_then(|(x, y)| hack_char_at(self.ui.as_ref(), x, y)) {
                if h.puzzle.span(h.puzzle.target(h.cursor)).contains(&i) {
                    pick = true;
                } else {
                    h.cursor = i;
                }
            }
            // The cursor's key click as it moves [observed: ui_hacking_charsingle].
            if h.cursor != cursor_was && !pick {
                self.sound.player("hack_char", 4, 0.5);
            }
            if pick {
                self.sound.player("hack_enter", 3, 0.6);
                match self.game.term_hack_pick(&mut s) {
                    crate::gameterm::HackPick::Granted(xp) => {
                        crate::info!("Terminal: {} hacked (+{xp:.0} XP)", s.name);
                        self.sound.player("hack_good", 1, 0.8);
                    }
                    crate::gameterm::HackPick::LockedOut => {
                        crate::info!("Terminal: {} locked out", s.name);
                        self.sound.player("hack_bad", 1, 0.8);
                        self.toast = Some(("Terminal locked".to_string(), 2.5));
                        return 0;
                    }
                    crate::gameterm::HackPick::Other => {}
                }
            }
            self.term = Some(s);
            return 0;
        }
        if s.note.is_some() {
            if pressed & (SCE_CTRL_CROSS | SCE_CTRL_CIRCLE) != 0 || touch.is_some() {
                s.note = None;
            }
            self.term = Some(s);
            return 0;
        }
        let mut touch_cross = false;
        let mut touch_back = false;
        {
            let v = self.game.term_view(&s);
            let n = v.items.len().max(1);
            if pressed & SCE_CTRL_UP != 0 {
                s.sel = (s.sel + n - 1) % n;
            }
            if pressed & SCE_CTRL_DOWN != 0 {
                s.sel = (s.sel + 1) % n;
            }
            s.sel = s.sel.min(n - 1);
            if let Some((tx, ty)) = touch {
                if tx >= 740.0 && ty >= 492.0 {
                    touch_back = true;
                } else if (50.0..=910.0).contains(&tx) {
                    if let Some(top) = self.ui.as_ref().map(|ui| terminal_menu_top(ui, &s, &v)) {
                        for (k, _) in v.items.iter().enumerate() {
                            let ry = top + k as f32 * 28.0;
                            if ry > 480.0 {
                                break;
                            }
                            if (ry - 2.0..=ry + 26.0).contains(&ty) {
                                if s.sel == k {
                                    touch_cross = true;
                                } else {
                                    s.sel = k;
                                }
                                break;
                            }
                        }
                    }
                }
            }
        }
        let mut open = true;
        if pressed & SCE_CTRL_CROSS != 0 || touch_cross {
            let v = self.game.term_view(&s);
            if let Some(&(i, ref label)) = v.items.get(s.sel) {
                crate::info!("Terminal: chose \"{label}\"");
                open = self.game.term_choose(&mut s, i);
            }
        }
        if pressed & SCE_CTRL_CIRCLE != 0 || touch_back {
            s.stack.pop();
            s.sel = 0;
            s.result.clear();
            open = !s.stack.is_empty();
        }
        if open {
            self.term = Some(s);
        } else {
            crate::info!("Terminal: {} closed", s.name);
        }
        0
    }

    /// A menu NVForever opened over the game (a script's message box, a tutorial): shown
    /// with its buttons; UP/DOWN pick, CROSS presses. Returns the buttons left.
    /// Character creation (`crate::gamechargen`): the name, S.P.E.C.I.A.L., tag skills and
    /// traits menus the opening's scripts open, answered here; Done (TRIANGLE or START, or
    /// its button) writes the sheet into the game and closes the menu.
    fn chargen_frame(&mut self, pressed: u32, touch: Option<(f32, f32)>) -> u32 {
        use crate::gamechargen::{Sheet, DELETE, DONE, KEYS};
        // The Vita's keyboard up while the name menu went away: its name is still the
        // player's when it comes back.
        if self.ime.is_some() && !matches!(self.chargen.as_ref().map(|c| &c.sheet), Some(Sheet::Name { .. })) {
            if let Some(done) = self.ime.as_mut().and_then(|k| k.poll()) {
                self.ime = None;
                if let Some(t) = done {
                    let name = self.game.set_player_name(t.trim());
                    crate::info!("Character creation: name {} (typed after the menu closed)", name.unwrap_or_default());
                }
            }
            return 0;
        }
        if let Some(c) = &self.chargen {
            // The game closed it by itself (the keyboard's name is taken above).
            if self.game.menu_code() != Some(c.code) && self.ime.is_none() {
                self.chargen = None;
            }
        }
        // The face menu: the RobCo Reflectron when cooked (`race_menu_frame`); without it,
        // no screen of its own (the default look is kept), left open half a second so the
        // opening's MenuMode 1036 block runs (it moves VCG01 from stage 36 to 40), then
        // closed.
        if self.game.menu_code() == Some(fnv_game::game::menus::RACE) && !self.creator.is_empty() {
            return self.race_menu_frame(pressed, touch);
        }
        if self.race_menu.take().is_some() {
            // The game closed it by itself.
            self.refresh_player_layers(true);
        }
        if self.chargen.is_none() && self.game.menu_code() == Some(fnv_game::game::menus::RACE) {
            self.race_frames += 1;
            if self.race_frames > 15 {
                self.game.close_menu_now();
                self.race_frames = 0;
                crate::info!("Character creation: the face menu closed (the default look is kept)");
            }
            return pressed;
        }
        self.race_frames = 0;
        let Some(mut c) = self.chargen.take() else {
            if self.nv_menu.is_none() {
                if let Some(c) = self.game.chargen_open() {
                    crate::info!("Character creation: menu {} open", c.code);
                    self.chargen = Some(c);
                    self.ime_offered = false;
                    return 0;
                }
            }
            return pressed;
        };
        let b = |m: u32| pressed & m != 0;
        // The name: the Vita's own keyboard comes up first; the name it enters is taken (as
        // Done). Closed without one, New Vitas's keys stay; R brings the Vita's back.
        let mut typed = false;
        if let Sheet::Name { text, limit, .. } = &mut c.sheet {
            if let Some(ime) = self.ime.as_mut() {
                match ime.poll() {
                    None => {
                        self.chargen = Some(c);
                        return 0;
                    }
                    Some(Some(t)) => {
                        self.ime = None;
                        let t: String = t.trim().chars().take(*limit).collect();
                        if !t.is_empty() {
                            *text = t;
                            typed = true;
                            // Taken now, whatever the menu does next; the sheet stays up with
                            // it so the player sees it, DONE (or R to type again) next.
                            let name = self.game.set_player_name(text);
                            crate::info!("Character creation: the Vita's keyboard typed {}", name.clone().unwrap_or_default());
                            c.notice = Some(format!("Your name is now {}", name.unwrap_or_default()));
                            self.sound.player("menu_ok", 1, 0.6);
                        }
                    }
                    Some(None) => self.ime = None,
                }
            } else if !self.ime_offered || b(SCE_CTRL_RTRIGGER) {
                self.ime_offered = true;
                // An empty box to type in while the name is still the game's default.
                let start = if text.as_str() == fnv_game::chargen::DEFAULT_NAME { "" } else { text.as_str() };
                // Not under test input automation (`input::AutoInput`): the emulator's keyboard
                // can't be driven by it; New Vitas's own keys take the pad.
                self.ime = if crate::input::auto_on() || crate::input::recording() { None } else { crate::ime::Ime::open("What is your name?", start, *limit) };
                if self.ime.is_some() {
                    self.chargen = Some(c);
                    return 0;
                }
            }
        }
        let mut toggle = if typed { None } else { c.pad(b(SCE_CTRL_UP), b(SCE_CTRL_DOWN), b(SCE_CTRL_LEFT), b(SCE_CTRL_RIGHT), b(SCE_CTRL_CROSS), b(SCE_CTRL_SQUARE)) };
        let mut done = b(SCE_CTRL_TRIANGLE) || b(SCE_CTRL_START);
        if typed {
            // The cursor on DONE, so CROSS takes the name.
            if let Sheet::Name { row, col, .. } = &mut c.sheet {
                *row = KEYS.len();
                *col = 1;
            }
        }
        if let Some((x, y)) = touch {
            let hit = c.hits.iter().find(|(r, _)| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]).map(|h| h.1);
            let name = matches!(c.sheet, Sheet::Name { .. });
            match hit {
                Some(DONE) => done = true,
                Some(DELETE) => c.type_key(KEYS.len(), 0),
                Some(w) if name => c.type_key(w / 100, w % 100),
                Some(w) if w >= 2000 => {
                    if let Sheet::Special { sheet, .. } = &mut c.sheet {
                        sheet.raise(w - 2000);
                    }
                    c.sel = w - 2000;
                }
                Some(w) if w >= 1000 => {
                    if let Sheet::Special { sheet, .. } = &mut c.sheet {
                        sheet.lower(w - 1000);
                    }
                    c.sel = w - 1000;
                }
                Some(w) => {
                    if !matches!(c.sheet, Sheet::Special { .. }) {
                        toggle = Some(w);
                    }
                    c.sel = w;
                }
                None => {}
            }
        }
        match toggle {
            Some(DONE) => done = true,
            Some(i) => {
                if self.game.chargen_toggle(&mut c, i) {
                    self.sound.player("vats_part", 1, 0.5);
                }
            }
            None => {}
        }
        if done && c.complete() {
            let l = self.game.chargen_done(&c);
            crate::info!("{l}");
            return 0;
        }
        self.chargen = Some(c);
        0
    }

    fn nv_menu_frame(&mut self, pressed: u32, touch: Option<(f32, f32)>) -> u32 {
        if self.chargen.is_some() {
            return pressed;
        }
        if self.nv_menu.is_none() {
            if self.game.menu_code().is_some_and(|c| matches!(c, fnv_game::game::menus::NAME | fnv_game::game::menus::LOVE_TESTER | fnv_game::game::menus::TAG_SKILLS | fnv_game::game::menus::TRAITS | fnv_game::game::menus::RACE)) {
                return pressed;
            }
            if let Some(m) = self.game.open_menu() {
                crate::info!("Game layer: menu {} open: {} {:?} buttons {:?}", m.code, m.title, m.text.chars().take(120).collect::<String>(), m.buttons.iter().map(|b| b.1.as_str()).collect::<Vec<_>>());
                self.nv_menu = Some((m, 0));
            }
            return pressed;
        }
        let touch_pick = touch.and_then(|(tx, ty)| {
            let ui = self.ui.as_ref()?;
            let (m, _) = self.nv_menu.as_ref()?;
            let labels: Vec<&str> = m.buttons.iter().map(|b| b.1.as_str()).collect();
            nvv_game::menus::message_touch(ui, &m.title, &m.text, &labels, tx, ty)
        });
        let Some((m, sel)) = self.nv_menu.as_mut() else { return pressed };
        let n = m.buttons.len().max(1);
        if pressed & SCE_CTRL_UP != 0 {
            *sel = (*sel + n - 1) % n;
        }
        if pressed & SCE_CTRL_DOWN != 0 {
            *sel = (*sel + 1) % n;
        }
        let mut touch_ok = false;
        if let Some(k) = touch_pick {
            if m.buttons.len() <= 1 || *sel == k {
                *sel = k;
                touch_ok = true;
            } else {
                *sel = k;
            }
        }
        if pressed & SCE_CTRL_CROSS != 0 || touch_ok {
            if let Some((m, sel)) = self.nv_menu.take() {
                let index = m.buttons.get(sel).map_or(0, |b| b.0);
                let l = self.game.menu_button(&m, index);
                crate::info!("{l}");
            }
        }
        0
    }

    /// What the compass marks [NVForever hud.md §11]: the living actors within Perception ×
    /// 300 (red when they would attack), the map markers within `iMapMarkerVisibleDistance`
    /// (10,000) while outdoors (hollow until found), the active quest's targets.
    fn compass_marks(&mut self, dt: f32) -> Vec<nvv_game::hud::CompassMark> {
        use nvv_game::hud::{CompassMark, MarkKind};
        let feet = self.body.pos;
        let here = self.here();
        let bearing = |p: Vec3| {
            let d = p - feet;
            d.x.atan2(d.y).to_degrees().rem_euclid(360.0)
        };
        let mut out = Vec::new();
        let perception = self.xp_rules.special.get(1).copied().unwrap_or(5).max(1) as f32;
        let range = perception * 300.0;
        if let Some(a) = &self.actors {
            let a = a.borrow();
            for &i in &self.nearby.actors {
                if i >= a.placed.len() {
                    continue;
                }
                let (p, s) = (&a.placed[i], &a.states[i]);
                if p.place != here || s.dead || a.hidden.contains(&i) {
                    continue;
                }
                let d = (s.pos - feet).truncate().length();
                if d > range || d < 1.0 {
                    continue;
                }
                let hostile = self.combat.arms.hostile.contains_key(&p.form_id) && !self.combat.peaceful.contains(&p.form_id);
                out.push(CompassMark { bearing: bearing(s.pos), kind: MarkKind::Actor { hostile } });
            }
        }
        if self.inside.is_none() {
            for (m, found) in self.pipboy.markers.iter().zip(self.pipboy.found.iter()) {
                if m.world == self.world && (m.pos - feet).truncate().length() < 10_000.0 {
                    out.push(CompassMark { bearing: bearing(m.pos), kind: MarkKind::Place { found: *found } });
                }
            }
        }
        self.quest_check -= dt;
        if self.quest_check <= 0.0 {
            self.quest_check = 0.5;
            let interior = self.inside.as_ref().map(|i| i.0);
            let marks = self.game.quest_marks(interior, self.world, self.pipboy.active_quest.as_deref(), &mut self.quest_doors);
            if marks.len() != self.quest_marks.len() {
                crate::info!("HUD: {} quest target(s) on the compass", marks.len());
            }
            self.quest_marks = marks;
        }
        for p in &self.quest_marks {
            out.push(CompassMark { bearing: bearing(Vec3::from(*p)), kind: MarkKind::Quest });
        }
        out
    }

    /// The enemy's health bar [NVForever hud.md §8]: a hurt actor under the crosshair (a
    /// ray along the view up to 8192, while no activation prompt is up), else the one the
    /// player fights, kept 5.5 s after the crosshair leaves it; none at full health or dead.
    fn enemy_bar_view(&mut self, dt: f32) -> Option<nvv_game::hud::EnemyBar> {
        if let Some((_, _, t)) = self.last_enemy_dt.as_mut() {
            *t -= dt;
            if *t <= 0.0 {
                self.last_enemy_dt = None;
            }
        }
        // In V.A.T.S. the bar is the target's, whole or hurt (the original's HUD stays up).
        if let (true, Some(i)) = (self.vats.mode != nvv_game::vats::Mode::Off, self.vats.target) {
            let a = self.actors.as_ref()?.borrow();
            let (p, s) = (a.placed.get(i)?, a.states.get(i)?);
            let hostile = self.combat.arms.hostile.contains_key(&p.form_id) && !self.combat.peaceful.contains(&p.form_id);
            // The damage preview: what the attacks queued on it take if they all land (the
            // weapon's damage times each part's multiplier), as a share of its health.
            let parts = self.combat.parts.get(&p.skeleton);
            let queued: f32 = self.vats.marks.iter().skip(if self.vats.mode == nvv_game::vats::Mode::Firing { self.vats.fired } else { 0 }).filter(|m| m.target == i)
                .map(|m| self.gun.def.damage * parts.and_then(|ps| ps.get(m.part)).map_or(1.0, |pt| pt.mult) * self.vats.style.shots_per_mark() as f32)
                .sum();
            let preview = (queued / s.max_health.max(1.0)).max(0.0);
            return Some(nvv_game::hud::EnemyBar { name: p.name.clone(), health: (s.health / s.max_health.max(1.0)).clamp(0.0, 1.0), hostile, dt_shield: None, preview, time: self.played });
        }
        let (eye, dir) = self.view_ray();
        let here = self.here();
        let prompt = self.npc.is_some() || self.door.is_some() || self.chest.is_some() || self.corpse.is_some() || self.activator.is_some() || self.terminal.is_some() || self.seat.is_some();
        let actors = self.actors.as_ref()?;
        let a = actors.borrow();
        let hurt = |i: usize| a.states.get(i).is_some_and(|s| !s.dead && s.health < s.max_health - 0.01);
        let under = self
            .nearby
            .actors
            .iter()
            .copied()
            .filter(|&i| i < a.placed.len() && a.placed[i].place == here && !a.states[i].dead && !a.hidden.contains(&i))
            .filter_map(|i| {
                let feet = a.states[i].pos;
                let (c, r) = a.bounds(i)?;
                let height = (2.0 * (c.z - feet.z)).clamp(50.0, 300.0);
                pick_capsule(eye, dir, feet + Vec3::Z * 10.0, feet + Vec3::Z * (height - 10.0).max(20.0), (r * 0.25).clamp(16.0, 55.0), 8192.0).map(|t| (i, t))
            })
            .min_by(|x, y| x.1.total_cmp(&y.1))
            .map(|(i, _)| i);
        let fought = self.combat.target.filter(|&i| hurt(i) && self.combat.engaged > 0);
        // The crosshair turns red over a living actor fighting the player or ready to.
        self.cross_hostile = under.is_some_and(|i| self.combat.arms.hostile.contains_key(&a.placed[i].form_id) && !self.combat.peaceful.contains(&a.placed[i].form_id));
        match (under.filter(|&i| hurt(i) && !prompt), fought) {
            (Some(i), _) | (None, Some(i)) => self.enemy_bar = Some((i, 5.5)),
            _ => {
                if let Some((_, t)) = self.enemy_bar.as_mut() {
                    *t -= dt;
                }
            }
        }
        let (i, t) = self.enemy_bar?;
        if t <= 0.0 || !hurt(i) || a.placed[i].place != here {
            self.enemy_bar = None;
            return None;
        }
        let (p, s) = (&a.placed[i], &a.states[i]);
        let hostile = self.combat.arms.hostile.contains_key(&p.form_id) && !self.combat.peaceful.contains(&p.form_id);
        let dt_shield = self.last_enemy_dt.and_then(|(idx, grazed, _)| (idx == i).then_some(grazed));
        Some(nvv_game::hud::EnemyBar { name: p.name.clone(), health: (s.health / s.max_health.max(1.0)).clamp(0.0, 1.0), hostile, dt_shield, preview: 0.0, time: self.played })
    }

    /// The view's ray: the eye and where the crosshair points.
    fn view_ray(&self) -> (Vec3, Vec3) {
        (self.eye, Vec3::new(self.yaw.cos() * self.pitch.cos(), self.yaw.sin() * self.pitch.cos(), self.pitch.sin()))
    }

    /// The living NPC (one `talkers` holds, not hostile, not hidden) the activation pick
    /// touches first: its body a standing capsule from its feet to its height (its model's
    /// bounds), as wide as a quarter of them [design: the original picks the actor's
    /// collision; NVForever physics.md].
    fn picked_npc(&self, a: &nvv_render::actors::ActorSet, talkers: &std::collections::HashSet<u32>) -> Option<usize> {
        let (eye, dir) = self.view_ray();
        let here = self.here();
        self.nearby
            .actors
            .iter()
            .copied()
            .filter(|&i| i < a.placed.len())
            .filter(|&i| {
                let (p, s) = (&a.placed[i], &a.states[i]);
                p.place == here && !s.dead && p.aggression == 0 && talkers.contains(&p.form_id) && !a.hidden.contains(&i) && (s.pos - eye).length() < PICK_REACH + 300.0
            })
            .filter_map(|i| {
                let feet = a.states[i].pos;
                let (c, r) = a.bounds(i).unwrap_or((feet + Vec3::Z * 64.0, 80.0));
                let height = (2.0 * (c.z - feet.z)).clamp(50.0, 300.0);
                let radius = (r * 0.25).clamp(16.0, 55.0);
                pick_capsule(eye, dir, feet + Vec3::Z * 10.0, feet + Vec3::Z * (height - 10.0).max(20.0), radius, PICK_REACH).map(|t| (i, t))
            })
            .min_by(|x, y| x.1.total_cmp(&y.1))
            .map(|(i, _)| i)
    }

    /// The name New Vitas shows for a reference (a placed NPC's), else empty.
    fn actor_name(&self, r: u32) -> String {
        self.actors.as_ref().and_then(|a| a.borrow().placed.iter().find(|p| p.form_id == r).map(|p| p.name.clone())).unwrap_or_default()
    }

    /// The NPC in reach to talk to (logged when it changes).
    fn find_npc(&mut self) {
        if self.controls_off[5] {
            self.npc = None;
            return;
        }
        let near = match (&self.actors, self.walking && self.combat.dead_for.is_none()) {
            (Some(a), true) => {
                let dir = Vec3::new(self.yaw.cos(), self.yaw.sin(), 0.0);
                let a = a.borrow();
                if self.game.running() {
                    if self.everyone.is_empty() {
                        self.everyone = a.placed.iter().map(|p| p.form_id).collect();
                    }
                    // Those fighting the player are not talked to (taken out when their number
                    // changes, not every frame: 1,429 removals a frame).
                    if self.everyone_trimmed != self.combat.arms.hostile.len() {
                        for r in self.combat.arms.hostile.keys() {
                            self.everyone.remove(r);
                        }
                        self.everyone_trimmed = self.combat.arms.hostile.len();
                    }
                    let _ = dir;
                    self.picked_npc(&a, &self.everyone).map(|i| (i, a.placed[i].form_id))
                } else {
                    self.picked_npc(&a, &self.talkers).map(|i| (i, a.placed[i].form_id))
                }
            }
            _ => None,
        };
        // With NVForever: only an NPC with a greeting now (asked again after 4 s), or one with
        // a cooked conversation.
        let now = self.seconds;
        let near = near.filter(|&(_, r)| {
            if !self.game.running() || self.talkers.contains(&r) {
                return true;
            }
            match self.talk_ok.get(&r) {
                Some(&(ok, at)) if now - at < 4.0 => ok,
                _ => {
                    let ok = self.game.can_talk(r) || self.game.has_wheel(r) || self.game.can_pickpocket(r);
                    self.talk_ok.insert(r, (ok, now));
                    ok
                }
            }
        });
        let near = near.map(|(i, _)| i);
        if near != self.npc {
            if let (Some(i), Some(a)) = (near, &self.actors) {
                crate::info!("In reach to talk: {} (CROSS)", a.borrow().placed[i].name);
            }
            self.npc = near;
        }
    }

    /// Opens the conversation of actor `i` and turns the NPC to the player.
    fn start_talk(&mut self, i: usize) {
        let Some(actors) = &self.actors else { return };
        let npc = actors.borrow().placed[i].form_id;
        if self.game.running() && self.sneaking && self.game.can_pickpocket(npc) {
            let name = actors.borrow().placed[i].name.clone();
            crate::info!("Pickpocket: {name}'s pockets");
            self.sound.player("menu_ok", 1, 0.6);
            let mut s = crate::gameloot::LootSession::new(npc, &name);
            s.steal = true;
            self.looting = Some(s);
            return;
        }
        if self.game.running() && self.game.has_wheel(npc) {
            // A teammate: its wheel opens instead [NVForever companion-wheel.md §3;
            // documented: SetPlayerTeammate "Enables the Companion Wheel"].
            let name = actors.borrow().placed[i].name.clone();
            if self.game.open_wheel(npc) {
                let mut a = actors.borrow_mut();
                let to = self.body.pos - a.states[i].pos;
                a.states[i].rot_z = to.x.atan2(to.y);
                drop(a);
                let buttons = self.game.wheel_view();
                crate::info!("Companion wheel: {name} ({})", buttons.iter().map(|b| format!("{}{}", b.label, if b.enabled { "" } else { " (off)" })).collect::<Vec<_>>().join(", "));
                self.sound.player("menu_ok", 1, 0.6);
                self.wheel = Some(WheelSession { buttons, sel: None, exit: false, refresh: 0.25, msg: String::new() });
            }
            return;
        }
        if self.game.running() {
            let name = actors.borrow().placed[i].name.clone();
            match self.game.talk_start(npc) {
                Ok(open) => {
                    let mut a = actors.borrow_mut();
                    let to = self.body.pos - a.states[i].pos;
                    a.states[i].rot_z = to.x.atan2(to.y);
                    drop(a);
                    self.talk_ok.clear();
                    if open {
                        crate::info!("Talking to {name} (NVForever's dialogue)");
                        self.live = Some(LiveTalk { actor: i, npc, name, sel: 0, said: String::new(), hits: Vec::new(), offered: 0 });
                    } else {
                        crate::info!("{name} said a greeting (no conversation)");
                    }
                    return;
                }
                Err(e) => {
                    crate::info!("Dialogue: NVForever would not start one with {name} ({e})");
                    // NVForever's own conversation is what counts while it runs (its box
                    // comes up by itself when one is running).
                    return;
                }
            }
        }
        let path = nvv_game::dialogue::file(Path::new(config::cooked_dir()), npc);
        let Some(conv) = std::fs::read_to_string(&path).ok().and_then(|t| nvv_game::dialogue::Conversation::parse(&t)) else {
            crate::warn!("Dialogue: could not read {}", path.display());
            return;
        };
        let mut a = actors.borrow_mut();
        let to = self.body.pos - a.states[i].pos;
        a.states[i].rot_z = to.x.atan2(to.y);
        crate::info!("Talking to {} ({} topics cooked)", conv.name, conv.nodes.len());
        drop(a);
        self.talk = Some(nvv_game::dialogue::Talk::new(conv, i));
    }

    /// The ragdolls: those of the actors killed this frame start, pushed along the shot
    /// `dir`; the moving ones move on; the actors are given their bones.
    fn ragdoll_frame(&mut self, dir: Vec3, dt: f32) {
        let t = crate::now_us();
        let pending = std::mem::take(&mut self.pending_rag);
        if let Some(actors) = self.actors.as_ref() {
            for i in pending {
                // A corpse already lying (or falling) is not started again from its standing
                // pose.
                if self.ragdolled.contains(&i) && actors.borrow().ragdoll.contains_key(&i) {
                    continue;
                }
                let outside = self.inside.is_none();
                let hit_bone = self.kill_bone.remove(&i);
                let blast = self.rag_blast.remove(&i);
                if let Some(mut r) = Self::start_ragdoll(&mut self.ragdoll_defs, &mut self.collision, &self.scene, outside, actors, i, dir, hit_bone) {
                    // Thrown by a blast: the whole body moves off with it.
                    if let Some(v) = blast {
                        r.velocity = v;
                    }
                    if !self.ragdolled.contains(&i) {
                        self.ragdolled.push(i);
                    }
                    self.rag_queue.push(nvv_ragdoll::Request::Spawn(r));
                }
            }
            // The player dead: their body falls too, from how it stands now.
            if self.combat.dead_for.is_some() && !self.player_rag && self.walking {
                if let Some(b) = self.player_body.as_mut() {
                    b.update(self.body.pos, self.yaw, nvv_render::thirdperson::Legs::Idle, nvv_render::thirdperson::Arms::None, 0.0);
                    let outside = self.inside.is_none();
                    let hit = Some(0usize).filter(|_| self.combat.hit_flash > 0.0);
                    if let Some(mut r) = Self::start_ragdoll_set(&mut self.ragdoll_defs, &mut self.collision, &self.scene, outside, b.set_mut(), 0, PLAYER_RAG, -dir, hit) {
                        r.velocity = self.body.vel * 0.5;
                        self.rag_queue.push(nvv_ragdoll::Request::Spawn(r));
                        self.player_rag = true;
                    }
                }
            }
            // The world steps on a worker, one job at a time; the time goes on piling up
            // while one runs.
            self.rag_dt += dt;
            let busy = self.rag_busy.load(std::sync::atomic::Ordering::Acquire);
            if !busy && (!self.rag_queue.is_empty() || self.rag_stats.0 > 0) {
                self.rag_busy.store(true, std::sync::atomic::Ordering::Release);
                let mut reqs = std::mem::take(&mut self.rag_queue);
                // Where the dragged corpse's grip is wanted, once for the frame.
                if let Some(t) = self.rag_target {
                    reqs.push(nvv_ragdoll::Request::Target(t));
                }
                let (w, flag, step) = (self.ragdolls.clone(), self.rag_busy.clone(), std::mem::take(&mut self.rag_dt));
                spawn_job(Box::new(move || {
                    w.lock().unwrap_or_else(|p| p.into_inner()).run_all(reqs, step);
                    flag.store(false, std::sync::atomic::Ordering::Release);
                }));
                // Counted as moving until the job says otherwise.
                self.rag_stats.0 = self.rag_stats.0.max(1);
            } else if !busy {
                self.rag_dt = 0.0;
            }
            if let Ok(w) = self.ragdolls.try_lock() {
                self.rag_stats = (w.moving(), w.step_ms);
                if self.player_rag {
                    if let (Some(p), Some(b)) = (w.poses(PLAYER_RAG), self.player_body.as_mut()) {
                        b.set_mut().ragdoll.insert(0, p);
                    }
                }
                let mut a = actors.borrow_mut();
                for &i in &self.ragdolled {
                    if let Some(p) = w.poses(i as u32) {
                        // A corpse the player moved lies where its bones are now (looting and
                        // aiming go by where the actor is).
                        if self.rag_pushed.contains(&i) && !p.is_empty() {
                            let n = p.len() as f32;
                            let c = p.iter().fold(Vec3::ZERO, |s, (_, m)| s + m.w_axis.truncate()) / n;
                            let low = p.iter().map(|(_, m)| m.w_axis.z).fold(f32::MAX, f32::min);
                            a.states[i].pos = Vec3::new(c.x, c.y, low - 6.0);
                        }
                        a.ragdoll.insert(i, p);
                    }
                }
            }
        }
        self.note("ragdoll", t);
    }

    /// The ground a ragdoll around `c` lies on: the collision's triangles near it and, out of
    /// doors, a grid of the land's heights.
    fn ragdoll_ground(collision: &mut nvv_phys::CollisionWorld, scene: &Loaded, outside: bool, c: Vec3) -> Vec<[Vec3; 3]> {
        let r = Vec3::new(260.0, 260.0, 220.0);
        let mut ground = collision.triangles_in(c - r, c + r);
        // The land under it (outside): a grid of its heights.
        if outside {
            const N: i32 = 6;
            const STEP: f32 = 90.0;
            let h = |x: f32, y: f32| scene.height_at(x, y);
            for gx in -N / 2..N / 2 {
                for gy in -N / 2..N / 2 {
                    let (x0, y0) = (c.x + gx as f32 * STEP, c.y + gy as f32 * STEP);
                    let (x1, y1) = (x0 + STEP, y0 + STEP);
                    if let (Some(a), Some(b), Some(cc), Some(d)) = (h(x0, y0), h(x1, y0), h(x1, y1), h(x0, y1)) {
                        let (pa, pb, pc, pd) = (Vec3::new(x0, y0, a), Vec3::new(x1, y0, b), Vec3::new(x1, y1, cc), Vec3::new(x0, y1, d));
                        ground.push([pa, pb, pc]);
                        ground.push([pa, pc, pd]);
                    }
                }
            }
        }
        ground
    }

    /// The bones of the corpse of actor `i` as it lies (the world matrices of the bones that
    /// have bodies, the rest identity), its ragdoll's definition, and where it is.
    fn corpse_bones(&mut self, i: usize) -> Option<(Vec<Mat4>, std::sync::Arc<nvv_ragdoll::RagdollDef>, Vec3)> {
        let actors = self.actors.as_ref()?;
        let a = actors.borrow();
        let poses = a.ragdoll.get(&i)?;
        let skel = a.placed.get(i)?.skeleton.clone();
        let n = poses.iter().map(|(b, _)| *b).max()? + 1;
        let mut bones = vec![Mat4::IDENTITY; n];
        for (b, m) in poses {
            bones[*b] = *m;
        }
        let at = a.states[i].pos;
        drop(a);
        let def = self
            .ragdoll_defs
            .entry(skel.clone())
            .or_insert_with(|| {
                let p = Path::new(config::cooked_dir()).join("actors").join("ragdolls").join(skel.replace(".nvb", ".txt"));
                std::fs::read_to_string(p).ok().map(|t| std::sync::Arc::new(nvv_ragdoll::RagdollDef::parse(&t))).filter(|d| !d.bodies.is_empty())
            })
            .clone()?;
        Some((bones, def, at))
    }

    /// The player walking into a corpse: the bodies near the contact are dragged along
    /// (slower than the player), the ragdoll woken if it lay still.
    fn ragdoll_push(&mut self, want: glam::Vec2) {
        const REACH: f32 = 46.0;
        if want.length() < 10.0 || !self.game.running() {
            return;
        }
        let feet = self.body.pos;
        let place = self.here();
        let outside = self.inside.is_none();
        let Some(actors) = self.actors.as_ref() else { return };
        // The corpses in reach: where a bone touches the player's body.
        let mut touched: Vec<(usize, Vec3, glam::Vec2)> = Vec::new();
        {
            let a = actors.borrow();
            for (&i, poses) in a.ragdoll.iter() {
                if i >= a.placed.len() || a.placed[i].place != place || a.states[i].pos.distance(feet) > 260.0 {
                    continue;
                }
                let mut best: Option<(f32, Vec3)> = None;
                for (_, m) in poses {
                    let p = m.w_axis.truncate();
                    let d = (p - feet).truncate().length();
                    if p.z > feet.z - 25.0 && p.z < feet.z + 150.0 && d < REACH && best.is_none_or(|b| d < b.0) {
                        best = Some((d, p));
                    }
                }
                if let Some((_, p)) = best {
                    let dir = (p - feet).truncate().normalize_or_zero();
                    let into = want.dot(dir);
                    if into > 0.0 {
                        touched.push((i, p, dir * into * 0.6));
                    }
                }
            }
        }
        for (i, at, vel) in touched {
            let Some((bones, def, c)) = self.corpse_bones(i) else { continue };
            // Where it already moves its ground is in the world; where it lies still it is
            // gathered (a corpse placed dead was never a ragdoll here).
            let active = self.ragdolls.try_lock().ok().map(|w| w.is_active(i as u32));
            let Some(active) = active else { continue };
            let ground = if active { Vec::new() } else { Self::ragdoll_ground(&mut self.collision, &self.scene, outside, c) };
            if !self.ragdolled.contains(&i) {
                self.ragdolled.push(i);
            }
            if self.rag_pushed.insert(i) {
                let name = self.actors.as_ref().map(|a| a.borrow().placed[i].name.clone()).unwrap_or_default();
                crate::info!("Corpse: {name} pushed by the player");
            }
            self.rag_queue.push(nvv_ragdoll::Request::Push(nvv_ragdoll::PushRequest { id: i as u32, def, bones, ground, at, vel: vel.extend(0.0), radius: 70.0 }));
        }
    }

    /// A corpse under the ray (`o`, `d`) within `max`: its body nearest the ray is taken hold
    /// of (it moves with the finger). True when one was.
    fn ragdoll_grab_at(&mut self, o: Vec3, d: Vec3, max: f32) -> bool {
        let place = self.here();
        let outside = self.inside.is_none();
        let Some(actors) = self.actors.as_ref() else { return false };
        let mut best: Option<(f32, usize, Vec3, f32)> = None;
        {
            let a = actors.borrow();
            for (&i, poses) in a.ragdoll.iter() {
                if i >= a.placed.len() || a.placed[i].place != place || !a.states[i].dead || a.hidden.contains(&i) {
                    continue;
                }
                for (_, m) in poses {
                    let p = m.w_axis.truncate();
                    let along = (p - o).dot(d);
                    if along <= 0.0 || along > max {
                        continue;
                    }
                    let off = (p - (o + d * along)).length();
                    if off < 30.0 && best.is_none_or(|b| off < b.0) {
                        best = Some((off, i, p, along));
                    }
                }
            }
        }
        let Some((_, i, at, along)) = best else { return false };
        if !self.collision.segment_clear(o, o + d * (along - 6.0).max(0.0)) {
            return false;
        }
        let Some((bones, def, c)) = self.corpse_bones(i) else { return false };
        let active = self.ragdolls.try_lock().ok().map(|w| w.is_active(i as u32));
        let Some(active) = active else { return false };
        let ground = if active { Vec::new() } else { Self::ragdoll_ground(&mut self.collision, &self.scene, outside, c) };
        if !self.ragdolled.contains(&i) {
            self.ragdolled.push(i);
        }
        let name = self.actors.as_ref().map(|a| a.borrow().placed[i].name.clone()).unwrap_or_default();
        self.rag_queue.push(nvv_ragdoll::Request::Grab(nvv_ragdoll::GrabRequest { id: i as u32, def, bones, ground, at }));
        self.rag_pushed.insert(i);
        self.holding_body = Some((i, along.max(nvv_game::loose::MIN_HOLD)));
        self.rag_target = Some(at);
        crate::info!("Grab: {name}'s body held {along:.0} units ahead");
        true
    }

    /// Lets go of the dragged corpse (`throw`: along that direction).
    fn ragdoll_release(&mut self, throw: Option<Vec3>) {
        if self.holding_body.take().is_some() {
            self.rag_target = None;
            self.rag_queue.push(nvv_ragdoll::Request::Release(throw));
            crate::info!("Grab: the body {}", if throw.is_some() { "thrown" } else { "let go" });
        }
    }

    /// Starts actor `i`'s ragdoll (its skeleton's cooked bodies and joints) from the pose it
    /// has now, moving along the shot `dir`, against the collision and the land around it.
    #[allow(clippy::too_many_arguments)]
    fn start_ragdoll(
        defs: &mut HashMap<String, Option<std::sync::Arc<nvv_ragdoll::RagdollDef>>>,
        collision: &mut nvv_phys::CollisionWorld,
        scene: &Loaded,
        outside: bool,
        actors: &std::cell::RefCell<nvv_render::actors::ActorSet>,
        i: usize,
        dir: Vec3,
        hit_bone: Option<usize>,
    ) -> Option<nvv_ragdoll::SpawnRequest> {
        Self::start_ragdoll_set(defs, collision, scene, outside, &mut actors.borrow_mut(), i, i as u32, dir, hit_bone)
    }

    /// [`Self::start_ragdoll`] for actor `i` of any set (the player's own body too), as
    /// ragdoll `id`.
    #[allow(clippy::too_many_arguments)]
    fn start_ragdoll_set(
        defs: &mut HashMap<String, Option<std::sync::Arc<nvv_ragdoll::RagdollDef>>>,
        collision: &mut nvv_phys::CollisionWorld,
        scene: &Loaded,
        outside: bool,
        actors: &mut nvv_render::actors::ActorSet,
        i: usize,
        id: u32,
        dir: Vec3,
        hit_bone: Option<usize>,
    ) -> Option<nvv_ragdoll::SpawnRequest> {
        let (skel, bones) = actors.bones_world(i)?;
        let def = defs
            .entry(skel.clone())
            .or_insert_with(|| {
                let p = Path::new(config::cooked_dir()).join("actors").join("ragdolls").join(skel.replace(".nvb", ".txt"));
                std::fs::read_to_string(p).ok().map(|t| std::sync::Arc::new(nvv_ragdoll::RagdollDef::parse(&t))).filter(|d| !d.bodies.is_empty())
            })
            .clone();
        let def = def?;
        let c = bones.iter().map(|m| m.w_axis.truncate()).fold(Vec3::ZERO, |s, p| s + p) / bones.len().max(1) as f32;
        let ground = Self::ragdoll_ground(collision, scene, outside, c);
        // The killing shot's shove on the part it struck (the rest of the body a share of
        // it): the corpse crumples about the hit; nothing to start with but gravity when
        // the death came from elsewhere.
        let shove = match hit_bone {
            Some(_) => Vec3::new(dir.x, dir.y, 0.0).normalize_or_zero() * 260.0 + Vec3::Z * 30.0,
            None => Vec3::ZERO,
        };
        crate::info!("Ragdoll: {} falls with {} bodies on {} ground triangles", actors.placed[i].name, def.bodies.len(), ground.len());
        Some(nvv_ragdoll::SpawnRequest { id, def, bones, velocity: Vec3::ZERO, ground, hit_bone, shove })
    }

    /// VATS starts on the closest actor to the crosshair. L/R cycles in screen order.
    /// Part visibility is tested in `vats_select`, so a visible arm can qualify an actor.
    fn vats_candidates(&mut self, dir: Vec3, cycle: bool) -> Vec<usize> {
        let place = self.here();
        let eye = self.eye;
        let right = dir.cross(Vec3::Z).normalize_or_zero();
        let rules = crate::gamecombat::data().map(|d| &d.rules);
        let max_engage = rules.map_or(5000.0, |r| r.vats_classic.max_engage);
        let melee_reach = self.gun.def.melee.map(|reach| {
            rules.map_or(reach * 214.0, |r| (reach * r.combat_distance * r.vats_melee_reach_mult).min(r.vats_melee_max_distance))
                + MELEE_EYE_MARGIN
        });
        self.sync_actors_here();
        let Some(a) = self.actors.as_ref() else { return Vec::new() };
        let here_list = self.actors_here.as_ref().map_or(&[][..], |h| h.2.as_slice());
        let mut out = Vec::new();
        {
            let a = a.borrow();
            for &i in here_list {
                let (p, s) = (&a.placed[i], &a.states[i]);
                if p.place != place || s.dead || a.hidden.contains(&i) {
                    continue;
                }
                let (at, radius) = a.bounds(i).unwrap_or((s.pos + Vec3::Z * 60.0, 48.0));
                let to = at - eye;
                let d = to.length();
                if d <= 1.0 || d > max_engage || melee_reach.is_some_and(|reach| d - radius > reach) {
                    continue;
                }
                let cos = to.dot(dir) / d;
                if cos < 55f32.to_radians().cos() {
                    continue;
                }
                let order = if cycle { to.dot(right) / to.dot(dir).max(1.0) } else { -cos };
                out.push((i, order));
            }
        }
        out.sort_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)));
        out.into_iter().map(|(i, _)| i).collect()
    }

    fn vats_visible(&mut self, point: Vec3) -> bool {
        (self.inside.is_some() || self.terrain_fraction(self.eye, point, 0.0, 80.0) >= 1.0)
            && self.collision.sight_fraction(self.eye, point, &self.loose_walls) >= 1.0
    }

    fn vats_cover_hit(&mut self, point: Vec3) -> Option<(Vec3, &'static str)> {
        let land = if self.inside.is_some() { 1.0 } else { self.terrain_fraction(self.eye, point, 0.0, 80.0) };
        let wall = self.collision.sight_fraction(self.eye, point, &self.loose_walls);
        let fraction = land.min(wall);
        (fraction < 1.0).then(|| (self.eye.lerp(point, fraction), if land < wall { "dirt" } else { "stone" }))
    }

    /// Check the centre first. When it is behind cover, test four nearby points.
    /// This bounds the extra rays to target selection and playback.
    fn vats_exposure(&mut self, part: &nvv_game::vats::Part, centre: Vec3) -> (Option<Vec3>, f32) {
        if self.vats_visible(centre) {
            return (Some(centre), 1.0);
        }
        if self.gun.def.melee.is_some() {
            return (None, 0.0);
        }
        let direction = (centre - self.eye).normalize_or(Vec3::Y);
        let right = direction.cross(Vec3::Z).normalize_or(Vec3::X);
        let up = right.cross(direction).normalize_or(Vec3::Z);
        let radius = 12.0 * part.size.clamp(0.25, 2.0).sqrt();
        let mut exposed = None;
        let mut visible = 0;
        for offset in [right, -right, up, -up] {
            let sample = centre + offset * radius;
            if self.vats_visible(sample) {
                exposed.get_or_insert(sample);
                visible += 1;
            }
        }
        (exposed, visible as f32 / 5.0)
    }

    /// The rear pad, the front taps and the buttons while V.A.T.S. is on (or to enter it);
    /// returns the buttons left for the rest of the game.
    fn vats_input(&mut self, pressed: u32, touch: Option<(f32, f32)>, back_tap: bool) -> u32 {
        use nvv_game::vats::Mode;
        let can = self.walking && !self.pipboy.open && self.talk.is_none() && self.live.is_none()
            && self.pause.is_none() && self.term.is_none() && self.looting.is_none()
            && self.craft.is_none() && self.barter.is_none() && self.picking.is_none()
            && self.wheel.is_none() && self.casino.is_none() && self.caravan.is_none()
            && self.chargen.is_none() && self.nv_menu.is_none() && self.opening_cam.is_none()
            && self.combat.dead_for.is_none() && !self.controls_off[2] && !self.gun.changing()
            && !self.gun.reloading() && !self.body.swimming
            && (self.gun.def.melee.is_none() || crate::gamecombat::data().is_some());
        match self.vats.mode {
            Mode::Off => {
                if back_tap && can {
                    let cost = self.game.vats_attack_cost(self.gun.def.id, self.gun.def.vats_ap);
                    // Refused, the world going on: the game's UIVATSEnterFail (its
                    // `ui_menu_cancel.wav`) [NVForever vats-classic.md §2].
                    if self.vats.ap + 0.001 < cost {
                        self.toast = Some(("Not enough AP".to_string(), 1.5));
                        self.sound.player("menu_cancel", 1, 0.8);
                        return pressed;
                    }
                    if self.vats_attack_slots() == 0 {
                        self.toast = Some(("No rounds loaded".to_string(), 1.5));
                        self.sound.player("menu_cancel", 1, 0.8);
                        return pressed;
                    }
                    self.vats.cost = cost;
                    self.vats_whole_targets.clear();
                    self.vats_search_dir = self.view_ray().1;
                    let loaded = self.ammo_pool().first().copied();
                    self.vats_cone_now = self.game.vats_cone(self.gun.def.id, loaded).unwrap_or(self.gun.def.vats_cone);
                    for i in self.vats_candidates(self.vats_search_dir, false) {
                        if self.vats_select(i) {
                            self.sound.player("vats_enter", 1, 0.9);
                            self.sound.player("vats_camera_in", 1, 0.6);
                            return 0;
                        }
                    }
                    self.toast = Some(("No target".to_string(), 1.5));
                    self.sound.player("menu_cancel", 1, 0.8);
                    crate::info!("V.A.T.S.: no target (UIVATSEnterFail)");
                }
                pressed
            }
            Mode::Firing => 0,
            Mode::Aiming => {
                // The screen's buttons and arrows tapped do what their keys do.
                let mut pressed = pressed;
                if let Some((x, y)) = touch {
                    let hit = self.vats_hits.iter().find(|(r, _)| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]).map(|h| h.1);
                    pressed |= match hit {
                        Some(VATS_HIT_LEFT) => SCE_CTRL_LTRIGGER,
                        Some(VATS_HIT_RIGHT) => SCE_CTRL_RTRIGGER,
                        Some(VATS_HIT_RETURN) => SCE_CTRL_CIRCLE,
                        Some(VATS_HIT_UNDO) => SCE_CTRL_SQUARE,
                        _ => 0,
                    };
                }
                // CIRCLE leaves (a rear tap only enters: the fingers holding the Vita made
                // V.A.T.S. come and go, 2026-11-28).
                if pressed & SCE_CTRL_CIRCLE != 0 {
                    self.vats.cancel();
                    self.sound.player("vats_cancel", 1, 0.8);
                    self.sound.player("vats_exit", 1, 0.8);
                    crate::info!("V.A.T.S.: left");
                    return 0;
                }
                if pressed & (SCE_CTRL_LTRIGGER | SCE_CTRL_RTRIGGER) != 0 {
                    let candidates = self.vats_candidates(self.vats_search_dir, true);
                    if let Some(current) = candidates.iter().position(|&i| Some(i) == self.vats.target) {
                        let n = candidates.len();
                        let step = if pressed & SCE_CTRL_RTRIGGER != 0 { 1 } else { n - 1 };
                        for offset in 1..n {
                            if self.vats_select(candidates[(current + offset * step) % n]) {
                                self.sound.player("vats_target", 1, 0.8);
                                break;
                            }
                        }
                    }
                }
                let n = self.vats_aim.len();
                if n > 0 {
                    if pressed & (SCE_CTRL_UP | SCE_CTRL_DOWN) != 0 {
                        self.sound.player("vats_move", 1, 0.6);
                    }
                    if pressed & (SCE_CTRL_UP | SCE_CTRL_DOWN) != 0 {
                        let step = if pressed & SCE_CTRL_DOWN != 0 { 1 } else { n - 1 };
                        self.vats.sel = (1..=n).map(|k| (self.vats.sel + k * step) % n)
                            .find(|&k| self.vats_aim[k].is_some()).unwrap_or(self.vats.sel);
                    }
                    if pressed & SCE_CTRL_CROSS != 0 {
                        self.vats_mark(self.vats.sel);
                    }
                }
                if pressed & SCE_CTRL_SQUARE != 0 {
                    self.vats.unmark();
                    self.sound.player("vats_cancel", 1, 0.6);
                }
                // A front tap on a part's label marks it; on the button, fires.
                if let Some((x, y)) = touch {
                    let hit = self.vats_hits.iter().find(|(r, _)| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]).map(|h| h.1);
                    match hit {
                        Some(usize::MAX) => {
                            self.vats_fire();
                        }
                        Some(p) if self.vats_aim.get(p).is_some_and(Option::is_some) => {
                            self.vats.sel = p;
                            self.vats_mark(p);
                        }
                        _ => {}
                    }
                }
                if pressed & SCE_CTRL_TRIANGLE != 0 {
                    self.vats_fire();
                }
                0
            }
        }
    }

    fn vats_attack_style(&self) -> fnv_combat::vats::AttackStyle {
        use fnv_combat::vats::AttackStyle;
        let def = &self.gun.def;
        self.game.weapon_stats(def.id).map_or(
            if def.melee.is_some() { AttackStyle::Melee } else if def.thrown { AttackStyle::Thrown } else { AttackStyle::Single },
            |weapon| AttackStyle::of(weapon, def.melee.is_some(), def.thrown),
        )
    }

    fn vats_attack_slots(&self) -> u32 {
        nvv_game::vats::ammo_attacks(self.gun.mag, self.gun.ammo_use, self.vats_attack_style())
    }

    fn vats_mark(&mut self, part: usize) {
        let attacks = self.vats_attack_slots();
        match self.vats.mark(part, attacks) {
            Ok(()) => self.sound.player("vats_part", 1, 0.8),
            Err(reason) => self.toast = Some((reason.message().to_string(), 1.2)),
        }
    }

    /// A melee mark approaches through the same controller as manual movement.
    /// A blocked or vanished target refunds the mark. The strike uses the animation hit key.
    fn vats_melee_step(&mut self, dt: f32) {
        use fnv_combat::vats::{MeleeAction, MeleeLimits, MeleeRun};
        let marks = self.vats.marks.len();
        let mut run = self.vats_melee.take().unwrap_or_else(|| MeleeRun::new(marks, MeleeLimits {
            approach: f32::INFINITY, swing: self.swing_timing("attack").len.max(1.6) + 0.2,
            after: nvv_game::vats::AFTER_LAST * nvv_game::vats::SLOW,
        }));
        let mut close = false;
        if let Some(k) = run.approaching() {
            let mark = self.vats.marks[k];
            self.vats.target = Some(mark.target);
            let centre = self.vats_melee_centre(mark.target);
            close = centre.is_some_and(|p| self.vats_melee_in_reach(p) && self.vats_visible(p));
            if self.gun.def.id != self.vats_weapon || self.body.swimming || self.controls_off[2]
                || self.combat.dead_for.is_some() || centre.is_none() || (!close && self.vats_approach >= 1.8)
            {
                run.skip();
                self.vats.refund_shot();
                self.vats_approach = 0.0;
                self.vats_melee = Some(run);
                return;
            }
            if let Some(p) = centre.filter(|_| !close) {
                let delta = (p - self.body.pos).truncate();
                self.vats_walk = Some(delta.clamp_length_max(1.0) * nvv_phys::RUN_SPEED);
                self.vats_approach += dt;
            }
        }
        let current = run.current;
        match run.step(dt * nvv_game::vats::SLOW, close, self.swing.is_some()) {
            Some(MeleeAction::Swing(k)) => {
                self.vats_approach = 0.0;
                self.vats_swing = true;
                self.vats_strike = Some((k, self.vats.marks[k]));
                crate::info!("V.A.T.S.: swing {} of {marks}", k + 1);
            }
            Some(MeleeAction::Done) | None => {
                self.vats.cancel();
                self.vats_strike = None;
                return;
            }
            Some(MeleeAction::Wait(_)) if run.current != current && self.vats_strike.take().is_some() => {
                self.vats.refund_shot();
                self.melee.reset();
                self.swing = None;
            }
            _ => {}
        }
        self.vats_melee = Some(run);
    }

    fn vats_melee_centre(&self, i: usize) -> Option<Vec3> {
        let a = self.actors.as_ref()?.borrow();
        let s = a.states.get(i)?;
        if s.dead || a.hidden.contains(&i) || a.placed.get(i)?.place != self.here() {
            return None;
        }
        Some(a.bounds(i).map_or(s.pos + Vec3::Z * 60.0, |b| b.0))
    }

    fn vats_melee_in_reach(&self, centre: Vec3) -> bool {
        let reach = self.gun.def.melee.unwrap_or(64.0);
        let range = crate::gamecombat::data().map_or(reach * 1.5, |d| reach * d.rules.combat_distance) + MELEE_EYE_MARGIN;
        (self.body.pos + Vec3::Z * 76.0).distance(centre) <= range
    }

    fn vats_fire(&mut self) {
        let n = self.vats.marks.len();
        let style = self.vats_attack_style();
        if self.vats.execute(style) {
            self.vats_origin = None;
            self.vats_throw = None;
            self.vats_kills_before = self.game.game_mut().map(|g| g.player_kill_count());
            self.vats_approach = 0.0;
            self.vats_strike = None;
            self.vats_swing = false;
            self.sound.player("vats_ready", 1, 0.9);
            crate::info!("V.A.T.S.: {n} attacks, {} shot(s) per attack, {:.0} AP left", style.shots_per_mark(), self.vats.ap);
        }
    }

    fn start_lockpick(&mut self, target: Pick, level: u8, pins: i32) {
        use fnv_game::lockpick::{self as lock, Level, Picking, Settings};
        let (skill, settings) = if let Some(g) = self.game.game_mut() {
            (lock::skill(g), Settings {
                force_near_bonus: g.tweaks.lockpick_force_near_bonus,
                force_spares_lock: g.tweaks.force_spares_lock,
                ..Settings::default()
            })
        } else {
            let skill = self.xp_rules.skills.iter().find(|s| s.0 == "Lockpick").map_or(0, |s| s.1);
            (skill as f32, Settings::default())
        };
        let level = Level::of(level);
        let spot = self.roll();
        crate::info!("Lockpick: {:08X}, {} lock, {pins} pins", self.pick_ref(&target), level.name());
        self.pick_touch.begin(self.touch_held.is_some());
        self.pick_rear_armed = !self.back_held;
        if !self.lock_view_tried {
            self.lock_view_tried = true;
            let t = std::time::Instant::now();
            match nvv_game::lockview::LockView::load(&mut self.renderer, Path::new(config::cooked_dir())) {
                Ok(v) => {
                    crate::info!("Lockpick: the game's lock and bobby pin models in {:.0} ms: {}", t.elapsed().as_secs_f32() * 1000.0, v.describe());
                    self.lock_view = Some(v);
                }
                Err(e) => crate::info!("Lockpick: the game's lock models unavailable ({e}): drawn flat"),
            }
        }
        self.pick_anim = (self.pick_clock, nvv_game::lockview::PinClip::In, self.pick_clock);
        self.picking = Some((target, Picking::new(level, skill, pins, spot, settings)));
    }

    fn pick_ref(&self, target: &Pick) -> u32 {
        match target {
            Pick::Door(d) => d.form_id,
            Pick::Ref(id, _) => *id,
            Pick::Container(k) => self.loot.containers[*k].id,
        }
    }

    /// A finger drag moves the pin. Holding the front pad, rear pad or L applies torque.
    fn lockpick_frame(&mut self, pad: &sys::SceCtrlData, pressed: u32, dt: f32) -> u32 {
        use fnv_game::lockpick::{Event, Phase};
        let Some((k, mut lp)) = self.picking.take() else {
            self.last_touch = self.touch_held;
            return pressed;
        };
        self.pick_clock += dt;
        if pressed & SCE_CTRL_CIRCLE != 0 {
            crate::info!("Lockpick: left ({} pins remaining)", lp.pins);
            self.last_touch = None;
            return 0;
        }
        let (drag, front) = self.pick_touch.step(self.touch_held.map(|(x, y)| glam::Vec2::new(x, y)));
        self.pick_rear_armed |= !self.back_held;
        // Torque: the front pad, L or R, the rear pad, or the right stick pushed right.
        let turning = front || pad.buttons & (SCE_CTRL_LTRIGGER | SCE_CTRL_RTRIGGER) != 0 || stick(pad.rx) > 0.5 || (self.back_held && self.pick_rear_armed);
        if !turning {
            let before = lp.pin;
            lp.set_pin(lp.pin + drag + stick(pad.lx) * 90.0 * dt);
            // The pin scraping as it moves: a sound every few degrees.
            self.pick_moved += (lp.pin - before).abs();
            if self.pick_moved > 8.0 {
                self.pick_moved = 0.0;
                self.sound.player("lockpick_move", 4, 0.5);
            }
        }
        let mut forced = false;
        let can_force = !turning && lp.turn == 0.0 && lp.phase == Phase::Picking && self.game.running();
        if can_force && pressed & SCE_CTRL_SQUARE != 0 {
            forced = true;
            if lp.force(self.roll() * 100.0) == Some(false) {
                let id = self.pick_ref(&k);
                if lp.phase == Phase::LockBroken {
                    if let Some(g) = self.game.game_mut() {
                        fnv_game::lockpick::broke(g, fnv_sim::FormId(id));
                    }
                    self.sound.player("lockpick_break", 3, 0.8);
                    self.toast = Some(("The lock is broken".into(), 2.0));
                    crate::info!("Lockpick: {:08X} broken by forcing it", id);
                    return 0;
                }
                self.lock_pin_lost(lp.pins);
            }
        }
        for event in lp.step(dt, turning) {
            match event {
                Event::PinBroke { left } => self.lock_pin_lost(left),
                Event::Turning => self.sound.player("lockpick_turn", 4, 0.7),
                Event::Stopped { .. } => {
                    self.sound.player("lockpick_stop", 4, 0.7);
                    self.sound.player("lockpick_tension", 1, 0.5);
                }
                Event::Opened => self.sound.player("lockpick_unlock", 1, 0.9),
                Event::NewPin => {
                    self.pick_anim.1 = nvv_game::lockview::PinClip::In;
                    self.pick_anim.2 = self.pick_clock;
                }
            }
        }
        match lp.phase {
            Phase::Open => self.finish_lockpick(k, lp.level, !forced),
            Phase::OutOfPins => {
                self.toast = Some(("Out of bobby pins".into(), 2.0));
                crate::info!("Lockpick: out of bobby pins");
            }
            _ => self.picking = Some((k, lp)),
        }
        0
    }

    fn lock_pin_lost(&mut self, left: i32) {
        // The pin twists and its long piece flies off.
        self.pick_anim.1 = nvv_game::lockview::PinClip::Break;
        self.pick_anim.2 = self.pick_clock;
        if self.game.running() {
            self.game.lock_pin_broke();
        } else {
            self.items.pins = left.max(0) as u32;
        }
        self.sound.player("lockpick_break", 3, 0.8);
        crate::info!("Lockpick: a pin broke ({left} left)");
    }

    fn finish_lockpick(&mut self, target: Pick, level: fnv_game::lockpick::Level, picked: bool) {
        let id = self.pick_ref(&target);
        self.game.lock_opened(id, level, picked);
        crate::info!("Lockpick: {id:08X} opened (forced: {})", !picked);
        match target {
            Pick::Door(_) | Pick::Ref(_, _) => {
                let _ = self.game.activate_ref(id);
            }
            Pick::Container(k) => {
                self.loot.containers[k].lock = None;
                let name = self.loot.containers[k].name.clone();
                if self.game.running() {
                    self.open_loot(id, &name);
                } else {
                    let got = self.loot.take(id, &self.gun.def.ammo, &mut self.gun.reserve, &mut self.items);
                    self.toast = Some((format!("Unlocked: {}", nvv_game::loot::Loot::describe(&got)), 2.5));
                }
            }
        }
    }

    /// Draws the lock's dial and the held torque pad at the same coordinates as the gestures.
    fn draw_lockpick(&mut self) {
        use fnv_game::lockpick::Phase;
        use nvv_game::lockpick::{CENTRE, TORQUE_PAD};
        use nvv_render::ui::{Align, AMBER};
        let Some((k, lp)) = self.picking.as_ref() else { return };
        let name = match k {
            Pick::Container(k) => self.loot.containers[*k].name.clone(),
            Pick::Door(d) => format!("Door to {}", self.place_name(d.to)),
            Pick::Ref(_, name) => name.clone(),
        };
        let _ = name;
        let Some(ui) = self.ui.as_mut() else { return };
        // The room dim behind the lock [observed: the original's screenshots].
        ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 0.72]);
        let (cx, cy) = (CENTRE.x, CENTRE.y);
        // The game's own lock and bobby pin, posed by their sequences (nvv_game::lockview):
        // drawn over the dimmed room, under the menu's words.
        if let Some(lv) = self.lock_view.as_ref() {
            ui.draw(&mut self.renderer);
            let now = self.pick_clock;
            let (opened, clip, since) = self.pick_anim;
            let shown = nvv_game::lockview::Shown {
                since_open: now - opened,
                clip,
                clip_t: now - since,
                turn: lp.turn,
                full_turn: fnv_game::lockpick::FULL_TURN,
                pin_from_up: lp.pin - fnv_game::lockpick::PIN_RANGE / 2.0,
                strained: lp.torque && lp.stopped && lp.phase == Phase::Picking,
                health: lp.health,
                now,
            };
            lv.draw(&mut self.renderer, &shown, CENTRE);
        } else {
        // The faceplate is fixed, while the cylinder and screwdriver turn independently
        // of the pin. The diffuse atlas is optional on older cooked installs.
        let turn = -lp.turn.to_radians();
        let centre = CENTRE.to_array();
        let atlas = |bounds: [f32; 4]| bounds.map(|v| v / 1024.0);
        let screwdriver = turn - 0.65;
        let (s, c) = screwdriver.sin_cos();
        let along = |distance: f32| [cx - s * distance, cy + c * distance];
        ui.disk([cx + 4.0, cy + 6.0], 115.0, 0.0, None, [0.014, 0.016, 0.014, 0.94]);
        ui.disk(centre, 114.0, 0.0, None, [0.14, 0.16, 0.15, 1.0]);
        if let Some(material) = self.pick_material {
            ui.disk(centre, 110.0, 0.0, Some((material, atlas([2.0, 2.0, 649.0, 649.0]))), [1.0; 4]);
            ui.disk(centre, 64.0, turn, Some((material, atlas([138.0, 138.0, 514.0, 514.0]))), [1.0; 4]);
            ui.image_region_rotated(material, along(34.0), [13.0, 69.0], screwdriver, atlas([595.0, 710.0, 632.0, 934.0]));
            ui.image_region_rotated(material, along(98.0), [35.0, 68.0], screwdriver, atlas([651.0, 429.0, 1018.0, 936.0]));
        } else {
            ui.disk(centre, 106.0, 0.0, None, [0.26, 0.29, 0.26, 1.0]);
            ui.disk(centre, 68.0, 0.0, None, [0.10, 0.12, 0.11, 1.0]);
            ui.disk(centre, 63.0, 0.0, None, [0.35, 0.37, 0.33, 1.0]);
            ui.rect_rotated(cx, cy, 13.0, 60.0, turn, [0.05, 0.06, 0.05, 1.0]);
            let [x, y] = along(34.0);
            ui.rect_rotated(x, y, 13.0, 69.0, screwdriver, [0.56, 0.59, 0.54, 1.0]);
            let [x, y] = along(98.0);
            ui.rect_rotated(x, y, 35.0, 68.0, screwdriver, [0.47, 0.18, 0.11, 1.0]);
        }
        if lp.phase == Phase::Picking {
            let shake = if lp.stopped { (self.pick_clock * 62.0).sin() * 0.018 } else { 0.0 };
            let pa = std::f32::consts::PI + lp.pin.to_radians() + shake;
            let col = if lp.stopped { [1.0, 0.48, 0.24, 1.0] } else { [0.86, 0.79, 0.62, 1.0] };
            ui.rect_rotated(cx + pa.cos() * 67.0, cy + pa.sin() * 67.0, 127.0, 4.0, pa, col);
            ui.rect_rotated(cx + pa.cos() * 130.0, cy + pa.sin() * 130.0, 20.0, 9.0, pa, col);
        }
        }
        // New Vegas's menu as its file lays it out (menus\lockpick_menu.xml; NVForever
        // spec-notes/lockpicking.md §2), in interface units (960 high) times `k`: the main
        // rectangle 30 in from the edges, the information box at its bottom left, the
        // buttons right-aligned 50 in from its right.
        let k = nvv_game::mainmenu::UNIT;
        let width = 960.0 / k;
        let faint = |a: f32| [AMBER[0], AMBER[1], AMBER[2], a];
        let (left, bottom, right) = (30.0, 960.0 - 30.0, width - 30.0);
        let (bx, by, bw, bh) = (left + 10.0, bottom - 10.0 - 175.0, 400.0, 175.0);
        let px = |u: f32| u * k;
        // The box's lines: up its left (fading up at the top), along its bottom (fading
        // right at the end).
        let t = 2.0;
        ui.rect(px(bx), px(by + 30.0), t, px(bh - 30.0), AMBER);
        ui.rect(px(bx), px(by + bh) - t, px(370.0), t, AMBER);
        for i in 0..6 {
            let a = 1.0 - (i as f32 + 0.5) / 6.0;
            ui.rect(px(bx), px(by + 30.0 - (i + 1) as f32 * 5.0), t, px(5.0), faint(a));
            ui.rect(px(bx + 370.0 + i as f32 * 5.0), px(by + bh) - t, px(5.0), t, faint(a));
        }
        let rows = [
            ("Lockpick", format!("{:.0}", lp.skill)),
            ("Bobby Pins", format!("{}", lp.pins.max(0))),
            ("Lock Level", lp.level.name().to_string()),
        ];
        for (j, (label, value)) in rows.iter().enumerate() {
            let y = px(by + 35.0 + 45.0 * j as f32) - px(12.0);
            ui.text(7, px(bx + 20.0), y, k, AMBER, Align::Left, label);
            ui.text(7, px(bx + bw - 80.0), y, k, AMBER, Align::Right, value);
        }
        // Turn (the touch pad for the front screen; L or the rear touch on the buttons).
        let [x, y, w, h] = TORQUE_PAD;
        let col = if lp.torque { AMBER } else { faint(0.55) };
        ui.rect(x, y, w, h, [0.0, 0.0, 0.0, if lp.torque { 0.55 } else { 0.35 }]);
        for (ex, ey) in [(x, y), (x + w - 10.0, y), (x, y + h - t), (x + w - 10.0, y + h - t)] {
            ui.rect(ex, ey, 10.0, t, col);
        }
        ui.rect(x, y, t, h, col);
        ui.rect(x + w - t, y, t, h, col);
        ui.text(7, x + w * 0.5, y + h * 0.5 - px(14.0), k, col, Align::Center, "Turn  L)");
        // Force Lock and Exit, right-aligned, the first 72 under the box's top.
        let bright = px(right - 50.0);
        let mut by2 = by + 72.0;
        if self.game.running() {
            let can = lp.turn == 0.0 && lp.phase == Phase::Picking;
            let line = format!("Force Lock [{:.0}%]  []) ", lp.force_chance());
            ui.text(7, bright, px(by2) - px(12.0), k, if can { AMBER } else { faint(0.5) }, Align::Right, &line);
            by2 += 47.0;
        }
        ui.text(7, bright, px(by2) - px(12.0), k, AMBER, Align::Right, "Exit  O) ");
        // The pin's controls, faint under the lock (a Vita's own, not in the original).
        ui.text(7, cx, px(bottom - 10.0) - px(30.0), k * 0.8, faint(0.6), Align::Center, "Drag the pin / left stick");
    }

    /// Draws the lock over everything (after the HUD drew its queue).
    fn draw_lockpick_now(&mut self) {
        if self.picking.is_none() {
            return;
        }
        self.draw_lockpick();
        if let Some(ui) = self.ui.as_mut() {
            ui.draw(&mut self.renderer);
        }
    }

    /// The target's body parts.
    /// The vertical field of view (degrees) that frames V.A.T.S.'s target whole at 0.6 of
    /// the view's height.
    fn vats_goal_fov(&self) -> Option<f32> {
        let i = self.vats.target?;
        let a = self.actors.as_ref()?.borrow();
        let (c, r) = a.bounds(i).unwrap_or((a.states[i].pos + Vec3::Z * 64.0, 64.0));
        let d = (c - self.eye).length().max(50.0);
        let h = (2.0 * r).clamp(40.0, 400.0) / 0.6;
        Some((2.0 * (h * 0.5 / d).atan()).to_degrees().clamp(8.0, 65.0))
    }

    /// Selects the clearest part of a visible actor, keeping any marks on other actors.
    fn vats_select(&mut self, i: usize) -> bool {
        use nvv_game::vats::{Mode, WHOLE_BODY};
        let Some((target, parts, bones)) = self.vats_body(i) else { return false };
        let aim: Vec<_> = parts.iter().map(|part| {
            let point = vats_part_point(part, &bones)?;
            let (_, exposure) = self.vats_exposure(part, point);
            Some(self.vats_odds(target, part, point, fnv_game::vats::MODE_TARGET_SELECT, exposure))
        }).collect();
        let Some((best, _)) = aim.iter().enumerate()
            .filter_map(|(k, o)| Some((k, o.as_ref().filter(|o| o.exposure > 0.0)?.for_mark(0))))
            .max_by(|x, y| x.1.total_cmp(&y.1).then(y.0.cmp(&x.0)))
        else { return false };
        if parts[best].bone == WHOLE_BODY && !self.vats_whole_targets.contains(&i) {
            self.vats_whole_targets.push(i);
        }
        if self.vats.mode == Mode::Off {
            self.vats_origin = Some((self.yaw, self.pitch));
            self.holstered = false;
            self.gun.ready_for_vats();
            self.game.set_player_weapon_out(true);
            self.vats.enter(i, self.vats.cost);
            self.vats_weapon = self.gun.def.id;
            crate::info!("V.A.T.S.: actor {target:08x} ({:.0} AP, {:.0} a shot)", self.vats.ap, self.vats.cost);
        } else {
            self.vats.select_target(i);
        }
        self.vats_aim = aim;
        self.vats_hits.clear();
        self.vats.sel = best;
        true
    }

    fn vats_body(&mut self, i: usize) -> Option<(u32, Vec<nvv_game::vats::Part>, Vec<Mat4>)> {
        let place = self.here();
        let target = {
            let a = self.actors.as_ref()?.borrow();
            let p = a.placed.get(i)?;
            if p.place != place || a.states.get(i)?.dead || a.hidden.contains(&i) {
                return None;
            }
            p.form_id
        };
        if self.game.game_mut().is_some_and(|g| g.vats_untargetable(fnv_sim::FormId(target)).is_some()) {
            return None;
        }
        let (parts, bones) = self.vats_pose(i)?;
        Some((target, parts, bones))
    }

    fn vats_pose(&self, i: usize) -> Option<(Vec<nvv_game::vats::Part>, Vec<Mat4>)> {
        let mut a = self.actors.as_ref()?.borrow_mut();
        let state = *a.states.get(i)?;
        if !self.vats_whole_targets.contains(&i) {
            if let Some(parts) = target_parts(&self.combat, &mut a, i).filter(|p| !p.is_empty()) {
                if let Some((_, bones)) = a.bones_world(i) {
                    if parts.iter().any(|p| p.bone < bones.len()) {
                        return Some((parts, bones));
                    }
                }
            }
        }
        let centre = a.bounds(i).map_or(state.pos + Vec3::Z * 60.0, |(at, _)| at);
        Some((vec![nvv_game::vats::Part::whole_body()], vec![Mat4::from_translation(centre)]))
    }

    fn vats_odds(&mut self, target: u32, part: &nvv_game::vats::Part, point: Vec3, mode: u8, exposure: f32) -> nvv_game::vats::Odds {
        use fnv_combat::vats::{raw_chance, HitInputs, HitTuning};
        use fnv_game::vats::VatsShot;
        if exposure <= 0.0 {
            return nvv_game::vats::Odds { chance: 0.0, repeat_bonus: 0.0, cap: 0.0, exposure: 0.0 };
        }
        let (weapon, fallback) = (self.gun.def.id, self.vats.settings);
        let tuning = self.game.vats_hit_tuning().unwrap_or(HitTuning {
            max_chance: fallback.max_chance, hit_chance_mult: fallback.hit_mult,
            spread_mult: fallback.spread_mult, ..HitTuning::default()
        });
        let distance = point.distance(self.eye);
        let melee = self.gun.def.melee.is_some();
        let skill = if melee {
            self.game.weapon_stats(weapon).and_then(|w| w.skill.as_deref())
                .and_then(fnv_game::functions::av_by_name)
                .and_then(|code| self.game.actor_value(0x14, code)).unwrap_or(0.0)
        } else {
            0.0
        };
        let raw = raw_chance(&HitInputs {
            base: part.to_hit, size: part.size, skill, distance,
            cone_deg: (!melee).then_some(self.vats_cone_now),
        }, &tuning);
        let perks = self.game.game_mut().map(|g| {
            let saved = g.vats;
            g.set_vats(mode, None);
            let perks = g.vats_hit_perks(VatsShot {
                weapon: fnv_sim::FormId(weapon), target: fnv_sim::FormId(target),
                distance: distance as f64, condition: crate::gamecombat::limb_condition(&part.name),
                success: false, height: (point.z - self.body.pos.z) as f64,
            });
            g.vats = saved;
            perks
        }).unwrap_or_default();
        nvv_game::vats::Odds {
            chance: perks.apply(raw as f64) as f32,
            repeat_bonus: if perks.concentrated_fire { tuning.concentrated_fire_bonus } else { 0.0 },
            cap: tuning.max_chance,
            exposure,
        }
    }

    fn vats_parts(&self) -> Vec<nvv_game::vats::Part> {
        let Some(i) = self.vats.target else { return Vec::new() };
        if self.vats_whole_targets.contains(&i) {
            return vec![nvv_game::vats::Part::whole_body()];
        }
        self.actors.as_ref().and_then(|a| target_parts(&self.combat, &mut a.borrow_mut(), i)).unwrap_or_default()
    }

    /// One frame of V.A.T.S. (`dt` real seconds): the view turned to the target, AP coming
    /// back, the marked shots going off (each rolled on its chance; a hit is the part's
    /// damage).
    fn vats_frame(&mut self, dt: f32, regen: bool) {
        use nvv_game::vats::Mode;
        use fnv_game::vats::{MODE_OFF, MODE_PLAYBACK, MODE_TARGET_SELECT};
        self.vats_walk = None;
        if let Some(g) = self.game.game_mut() {
            let mode = match self.vats.mode {
                Mode::Off => MODE_OFF,
                Mode::Aiming => MODE_TARGET_SELECT,
                Mode::Firing => MODE_PLAYBACK,
            };
            if g.vats.mode != mode {
                g.set_vats(mode, None);
            }
        }
        // The most AP is NVForever's (Agility, perks, level).
        if let Some(m) = self.game.player_ap() {
            if (m - self.vats.max_ap).abs() > 0.5 {
                self.vats.max_ap = m;
                self.vats.ap = self.vats.ap.min(m);
            }
        }
        let before = self.vats.mode;
        let regen_mult = if regen && before == Mode::Off && self.vats.ap < self.vats.max_ap {
            self.game.game_mut().map_or(1.0, |g| g.ap_regen_mult() as f32)
        } else {
            0.0
        };
        // While the attacks play: a target that died loses what is queued on it (the mode
        // ends soon after if nothing else is left), and a queue that would never end is
        // left whatever holds it (no softlock) [NVForever vats-classic.md §8.1].
        if before == Mode::Firing {
            let died: Vec<usize> = match self.actors.as_ref() {
                Some(a) => {
                    let a = a.borrow();
                    self.vats.targets_ahead().into_iter().filter(|&t| a.states.get(t).is_none_or(|s| s.dead)).collect()
                }
                None => Vec::new(),
            };
            for t in died {
                crate::info!("V.A.T.S.: target {t} died, its queued attacks dropped");
                self.vats.target_died(t);
            }
            if self.vats.overdue(dt) {
                self.vats_melee = None;
                crate::info!("V.A.T.S.: the queue took too long; left (safety timeout)");
            }
        }
        if self.vats.mode != Mode::Off || before == Mode::Off {
            self.vats_frame_inner(dt, regen_mult);
        }
        if before == Mode::Firing && self.vats.mode == Mode::Off {
            self.vats_throw = None;
            if let (Some(kills), Some(g)) = (self.vats_kills_before.take(), self.game.game_mut()) {
                if g.player_kill_count() > kills {
                    let reward = g.vats_kill_ap_reward() as f32;
                    self.vats.ap = (self.vats.ap + reward).min(self.vats.max_ap);
                }
            }
            self.sound.player("vats_camera_out", 1, 0.6);
            self.sound.player("vats_exit", 1, 0.8);
        }
    }

    /// A V.A.T.S. attack starts: with Mysterious Stranger or Miss Fortune, one of them may
    /// come for it, one at a time [NVForever vats-mode.md §18.1, §18.2]: the odds the game
    /// gives (`Game::vats_helper_odds`), standing `fVATSStrangerDistance` from the player
    /// beside the line to the mark (its right, else its left, else behind) where nothing
    /// hides the mark, turned to it.
    fn call_vats_helper(&mut self, target: u32, part: String, mult: f32, point: Vec3) {
        use fnv_game::vats::Helper;
        if self.vats_helper.is_some() {
            return;
        }
        let u = self.roll() as f64;
        let feet = self.body.pos;
        let Some(g) = self.game.game_mut() else { return };
        let odds = g.vats_helper_odds(fnv_sim::FormId(target));
        if odds.stranger + odds.fortune <= 0.0 {
            return;
        }
        let who = if u < odds.stranger {
            Helper::Stranger
        } else if u < odds.stranger + odds.fortune {
            Helper::Fortune
        } else {
            return;
        };
        let away = odds.distance as f32;
        let flat = Vec3::new(point.x - feet.x, point.y - feet.y, 0.0).normalize_or(Vec3::X);
        let spots = [feet + Vec3::new(flat.y, -flat.x, 0.0) * away, feet + Vec3::new(-flat.y, flat.x, 0.0) * away, feet - flat * away];
        let Some(spot) = spots.into_iter().find(|&at| self.collision.sight_fraction(at + Vec3::Z * VATS_HELPER_EYE, point, &self.loose_walls) >= 0.97) else {
            crate::info!("V.A.T.S.: {} would come, but nowhere beside the player sees the mark", who.label());
            return;
        };
        // The game's Z angle: clockwise from north (+y).
        let heading = (point.x - spot.x).atan2(point.y - spot.y);
        let Some(g) = self.game.game_mut() else { return };
        let (reference, weapon) = (g.summon_vats_helper(who, spot.to_array(), heading), g.data.by_edid(who.weapon_edid()));
        let (Some(reference), Some(weapon)) = (reference, weapon) else {
            crate::info!("V.A.T.S.: {} cannot come (no {} or {} in the load order)", who.label(), who.edid(), who.weapon_edid());
            return;
        };
        crate::info!("V.A.T.S.: {} comes for {target:08X} ({:.0}% odds, rolled {:.0})", who.label(), if who == Helper::Stranger { odds.stranger } else { odds.fortune } * 100.0, u * 100.0);
        // The Stranger's theme, one of the two [NVForever: MUSMysteriousStrangerA01, A02].
        if who == Helper::Stranger {
            let edid = if u < odds.stranger / 2.0 { "MUSMysteriousStrangerA01" } else { "MUSMysteriousStrangerA02" };
            if let Some(id) = self.game.form_by_edid(edid) {
                let (ear, fwd) = self.view_ray();
                self.sound.scripted(id, None, ear, fwd);
            }
        }
        // Drawn at once (the game's created actors are looked for every second).
        self.spawn_in = 0.0;
        self.vats_helper = Some(VatsHelper { who, reference: reference.0, weapon: weapon.0, at: spot, target, part, mult, age: 0.0, fired: false });
    }

    /// The helper's frame [NVForever vats-mode.md §18.2]: the shot at the mark after
    /// 0.3 s (the game's rules dealing its damage: the Stranger's .44 does 9,000, Miss
    /// Fortune's gun its object effect), gone after 1.2 s.
    fn vats_helper_frame(&mut self, dt: f32) {
        let Some(mut h) = self.vats_helper.take() else { return };
        h.age += dt.max(0.0);
        if !h.fired && h.age >= VATS_HELPER_DRAW {
            h.fired = true;
            let def = self.npc_weapons.entry(h.weapon).or_insert_with(|| nvv_game::weapon::WeaponDef::load_id(Path::new(config::cooked_dir()), h.weapon)).clone();
            if let Some(files) = def.as_ref().and_then(|d| d.sounds.get("fire")).cloned() {
                let (ear, fwd) = self.view_ray();
                self.sound.effect_at(&files, h.at + Vec3::Z * VATS_HELPER_EYE, 400.0, 6000.0, ear, fwd, nvv_game::sound::GUN_GAIN);
            }
            let roll = self.roll();
            let r = self.game.rules_hit(h.reference, h.weapon, None, h.target, &h.part, h.mult, 1, false, true, roll, false, 1.0);
            crate::info!("V.A.T.S.: {} fires at {:08X}{}", h.who.label(), h.target, r.map_or(String::new(), |r| format!(" ({:.0} damage{})", r.dealt, if r.died { ", killed" } else { "" })));
        }
        if h.age >= VATS_HELPER_STAY {
            if let Some(g) = self.game.game_mut() {
                g.dismiss_vats_helper(fnv_sim::FormId(h.reference));
            }
            self.spawn_in = 0.0;
            crate::info!("V.A.T.S.: {} leaves", h.who.label());
            return;
        }
        self.vats_helper = Some(h);
    }

    fn vats_frame_inner(&mut self, dt: f32, regen_mult: f32) {
        use nvv_game::vats::Mode;
        self.vats_helper_frame(dt);
        if self.vats.mode == Mode::Off {
            if let Some((yaw, pitch)) = self.vats_origin {
                if self.turn_vats_view(yaw, pitch, dt) {
                    self.vats_origin = None;
                }
            }
        }
        // The target lit in the HUD's amber, its picked part brighter, pulsing gently (the
        // game's V.A.T.S. highlight).
        let hl = match (self.vats.mode, self.vats.target) {
            (Mode::Off, _) | (_, None) => None,
            (_, Some(i)) => {
                let bone = self.vats_parts().get(self.vats.sel).map(|p| p.bone)
                    .filter(|&bone| bone != nvv_game::vats::WHOLE_BODY && self.vats.mode == Mode::Aiming);
                // In real time (the world's clock stands still while aiming), 2.5 times a second.
                let pulse = 0.78 + 0.22 * (self.played * std::f32::consts::TAU * 2.5).sin();
                let a = nvv_render::ui::hud_color();
                Some((i, bone, pulse, [a[0], a[1], a[2]]))
            }
        };
        if let Some(a) = self.actors.as_ref() {
            a.borrow_mut().highlight = hl;
        }
        if self.vats.mode != Mode::Off {
            // The target gone (dead, or out of the actor set): leave.
            let here = self.here();
            let alive = self.vats.target.is_some_and(|i| self.actors.as_ref().is_some_and(|a| {
                let a = a.borrow();
                a.states.get(i).is_some_and(|s| !s.dead) && a.placed[i].place == here && !a.hidden.contains(&i)
            }));
            if !alive && self.vats.mode == Mode::Aiming {
                self.vats.cancel();
                return;
            }
            if let Some(i) = self.vats.target {
                let at = self.actors.as_ref().map(|a| {
                    let a = a.borrow();
                    a.states.get(i).map(|s| a.bounds(i).map_or(s.pos + Vec3::Z * 60.0, |b| b.0))
                }).flatten();
                if let Some(at) = at {
                    let to = at - self.eye;
                    let want_yaw = to.y.atan2(to.x);
                    let want_pitch = (to.z / to.truncate().length().max(1.0)).atan().clamp(-1.4, 1.4);
                    self.turn_vats_view(want_yaw, want_pitch, dt);
                }
            }
        }
        // A melee weapon's marks are swings (and the AP comes back as for the guns outside).
        if self.vats.style == fnv_combat::vats::AttackStyle::Melee && self.vats.mode == Mode::Firing {
            self.vats_melee_step(dt);
            return;
        }
        self.vats_melee = None;
        if let Some(mut animation) = self.vats_throw.take() {
            animation.elapsed += dt;
            if animation.elapsed >= animation.release {
                if let Some((index, round, mark)) = animation.attack.take() {
                    self.vats_shot(index, round, mark);
                }
            }
            if animation.elapsed < animation.duration {
                self.vats_throw = Some(animation);
            }
            return;
        }
        if let Some((index, round, mark)) = self.vats.update(dt, regen_mult) {
            if self.vats.style == fnv_combat::vats::AttackStyle::Thrown && self.gun.def.id == self.vats_weapon
                && self.vats_melee_centre(mark.target).is_some()
            {
                let release = self.gun.def.clips.get("tp_attack_hit").and_then(|t| t.parse::<f32>().ok()).filter(|t| t.is_finite() && *t > 0.0);
                if let Some(release) = release {
                    let duration = self.player_body.as_ref().map_or(release + 0.2, |b| b.attack_duration());
                    self.vats_throw = Some(VatsThrow { attack: Some((index, round, mark)), elapsed: 0.0, release, duration: duration.max(release + 0.12) });
                    return;
                }
            }
            self.vats_shot(index, round, mark);
        }
    }

    fn vats_shot(&mut self, index: usize, round: u32, mark: nvv_game::vats::Mark) {
        if self.gun.def.id != self.vats_weapon || self.combat.dead_for.is_some() || self.body.swimming || self.controls_off[2] {
            self.vats.skip_attack(round);
            return;
        }
        let i = mark.target;
        let Some((target, parts, bones)) = self.vats_body(i) else {
            self.vats.skip_attack(round);
            return;
        };
        let Some(part) = parts.get(mark.part) else {
            self.vats.skip_attack(round);
            return;
        };
        let Some(point) = vats_part_point(part, &bones) else {
            self.vats.skip_attack(round);
            return;
        };
        let loaded = self.ammo_pool().first().copied();
        if !self.gun.fire_now() {
            self.vats.skip_attack(round);
            return;
        }
        let (exposed_point, exposure) = self.vats_exposure(part, point);
        if let Some(at) = exposed_point.filter(|_| round == 0) {
            self.call_vats_helper(target, part.name.clone(), part.mult, at);
        }
        self.sync_ammo();
        let spent = self.gun.last_shot_spent();
        self.sound.gun_with_silence(&self.gun.def, &nvv_game::weapon::GunEvent::Shot, self.gun.silenced);
        let earlier = self.vats.earlier_attacks_at(index);
        let (hit, chance) = self.vats_roll_mark(target, part, point, earlier, exposure);
        // A weapon whose shot flies (dynamite, a grenade, the grenade rifle, a missile):
        // its projectile leaves for the part (beside it on a miss) and goes off where it
        // lands, as in the original's playback [NVForever vats-classic.md §8.2]. Before,
        // V.A.T.S. struck at once as with a bullet and nothing was thrown (2026-12-01).
        if let Some((p, _)) = self.game.flying_shot(self.gun.def.id, loaded) {
            let aim = if hit {
                exposed_point.unwrap_or(point)
            } else if exposure < 1.0 {
                point
            } else {
                let side = (point - self.eye).cross(Vec3::Z).normalize_or(Vec3::X);
                point + side * if self.roll() < 0.5 { -70.0 } else { 70.0 } - Vec3::Z * 20.0
            };
            let gravity = p.fall() * nvv_game::projectiles::GRAVITY;
            let dir = lob_direction(self.eye, aim, p.speed, gravity);
            crate::info!("V.A.T.S. throw at the {}: {:.0} %, {} (it flies)", part.name, chance, if hit { "on target" } else { "off target" });
            self.launch(dir, Vec::new());
        } else {
            crate::info!("V.A.T.S. attack {}, round {}: {} at {:.0} %, {}", index + 1, round + 1, part.name, chance, if hit { "hit" } else { "missed" });
            if hit {
                let weapon = self.gun.def.id;
                let pellets = self.game.shot_pellets(weapon, loaded);
                self.combat.queue_vats_hit(i, self.gun.def.damage, part, (weapon, loaded), pellets);
            } else if exposure < 1.0 {
                if let Some((at, material)) = self.vats_cover_hit(point) {
                    let back = (self.eye - at).normalize_or_zero() * 2.0;
                    self.add_impact(material, at + back);
                    crate::info!("V.A.T.S.: shot struck cover");
                }
            }
        }
        if self.player_shot_effects(spent) {
            self.vats_weapon = 0;
        }
    }

    fn turn_vats_view(&mut self, yaw: f32, pitch: f32, dt: f32) -> bool {
        use std::f32::consts::{PI, TAU};
        let dy = (yaw - self.yaw + PI).rem_euclid(TAU) - PI;
        let dp = pitch - self.pitch;
        if dy.abs().max(dp.abs()) < 0.005 {
            self.yaw = yaw;
            self.pitch = pitch;
            return true;
        }
        let share = (dt * 7.0).min(1.0);
        self.yaw += dy * share;
        self.pitch += dp * share;
        false
    }

    fn vats_roll_mark(&mut self, target: u32, part: &nvv_game::vats::Part, point: Vec3, earlier: usize, exposure: f32) -> (bool, f32) {
        let chance = self.vats_odds(target, part, point, fnv_game::vats::MODE_PLAYBACK, exposure).for_mark(earlier);
        // Keep V.A.T.S. rolls independent of ordinary combat.
        self.vats_rng ^= self.vats_rng << 13;
        self.vats_rng ^= self.vats_rng >> 17;
        self.vats_rng ^= self.vats_rng << 5;
        let hit = fnv_combat::vats::rolled_hit(chance, (self.vats_rng >> 8) as f32 / 16_777_216.0);
        if let Some(g) = self.game.game_mut() {
            g.set_vats(fnv_game::vats::MODE_PLAYBACK, Some(fnv_game::vats::VatsShot {
                weapon: fnv_sim::FormId(self.gun.def.id), target: fnv_sim::FormId(target),
                distance: self.eye.distance(point) as f64,
                condition: crate::gamecombat::limb_condition(&part.name), success: hit,
                height: (point.z - self.body.pos.z) as f64,
            }));
        }
        (hit, chance)
    }

    fn vats_melee_hit(&mut self, k: usize, mark: nvv_game::vats::Mark) {
        if self.gun.def.id != self.vats_weapon || self.body.swimming
            || !self.vats_melee_centre(mark.target).is_some_and(|p| self.vats_melee_in_reach(p))
        {
            self.vats.refund_shot();
            return;
        }
        let Some((target, parts, bones)) = self.vats_body(mark.target) else {
            self.vats.refund_shot();
            return;
        };
        let Some(part) = parts.get(mark.part) else { self.vats.refund_shot(); return };
        let Some(point) = vats_part_point(part, &bones) else { self.vats.refund_shot(); return };
        let earlier = self.vats.marks.iter().take(k).filter(|&&m| m == mark).count();
        let exposure = f32::from(u8::from(self.vats_visible(point)));
        let (hit, chance) = self.vats_roll_mark(target, part, point, earlier, exposure);
        if hit {
            self.combat.queue_vats_hit(mark.target, self.gun.def.damage, part, (self.gun.def.id, None), 1);
        }
        if self.game.player_fired(self.gun.def.id, None, false, 1.0).is_some_and(|(_, broke)| broke) {
            self.vats_weapon = 0;
            self.gun.broken = true;
            if self.gun.def.id != nvv_game::weapon::FISTS_ID {
                self.equip_now(nvv_game::weapon::FISTS_ID);
            }
        }
        crate::info!("V.A.T.S. swing at the {}: {chance:.0} %, {}", part.name, if hit { "hit" } else { "missed" });
    }

    /// V.A.T.S.'s screen: the world dimmed at the edges, each part's label at its bone with
    /// its chance and marks, the AP, the fire button.
    fn draw_vats(&mut self, viewproj: &Mat4) {
        use nvv_game::vats::Mode;
        use nvv_render::ui::{Align, AMBER};
        self.vats_hits.clear();
        if self.vats.mode == Mode::Off {
            return;
        }
        let Some(i) = self.vats.target else { return };
        let Some((parts, bones)) = self.vats_pose(i) else { return };
        let (name, health) = self.actors.as_ref().map(|a| {
            let a = a.borrow();
            (a.placed[i].name.clone(), a.states[i].health / a.states[i].max_health)
        }).unwrap_or_default();
        let (ap, ap_left, max_ap, aiming) = (self.vats.ap, self.vats.ap_left(), self.vats.max_ap, self.vats.mode == Mode::Aiming);
        let (sel, marks) = (self.vats.sel, self.vats.marks.clone());
        // Each part's condition (its limb's condition actor value, 0 to 100) for the bar
        // under its label.
        let target_ref = self.actors.as_ref().map_or(0, |a| a.borrow().placed[i].form_id);
        let conditions: Vec<Option<f32>> = parts
            .iter()
            .map(|p| crate::gamecombat::limb_condition(&p.name).and_then(|c| self.game.actor_value(target_ref, c)))
            .collect();
        let rounds_left = if aiming {
            let reserved = nvv_game::vats::ammo_reserved(marks.len(), self.gun.ammo_use, self.vats_attack_style());
            self.gun.mag.saturating_sub(reserved)
        } else {
            self.gun.mag
        };
        // The queue's rows, "<target>: <part>" (vats-classic.md §13), the next to go first.
        let queue: Vec<String> = self.actors.as_ref().map(|a| {
            let a = a.borrow();
            marks.iter().skip(if aiming { 0 } else { self.vats.fired }).map(|m| {
                let who = a.placed.get(m.target).map_or(String::new(), |p| p.name.clone());
                let part = a.placed.get(m.target).and_then(|p| self.combat.parts.get(&p.skeleton)).and_then(|ps| ps.get(m.part).map(|p| p.name.clone()).or_else(|| (m.part == ps.len()).then(|| WEAPON_PART.to_string())));
                part.map_or(who.clone(), |part| format!("{who}: {part}"))
            }).collect()
        }).unwrap_or_default();
        // New Vegas's target screen as its menu file lays it out (menus\vats_menu.xml; NVForever
        // spec-notes/vats-menu.md): in interface units (960 high) times `k`.
        let k = nvv_game::mainmenu::UNIT;
        let (Some(ui), art) = (self.ui.as_mut(), &self.hud_art) else { return };
        let amber = AMBER;
        let faint = |a: f32| [AMBER[0], AMBER[1], AMBER[2], a];
        // Each part's point on the screen; the target's middle decides the sides' brackets.
        let points: Vec<Option<(f32, f32)>> = parts
            .iter()
            .map(|p| {
                let point = vats_part_point(p, &bones)?;
                let c = *viewproj * point.extend(1.0);
                (c.w > 1.0).then(|| ((c.x / c.w * 0.5 + 0.5) * 960.0, (1.0 - (c.y / c.w * 0.5 + 0.5)) * 544.0))
            })
            .collect();
        let shown: Vec<(f32, f32)> = points.iter().flatten().copied().collect();
        let mid = if shown.is_empty() { 480.0 } else { shown.iter().map(|p| p.0).sum::<f32>() / shown.len() as f32 };
        // The bracket by the part (the file's `_chanceToHitType` 1 right, 2 left, 3 chest,
        // 4 head): the head's opens up, the torso's down, a limb's to its side.
        const LABELS: usize = nvv_game::vats::MAX_LABELS;
        let mut kinds = [0usize; LABELS];
        let mut columns = [u8::MAX; LABELS];
        let mut label_y = [0.0f32; LABELS];
        for (n, p) in parts.iter().enumerate().take(LABELS) {
            let Some((sx, sy)) = points[n] else { continue };
            let lower = p.name.to_ascii_lowercase();
            kinds[n] = if p.head || lower.contains("head") {
                3
            } else if lower.contains("torso") || lower.contains("body") || lower.contains("chest") {
                2
            } else if sx >= mid {
                0
            } else {
                1
            };
            columns[n] = kinds[n].min(2) as u8;
            label_y[n] = sy;
        }
        // Labels of one side never stack: pushed apart down the column, a leader line back
        // to the part when one had to move.
        for (column, gap) in [(0u8, 50.0 * k), (1, 50.0 * k), (2, 60.0 * k)] {
            nvv_game::vats::spread_labels(&mut label_y, &columns, column, gap, 60.0 * k, 544.0 - 60.0 * k);
        }
        for (n, p) in parts.iter().enumerate() {
            let Some((sx, sy)) = points[n] else { continue };
            let kind = if n < LABELS { kinds[n] } else { 2 };
            let ly = if n < LABELS { label_y[n] } else { sy };
            if (ly - sy).abs() > 2.0 {
                let (top, len) = if ly > sy { (sy, ly - sy) } else { (ly, sy - ly) };
                ui.rect(sx.round() - 1.0, top.round(), 2.0, len.round(), faint(0.6));
                ui.rect(sx.round() - 2.0, sy.round() - 2.0, 4.0, 4.0, faint(0.9));
            }
            let sy = ly;
            let marked = marks.iter().filter(|m| m.target == i && m.part == n).count();
            let odds = self.vats_aim.get(n).copied().flatten();
            let chance = odds.map_or(0.0, |o| o.for_mark(marked));
            let sel_part = n == sel && aiming;
            let text = if !aiming {
                format!("x{marked}")
            } else if odds.is_none() {
                "--".to_string()
            } else if marked > 0 {
                format!("{chance:.0}% x{marked}")
            } else {
                format!("{chance:.0}%")
            };
            // The selected part's box is fainter (its part is lit on the body) [observed:
            // the original's screenshots, NVForever vats-menu.md §4: alpha 215 of 255].
            let a = if sel_part { 215.0 / 255.0 } else { 1.0 };
            // Where the bracket's picture stands from the part's point.
            let (bx, by) = match kind {
                0 | 1 => (-75.0, -45.0),
                2 => (-45.0, -35.0),
                _ => (-65.0, -45.0),
            };
            let (x0, y0) = (sx + bx * k, sy + by * k);
            // Each bracket at its own picture's size (the sides' 256x128, the chest's 128x64,
            // the head's 128x128): drawn all at 256x128 the chest's and head's were stretched
            // twice as wide, a box far bigger than its words (seen on the Vita, 2026-12-02).
            let (bw, bh) = [(256.0, 128.0), (256.0, 128.0), (128.0, 64.0), (128.0, 128.0)][kind];
            if let Some(t) = art.vats_shadow[kind] {
                ui.image(t, x0, y0, bw * k, bh * k, [0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 0.0, 0.6 * a]);
            }
            match art.vats_bracket[kind] {
                Some(t) => ui.image(t, x0, y0, bw * k, bh * k, [0.0, 0.0, 1.0, 1.0], faint(a)),
                None => {
                    ui.rect(x0 + 20.0 * k, y0 + 40.0 * k, 110.0 * k, 2.0, faint(a));
                }
            }
            // The chance, the part's name (the selected one only) and its condition meter:
            // the chest's sit 20 units higher, the left's are right-justified.
            let down = if kind == 2 { 20.0 } else { 0.0 };
            let (tx, align) = match kind {
                0 => (30.0, Align::Left),
                1 => (120.0, Align::Right),
                2 => (43.0, Align::Center),
                _ => (63.0, Align::Center),
            };
            ui.text(7, x0 + tx * k, y0 + (45.0 - down) * k, k, faint(a), align, &text);
            if sel_part {
                let nx = match kind {
                    0 => 15.0,
                    1 => 132.0,
                    2 => 40.0,
                    _ => 60.0,
                };
                // The chest's and head's meter sits above their box, so their name goes
                // above the meter, not over it.
                let ny = if kind >= 2 { -15.0 - down - 32.0 } else { -15.0 - down };
                ui.text(7, x0 + nx * k, y0 + ny * k, k, faint(a), align, &p.name);
            }
            if let Some(cond) = conditions.get(n).copied().flatten() {
                let (mw, mh) = (70.0 * k, 16.0 * k);
                let fill = (cond / 100.0).clamp(0.0, 1.0);
                let my = y0 + (25.0 - down) * k;
                // Left-justified on the right's, right-justified on the left's, centred on
                // the others (the meter's `justify`).
                let mx = match kind {
                    0 => x0 + 26.0 * k,
                    1 => x0 + 124.0 * k - mw,
                    2 => x0 + 45.0 * k - mw * 0.5,
                    _ => x0 + 63.0 * k - mw * 0.5,
                };
                let my = if kind >= 2 { my - 30.0 * k } else { my };
                ui.rect(mx, my, mw, mh, faint(0.2 * a));
                match kind {
                    1 => ui.rect(mx + mw * (1.0 - fill), my, mw * fill, mh, faint(a)),
                    2 | 3 => ui.rect(mx + mw * (1.0 - fill) * 0.5, my, mw * fill, mh, faint(a)),
                    _ => ui.rect(mx, my, mw * fill, mh, faint(a)),
                }
            }
            if aiming && odds.is_some() {
                // The box's words and meter are the touch target.
                let (hx, hw) = match kind {
                    0 => (x0 + 20.0 * k, 130.0 * k),
                    1 => (x0 + 10.0 * k, 130.0 * k),
                    _ => (x0 + 0.0, 120.0 * k),
                };
                self.vats_hits.push(([hx, y0 + 10.0 * k, hw, 90.0 * k], n));
            }
        }
        // The two arrows (another target) at the edges, 30 units in; lit while there is
        // another to go to. Halfway down, not a quarter: there the right one sat under the
        // buttons' column (Accept, Return), the two drawn over each other.
        if aiming {
            let (aw, ah) = (86.0 * k, 134.0 * k);
            let ay = 544.0 * 0.5 - ah * 0.5;
            let (lx, rx) = (30.0 * k, 960.0 - 30.0 * k - aw);
            for (x, pic, hit) in [(lx, art.caps_sell, VATS_HIT_LEFT), (rx, art.caps_buy, VATS_HIT_RIGHT)] {
                match pic {
                    Some(t) => ui.image(t, x, ay, aw, ah, [0.0, 0.0, 1.0, 1.0], amber),
                    None => ui.text(7, x + aw * 0.5, ay + ah * 0.4, k, amber, Align::Center, if hit == VATS_HIT_LEFT { "<" } else { ">" }),
                }
                self.vats_hits.push(([x, ay, aw, ah], hit));
            }
        }
        // The buttons, right-justified 15 units in from the right edge, 47 apart from the
        // console's first place (130): each with its key after it.
        if aiming {
            let right = 960.0 - 15.0 * k;
            let rows: [(&str, &str, bool, usize); 5] = [
                ("Select", "X)", true, usize::MAX - 10),
                ("Accept", "TRIANGLE)", !marks.is_empty(), usize::MAX),
                ("Return", "O)", true, VATS_HIT_RETURN),
                ("Undo", "[])", !marks.is_empty(), VATS_HIT_UNDO),
                ("Target", "L) R)", true, usize::MAX - 10),
            ];
            // The pad's pictures bigger here than in the other lines (the owner's choice).
            ui.set_button_size(1.5);
            for (j, (label, key, lit, hit)) in rows.into_iter().enumerate() {
                let y = (130.0 + 47.0 * j as f32 + 5.0) * k;
                let col = if lit { amber } else { faint(0.5) };
                let line = format!("{label}  {key}");
                ui.text(7, right - 20.0 * k, y, k, col, Align::Right, &line);
                if hit != usize::MAX - 10 && lit {
                    self.vats_hits.push(([right - 220.0 * k, y - 4.0 * k, 220.0 * k, 44.0 * k], hit));
                }
            }
            ui.set_button_size(1.0);
        }
        // The queue: right-justified rows above the AP meter, the latest lowest; the
        // divider under them once there are two.
        if !queue.is_empty() {
            let row_h = 30.0 * k;
            let bottom = 544.0 - (30.0 + 127.0 + 20.0) * k;
            let x = 960.0 - (30.0 + 65.0 - 15.0) * k;
            let rows: Vec<&String> = queue.iter().rev().take(6).collect();
            for (n, row) in rows.iter().enumerate() {
                let y = bottom - (n + 1) as f32 * row_h;
                let first = n == rows.len() - 1 && !aiming;
                ui.text(7, x, y, k, if first { amber } else { faint(0.85) }, Align::Right, row);
            }
            if queue.len() >= 2 {
                if let Some(t) = art.vats_queue {
                    let (dw, dh) = (512.0 * k, 64.0 * k);
                    ui.image(t, 960.0 - (30.0 + 512.0 - 123.0) * k, 544.0 - (30.0 + 64.0 + 127.0) * k, dw, dh, [0.0, 0.0, 1.0, 1.0], amber);
                }
            }
        }
        let _ = (name, health, ap, ap_left, max_ap, rounds_left);
    }

    pub fn in_menu(&self) -> bool {
        self.menu.is_some()
    }

    pub fn quit_requested(&self) -> bool {
        self.quit
    }

    /// Settings > Controls > DualShock 4 Controller.
    pub fn ds4_on(&self) -> bool {
        self.settings.ds4
    }

    fn credits_frame(&mut self, pressed: u32, dt: f32) -> FrameInfo {
        self.renderer.stats = Default::default();
        if let (Some(credits), Some(ui)) = (self.credits.as_mut(), self.ui.as_mut()) {
            if pressed & (SCE_CTRL_START | SCE_CTRL_CIRCLE) == 0 && credits.update(dt) {
                credits.draw(ui);
                ui.draw(&mut self.renderer);
                return FrameInfo { draws: self.renderer.stats.draws, triangles: self.renderer.stats.triangles };
            }
        }
        if let Some(mut c) = self.credits.take() {
            c.free(&mut self.renderer);
        }
        crate::info!("Quest ending: credits closed");
        self.relaunch(None);
        FrameInfo { draws: 0, triangles: 0 }
    }

    /// The intro film: drawn over the whole screen while the game's data goes on loading;
    /// any button skips it. Then the opening's loading screen.
    fn intro_frame(&mut self, pressed: u32) -> FrameInfo {
        self.renderer.stats = Default::default();
        if let Some(l) = self.game.frame_loading_only() {
            crate::info!("{l}");
        }
        let Some(mut intro) = self.intro.take() else { return FrameInfo { draws: 0, triangles: 0 } };
        unsafe {
            sys::glClearColor(0.0, 0.0, 0.0, 1.0);
            sys::glClear(sys::GL_COLOR_BUFFER_BIT | sys::GL_DEPTH_BUFFER_BIT);
        }
        let playing = match self.ui.as_mut() {
            Some(ui) => {
                let p = intro.frame(&mut self.renderer, ui);
                ui.draw(&mut self.renderer);
                p
            }
            None => false,
        };
        // The sound with the first picture.
        if let (true, Some(bytes)) = (intro.showing(), intro.audio.take()) {
            intro.sound = self.sound.mixer.lock().unwrap_or_else(|p| p.into_inner()).play_stream(bytes.into(), "ogg", 1.0, false).ok();
        }
        if playing && pressed == 0 {
            self.intro = Some(intro);
        } else {
            if pressed != 0 {
                crate::info!("Intro: skipped");
            }
            if let Some(id) = intro.sound {
                self.sound.mixer.lock().unwrap_or_else(|p| p.into_inner()).stop(id);
            }
            intro.stop(&mut self.renderer);
            // The opening's wait starts now (the film may have taken minutes).
            self.opening_wait = Some(std::time::Instant::now());
        }
        FrameInfo { draws: 0, triangles: 0 }
    }

    /// The main menu (`nvv_game::mainmenu`, the original's start menu): UP/DOWN and CROSS,
    /// CIRCLE back, or a tap on an entry; its theme plays meanwhile. NVForever's data keeps
    /// reading behind it.
    fn menu_frame(&mut self, pressed: u32, touch: Option<(f32, f32)>, dt: f32) -> FrameInfo {
        use nvv_game::mainmenu::{Choice, Input, Page, THEME_GAIN};
        self.renderer.stats = Default::default();
        if matches!(self.game, crate::gamelayer::GameLayer::NotStarted) {
            self.game = crate::gamelayer::GameLayer::start(Path::new(config::cooked_dir()));
            crate::gamecombat::start_loading(Path::new(config::cooked_dir()));
        }
        if let Some(l) = self.game.frame_loading_only() {
            crate::info!("{l}");
        }
        let game_ready = self.game.running() || self.game.ready();
        let mut pressed = pressed;
        let mut touch = touch;
        let mut held = self.held;
        if let Some(Page::Settings(row)) = self.menu.as_ref().map(|m| m.page) {
            let page = self.settings_frame(row, pressed, touch, false).map_or(Page::Main, Page::Settings);
            if let Some(m) = self.menu.as_mut() {
                m.page = page;
            }
            pressed = 0;
            held = 0;
            touch = None;
        }
        if matches!(self.menu.as_ref().map(|m| m.page), Some(Page::Credits)) {
            if self.menu_credits.is_none() {
                if let Some(ui) = self.ui.as_ref() {
                    self.menu_credits = nvv_game::credits::Credits::load(&mut self.renderer, ui, Path::new(config::cooked_dir()));
                }
            }
            let cancel = pressed & (SCE_CTRL_CIRCLE | SCE_CTRL_START) != 0;
            let up = self.held & SCE_CTRL_UP != 0;
            let down = self.held & SCE_CTRL_DOWN != 0;
            let fast = self.held & SCE_CTRL_CROSS != 0;
            let alive = !cancel && self.menu_credits.as_mut().is_some_and(|c| c.update_input(dt, up, down, fast));
            if !alive {
                if let Some(mut c) = self.menu_credits.take() {
                    c.free(&mut self.renderer);
                }
                if let Some(m) = self.menu.as_mut() {
                    m.page = Page::Main;
                }
                self.sound.player("menu_cancel", 1, 0.8);
            }
            pressed = 0;
            held = 0;
            touch = None;
        }
        let Some(m) = self.menu.as_mut() else { return FrameInfo { draws: 0, triangles: 0 } };
        m.importing = self.import_job.is_some() || self.import_wanted.is_some();
        m.status = if let Some(s) = &self.import_status {
            Some(s.clone())
        } else {
            (!game_ready).then(|| "Loading the game's quests...".to_string())
        };
        let input = Input {
            up: pressed & SCE_CTRL_UP != 0,
            down: pressed & SCE_CTRL_DOWN != 0,
            ok: pressed & SCE_CTRL_CROSS != 0,
            back: pressed & SCE_CTRL_CIRCLE != 0,
            delete: pressed & SCE_CTRL_SQUARE != 0,
            page_up: pressed & SCE_CTRL_LTRIGGER != 0,
            page_down: pressed & SCE_CTRL_RTRIGGER != 0,
            held_up: held & SCE_CTRL_UP != 0,
            held_down: held & SCE_CTRL_DOWN != 0,
            touch,
        };
        let choice = m.update(input, dt);
        // An original game's save picked to import: converted on a thread of its own over the
        // game's data (read, no game running yet), then the app starts again on the save made.
        if let Some(j) = m.take_import() {
            self.import_wanted = Some(j);
            if self.game.state().is_none() {
                crate::info!("Import: picked; waiting for the game's data");
                self.import_status = Some("Waiting for the game's data to import...".into());
            }
        }
        if let (Some(j), Some(_)) = (self.import_wanted, self.game.state()) {
            self.import_wanted = None;
            self.start_import(j);
        }
        if let Some(done) = self.import_job.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.import_job = None;
            match done {
                Ok(imported) => {
                    for l in &imported.lines {
                        crate::info!("Import: {l}");
                    }
                    self.relaunch(Some(&imported.dir));
                    return FrameInfo { draws: 0, triangles: 0 };
                }
                Err(e) => {
                    crate::warn!("Import: {e}");
                    self.import_status = Some(format!("Not imported: {e}"));
                }
            }
        }
        let Some(m) = self.menu.as_mut() else { return FrameInfo { draws: 0, triangles: 0 } };
        // A save deleted from the load list: off the card, the list read again.
        if let Some(j) = m.take_delete() {
            if let Some(slot) = self.slots.get(j).cloned() {
                let label = slot.meta.kind.label();
                match nvv_game::saves::delete(&saves_root(), &slot) {
                    Ok(()) => crate::info!("Main menu: {label} deleted"),
                    Err(e) => crate::warn!("Main menu: {label} not deleted: {e}"),
                }
                // The save the world loaded around at boot is read again from the card.
                self.pending_save = None;
                self.resume_at = None;
                self.slots = nvv_game::saves::list(&saves_root());
                let saves: Vec<nvv_game::mainmenu::SaveInfo> = self.slots.clone().iter().map(|s| self.save_info(s)).collect();
                if let Some(m) = self.menu.as_mut() {
                    m.set_saves(saves);
                }
            }
        }
        let Some(m) = self.menu.as_mut() else { return FrameInfo { draws: 0, triangles: 0 } };
        let sounds = m.take_sounds();
        let gain = THEME_GAIN * m.theme_gain();
        for s in sounds {
            self.sound.player(s, 1, 0.8);
        }
        if let Some(id) = self.theme {
            if let Ok(mut mx) = self.sound.mixer.try_lock() {
                mx.set(id, gain, 0.0);
            }
        }
        if let Some(a) = self.menu_screen.as_mut() {
            a.update(&mut self.renderer, dt);
        }
        if choice.is_some() {
            if let Some(id) = self.theme.take() {
                self.sound.mixer.lock().unwrap_or_else(|p| p.into_inner()).stop(id);
            }
            if let Some(mut art) = self.menu_screen.take() {
                art.free(&mut self.renderer);
            }
            if let Some(mut c) = self.menu_credits.take() {
                c.free(&mut self.renderer);
            }
        }
        match choice {
            Some(Choice::Continue) => self.take_save(0),
            Some(Choice::Load(i)) => self.take_save(i),
            Some(Choice::New) => {
                self.menu = None;
                self.game_choice = Some(false);
                self.pending_save = None;
                self.pipboy.set_found(&[]);
                // At the start (outside Doc Mitchell's house), wherever the world loaded.
                if let Some((_, mut w, ..)) = self.inside.take() {
                    w.clear(&mut self.renderer);
                }
                self.switch_world(main_world());
                self.collision.set_space(nvv_phys::Space::Exterior(main_world()));
                self.body = nvv_phys::Character::new(self.start + Vec3::new(0.0, 0.0, 40.0));
                self.eye = self.body.eye();
                self.land_on_ground = true;
                crate::info!("Main menu: New (the save is replaced at the next save)");
                self.opening_wait = Some(std::time::Instant::now());
                // The intro film, as the original's New: its opening (VCG00 stage 0) asks for
                // it first thing; shown here at once it covers the game's data still loading.
                self.play_intro();
            }
            Some(Choice::Quit) => {
                crate::info!("Main menu: Quit");
                self.quit = true;
            }
            Some(Choice::Profile(j)) => {
                // Another mod profile: kept for the next start, and the app starts again on it
                // (every cooked file and the game's data are its own).
                let name = self.menu.as_ref().and_then(|m| m.profiles.get(j)).and_then(|p| p.name.clone());
                match config::choose_profile(name.as_deref()) {
                    Ok(()) => {
                        crate::info!("Mods: playing {} from the next start", name.as_deref().unwrap_or("the plain game"));
                        self.relaunch(None);
                    }
                    Err(e) => crate::error!("Mods: {} not kept ({e})", config::PROFILE_FILE),
                }
            }
            None => {}
        }
        unsafe {
            sys::glClearColor(0.0, 0.0, 0.0, 1.0);
            sys::glClear(sys::GL_COLOR_BUFFER_BIT | sys::GL_DEPTH_BUFFER_BIT);
        }
        let showing_credits = matches!(self.menu.as_ref().map(|m| m.page), Some(Page::Credits));
        let Some(ui) = self.ui.as_mut() else { return FrameInfo { draws: 0, triangles: 0 } };
        if let (true, Some(c)) = (showing_credits, self.menu_credits.as_ref()) {
            c.draw(ui);
        } else if let (Some(m), Some(a)) = (self.menu.as_mut(), self.menu_screen.as_ref()) {
            a.draw_back(ui, m.backdrop());
            m.draw(ui, a);
            if let Page::Settings(row) = m.page {
                let left = 960.0 - 425.0 * nvv_game::mainmenu::UNIT;
                Self::draw_settings(ui, row, &self.settings, None, left);
            }
        }
        ui.draw(&mut self.renderer);
        FrameInfo { draws: self.renderer.stats.draws, triangles: self.renderer.stats.triangles }
    }

    /// Opens the main menu: its art, the save as LOAD lists it, and its theme
    /// (`ui/menu/theme.mp3`, looping).
    fn open_menu(&mut self) {
        let dir = Path::new(config::cooked_dir());
        let saves: Vec<nvv_game::mainmenu::SaveInfo> = self.slots.clone().iter().map(|s| self.save_info(s)).collect();
        let t = crate::now_us();
        let mut menu = nvv_game::mainmenu::MainMenu::new(saves);
        menu.has_credits = dir.join("ui").join("credits").join("credits.txt").is_file();
        // The mod profiles on the card, after the plain game; the one played now.
        for (name, mods) in config::list_profiles() {
            if config::active_profile() == Some(name.as_str()) {
                menu.active_profile = menu.profiles.len();
            }
            menu.profiles.push(nvv_game::mainmenu::ModProfile { name: Some(name), mods });
        }
        // The original game's saves put on the card to import, newest first.
        let mut fos: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(config::IMPORT_DIR)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("fos")))
            .map(|p| (std::fs::metadata(&p).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), p))
            .collect();
        fos.sort_by(|a, b| b.0.cmp(&a.0));
        self.import_files.clear();
        for (_, p) in fos {
            let file = p.file_name().and_then(|f| f.to_str()).unwrap_or("?").to_string();
            match std::fs::read(&p).map_err(|e| e.to_string()).and_then(|b| nvv_fos::header(&b)) {
                Ok(h) => {
                    let name = if h.name.trim().is_empty() { nvv_cooked::game_profile::current().default_player_name().to_string() } else { h.name };
                    menu.imports.push(nvv_game::mainmenu::SaveInfo {
                        row: format!("{name}, {}", h.location),
                        details: vec![format!("{name}, level {}", h.level), h.location, format!("Played {}", h.play_time), file],
                    });
                    self.import_files.push(p);
                }
                Err(e) => crate::warn!("Import: {file} left out ({e})"),
            }
        }
        if !self.import_files.is_empty() {
            crate::info!("Import: {} original saves offered ({})", self.import_files.len(), config::IMPORT_DIR);
        }
        // Started from the LiveArea's Mods button: the list at once (only the first time).
        if crate::sys::take_mods_request() {
            menu.open_mods();
        }
        self.menu = Some(menu);
        if let Some(mut c) = self.menu_credits.take() {
            c.free(&mut self.renderer);
        }
        if let Some(mut old) = self.menu_screen.take() {
            old.free(&mut self.renderer);
        }
        self.menu_screen = Some(nvv_game::mainmenu::MenuArt::load(&mut self.renderer, dir, (crate::now_us() & 0xFFFF_FFFF) as u32));
        match std::fs::read(dir.join("ui").join("menu").join("theme.mp3")) {
            Ok(bytes) => match nvv_audio::Mixer::prepare_stream(bytes.into(), "mp3", 0.0) {
                Ok(p) => self.theme = Some(self.sound.mixer.lock().unwrap_or_else(|p| p.into_inner()).add_prepared(p, nvv_game::mainmenu::THEME_GAIN, true, nvv_audio::Volume::Music)),
                Err(e) => crate::info!("Main menu: theme not played ({e})"),
            },
            Err(e) => crate::info!("Main menu: no theme ({e}); run nvv-loading --menu"),
        }
        crate::info!("Main menu: open ({:.0} ms, theme {})", (crate::now_us() - t) as f32 / 1000.0, self.theme.is_some());
    }

    /// Starts the intro film (`video/intro.mp4` + `intro.ogg`) if it is cooked and was not
    /// shown yet this run.
    fn play_intro(&mut self) {
        let dir = Path::new(config::cooked_dir());
        if self.intro_shown || !crate::intro::Intro::available(dir) {
            return;
        }
        if !config::INTRO_FILM {
            crate::info!("Intro: the film is off (config::INTRO_FILM): AvPlayer never showed a picture on the Vita");
            self.intro_shown = true;
            return;
        }
        if let Some(mut i) = crate::intro::Intro::start(&mut self.renderer, dir) {
            // Its sound starts with its first picture (`intro_frame`).
            i.audio = std::fs::read(dir.join("video").join("intro.ogg")).ok();
            self.intro = Some(i);
            self.intro_shown = true;
        }
    }

    /// First part of a ray that goes below the exterior terrain, or 1 if it stays clear.
    fn terrain_fraction(&self, from: Vec3, to: Vec3, clearance: f32, spacing: f32) -> f32 {
        if self.inside.is_some() {
            return 1.0;
        }
        let samples = ((to - from).length() / spacing).ceil().max(1.0) as u32;
        for i in 1..=samples {
            let point = from.lerp(to, i as f32 / samples as f32);
            if self.scene.height_at(point.x, point.y).is_some_and(|z| point.z < z + clearance) {
                return (i - 1) as f32 / samples as f32;
            }
        }
        1.0
    }

    /// The death camera: out of the head, circling slowly around the falling body and
    /// drawing back, looking down at it (New Vegas's death: third person, slow motion).
    fn death_view(&mut self, eye: Vec3, real_dt: f32) -> (Vec3, Vec3) {
        let focus = self
            .player_body
            .as_mut()
            .and_then(|b| {
                let p = b.set_mut().ragdoll.get(&0)?;
                let n = p.len().max(1) as f32;
                Some(p.iter().fold(Vec3::ZERO, |s, (_, m)| s + m.w_axis.truncate()) / n)
            })
            .unwrap_or(self.body.pos + Vec3::Z * 30.0);
        let t = self.combat.dead_for.unwrap_or(0.0);
        self.death_spin += real_dt * 0.18;
        let a = self.yaw + std::f32::consts::PI + 0.5 + self.death_spin;
        let reach = 110.0 + 90.0 * (t / 2.0).min(1.0);
        let want = focus + Vec3::new(a.cos(), a.sin(), 0.0) * reach + Vec3::Z * (60.0 + 40.0 * (t / 2.0).min(1.0));
        let start = (eye + focus) * 0.5;
        let cam = start.lerp(want, self.camera_clearance(start, want).max(0.3));
        self.camera_boom = 1.0;
        (cam, (focus - cam).normalize_or(Vec3::X))
    }

    fn camera_clearance(&mut self, from: Vec3, to: Vec3) -> f32 {
        let solid = self.collision.clearance_fraction(from, to, 10.0, &self.loose_walls);
        let terrain = self.terrain_fraction(from, to, 12.0, 12.0);
        let clear = solid.min(terrain);
        if clear < 1.0 {
            (clear - 8.0 / from.distance(to).max(8.0)).max(0.0)
        } else {
            1.0
        }
    }

    fn third_person_view(&mut self, eye: Vec3, dir: Vec3, dt: f32) -> (Vec3, Vec3) {
        let pivot = eye - Vec3::Z * 8.0;
        let right = dir.cross(Vec3::Z).normalize_or(Vec3::X);
        let want = pivot - dir * 170.0 + right * 28.0 + Vec3::Z * 12.0;
        let clear = self.camera_clearance(pivot, want);
        // Pull in immediately, ease back out after passing a corner.
        self.camera_boom = (self.camera_boom + (clear - self.camera_boom) * (1.0 - (-9.0 * dt).exp())).min(clear);
        let cam = pivot.lerp(want, self.camera_boom);
        // Converge on the gameplay sight line so the reticle follows nearby geometry.
        let end = self.eye + dir * 960.0;
        let clear = self.collision.clearance_fraction(self.eye, end, 0.0, &self.loose_walls)
            .min(self.terrain_fraction(self.eye, end, 0.0, 48.0));
        let reach = 960.0 * clear;
        let actor = self.actors.as_ref().and_then(|actors| actors.borrow().hit_in(
            self.nearby.actors.iter().copied(), self.here(), self.eye, dir, reach,
        ));
        let point = self.eye + dir * actor.map_or(reach, |(_, t)| t).max(32.0);
        (cam, (point - cam).normalize_or(dir))
    }

    /// The player's body in the third-person view.
    fn draw_body(&mut self, viewproj: &Mat4, cam: Vec3, light: &nvv_render::Lighting, dt: f32) {
        let third = self.third_person && self.vats.mode == nvv_game::vats::Mode::Off;
        // Dead: the body lies as its ragdoll has it, seen by the death camera.
        if self.combat.dead_for.is_some() {
            if self.player_rag && self.walking {
                if let Some(b) = self.player_body.as_mut() {
                    let planes = nvv_render::cooked::frustum_planes(viewproj);
                    b.draw(&mut self.renderer, viewproj, &planes, cam, light);
                    self.renderer.end();
                }
            }
            return;
        }
        if !(third || self.cine) || !self.walking {
            return;
        }
        let seated = self.seated.is_some() && self.seat_view.is_some();
        let Some(b) = self.player_body.as_mut() else { return };
        use nvv_render::thirdperson::{Arms, Attack, Legs};
        if seated {
            b.update(self.seat_feet, self.seat_yaw, Legs::Furniture, Arms::None, dt);
            let planes = nvv_render::cooked::frustum_planes(viewproj);
            b.draw(&mut self.renderer, viewproj, &planes, cam, light);
            self.renderer.end();
            return;
        }
        use nvv_game::weapon::HandsPose;
        use nvv_render::firstperson::Pose;
        let arms = if self.body.swimming || !self.gun.shown() {
            Arms::None
        } else if let Some(animation) = &self.vats_throw {
            Arms::Throw(animation.elapsed, animation.attack.is_some())
        } else if let Some((pose, t)) = self.swing {
            let attack = match pose { Pose::AttackLeft => Attack::Left, Pose::AttackPower => Attack::Power, _ => Attack::Standard };
            if self.vats.mode == nvv_game::vats::Mode::Firing && self.body.on_ground {
                Arms::Melee(attack, t)
            } else {
                Arms::Attack(attack, t)
            }
        } else {
            match self.gun.hands(b.attack_duration()) {
                HandsPose::Held => Arms::Aim(self.pitch),
                HandsPose::Equipping(t) => Arms::Equip(t / self.gun.clips.equip.max(0.001), self.gun.in_hand()),
                HandsPose::Unequipping(t) => Arms::Holster(t / self.gun.clips.unequip.max(0.001), self.gun.in_hand()),
                HandsPose::Shot(t) => Arms::Attack(Attack::Standard, t),
                HandsPose::ReloadOpen(k) => Arms::ReloadOpen(k),
                HandsPose::Reloading(k) => Arms::Reload(k),
            }
        };
        b.update(self.body.pos + self.body.draw_offset(), self.yaw, self.body_legs, arms, dt);
        let planes = nvv_render::cooked::frustum_planes(viewproj);
        b.draw(&mut self.renderer, viewproj, &planes, cam, light);
        self.renderer.end();
    }

    fn waiting_for_saved_game(&self) -> bool {
        self.game_choice == Some(true)
            && matches!(self.game, crate::gamelayer::GameLayer::Loading { .. } | crate::gamelayer::GameLayer::Ready(..))
    }

    fn step_breath(&mut self, under: bool, dt: f32) {
        use fnv_game::breath::{Breath, BreathRules, DROWN_SHARE};
        use fnv_sim::FormId;
        if !under && !self.breath.under {
            return;
        }
        let player = FormId::PLAYER_REF;
        let (rules, protected) = self.game.game_mut().map_or_else(
            || (BreathRules { seconds: 10.0, damage: DROWN_SHARE * self.combat.max_health, recover: f32::INFINITY }, false),
            |g| (g.breath_rules(player), under && g.breathes_water(player)),
        );
        if under && !self.breath.under {
            self.breath = Breath::full(&rules);
            crate::info!("Swimming: submerged ({:.1}s breath, water breathing {protected})", rules.seconds);
        } else if !under {
            crate::info!("Swimming: surfaced");
        }
        let had_breath = self.breath.left > 0.0;
        let damage = self.breath.step(&rules, under, protected, dt);
        if damage > 0.0 {
            if had_breath {
                crate::info!("Swimming: out of breath");
            }
            self.drowning_damage += damage;
        }
        if self.drowning_damage > 0.0 && (!under || protected || self.drowning_damage >= rules.damage * 0.25) {
            let damage = std::mem::take(&mut self.drowning_damage);
            if let Some(g) = self.game.game_mut() {
                g.hit_without_lines(player, f64::from(damage), Default::default());
            } else {
                self.combat.health = (self.combat.health - damage).max(0.0);
                if self.combat.health == 0.0 {
                    self.combat.dead_for = Some(0.0);
                }
            }
        }
    }

    /// Active scope overlay when aiming down a scoped weapon in first-person (`Some(night_vision)`).
    fn active_scope(&self) -> Option<bool> {
        if !self.walking
            || self.third_person
            || self.pipboy.open
            || self.vats.mode != nvv_game::vats::Mode::Off
            || self.cine
            || self.aim <= 0.82
            || !self.gun.shown()
            || !self.gun.in_hand()
            || self.gun.changing()
            || self.gun.reloading()
            || self.gun.def.melee.is_some()
        {
            return None;
        }
        if self.game.running() && crate::gamecombat::data().is_some() {
            let (scoped, nv) = self.game.is_scoped_weapon(self.gun.def.id);
            return scoped.then_some(nv);
        }
        (self.gun.def.sight_fov > 0.0 && self.gun.def.sight_fov < 30.0).then_some(false)
    }

    /// Re-syncs `self.gun` from `CombatData` and `GameLayer` whenever the weapon, attached mods, or readiness change.
    fn sync_gun_if_needed(&mut self) {
        let id = self.gun.def.id;
        let mods = self.game.weapon_mods_on(id);
        let key = (id, mods, self.game.running(), crate::gamecombat::data().is_some());
        if self.gun_synced_for == Some(key) {
            return;
        }
        self.gun_synced_for = Some(key);
        self.sync_gun_stats();
    }

    /// Applies modded `WeaponStats`, trigger mode, `ammo_use`, `regen_rate`, speed perks, and condition to `self.gun`.
    fn sync_gun_stats(&mut self) {
        let id = self.gun.def.id;
        if let Some(w) = self.game.modded_weapon_stats(id) {
            if self.gun.def.melee.is_none() && id != nvv_game::weapon::FISTS_ID {
                let clip = w.clip_size.max(1);
                if clip != self.gun.def.clip {
                    self.gun.def.clip = clip;
                    if self.gun.mag > clip {
                        self.gun.reserve += self.gun.mag - clip;
                        self.gun.mag = clip;
                    }
                }
                self.gun.def.damage = w.base_damage.max(0) as f32;
                if w.sight_fov > 0.0 {
                    self.gun.def.sight_fov = w.sight_fov;
                }
                if w.automatic && w.fire_rate > 0.0 {
                    self.gun.def.delay = (1.0 / w.fire_rate).max(0.025);
                } else if w.attack_shots_per_sec > 0.0 {
                    self.gun.def.delay = (1.0 / w.attack_shots_per_sec).max(0.025);
                }
            }
            self.gun.automatic = w.automatic;
            self.gun.ammo_use = w.ammo_use;
            self.gun.free_fourth_shot = w.free_fourth_shot;
            self.gun.regen_rate = w.regen_rate.max(0.0);
            self.gun.jam_time = w.jam_time.max(0.0);
            self.gun.silenced = self.game.silence_mod_on(id);
            if self.gun.spin_up == 0.0 && w.automatic && w.attack_anim.as_deref() == Some("AttackSpin") {
                self.gun.spin_up = 0.4;
            }
        }
        if self.game.running() {
            self.gun.reload_rate = self.game.player_reload_rate(id);
            self.gun.attack_rate = self.game.player_attack_rate(id);
            if let Some(cond) = self.game.player_weapon_condition(id) {
                self.gun.condition = cond;
                self.gun.broken = cond <= 0.0001;
                self.hud_condition = Some(cond);
            } else {
                self.gun.condition = 1.0;
                self.gun.broken = false;
            }
        }
    }

    /// Effects of a round leaving the weapon, whether fired normally or through V.A.T.S.
    /// Returns true when that round broke the weapon.
    fn player_shot_effects(&mut self, spent_ammo: bool) -> bool {
        let id = self.gun.def.id;
        self.flash_left = self.gun.def.muzzle.as_ref().map_or(0.0, |m| m.1.max(0.034));
        let mods = self.game.weapon_mods_on(id);
        self.shot_noise = self.shot_noise.max(self.game.shot_sound(id, mods));
        let loaded = self.ammo_pool().first().copied();
        let roll = self.roll();
        let Some((condition, broke)) = self.game.player_fired(id, loaded, spent_ammo, roll) else { return false };
        self.gun.condition = condition;
        self.hud_condition = Some(condition);
        if broke {
            crate::info!("Weapon broke: {}", self.gun.def.name);
            self.toast = Some((format!("{} is broken", self.gun.def.name), 3.0));
            self.gun.broken = true;
            if self.game.is_equipped(id) {
                let _ = self.game.use_item(id);
            }
            if !self.gun.def.thrown && id != nvv_game::weapon::FISTS_ID {
                self.equip_now(nvv_game::weapon::FISTS_ID);
            }
        } else if condition < 0.25 && self.weapon_warned != Some(id) {
            self.weapon_warned = Some(id);
            self.toast = Some((format!("{} is almost broken", self.gun.def.name), 2.5));
        }
        broke
    }

    /// One frame of a melee weapon's swings (NVForever `fnv_combat::melee`): R starts a
    /// swing, held [`CombatTuning::power_hold`] a power attack; the clip plays on the arms
    /// and at its `Hit` key the strike goes along the view within the weapon's reach
    /// (× fCombatDistance, from the eye with a margin for the eye's place). Returns the
    /// strike's damage (the cooked weapon's, the game's formula decides with its rules).
    fn melee_frame(&mut self, reach: f32, armed: bool, dt: f32) -> Option<f32> {
        use fnv_combat::melee::{MeleeEvent, MeleeInput};
        let data = crate::gamecombat::data()?;
        let vats_swing = std::mem::take(&mut self.vats_swing);
        if !armed || !self.gun.ready() {
            self.melee.reset();
            self.swing = None;
            if self.vats_strike.take().is_some() {
                self.vats.refund_shot();
            }
            return None;
        }
        let rolls = [self.roll(), self.roll()];
        let (forward, right) = self.stick_move;
        // V.A.T.S. asks for its swings itself; holding L raises a block that suppresses swings.
        let blocking = self.block > 0.45 && !vats_swing;
        // Unarmed: a power attack may be a special move; a blow begun just after the block
        // stopped one is Scribe Counter, a standing power attack at once (NVForever
        // perk-entry-points.md §11.2).
        let unarmed = self.game.is_unarmed(self.gun.def.id);
        let counter = unarmed
            && !vats_swing
            && self.trigger_held
            && self.melee.swing.is_none()
            && self.seconds - self.blocked_at <= crate::gamecombat::COUNTER_WINDOW
            && self.game.scribe_counter().is_some();
        let (forward, right) = if counter { (0.0, 0.0) } else { (forward, right) };
        // The weapon's power attack override (WEAP DNAM) plays for the standing one.
        let power_override = data.forms.weapons.get(&fnv_sim::FormId(self.gun.def.id)).and_then(|w| w.power_attack_override.as_deref());
        let input = MeleeInput { trigger: self.trigger_held || vats_swing, dt, forward, right, first: "attackright", rolls, power_override, blocking, instant_power: counter };
        let provisional = self.swing_timing("attack");
        let mut strike = None;
        for e in self.melee.tick(input, &data.tuning, provisional) {
            match e {
                MeleeEvent::Started { stem, power, chained } => {
                    let kind = if power.is_some() { "attackpower" } else if stem.contains("left") { "attackleft" } else { "attack" };
                    let timing = self.swing_timing(kind);
                    self.melee.set_timing(&stem, timing);
                    self.special_move = match power.filter(|_| unarmed && !vats_swing) {
                        Some(_) if counter => self.game.scribe_counter(),
                        Some(dir) => self.game.special_move(dir),
                        None => None,
                    };
                    if let Some(mv) = self.special_move {
                        crate::info!("combat: {} ({}, unarmed)", mv.name, if counter { "the blow after the block".to_string() } else { format!("{power:?} power attack") });
                    }
                    self.swing = Some((swing_pose(kind), 0.0));
                    if self.gun.def.sounds.contains_key("fire") {
                        self.sound.gun_with_silence(&self.gun.def, &nvv_game::weapon::GunEvent::Shot, false);
                    }
                    crate::info!("Melee: {} {stem}{}{} (strikes at {:.2} s of {:.2})", self.gun.def.name, if chained { ", chained" } else { "" }, power.map_or(String::new(), |p| format!(", power {p:?}")), timing.hit, timing.len);
                }
                MeleeEvent::Strike { power } => strike = Some(power.map_or(1.0, |p| p.damage(&data.rules))),
                MeleeEvent::Ended => self.swing = None,
            }
        }
        if let Some((_, t)) = self.swing.as_mut() {
            *t += dt;
        }
        let scale = strike?;
        self.strike_scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
        if self.vats.mode == nvv_game::vats::Mode::Firing {
            if let Some((k, mark)) = self.vats_strike.take() {
                self.vats_melee_hit(k, mark);
            }
            return None;
        }
        let range = reach * data.rules.combat_distance + MELEE_EYE_MARGIN;
        self.combat.shot_range = Some(range);
        self.combat.pellets.clear();
        // The game's side of the blow: OnFire scripts and the weapon's wear.
        if self.game.player_fired(self.gun.def.id, None, false, 1.0).is_some_and(|(c, broke)| {
            self.gun.condition = c;
            self.hud_condition = Some(c);
            broke
        }) && self.gun.def.id != nvv_game::weapon::FISTS_ID {
            crate::info!("Weapon broke: {}", self.gun.def.name);
            self.toast = Some((format!("{} is broken", self.gun.def.name), 3.0));
            self.equip_now(nvv_game::weapon::FISTS_ID);
        }
        crate::info!("Melee: strike within {range:.0} units (damage x{:.2})", self.strike_scale);
        Some(self.gun.def.damage)
    }

    /// A swing clip's timing (`fp_<kind>` on the arms; its cooked `Hit` and `a:` keys).
    fn swing_timing(&self, kind: &str) -> fnv_combat::melee::SwingTiming {
        use fnv_combat::melee::{NextAttack, SwingTiming};
        let clips = &self.gun.def.clips;
        let len = self.hands.as_ref().map(|h| h.length(swing_pose(kind)));
        let hit = clips.get(&format!("fp_{kind}_hit")).and_then(|v| v.parse::<f32>().ok());
        let chain = clips.get(&format!("fp_{kind}_chain")).and_then(|v| {
            let mut f = v.split_whitespace();
            let t = f.next()?.parse::<f32>().ok()?;
            let next = f.next().filter(|n| *n != "-").unwrap_or("");
            Some((t, NextAttack::parse(next)?))
        });
        SwingTiming::of(len, hit, chain, 1.0, 0.6)
    }

    /// Why the Sleep / Wait menu cannot open now (the game's own refusal texts,
    /// wait-menu.md §9): enemies near (an actor hostile to the player within 2,000 units
    /// outside or 1,000 inside, or a fight going on [hypothesis: the distances]), or
    /// someone else's bed.
    fn wait_refusal(&mut self, sleep: bool, bed: Option<u32>) -> Option<String> {
        let text = |w: &Self, k: &str| w.ui.as_ref().map_or_else(|| k.to_string(), |u| u.string(k).to_string());
        let place = self.here();
        let reach = if self.inside.is_some() { 1000.0 } else { 2000.0 };
        let near: Vec<u32> = self.actors.as_ref().map_or_else(Vec::new, |a| {
            let a = a.borrow();
            (0..a.placed.len()).filter(|&i| a.placed[i].place == place && !a.states[i].dead && a.states[i].pos.distance(self.body.pos) < reach).map(|i| a.placed[i].form_id).collect()
        });
        let hostile = self.game.hostile_among(&near);
        if self.combat.engaged > 0 || hostile.is_some() {
            crate::info!("Wait menu refused: {}", hostile.unwrap_or_else(|| "a fight goes on".into()));
            return Some(text(self, if sleep { "sNoSleepHostileActorsNear" } else { "sNoWaitHostilActorsNear" }));
        }
        if let Some(owner) = bed.filter(|_| sleep).and_then(|b| self.game.bed_owner(b)) {
            crate::info!("Sleep refused: the bed is {owner}'s");
            return Some(text(self, "sNoSleepInOwnedBed"));
        }
        None
    }

    /// Opens the Sleep (`sleep`, in bed `bed`) or Wait menu, unless the game refuses
    /// (`check`); not while the Pip-Boy group of controls is off.
    fn open_wait(&mut self, sleep: bool, bed: Option<u32>, check: bool) {
        if self.wait.is_some() || (check && self.controls_off[1]) {
            return;
        }
        if check {
            if let Some(why) = self.wait_refusal(sleep, bed) {
                self.toast = Some((why, 3.0));
                return;
            }
        }
        self.game.wait_menu(true);
        self.wait = Some(WaitMenu { sleep, bed, hours: 1, passed: 0, passing: None, ends_at: 0.0 });
        crate::info!("{} menu open{}", if sleep { "Sleep" } else { "Wait" }, bed.map_or(String::new(), |b| format!(" (bed {b:08X})")));
    }

    /// Closes the menu: the hours passed stay passed.
    fn close_wait(&mut self, why: &str) {
        let Some(w) = self.wait.take() else { return };
        self.game.rest_end();
        self.game.wait_menu(false);
        let save = if w.sleep { self.settings.save_on_rest } else { self.settings.save_on_wait };
        if w.passed > 0 && save {
            self.save_timer = self.save_timer.min(1.0);
        }
        let bed = w.bed.map_or(String::new(), |b| format!(" in bed {b:08X}"));
        crate::info!("{}{bed}: {} of {} hour(s) passed; closed ({why})", if w.sleep { "Sleep" } else { "Wait" }, w.passed, w.hours);
    }

    /// The Sleep / Wait menu's frame: scripts' requests, the menu asked from the pause
    /// menu, the slider (LEFT/RIGHT an hour, L/R six), CROSS to start, CIRCLE to cancel or
    /// stop; an hour every [`HOUR_SECONDS`] of real time once started. Takes every button
    /// while it is open.
    fn wait_frame(&mut self, pressed: u32, touch: Option<(f32, f32)>, dt: f32) -> u32 {
        use fnv_game::rest::RestRequest;
        for r in self.game.take_rest_requests() {
            crate::info!("Wait menu: a script asks {r:?}");
            match r {
                RestRequest::Menu { sleep, check } => self.open_wait(sleep, None, check),
                RestRequest::Sleep { hours } => {
                    self.open_wait(true, None, false);
                    let now = self.hour;
                    if let Some(w) = self.wait.as_mut().filter(|w| w.passing.is_none()) {
                        w.hours = hours.clamp(1, 24);
                        w.passing = Some(0.0);
                        w.ends_at = (now + w.hours as f32).rem_euclid(24.0);
                        self.game.rest_begin(true, w.hours);
                    }
                }
                RestRequest::Wake => {
                    if self.wait.as_ref().is_some_and(|w| w.passing.is_some()) {
                        self.close_wait("WakeUpPC");
                    }
                }
            }
        }
        if std::mem::take(&mut self.wait_asked) {
            // Lying on a bed, the Wait menu is a Sleep menu.
            let bed = self.seated.map(|(k, _)| self.seats[k].0).filter(|r| self.seat_beds.contains(r));
            self.open_wait(bed.is_some(), bed, true);
        }
        // The sleep's fade: to black over a second while its hours pass, back after.
        let dark = self.wait.as_ref().is_some_and(|w| w.sleep && w.passing.is_some());
        self.sleep_fade = if dark { (self.sleep_fade + dt).min(1.0) } else { (self.sleep_fade - dt).max(0.0) };
        let Some(mut w) = self.wait.take() else { return pressed };
        let u = nvv_game::mainmenu::UNIT;
        let (bw, bh) = (860.0 * u, 400.0 * u);
        let (x0, y0) = ((960.0 - bw) * 0.5, (544.0 - bh) * 0.5);
        let in_cancel = touch.is_some_and(|(tx, ty)| (x0 + bw * 0.5..=x0 + bw).contains(&tx) && (y0 + bh - 82.0 * u..=y0 + bh - 20.0 * u).contains(&ty));
        match w.passing {
            Some(t) => {
                if pressed & SCE_CTRL_CIRCLE != 0 || in_cancel {
                    self.wait = Some(w);
                    self.close_wait("cancelled");
                    return 0;
                }
                let mut t = t + dt;
                while t >= HOUR_SECONDS && w.passed < w.hours {
                    t -= HOUR_SECONDS;
                    match self.game.pass_hour() {
                        Some(c) => {
                            w.passed += 1;
                            crate::info!("{}: hour {} of {} passed (GameHour {:.2}, GameDaysPassed {:.2})", if w.sleep { "sleep" } else { "wait" }, w.passed, w.hours, c[3], c[4]);
                        }
                        None => {
                            // No game: New Vitas's own clock moves on.
                            self.hour = (self.hour + 1.0).rem_euclid(24.0);
                            w.passed += 1;
                        }
                    }
                }
                w.passing = Some(t);
                let done = w.passed >= w.hours;
                self.wait = Some(w);
                if done {
                    self.close_wait("all hours passed");
                }
            }
            None => {
                if pressed & SCE_CTRL_CIRCLE != 0 || in_cancel {
                    self.wait = Some(w);
                    self.close_wait("cancelled");
                    return 0;
                }
                let step = |p: u32, b: u32| if pressed & b != 0 { p } else { 0 };
                let up = step(1, SCE_CTRL_RIGHT) + step(6, SCE_CTRL_RTRIGGER);
                let down = step(1, SCE_CTRL_LEFT) + step(6, SCE_CTRL_LTRIGGER);
                w.hours = (w.hours + up).saturating_sub(down).clamp(1, 24);
                let mut touch_accept = false;
                if let Some((tx, ty)) = touch {
                    let (sw, sh) = (688.0 * u, 86.0 * u);
                    let (sx, sy) = ((960.0 - sw) * 0.5, y0 + 150.0 * u);
                    if (sx..=sx + sw).contains(&tx) && (sy..=sy + sh).contains(&ty) {
                        let frac = ((tx - sx) / sw - 0.068) / (0.926 - 0.068);
                        w.hours = (1.0 + frac.clamp(0.0, 1.0) * 23.0).round() as u32;
                        self.sound.player("menu_focus", 1, 0.4);
                    } else if (x0 + bw * 0.5..=x0 + bw).contains(&tx) && (y0 + bh - 130.0 * u..y0 + bh - 82.0 * u).contains(&ty) {
                        touch_accept = true;
                    }
                }
                if pressed & SCE_CTRL_CROSS != 0 || touch_accept {
                    w.passing = Some(0.0);
                    w.ends_at = (self.hour + w.hours as f32).rem_euclid(24.0);
                    self.game.rest_begin(w.sleep, w.hours);
                    crate::info!("{}: {} hour(s) accepted", if w.sleep { "Sleep" } else { "Wait" }, w.hours);
                }
                self.wait = Some(w);
            }
        }
        0
    }

    /// The loose object the crosshair is on within reach and in sight (an item: CROSS
    /// takes it).
    fn find_loose(&mut self) {
        let dir = Vec3::new(self.yaw.cos() * self.pitch.cos(), self.yaw.sin() * self.pitch.cos(), self.pitch.sin());
        let eye = self.eye;
        let hit = if self.walking && self.holding.is_none() { self.loose.pick(&self.loose_near, eye, dir, nvv_game::loose::REACH, |o| o.item || o.holdable) } else { None };
        let item = hit.filter(|h| h.1 < 3.0 || self.collision.segment_clear(eye, eye + dir * (h.1 - 2.0))).map(|h| h.0);
        if item != self.item {
            if let Some(k) = item {
                let o = &self.loose.objs[k];
                let name = self.loose.name(k);
                crate::info!("In reach: {} ({:08X}; {})", if name == "-" { "an object" } else { name }, o.form_id, if o.item { "CROSS takes it" } else { "a finger holds it" });
            }
            self.item = item;
        }
    }

    /// CROSS on a loose item: NVForever takes it into the player's inventory (its OnAdd,
    /// the owner's say over it); gone from the world when it went.
    fn take_loose(&mut self, k: usize) {
        let fid = self.loose.objs[k].form_id;
        let name = self.loose.name(k).to_string();
        if !self.game.running() {
            crate::info!("Take {name} ({fid:08X}): the game layer is not running");
            return;
        }
        match self.game.activate_ref(fid) {
            Ok(v) => {
                let gone = !self.game.ref_enabled(fid);
                crate::info!("Take {name} ({fid:08X}): {v}{}", if gone { "; gone from the world" } else { "; still there" });
                if gone {
                    self.loose.objs[k].taken = true;
                    self.loose_phys.remove(fid);
                    self.item = None;
                    self.loose_check = 0.0;
                    // A weapon taken joins the carried ones at once; carry weight refreshes immediately.
                    self.carried_check = 0.0;
                    self.mobility_in = 0.0;
                }
            }
            Err(e) => crate::info!("Take {name} ({fid:08X}) refused: {e}"),
        }
    }

    /// The ground loose objects fall on around `c`: the collision within `r`, and outside
    /// a grid of the land's heights.
    fn ground_around(&mut self, c: Vec3, r: Vec3) -> Vec<[Vec3; 3]> {
        let mut ground = self.collision.triangles_in(c - r, c + r);
        if self.inside.is_none() {
            const N: i32 = 8;
            const STEP: f32 = 110.0;
            for gx in -N / 2..N / 2 {
                for gy in -N / 2..N / 2 {
                    let (x0, y0) = (c.x + gx as f32 * STEP, c.y + gy as f32 * STEP);
                    let (x1, y1) = (x0 + STEP, y0 + STEP);
                    let h = |x: f32, y: f32| self.scene.height_at(x, y);
                    if let (Some(a), Some(b), Some(cc), Some(d)) = (h(x0, y0), h(x1, y0), h(x1, y1), h(x0, y1)) {
                        let (pa, pb, pc, pd) = (Vec3::new(x0, y0, a), Vec3::new(x1, y0, b), Vec3::new(x1, y1, cc), Vec3::new(x0, y1, d));
                        ground.push([pa, pb, pc]);
                        ground.push([pa, pc, pd]);
                    }
                }
            }
        }
        ground
    }

    /// The loose objects near the player now: those NVForever has not taken or disabled,
    /// where it keeps them (a save, a script's move), and the draw list.
    fn loose_refresh(&mut self, place: Place, logged: bool) {
        let mut near = std::mem::take(&mut self.loose_near);
        self.loose.near(place, self.eye, nvv_render::actors::LOOSE_DISTANCE + 400.0, &mut near);
        let running = self.game.running();
        let total = near.len();
        near.retain(|&k| {
            let o = &self.loose.objs[k];
            let known = if running { self.game.ref_shown(o.form_id) } else { None };
            known.unwrap_or(!o.disabled) && !o.taken
        });
        // Those in motion stay, wherever they are.
        for id in self.loose_phys.ids() {
            if let Some(k) = self.loose_index(id, &near).or_else(|| self.loose.objs.iter().position(|o| o.form_id == id)) {
                if !near.contains(&k) {
                    near.push(k);
                }
            }
        }
        if running {
            for &k in &near {
                let fid = self.loose.objs[k].form_id;
                if self.loose_phys.has(fid) {
                    continue;
                }
                if let Some((pos, rot)) = self.game.ref_pose(fid) {
                    let o = &mut self.loose.objs[k];
                    let p = Vec3::from(pos);
                    if p.is_finite() && rot.iter().all(|v| v.is_finite()) && (p.distance(o.pos) > 0.5 || (o.angles().iter().zip(&rot).any(|(a, b)| (a - b).abs() > 1e-3))) {
                        o.pos = p;
                        o.rot = glam::Quat::from_mat3(&nvv_game::loose::rotation(rot)).normalize();
                    }
                }
            }
        }
        if logged {
            crate::info!("Loose objects here: {} near ({} gone or disabled by the game)", near.len(), total.saturating_sub(near.len()));
        }
        self.loose_near = near;
        if let Some(a) = &self.actors {
            let mut a = a.borrow_mut();
            a.loose = self
                .loose_near
                .iter()
                .map(|&k| {
                    let o = &self.loose.objs[k];
                    nvv_render::actors::SwapObject { place: o.place, world: self.loose_phys.pose(o.form_id).unwrap_or_else(|| o.pose()), model: self.loose.model(k).to_string(), texture: None, shown: true }
                })
                .chain(self.prop_objects.iter().cloned())
                .collect();
        }
    }

    /// Index of the loose object with reference `id` among `among`.
    fn loose_index(&self, id: u32, among: &[usize]) -> Option<usize> {
        among.iter().copied().find(|&k| self.loose.objs[k].form_id == id)
    }

    /// One frame of the loose objects: the near list (once a second, at once in a new
    /// place), a finger's grab (`live`: play goes on), the hold following the finger, R
    /// (`fire`) throwing, the physics and the draw list. Returns whether R belongs to the
    /// hold (nothing fires).
    fn loose_frame(&mut self, dir: Vec3, dt: f32, live: bool, fire: bool) -> bool {
        use nvv_game::loose::{in_play_area, screen_ray};
        // The list from its worker, once read.
        if let Some(rx) = self.loose_rx.as_ref() {
            match rx.try_recv() {
                Ok(set) => {
                    self.loose = set;
                    // An object that moves in place is drawn as one (`crate::gameobjects`),
                    // not as a loose object too.
                    let mut dropped = 0;
                    for o in self.loose.objs.iter_mut().filter(|o| self.objects.has(o.form_id)) {
                        o.taken = true;
                        o.disabled = true;
                        dropped += 1;
                    }
                    if dropped > 0 {
                        crate::info!("Loose objects drawn as objects that move instead: {dropped}");
                    }
                    self.loose_rx = None;
                    self.loose_place = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => return false,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.loose_rx = None,
            }
        }
        let place = self.here();
        if self.loose_place != Some(place) {
            // A new place: what moved comes to rest where it is.
            for id in self.loose_phys.ids() {
                self.loose_rest(id);
            }
            if self.holding.take().is_some() {
                self.game.set_player_grab(None);
            }
            self.loose_place = Some(place);
            self.loose_check = 0.0;
            self.item = None;
            self.loose_refresh(place, true);
            self.loose_check = 1.0;
        }
        // A script moved an object (Dead Money's snow globes, a SetPos): seen within a
        // tenth of a second rather than the next second's look.
        if self.game.objects_placed_by_script() {
            self.loose_check = self.loose_check.min(0.1);
        }
        self.loose_check -= dt.max(0.0);
        if self.loose_check <= 0.0 {
            self.loose_check = 1.0;
            self.loose_refresh(place, false);
        }
        let finger = self.touch_held;
        let fresh = finger.is_some() && self.loose_finger.is_none();
        self.loose_finger = finger;
        let mut busy = false;
        // A corpse dragged: the finger holds it ahead, lets go, or throws it with a shot.
        if let Some((_, dist)) = self.holding_body {
            busy = true;
            match finger {
                None => self.ragdoll_release(None),
                Some(_) if fire => self.ragdoll_release(Some(dir)),
                Some((x, y)) => {
                    if let Some((o, d)) = screen_ray(&self.last_viewproj, x, y, 960.0, 544.0) {
                        self.rag_target = Some(o + d * dist);
                    }
                }
            }
        }
        if !live {
            self.loose_release(None, "dropped (play stopped)");
            self.ragdoll_release(None);
        } else if let (true, Some((x, y)), true) = (fresh, finger, self.holding.is_none() && self.holding_body.is_none()) {
            if in_play_area(x, y) {
                self.loose_grab_at(x, y, dir);
            }
        }
        if let Some((k, dist)) = self.holding.as_ref().map(|h| (h.k, h.dist)) {
            busy = true;
            match finger {
                None => self.loose_release(None, "let go"),
                Some(_) if fire => self.loose_release(Some(dir), "thrown"),
                Some((x, y)) => {
                    if let Some((o, d)) = screen_ray(&self.last_viewproj, x, y, 960.0, 544.0) {
                        self.loose_phys.set_target(o + d * dist);
                    }
                }
            }
            let _ = k;
        }
        if !self.loose_phys.is_empty() {
            // The ground around each of those in motion (gathered again once one wanders
            // off it). Around their average only, one far from the others had none and fell
            // through the land (device log 2026-12-02: 9,684 units down).
            let poses: Vec<Vec3> = self.loose_phys.ids().iter().filter_map(|id| self.loose_phys.pose(*id)).map(|m| m.w_axis.truncate()).collect();
            if poses.iter().any(|p| !self.loose_phys.ground_near(*p, 250.0)) {
                let mut centres: Vec<Vec3> = Vec::new();
                for p in poses {
                    if !centres.iter().any(|c| c.distance(p) < 300.0) {
                        centres.push(p);
                    }
                }
                let mut tris = Vec::new();
                for c in &centres {
                    tris.extend(self.ground_around(*c, Vec3::new(450.0, 450.0, 350.0)));
                }
                self.loose_phys.set_ground_around(&tris, centres);
            }
            self.loose_neighbours();
            let (rested, dropped) = self.loose_phys.step(dt);
            if dropped.is_some() {
                if let Some(h) = self.holding.take() {
                    let (released, _) = self.game.set_player_grab(None);
                    crate::info!("Grab: {} caught on something, dropped{}", self.loose.name(h.k), if released { "; its OnRelease ran" } else { "" });
                }
            }
            for id in rested {
                self.loose_rest(id);
            }
            // The moving ones drawn where they are.
            if let Some(a) = &self.actors {
                let mut a = a.borrow_mut();
                for id in self.loose_phys.ids() {
                    if let (Some(slot), Some(m)) = (self.loose_near.iter().position(|&k| self.loose.objs[k].form_id == id), self.loose_phys.pose(id)) {
                        if let Some(o) = a.loose.get_mut(slot) {
                            o.world = m;
                        }
                    }
                }
            }
        }
        busy
    }

    /// The objects lying near those in motion meet them: a light one within reach of one in
    /// motion is woken (it is knocked along); the heavy ones and those the game shows and
    /// hides are boxes that stand fast, so a thrown or pushed thing bounces off a barrel or a
    /// crate and does not go through it.
    fn loose_neighbours(&mut self) {
        use nvv_ragdoll::loose::{Static, MAX_MOVING};
        /// Objects up to this heavy are knocked along, kg [design: barrels 45-50 kg].
        const KNOCK_MAX: f32 = 200.0;
        /// Within this much of touching a neighbour counts, game units [design].
        const WAKE_GAP: f32 = 12.0;
        /// Boxes of neighbours are kept this far from the moving ones, game units [design].
        const STATIC_GAP: f32 = 220.0;
        let near = self.loose_near.clone();
        let mut moving: Vec<(Vec3, f32)> = Vec::new();
        for &k in &near {
            let o = &self.loose.objs[k];
            if let Some(m) = self.loose_phys.pose(o.form_id) {
                moving.push((m.w_axis.truncate(), o.radius()));
            }
        }
        if moving.is_empty() {
            self.loose_phys.set_statics(&[]);
            return;
        }
        let held = self.holding.as_ref().map(|h| h.k);
        let mut statics: Vec<Static> = Vec::new();
        let mut wake: Vec<usize> = Vec::new();
        for &k in &near {
            let o = &self.loose.objs[k];
            if o.taken || o.disabled || self.loose_phys.has(o.form_id) || Some(k) == held {
                continue;
            }
            let gap = moving.iter().map(|(p, r)| o.pos.distance(*p) - o.radius() - *r).fold(f32::MAX, f32::min);
            if gap > STATIC_GAP {
                continue;
            }
            if gap < WAKE_GAP && !o.fixed && o.mass <= KNOCK_MAX && (o.holdable || o.item) {
                wake.push(k);
            } else {
                statics.push(Static { id: o.form_id, pose: o.pose(), centre: Vec3::from(o.centre), half: Vec3::from(o.half) });
            }
        }
        for k in wake {
            if self.loose_phys.ids().len() >= MAX_MOVING {
                // No room: it stands fast.
                let o = &self.loose.objs[k];
                statics.push(Static { id: o.form_id, pose: o.pose(), centre: Vec3::from(o.centre), half: Vec3::from(o.half) });
                continue;
            }
            let o = self.loose.objs[k].clone();
            if self.loose_phys.wake(o.form_id, o.pose(), Vec3::from(o.centre), Vec3::from(o.half), o.mass) {
                if self.loose_pushed.insert(o.form_id) {
                    crate::info!("Loose: {} knocked by another ({:.0} kg)", self.loose.name(k), o.mass);
                }
            }
        }
        self.loose_phys.set_statics(&statics);
    }

    /// A finger came down at (`x`, `y`): the loose object under it that can be held, in
    /// reach and in sight, is held by the point it touched (near the screen's centre, the
    /// crosshair's).
    fn loose_grab_at(&mut self, x: f32, y: f32, dir: Vec3) {
        use nvv_game::loose::{screen_ray, MAX_WEIGHT, MIN_HOLD, REACH, WALK_WEIGHT};
        let centre = (x - 480.0).hypot(y - 272.0) < 80.0;
        let ray = if centre { Some((self.eye, dir)) } else { screen_ray(&self.last_viewproj, x, y, 960.0, 544.0) };
        let Some((o, d)) = ray else { return };
        // Reach from the player's eye (the third-person camera stands behind it).
        let max = REACH + (o - self.eye).length();
        let Some((k, t, at)) = self.loose.pick(&self.loose_near, o, d, max, |l| l.holdable) else {
            // No object: a corpse lying there is dragged by its body.
            if self.ragdoll_grab_at(o, d, max) {
                if centre {
                    self.loose_finger = Some((480.0, 272.0));
                }
                return;
            }
            // Why nothing: the nearest object that can be held along the ray, at any range.
            let far = self.loose.pick(&self.loose_near, o, d, 2000.0, |l| l.holdable);
            crate::info!(
                "Grab: a finger at ({x:.0}, {y:.0}){}: nothing to hold in reach{}",
                if centre { " (the crosshair's ray)" } else { "" },
                far.map_or(String::new(), |f| format!(" ({} is {:.0} units away, reach {max:.0})", self.loose.name(f.0), f.1))
            );
            return;
        };
        if t > 3.0 && !self.collision.segment_clear(o, o + d * (t - 2.0)) {
            crate::info!("Grab: {} is behind something", self.loose.name(k));
            return;
        }
        let ob = self.loose.objs[k].clone();
        let name = self.loose.name(k).to_string();
        if ob.mass > MAX_WEIGHT {
            crate::info!("Grab: {name} is too heavy ({:.0} kg)", ob.mass);
            return;
        }
        if !self.loose_phys.wake(ob.form_id, ob.pose(), Vec3::from(ob.centre), Vec3::from(ob.half), ob.mass) {
            return;
        }
        let tris = self.ground_around(at, Vec3::new(450.0, 450.0, 350.0));
        self.loose_phys.set_ground(&tris, at);
        let Some(mass) = self.loose_phys.grab(ob.form_id, at, nvv_ragdoll::loose::HoldParams::default()) else { return };
        // From the crosshair the hold stays on the view's ray; from a finger, on its ray.
        let dist = if centre { t.max(MIN_HOLD) } else { t.max(MIN_HOLD - (o - self.eye).length()).max(10.0) };
        self.holding = Some(Held { k, dist, heavy: mass > WALK_WEIGHT });
        if centre {
            self.loose_finger = Some((480.0, 272.0));
        }
        let (_, grabbed) = self.game.set_player_grab(Some(ob.form_id));
        crate::info!(
            "Grab: {name} ({:08X}, {mass:.1} kg) held by a finger at ({x:.0}, {y:.0}), {t:.0} units ahead, {} ground triangles{}",
            ob.form_id,
            tris.len(),
            if grabbed { "; its OnGrab ran" } else { "" }
        );
    }

    /// Lets go of the held object (`throw`: along that direction) and tells the game.
    fn loose_release(&mut self, throw: Option<Vec3>, why: &str) {
        let Some(h) = self.holding.take() else { return };
        self.loose_phys.release(throw);
        let (released, _) = self.game.set_player_grab(None);
        crate::info!("Grab: {} {why}{}", self.loose.name(h.k), if released { "; its OnRelease ran" } else { "" });
    }

    /// Loose object `id` came to rest: it stays there (NVForever keeps it, in its saves
    /// too) and leaves the physics.
    /// The player walking into loose objects: one up to [`nvv_game::loose::PUSH_MAX`] kg it
    /// touches moves on ahead of it, slower the heavier it is (a barrel at about half the
    /// player's pace); a small one is kicked aside. Heavier ones only stand in the way
    /// (`step_among`) [design, after the original's Havok character pushing objects].
    fn loose_push(&mut self, solids: &[nvv_game::loose::Solid], want: glam::Vec2) {
        use nvv_game::loose::PUSH_MAX;
        if want.length() < 10.0 || !self.game.running() {
            return;
        }
        let feet = self.body.pos;
        let now = crate::now_us();
        self.loose_stuck.retain(|_, at| now.saturating_sub(*at) < 3_000_000);
        for b in solids {
            // Heavy ones and those the game shows and hides only stand in the way, and so
            // do those that just rested without moving (stuck against something).
            if (b.solid && b.mass > PUSH_MAX) || self.loose.objs[b.k].fixed || (b.solid && self.loose_stuck.contains_key(&self.loose.objs[b.k].form_id)) {
                continue;
            }
            let dir = (b.centre - feet).truncate().normalize_or_zero();
            let into = want.dot(dir);
            if into <= 0.0 || b.gap(feet, &nvv_phys::SPHERES) > nvv_phys::RADIUS + 3.0 {
                continue;
            }
            // Small things are kicked only off the floor: a cup on a table the player walks
            // against stays on it.
            if !b.solid && b.centre.z > feet.z + 40.0 {
                continue;
            }
            let o = self.loose.objs[b.k].clone();
            let id = o.form_id;
            if !self.loose_phys.has(id) {
                // Room for it: the one moving longest comes to rest where it is.
                while self.loose_phys.ids().len() >= nvv_ragdoll::loose::MAX_MOVING {
                    match self.loose_phys.oldest_free() {
                        Some(old) => self.loose_rest(old),
                        None => break,
                    }
                }
                if !self.loose_phys.wake(id, o.pose(), Vec3::from(o.centre), Vec3::from(o.half), o.mass) {
                    continue;
                }
            }
            let (speed, up) = if b.solid { (into * (1.0 - o.mass / 110.0).clamp(0.3, 1.0), 0.0) } else { (into * 1.3 + 30.0, 40.0) };
            self.loose_phys.shove(id, (dir * speed).extend(up));
            if self.loose_pushed.insert(id) {
                crate::info!("Loose: {} {} ({:.0} kg)", if b.solid { "pushed" } else { "kicked" }, self.loose.name(b.k), o.mass);
            }
        }
    }

    /// The player's shot struck loose object `k` at `at`, going along `d`.
    fn shoot_loose(&mut self, k: usize, d: Vec3, at: Vec3) {
        let o = self.loose.objs[k].clone();
        let ran = self.game.hit_object(o.form_id, self.gun.def.id);
        crate::info!("Shot strikes {} ({:08X}, an object){}", self.loose.name(k), o.form_id, if ran { ": its script ran" } else { "" });
        self.impact_queue.push((at, None));
        // Knocked along the shot, harder the lighter it is; a fixed one stays.
        if o.fixed || o.taken || self.holding.as_ref().is_some_and(|h| h.k == k) {
            return;
        }
        if !self.loose_phys.has(o.form_id) {
            while self.loose_phys.ids().len() >= nvv_ragdoll::loose::MAX_MOVING {
                match self.loose_phys.oldest_free() {
                    Some(old) => self.loose_rest(old),
                    None => break,
                }
            }
            if !self.loose_phys.wake(o.form_id, o.pose(), Vec3::from(o.centre), Vec3::from(o.half), o.mass) {
                return;
            }
        }
        let speed = (2500.0 / o.mass.max(0.5)).clamp(60.0, 700.0);
        let flat = Vec3::new(d.x, d.y, 0.0).normalize_or_zero();
        self.loose_phys.shove(o.form_id, flat * speed + Vec3::Z * speed * 0.35);
    }

    fn loose_rest(&mut self, id: u32) {
        let Some(m) = self.loose_phys.pose(id) else {
            self.loose_phys.remove(id);
            return;
        };
        let k = self.loose_index(id, &self.loose_near).or_else(|| self.loose.objs.iter().position(|o| o.form_id == id));
        if let Some(k) = k {
            let from = self.loose.objs[k].pos;
            // Fallen through the floor (under the land outside, far down inside): it stays
            // where it was before it moved.
            let at = m.w_axis.truncate();
            let land = if self.inside.is_none() { self.scene.height_at(at.x, at.y) } else { None };
            let lost = from.z - at.z > 300.0 && land.map_or(from.z - at.z > 2000.0, |h| at.z < h - 100.0);
            if lost {
                crate::info!("Loose: {} fell through the ground to ({:.0}, {:.0}, {:.0}); put back where it was", self.loose.name(k), at.x, at.y, at.z);
                let back = self.loose.objs[k].pose();
                if let (Some(a), Some(slot)) = (&self.actors, self.loose_near.iter().position(|&j| j == k)) {
                    if let Some(o) = a.borrow_mut().loose.get_mut(slot) {
                        o.world = back;
                    }
                }
                self.loose_phys.remove(id);
                return;
            }
            if from.distance(at) < 2.0 {
                self.loose_stuck.insert(id, crate::now_us());
            }
            self.loose.objs[k].set_pose(&m);
            let (pos, ang) = (self.loose.objs[k].pos, self.loose.objs[k].angles());
            let kept = self.game.set_ref_pose(id, pos.into(), ang);
            crate::info!("Loose: {} came to rest at ({:.0}, {:.0}, {:.0}), {:.0} units from where it was{}", self.loose.name(k), pos.x, pos.y, pos.z, pos.distance(from), if kept { "" } else { " (not kept by the game)" });
        }
        self.loose_phys.remove(id);
    }

    /// Gives the gun its draw cycle's timing from the arms' clips (their lengths) and the
    /// weapon's cooked `fp_attach` / `fp_detach` keys (`nvv-actors --weapons`), once per
    /// weapon. Without the arms, the default timing.
    fn sync_draw_clips(&mut self) {
        let id = self.gun.def.id;
        if self.draw_clips_for == Some(id) {
            return;
        }
        let Some(h) = self.hands.as_ref() else { return };
        use nvv_render::firstperson::Pose;
        let key = |k: &str| self.gun.def.clips.get(k).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite());
        let (equip, unequip) = (h.length(Pose::Equip), h.length(Pose::Unequip));
        let attach = key("fp_attach").unwrap_or(0.0).clamp(0.0, equip);
        // An unequip clip that is the equip clip backwards lets go where that one takes hold.
        let detach = key("fp_detach").or_else(|| (!self.gun.def.clips.contains_key("fp_unequip")).then_some(unequip - attach)).unwrap_or(unequip).clamp(0.0, unequip);
        self.gun.clips = nvv_game::weapon::DrawClips { equip, attach, unequip, detach };
        if let Some(spin) = key("fp_spin_up") {
            self.gun.spin_up = spin.max(0.0);
        }
        self.gun.round_reload = None;
        let reload_len = h.length(Pose::Reload);
        self.gun.reload_clip = (reload_len > 0.1).then_some(reload_len);
        if h.has_reload_open() {
            if let Some(hit) = key("fp_reload_hit") {
                let len = h.length(Pose::Reload);
                if hit > 0.01 && hit < len {
                    self.gun.round_reload = Some(nvv_game::weapon::RoundReload { open: h.length(Pose::ReloadOpen), round: hit, close: (len - hit).max(0.01) });
                }
            }
        }
        self.draw_clips_for = Some(id);
        crate::info!("Draw cycle for {}: equip {equip:.2} s (in the hand at {attach:.2}), unequip {unequip:.2} s (out of it at {detach:.2}), reload {}", self.gun.def.name, match self.gun.round_reload { Some(r) => format!("round by round (open {:.2}, round {:.2}, close {:.2})", r.open, r.round, r.close), None => format!("whole {reload_len:.2} s") });
    }

    /// The weapon in hand, drawn over the world (not while dead or flying).
    fn draw_gun(&mut self, dir: Vec3, light: &nvv_render::Lighting) {
        let third = self.third_person && self.vats.mode != nvv_game::vats::Mode::Firing;
        if !self.walking || self.combat.dead_for.is_some() || self.pipboy.open || third || self.cine || self.active_scope().is_some() {
            return;
        }
        let allow_is = self.settings.true_iron_sights && self.game.allows_iron_sights_anim(self.gun.def.id);
        if let Some(h) = self.hands.as_mut() {
            use nvv_game::weapon::HandsPose;
            use nvv_render::firstperson::Pose;
            if !self.gun.shown() {
                return;
            }
            let sights = self.aim > 0.5 && h.has_sights() && allow_is;
            // True iron sights: the gun up onto the eye over the second half of the aim's
            // way (the sights' clips start at its middle), only in the sights' hold and
            // shot when the weapon uses iron sights animations.
            let pose = self.vats_throw.as_ref().map_or_else(|| self.gun.hands(h.length(Pose::Attack)), |a| {
                let length = h.length(Pose::Attack);
                HandsPose::Shot((a.elapsed / a.duration * length).min((length - 0.001).max(0.0)))
            });
            let up = matches!(pose, HandsPose::Held | HandsPose::Shot(_)) && sights;
            h.set_sights(if up { ((self.aim - 0.5) * 2.0).clamp(0.0, 1.0) } else { 0.0 });
            match pose {
                HandsPose::Held if sights => h.set(Pose::AimSights, self.seconds),
                HandsPose::Held => h.set(Pose::Aim, self.seconds),
                HandsPose::Equipping(t) => h.set(Pose::Equip, t),
                HandsPose::Unequipping(t) => h.set(Pose::Unequip, t),
                HandsPose::Shot(t) if sights => h.set(Pose::AttackSights, t),
                HandsPose::Shot(t) => h.set(Pose::Attack, t),
                HandsPose::ReloadOpen(k) => h.set(Pose::ReloadOpen, k * h.length(Pose::ReloadOpen)),
                HandsPose::Reloading(k) => h.set(Pose::Reload, k * h.length(Pose::Reload)),
            }
            h.show_weapon(self.gun.in_hand() && self.vats_throw.as_ref().is_none_or(|a| a.attack.is_some()));
            // A melee swing plays its own clip.
            if let Some((p, t)) = self.swing {
                h.set(p, t);
            }
            let mut sway = self.gun.sway();
            if self.block > 0.001 {
                let b = self.block * self.block * (3.0 - 2.0 * self.block);
                sway += Vec3::new(-4.5 * b, 5.5 * b, -2.5 * b);
            }
            h.flash(self.flash_left > 0.0);
            h.draw(&mut self.renderer, 960.0, 544.0, dir, light, sway);
            return;
        }
        let Some(h) = &self.in_hand else { return };
        let vp = self.gun_proj * Mat4::look_at_rh(self.eye, self.eye + dir, Vec3::Z);
        h.draw(&mut self.renderer, &vp, &self.gun.held(self.eye, dir), self.eye, light);
    }

    /// Where a line from `from` along unit `dir` first meets the world within `max` units
    /// (the collision near the player, and the land outside): the point and whether it is
    /// the land.
    fn ray_hit(&mut self, from: Vec3, dir: Vec3, max: f32) -> Option<(Vec3, bool)> {
        let outside = self.inside.is_none();
        let step = 96.0;
        let n = (max / step) as i32;
        let mut prev = from;
        for k in 1..=n {
            let p = from + dir * (k as f32 * step);
            let land = outside && self.scene.height_at(p.x, p.y).is_some_and(|h| h > p.z);
            let blocked = land || !self.collision.sight_clear(prev, p);
            if blocked {
                // Halved down to a few units.
                let (mut a, mut b) = (prev, p);
                for _ in 0..6 {
                    let m = (a + b) * 0.5;
                    let m_land = outside && self.scene.height_at(m.x, m.y).is_some_and(|h| h > m.z);
                    if m_land || !self.collision.sight_clear(a, m) {
                        b = m;
                    } else {
                        a = m;
                    }
                }
                return Some((a, land));
            }
            prev = p;
        }
        None
    }

    /// An impact of the weapon's on material `mat` at `at` (its texture read on first use).
    fn add_impact(&mut self, mat: &str, at: Vec3) {
        let Some((tex, life)) = self.gun.def.impacts.get(mat).cloned() else { return };
        let id = match self.impact_tex.get(&tex) {
            Some(t) => *t,
            None => {
                let bytes = nvv_cooked::read_texture(Path::new(config::cooked_dir()), &tex);
                let t = bytes.and_then(|b| {
                    let gl = &self.renderer.gl;
                    self.renderer.textures.load_dds(gl, &tex, &b, 0)
                });
                self.impact_tex.insert(tex.clone(), t);
                t
            }
        };
        let Some(id) = id else { return };
        // The impact's own time, at least long enough to be seen; a puff of dust or a
        // spray of blood about a hand across [design: the effect's particles are not drawn].
        let (size, tint) = match mat {
            "organic" => (22.0, [0.55, 0.06, 0.04]),
            "metal" => (14.0, [1.0, 0.85, 0.55]),
            _ => (26.0, [0.78, 0.71, 0.6]),
        };
        if self.impacts.len() >= 24 {
            self.impacts.remove(0);
        }
        self.impacts.push((at, id, 0.0, life.max(0.35), size, tint));
    }

    /// An actor's shot with a weapon whose projectile flies (plasma, missiles, grenades): it
    /// leaves from the actor's gun toward the player's chest, off by a miss's spread when the
    /// shot was rolled a miss, and its hit or its blast is the game's when it gets there
    /// (NVForever fnv_combat::projectile, as the player's own). Whether it flies.
    fn launch_npc(&mut self, i: usize, form: u32, weapon: u32, shot: NpcShot) -> bool {
        let (Some((p, chain)), Some(cd)) = (self.game.flying_shot(weapon, None), crate::gamecombat::data()) else { return false };
        let Some(actors) = self.actors.as_ref() else { return false };
        let (from, facing) = {
            let a = actors.borrow();
            if a.placed[i].form_id != form || a.placed[i].place != self.here() || a.states[i].dead || a.states[i].fall > 0.0 || a.hidden.contains(&i) {
                return false;
            }
            (a.states[i].pos, a.states[i].rot_z)
        };
        let fwd = Vec3::new(facing.sin(), facing.cos(), 0.0);
        let origin = from + Vec3::Z * 110.0 + fwd * 30.0;
        let speed_mult = cd.forms.weapons.get(&fnv_sim::FormId(weapon)).and_then(|w| w.projectile_speed_mult);
        let (d, n) = match shot {
            NpcShot::Gun { hit, roll } => {
                let chest = self.body.pos + Vec3::Z * 60.0;
                let side = (chest - origin).cross(Vec3::Z).normalize_or(Vec3::X);
                let aim = if hit { chest } else { chest + side * (60.0 + 90.0 * roll) * if roll < 0.5 { -1.0 } else { 1.0 } + Vec3::Z * 40.0 * roll };
                ((aim - origin).normalize_or(fwd), chain.projectiles_per_shot.max(1) as usize)
            }
            NpcShot::Throw => {
                if self.combat.dead_for.is_some() || self.live.is_some() {
                    return false;
                }
                let target = self.body.pos + Vec3::Z * 24.0;
                let speed = p.speed * speed_mult.unwrap_or(1.0);
                let gravity = p.fall() * nvv_game::projectiles::GRAVITY;
                let Some(dir) = fnv_combat::vats::lob_dir(origin.into(), target.into(), speed, gravity) else { return false };
                // The first part of the arc must clear the cover at the thrower's hand.
                let d = Vec3::from(dir);
                let t = (100.0 / speed).min(0.15);
                let next = origin + d * speed * t - Vec3::Z * (0.5 * gravity * t * t);
                if !self.collision.segment_clear(origin, next) || !self.game.spend_npc_throw(form, weapon) {
                    return false;
                }
                actors.borrow_mut().held.remove(&i);
                (d, 1)
            }
        };
        let def = self.npc_weapons.entry(weapon).or_insert_with(|| nvv_game::weapon::WeaponDef::load_id(Path::new(config::cooked_dir()), weapon)).clone();
        for _ in 0..n {
            let mut pr = fnv_combat::projectile::Projectile::spawn(p, chain.explosion, origin.into(), d.into(), Some(i as u64 + 1), nvv_game::projectiles::GRAVITY, &cd.tuning);
            if let Some(m) = speed_mult {
                pr.speed_up(m);
            }
            if self.flights.len() >= nvv_game::projectiles::MAX_FLYING {
                self.flights.remove(0);
            }
            let (model, billboard, blast, sound) = match &def {
                Some(w) => (w.projectile.as_ref().and_then(|x| x.model.clone()), w.projectile.as_ref().is_some_and(|x| x.billboard), w.explosion.clone(), w.sounds.get("explode").cloned().unwrap_or_default()),
                None => (None, false, None, Vec::new()),
            };
            self.flights.push(nvv_game::projectiles::Flight { p: pr, weapon, model, blast, explode_sound: sound, spin: 0.0, share: n as u32, billboard, shooter: Some(form) });
        }
        true
    }

    /// A script's `FireWeapon` (NVForever `CombatRequest::Fire`): reference `from` fires
    /// `weapon` once the way it faces (an actor from its eyes, anything else from where it
    /// stands, or from the muzzle the game gives), with the weapon's sound where it is. A
    /// weapon whose projectile flies sends it off (`nvv_game::projectiles`, the shooter's
    /// hits are the game's); any other strikes the first actor or wall along its line, the
    /// game's rules dealing the damage [NVForever fnv_combat: the weapon's own projectile
    /// and damage].
    fn script_fire(&mut self, from: u32, weapon: u32, muzzle: Option<[f32; 3]>) {
        let Some(actors) = self.actors.as_ref() else { return };
        let here = self.here();
        let actor = self.ai_index.get(&from).copied().filter(|&i| actors.borrow().placed[i].place == here);
        let (origin, dir) = match actor {
            Some(i) => {
                let a = actors.borrow();
                let s = a.states[i];
                let fwd = Vec3::new(s.rot_z.sin(), s.rot_z.cos(), 0.0);
                (muzzle.map(Vec3::from).unwrap_or(s.pos + Vec3::Z * 110.0 + fwd * 30.0), fwd)
            }
            None => {
                let Some((pos, rot)) = self.game.ref_pose(from) else {
                    crate::info!("FireWeapon: {from:08X} fires {weapon:08X}, not in the world here");
                    return;
                };
                // The way the reference faces: its z turn, tipped by its x turn.
                let (sx, cx) = rot[0].sin_cos();
                let fwd = Vec3::new(rot[2].sin() * cx, rot[2].cos() * cx, -sx);
                (muzzle.map(Vec3::from).unwrap_or(Vec3::from(pos)), fwd)
            }
        };
        if origin.distance(self.eye) > 8000.0 {
            return;
        }
        let def = self.npc_weapons.entry(weapon).or_insert_with(|| nvv_game::weapon::WeaponDef::load_id(Path::new(config::cooked_dir()), weapon)).clone();
        if let Some(files) = def.as_ref().and_then(|d| d.sounds.get("fire")).cloned() {
            let (ear, fwd) = self.view_ray();
            self.sound.effect_at(&files, origin, 400.0, 6000.0, ear, fwd, nvv_game::sound::GUN_GAIN);
        }
        // A flying projectile goes off along the line.
        if let (Some((p, chain)), Some(cd)) = (self.game.flying_shot(weapon, None), crate::gamecombat::data()) {
            let pr = fnv_combat::projectile::Projectile::spawn(p, chain.explosion, origin.into(), dir.into(), actor.map(|i| i as u64 + 1), nvv_game::projectiles::GRAVITY, &cd.tuning);
            if self.flights.len() >= nvv_game::projectiles::MAX_FLYING {
                self.flights.remove(0);
            }
            let (model, billboard, blast, sound) = match &def {
                Some(w) => (w.projectile.as_ref().and_then(|x| x.model.clone()), w.projectile.as_ref().is_some_and(|x| x.billboard), w.explosion.clone(), w.sounds.get("explode").cloned().unwrap_or_default()),
                None => (None, false, None, Vec::new()),
            };
            self.flights.push(nvv_game::projectiles::Flight { p: pr, weapon, model, blast, explode_sound: sound, spin: 0.0, share: 1, billboard, shooter: Some(from) });
            crate::info!("FireWeapon: {from:08X} fires {} (a projectile)", def.as_ref().map_or(format!("{weapon:08X}"), |d| d.name.clone()));
            return;
        }
        // Else along its line: the player, an actor, or a wall first.
        const RANGE: f32 = 6000.0;
        let wall = self.collision.sight_first(origin, origin + dir * RANGE).map_or(RANGE, |(t, _)| t * RANGE);
        let chest = self.body.pos + Vec3::Z * 60.0;
        let along = (chest - origin).dot(dir);
        let player_hit = along > 0.0 && along < wall && (chest - (origin + dir * along)).length() < 40.0;
        let near: Vec<usize> = {
            let a = actors.borrow();
            (0..a.placed.len()).filter(|&i| Some(i) != actor && a.placed[i].place == here && !a.states[i].dead && a.states[i].pos.distance(origin) < RANGE).collect()
        };
        let struck = actors.borrow().hit_in(near, here, origin, dir, wall.min(if player_hit { along } else { RANGE })).map(|h| h.0);
        let name = def.as_ref().map_or(format!("{weapon:08X}"), |d| d.name.clone());
        let struck = struck.map(|i| {
            let a = actors.borrow();
            (a.placed[i].form_id, a.states[i].pos)
        });
        let roll = self.roll();
        if let Some((target, at)) = struck {
            let r = self.game.rules_hit(from, weapon, None, target, "", 1.0, 1, false, false, roll, false, 1.0);
            crate::info!("FireWeapon: {from:08X} fires {name} and strikes {target:08X}{}", r.map_or(String::new(), |r| format!(" ({:.0} damage)", r.dealt)));
            self.add_impact("organic", at + Vec3::Z * 60.0);
        } else if player_hit {
            let r = self.game.rules_hit(from, weapon, None, 0x14, "", 1.0, 1, false, false, roll, false, 1.0);
            crate::info!("FireWeapon: {from:08X} fires {name} and strikes the player{}", r.map_or(String::new(), |r| format!(" ({:.0} damage)", r.dealt)));
        } else {
            crate::info!("FireWeapon: {from:08X} fires {name}");
            if wall < RANGE {
                self.add_impact("dirt", origin + dir * (wall - 4.0));
            }
        }
    }

    /// The shot just fired leaves flying (`nvv_game::projectiles`): each of its projectiles on
    /// its line of the spread (`lines`, or the view's), from before the eye on the hand's
    /// side, as NVForever's `fnv_combat::projectile` spawns them (the PROJ's speed, its
    /// gravity under the world's, a mod's projectile speed).
    fn launch(&mut self, dir: Vec3, lines: Vec<Vec3>) {
        let id = self.gun.def.id;
        let loaded = self.ammo_pool().first().copied();
        let (Some((p, chain)), Some(cd)) = (self.game.flying_shot(id, loaded), crate::gamecombat::data()) else { return };
        let f = dir.normalize_or(Vec3::Y);
        let right = f.cross(Vec3::Z).normalize_or(Vec3::X);
        // From the hand [design: a little ahead, right and down of the eye], or the eye when
        // a wall stands that close.
        let hand = self.eye + f * 24.0 + right * 6.0 - Vec3::Z * 6.0;
        let origin = if self.collision.segment_clear(self.eye, hand) { hand } else { self.eye };
        let lines = if lines.is_empty() { vec![f] } else { lines };
        let n = chain.projectiles_per_shot.max(1) as usize;
        let speed_mult = self.game.modded_weapon_stats(id).and_then(|w| w.projectile_speed_mult);
        let model = p.model.as_deref()
            .filter(|m| !m.is_empty())
            .and_then(|_| self.gun.def.projectile.as_ref().and_then(|x| x.model.clone()));
        let model = model.or_else(|| self.gun.def.projectile.as_ref().and_then(|x| x.model.clone()));
        let billboard = self.gun.def.projectile.as_ref().is_some_and(|x| x.billboard);
        let sound = self.gun.def.sounds.get("explode").cloned().unwrap_or_default();
        let blast = chain.explosion.map(|eid| {
            if let Some(b) = &self.gun.def.explosion {
                if b.id == eid.0 {
                    return b.clone();
                }
            }
            let radius = cd.forms.explosions.get(&eid).map_or(300.0, |e| e.radius);
            nvv_game::weapon::Blast { id: eid.0, texture: self.gun.def.explosion.as_ref().and_then(|b| b.texture.clone()), radius, grid: (1, 1) }
        });
        for k in 0..n {
            let d = lines[k % lines.len()];
            let mut pr = fnv_combat::projectile::Projectile::spawn(p, chain.explosion, origin.into(), d.into(), Some(nvv_game::projectiles::PLAYER), nvv_game::projectiles::GRAVITY, &cd.tuning);
            // The fuse already burnt in the hand.
            if let Some(t) = self.throw_cooked {
                pr.age = t;
            }
            if let Some(m) = speed_mult {
                pr.speed_up(m);
            }
            if self.flights.len() >= nvv_game::projectiles::MAX_FLYING {
                self.flights.remove(0);
            }
            self.flights.push(nvv_game::projectiles::Flight { p: pr, weapon: id, model: model.clone(), blast: blast.clone(), explode_sound: sound.clone(), spin: 0.0, share: n as u32, billboard, shooter: None });
        }
        if let Some(t) = self.throw_cooked.take() {
            crate::info!("{}: thrown after {t:.1} s in the hand", self.gun.def.name);
        }
        crate::info!(
            "Shot flies: {} ({} x{n}, {:.0} units/s, gravity {:.0}{})",
            self.gun.def.name,
            p.kind.as_deref().unwrap_or("Missile"),
            p.speed,
            p.fall() * nvv_game::projectiles::GRAVITY,
            chain.explosion.map_or(String::new(), |e| format!(", sets off {:08X}", e.0))
        );
    }

    /// Blood on the surfaces: the models of the marks are made once, what was asked to be laid
    /// is cast (two a frame) and the marks of this place are drawn.
    fn decals_frame(&mut self) {
        use nvv_game::decals::{model_name, quad_model, SHOWN};
        if self.actors.is_none() {
            return;
        }
        if self.decal_ready.is_none() {
            let text = std::fs::read_to_string(Path::new(config::cooked_dir()).join("actors").join("decals.txt")).unwrap_or_default();
            let name = text.lines().find_map(|l| l.strip_prefix("blood ")).map(|n| n.trim().to_string());
            let mut ok = false;
            if let Some(name) = name {
                if let Some(bytes) = nvv_cooked::read_texture(Path::new(config::cooked_dir()), &name) {
                    let gl = &self.renderer.gl;
                    if self.renderer.textures.load_dds(gl, &name, &bytes, 0).is_some() {
                        if let Some(actors) = self.actors.as_ref() {
                            let mut a = actors.borrow_mut();
                            for q in 0..4u8 {
                                a.add_model(&mut self.renderer, &model_name(q), &quad_model(&name, q));
                            }
                        }
                        ok = true;
                    }
                }
            }
            crate::info!("Decals: the blood marks are {}", if ok { "ready" } else { "not cooked" });
            self.decal_ready = Some(ok);
        }
        if self.decal_ready != Some(true) {
            self.decal_casts.clear();
            return;
        }
        for _ in 0..2 {
            let Some(c) = self.decal_casts.pop() else { break };
            self.cast_decals(c);
        }
        if self.decals.is_empty() {
            return;
        }
        let (place, eye) = (self.here(), self.eye);
        if let Some(actors) = self.actors.as_ref() {
            let mut a = actors.borrow_mut();
            for d in self.decals.iter().filter(|d| d.place == place && d.pos.distance(eye) < SHOWN) {
                a.objects.push(nvv_render::actors::SwapObject { place, world: d.matrix(), model: model_name(d.quad), texture: None, shown: true });
            }
        }
    }

    /// Where a line from `from` along `dir` first meets a surface within `max` units: the point
    /// and the surface's normal (the collision's triangles, and the land outside).
    fn surface_hit(&mut self, from: Vec3, dir: Vec3, max: f32) -> Option<(Vec3, Vec3)> {
        let mut best: Option<(f32, Vec3)> = self.collision.segment_first(from, from + dir * max).map(|(t, n)| (t * max, n));
        if self.inside.is_none() && dir.z < -0.2 {
            let scene = &self.scene;
            let mut t = 0.0;
            while t <= max {
                let p = from + dir * t;
                if scene.height_at(p.x, p.y).is_some_and(|h| p.z <= h) {
                    if best.is_none_or(|b| t < b.0) {
                        best = Some((t, nvv_game::decals::land_normal(&|x, y| scene.height_at(x, y), p.x, p.y)));
                    }
                    break;
                }
                t += 16.0;
            }
        }
        best.map(|(t, n)| (from + dir * t, n))
    }

    /// Blood asked for at `c.at`: a mark on the floor under it and, with a direction, one on
    /// the wall that way; more marks about it on the floor.
    fn cast_decals(&mut self, c: nvv_game::decals::Cast) {
        let place = self.here();
        for k in 0..c.marks {
            let (r1, r2, r3) = (self.roll(), self.roll(), self.roll());
            let wall = c.dir.length_squared() > 0.01 && k % 2 == 1;
            let hit = if wall {
                let d = Vec3::new(c.dir.x + (r1 - 0.5) * 0.5, c.dir.y + (r2 - 0.5) * 0.5, (r3 - 0.4) * 0.5).normalize_or(Vec3::X);
                self.surface_hit(c.at, d, 220.0)
            } else {
                let off = if k == 0 { Vec3::ZERO } else { Vec3::new((r1 - 0.5) * 120.0, (r2 - 0.5) * 120.0, 0.0) };
                self.surface_hit(c.at + off + Vec3::Z * 40.0, -Vec3::Z, 220.0)
            };
            let Some((point, normal)) = hit else { continue };
            if self.decals.len() >= nvv_game::decals::MAX {
                self.decals.remove(0);
            }
            let size = c.size * (0.7 + 0.6 * r3);
            self.decals.push(nvv_game::decals::Decal { place, pos: point, normal, size, quad: ((r1 * 4.0) as u8).min(3), spin: r2 * std::f32::consts::TAU });
        }
    }

    /// Destructible objects: the damage shots and blasts did goes to the game (its stages
    /// explode, burn, disable the object or swap its model), the burning ones move on, and the
    /// objects drawn as hulks follow what the game says (after a load too).
    fn dest_frame(&mut self, dt: f32) {
        use fnv_combat::damage::explosion_damage;
        if !self.game.running() || self.loose.objs.is_empty() || self.loose_rx.is_some() {
            return;
        }
        let Some(cd) = crate::gamecombat::data() else { return };
        if self.dest_refs.as_ref().map_or(true, |(n, _)| *n != self.loose.objs.len()) {
            let mut known: HashMap<u32, bool> = HashMap::new();
            let list: Vec<usize> = (0..self.loose.objs.len())
                .filter(|&k| {
                    let b = self.loose.objs[k].base;
                    *known.entry(b).or_insert_with(|| self.game.base_destructible(b))
                })
                .collect();
            self.dest_by_ref = list.iter().map(|&k| (self.loose.objs[k].form_id, k)).collect();
            if self.dest_models.is_empty() {
                let text = std::fs::read_to_string(Path::new(config::cooked_dir()).join("actors").join("destroyed.txt")).unwrap_or_default();
                self.dest_models = text.lines().filter_map(|l| l.rsplit_once(' ')).map(|(p, m)| (p.to_string(), m.to_string())).collect();
            }
            crate::info!("Destructibles: {} loose objects can be destroyed, {} hulk models", list.len(), self.dest_models.len());
            self.dest_refs = Some((self.loose.objs.len(), list));
            self.sync_hulks();
        }
        let mut work: Vec<(usize, f32, Option<u32>, u32, bool)> = std::mem::take(&mut self.dest_hits).into_iter().map(|(k, a, by, w)| (k, a, by, w, false)).collect();
        if !self.blast_points.is_empty() {
            let place = self.here();
            if let Some((_, list)) = self.dest_refs.as_ref() {
                for &(at, radius, damage) in &self.blast_points {
                    for &k in list {
                        if self.loose.objs[k].place != place || self.loose.objs[k].taken {
                            continue;
                        }
                        let (c, r) = self.loose.hit_sphere(k);
                        let d = (c.distance(at) - r).max(0.0);
                        if d < radius {
                            work.push((k, explosion_damage(&cd.tuning, damage, radius, d), None, 0, true));
                        }
                    }
                }
            }
        }
        let mut changed = false;
        for (k, amount, by, weapon, explosion) in work {
            if amount <= 0.0 {
                continue;
            }
            let (r, pos) = (self.loose.objs[k].form_id, self.loose.hit_sphere(k).0);
            if let Some(d) = self.game.hit_destructible(r, amount, by, (weapon != 0).then_some(weapon), explosion) {
                changed |= self.destruction_news(r, pos, d, by);
            }
        }
        self.dest_tick += dt;
        if self.dest_tick >= 0.5 {
            let t = std::mem::take(&mut self.dest_tick) as f64;
            for (r, d) in self.game.tick_destruction(t) {
                if let Some(pos) = self.dest_by_ref.get(&r).map(|&k| self.loose.hit_sphere(k).0) {
                    changed |= self.destruction_news(r, pos, d, None);
                }
            }
        }
        for (r, d) in self.game.take_script_destruction() {
            if let Some(pos) = self.dest_by_ref.get(&r).map(|&k| self.loose.hit_sphere(k).0).or_else(|| self.game.ref_now(r).map(|(_, p, _)| p)) {
                changed |= self.destruction_news(r, pos, d, None);
            }
        }
        if changed {
            self.sync_hulks();
            self.loose_check = 0.0;
        }
    }

    /// What a destruction stage asked for: its explosions go off where the object is. True
    /// when it reached a new stage.
    fn destruction_news(&mut self, r: u32, pos: Vec3, d: crate::gamedestruct::Destroyed, by: Option<u32>) -> bool {
        if d.after == d.before {
            return false;
        }
        crate::info!(
            "Destructible {r:08X}: stage {} -> {}{}{}{}",
            d.before,
            d.after,
            if d.destroyed { ", destroyed" } else { "" },
            if d.disabled { ", taken away" } else { "" },
            if d.explosions.is_empty() { String::new() } else { format!(", {} explosion(s)", d.explosions.len()) }
        );
        for e in d.explosions {
            self.script_blasts.push((e, pos + Vec3::Z * 40.0, by.unwrap_or(0)));
        }
        true
    }

    /// The objects the game has damaged are drawn with the replacement model of the stage they
    /// reached (the hulk of a burnt car), once.
    fn sync_hulks(&mut self) {
        for (r, path) in self.game.damaged_models() {
            let Some(path) = path else { continue };
            if self.dest_swapped.contains(&r) {
                continue;
            }
            let key = path.to_ascii_lowercase().replace('/', &char::from(92).to_string());
            let (Some(model), Some(&k)) = (self.dest_models.get(&key).cloned(), self.dest_by_ref.get(&r)) else { continue };
            self.loose.set_model(k, &model);
            self.dest_swapped.insert(r);
            crate::info!("Destructible {r:08X} is drawn as {path}");
        }
    }

    /// The mines the plugins placed (PGRE): drawn where the game has them; a live actor near
    /// one starts its fuse (what NVForever's `mines` module does), a shot or a blast sets it
    /// off, DisableAllMines takes the ones of the place, and the player's activation disarms
    /// it (`activator_frame`).
    fn map_mines_frame(&mut self, dt: f32, dir: Vec3) {
        use fnv_combat::mine::MineRules;
        use crate::gamemines::{MineStep, NEAR};
        if !self.game.running() || dt <= 0.0 {
            return;
        }
        self.sync_actors_here();
        let (Some(cd), Some(actors)) = (crate::gamecombat::data(), self.actors.as_ref()) else { return };
        if self.map_mines.is_none() {
            let mines = self.game.placed_mines(&cd.forms);
            let is_charge = |p: &fnv_combat::data::ProjectileStats| fnv_combat::mine::is_mine(p) || p.has("Detonates");
            self.mine_items = cd.forms.weapons.iter().filter(|(_, w)| w.projectile.is_some_and(|p| cd.forms.projectiles.get(&p).is_some_and(is_charge))).map(|(id, _)| id.0).collect();
            self.mine_ids = mines.iter().map(|m| m.r).collect();
            self.activators.extend(mines.iter().map(|m| (m.r, m.place, m.pos, m.name.clone())));
            self.nearby.place = None;
            crate::info!("Mines: {} placed by the plugins", mines.len());
            self.map_mines = Some(mines);
        }
        let mut mines = self.map_mines.take().unwrap_or_default();
        let place = self.here();
        let outside = matches!(place, Place::Exterior(_));
        let feet = self.body.pos;
        let off_now = {
            let asked = self.game.mines_disabled();
            let changed = asked != self.mines_off_count;
            self.mines_off_count = asked;
            changed
        };
        if off_now {
            let n = self.mines.iter().filter(|m| m.place == place).count();
            self.mines.retain(|m| m.place != place);
            crate::info!("DisableAllMines: the mines of the place are taken away ({n} thrown ones too)");
        }
        let hits = std::mem::take(&mut self.mine_hits);
        let blasts = std::mem::take(&mut self.blast_points);
        let near: Vec<usize> = (0..mines.len()).filter(|&i| mines[i].place == place && (mines[i].pos - feet).truncate().length() < NEAR).collect();
        if near.is_empty() {
            self.map_mines = Some(mines);
            return;
        }
        // The player's Explosives skill and Light Step, looked at once a second.
        self.mine_skill.0 -= dt;
        if self.mine_skill.0 <= 0.0 {
            let skill = self.game.actor_value(0x14, fnv_game::actor_values::EXPLOSIVES).unwrap_or(50.0);
            self.mine_skill = (1.0, skill, self.game.mine_spared(0x14));
        }
        let (skill_p, spared_p) = (self.mine_skill.1, self.mine_skill.2);
        // The live actors near, and the player.
        let mut bodies: Vec<(u32, Vec3, f32)> = vec![(0x14, feet, 120.0)];
        {
            let here_list = self.actors_here.as_ref().map_or(&[][..], |h| h.2.as_slice());
            let a = actors.borrow();
            bodies.extend(here_list.iter().copied().filter(|&i| a.placed[i].place == place && !a.states[i].dead && !a.hidden.contains(&i) && (a.states[i].pos - feet).truncate().length() < NEAR + 400.0).map(|i| (a.placed[i].form_id, a.states[i].pos, 110.0)));
        }
        let rules = MineRules::from_forms(&cd.forms);
        let mut drawn = Vec::new();
        let mut beeps: Vec<(u32, Vec3)> = Vec::new();
        for &i in &near {
            let m = &mut mines[i];
            let alive = self.game.mine_present(m.r);
            if !alive {
                m.live = false;
                m.put_out();
                continue;
            }
            m.live = true;
            let Some(p) = cd.forms.projectiles.get(&fnv_sim::FormId(m.base)) else { continue };
            if off_now {
                self.game.put_out_mine(m.r);
                m.live = false;
                m.put_out();
                continue;
            }
            if let Some(&(_, by)) = hits.iter().find(|h| h.0 == i) {
                m.set_off(by);
            }
            if blasts.iter().any(|&(at, radius, _)| (m.pos + Vec3::Z * 10.0).distance(at) < radius) {
                m.set_off(None);
            }
            match m.step(dt, &rules, p, outside, &bodies, &mut |a| if a == 0x14 { skill_p } else { 50.0 }, &mut |a| a == 0x14 && spared_p) {
                MineStep::Off => {
                    self.game.put_out_mine(m.r);
                    m.live = false;
                    m.put_out();
                    match p.explodes().or(p.explosion) {
                        Some(e) => {
                            crate::info!("A placed mine {:08X} ({}) goes off at ({:.0}, {:.0}, {:.0}){}", m.r, m.name, m.pos.x, m.pos.y, m.pos.z, m.by.map_or(String::new(), |b| format!(", set off by {b:08X}")));
                            self.script_blasts.push((e.0, m.pos + Vec3::Z * 40.0, 0));
                        }
                        None => crate::warn!("Placed mine {:08X} has no explosion", m.r),
                    }
                    continue;
                }
                MineStep::Tick => {
                    // Its countdown beep (the PROJ's sound_countdown, cooked with the
                    // weapon it is the default projectile of).
                    if let Some(w) = p.default_weapon {
                        beeps.push((w.0, m.pos));
                    }
                }
                MineStep::Quiet => {}
            }
            if let Some((model, s)) = self.props.get(&m.base) {
                drawn.push(nvv_render::actors::SwapObject { place, world: nvv_game::loose::placement(m.pos.into(), m.rot, *s), model: model.clone(), texture: None, shown: true });
            }
        }
        if !drawn.is_empty() {
            actors.borrow_mut().objects.extend(drawn);
        }
        self.map_mines = Some(mines);
        for (w, at) in beeps {
            let beep = self.weapon_sounds(w, "countdown");
            self.sound.effect_at(&beep, at, 150.0, 2500.0, self.eye, dir, 1.0);
        }
    }

    /// A shot of the player's that struck no actor, from `from` along `d`: the first live
    /// explosive on its line before the wall (a grenade or missile in the air, a mine or
    /// charge lying about, a mine the plugins placed) goes off at once. True when one did.
    fn shoot_explosives(&mut self, from: Vec3, d: Vec3) -> bool {
        const REACH: f32 = 6000.0;
        let wall = self.collision.sight_first(from, from + d * REACH).map_or(REACH, |(t, _)| t * REACH);
        let place = self.here();
        // Along the line, how far to the sphere (centre, radius), if it is crossed.
        let along = |c: Vec3, r: f32| -> Option<f32> {
            let t = (c - from).dot(d);
            (t > 0.0 && t < wall && (c - (from + d * t)).length() < r).then_some(t)
        };
        enum Struck {
            Flight(usize),
            Thrown(usize),
            Placed(usize),
        }
        let mut best: Option<(f32, Struck)> = None;
        let mut take = |t: Option<f32>, s: Struck| {
            if let Some(t) = t {
                if best.as_ref().is_none_or(|b| t < b.0) {
                    best = Some((t, s));
                }
            }
        };
        for (k, f) in self.flights.iter().enumerate() {
            if f.p.alive && f.p.explosion.is_some() && !f.p.hitscan {
                take(along(Vec3::from(f.p.pos), 14.0), Struck::Flight(k));
            }
        }
        for (k, m) in self.mines.iter().enumerate() {
            if m.place == place {
                take(along(m.pos + Vec3::Z * 6.0, 14.0), Struck::Thrown(k));
            }
        }
        for (k, m) in self.map_mines.iter().flatten().enumerate() {
            if m.live && m.place == place {
                take(along(m.pos + Vec3::Z * 8.0, 14.0), Struck::Placed(k));
            }
        }
        let Some((t, s)) = best else { return false };
        let at = from + d * t;
        match s {
            Struck::Flight(k) => {
                // Its trigger fires on its next step, where it is (its blast, fireball and
                // sound as on its fuse) [design: NVForever's projectile has no "shot" event].
                let p = &mut self.flights[k].p;
                p.alt_trigger = true;
                p.mine = false;
                p.detonates = false;
                p.proximity = 0.0;
                p.timer = 1e-4;
                crate::info!("Shot: a projectile in the air is struck and goes off at ({:.0}, {:.0}, {:.0})", at.x, at.y, at.z);
            }
            Struck::Thrown(k) => {
                self.mines[k].blow();
                crate::info!("Shot: a mine lying at ({:.0}, {:.0}, {:.0}) is struck and goes off", at.x, at.y, at.z);
            }
            Struck::Placed(k) => {
                self.mine_hits.push((k, Some(0x14)));
                crate::info!("Shot: a placed mine is struck at ({:.0}, {:.0}, {:.0})", at.x, at.y, at.z);
            }
        }
        true
    }

    /// A weapon's cooked sound of `kind` (`sound <kind>` in its file), its definition read
    /// once into the NPC weapons' cache.
    fn weapon_sounds(&mut self, weapon: u32, kind: &str) -> Vec<String> {
        Self::weapon_sounds_in(&mut self.npc_weapons, weapon, kind)
    }

    fn weapon_sounds_in(cache: &mut std::collections::HashMap<u32, Option<nvv_game::weapon::WeaponDef>>, weapon: u32, kind: &str) -> Vec<String> {
        cache
            .entry(weapon)
            .or_insert_with(|| nvv_game::weapon::WeaponDef::load_id(Path::new(config::cooked_dir()), weapon))
            .as_ref()
            .and_then(|d| d.sounds.get(kind).cloned())
            .unwrap_or_default()
    }

    /// The player disarmed placed mine `r` (the game made it the weapon lying where it was):
    /// that item joins the things X takes.
    fn mine_disarmed(&mut self, r: u32) {
        let Some(m) = self.map_mines.as_ref().and_then(|v| v.iter().find(|m| m.r == r)) else { return };
        let (place, pos, base) = (m.place, m.pos, m.base);
        let items = self.game.created_near(&self.mine_items, pos, 40.0);
        let Some(cd) = crate::gamecombat::data() else { return };
        // Its disarming click (the PROJ's sound_disable, cooked with its weapon).
        if let Some(w) = cd.forms.projectiles.get(&fnv_sim::FormId(base)).and_then(|p| p.default_weapon) {
            let click = self.weapon_sounds(w.0, "disable");
            let toward = (pos - self.eye).normalize_or(Vec3::Y);
            self.sound.effect_at(&click, pos, 150.0, 2500.0, self.eye, toward, 1.0);
        }
        for (id, base) in items {
            if self.activators.iter().any(|a| a.0 == id) {
                continue;
            }
            let name = cd.forms.weapons.get(&fnv_sim::FormId(base)).and_then(|w| w.name.clone()).unwrap_or_else(|| "Mine".into());
            crate::info!("Mines: {r:08X} disarmed; {name} lies there ({id:08X})");
            self.activators.push((id, place, pos, name.trim().to_string()));
        }
        self.nearby.place = None;
    }

    /// The shots in flight move on (NVForever's steps through [`nvv_game::projectiles::View`]):
    /// one that strikes an actor is the game's hit (the part it struck, queued for the
    /// fight), one that strikes the world leaves its impact, and an explosion's blast
    /// reaches who it catches (the game's blast damage through their DT and DR, the player
    /// too), with its fireball and its sound; those it kills are thrown by it.
    fn fly(&mut self, dir: Vec3, dt: f32) {
        use nvv_game::projectiles::{actor_of, Body, Fireball, View, PLAYER};
        use fnv_combat::projectile::{Motion, ProjEvent};
        self.decals_frame();
        self.equip_frame();
        for (from, d) in std::mem::take(&mut self.explosive_shots) {
            self.shoot_explosives(from, d);
        }
        for (i, f, w, shot) in std::mem::take(&mut self.npc_launch) {
            if self.launch_npc(i, f, w, shot) {
                match shot {
                    NpcShot::Gun { hit, .. } => crate::info!("{f:08X} fires a flying shot ({})", if hit { "on target" } else { "wide" }),
                    NpcShot::Throw => {
                        let name = self.npc_weapons.get(&w).and_then(|d| d.as_ref()).map_or("throwable", |d| d.name.as_str());
                        crate::info!("NPC attack: {f:08X} throws {name} ({w:08X}), one used");
                    }
                }
            }
        }
        for fb in self.fireballs.iter_mut() {
            fb.age += dt;
        }
        if let Some(l) = self.blast_light.as_mut() {
            l.2 -= dt;
        }
        self.blast_light = self.blast_light.filter(|l| l.2 > 0.0);
        self.fireballs.retain(|fb| fb.age < fb.life);
        self.blast_fx.step(dt);
        // The gore pieces, where they are.
        if !self.gore_bits.is_empty() {
            if let Some(actors) = self.actors.as_ref() {
                let mut a = actors.borrow_mut();
                for b in &self.gore_bits {
                    if let Some(world) = self.gore_phys.pose(b.id).or(b.rest) {
                        a.objects.push(nvv_render::actors::SwapObject { place: b.place, world, model: b.model.clone(), texture: None, shown: true });
                    }
                }
            }
        }
        // The mines lying about, drawn where they are.
        if !self.mines.is_empty() {
            if let Some(actors) = self.actors.as_ref() {
                let mut a = actors.borrow_mut();
                for m in &self.mines {
                    if let Some(model) = &m.flight.model {
                        a.objects.push(nvv_render::actors::SwapObject { place: m.place, world: m.matrix(), model: model.clone(), texture: None, shown: true });
                    }
                }
            }
        }
        self.dest_frame(dt);
        self.map_mines_frame(dt, dir);
        self.blast_points.clear();
        if (self.flights.is_empty() && self.script_blasts.is_empty() && self.mines.is_empty()) || dt <= 0.0 {
            return;
        }
        let Some(cd) = crate::gamecombat::data() else {
            self.flights.clear();
            self.script_blasts.clear();
            return;
        };
        let script_blasts = std::mem::take(&mut self.script_blasts);
        self.sync_actors_here();
        let Some(actors) = self.actors.as_ref() else { return };
        let place = self.here();
        let outside = matches!(place, Place::Exterior(_));
        // The bodies: the player, and the living actors of the place near a flight, blast, or mine.
        let mut bodies = vec![Body { id: PLAYER, centre: self.body.pos + Vec3::Z * 60.0, radius: 36.0 }];
        {
            let here_list = self.actors_here.as_ref().map_or(&[][..], |h| h.2.as_slice());
            let a = actors.borrow();
            let at: Vec<Vec3> = self
                .flights
                .iter()
                .map(|f| Vec3::from(f.p.pos))
                .chain(script_blasts.iter().map(|b| b.1))
                .chain(self.mines.iter().filter(|m| m.place == place).map(|m| m.pos))
                .collect();
            for &i in here_list {
                if a.placed[i].place != place || a.states[i].dead || a.hidden.contains(&i) || !at.iter().any(|p| p.distance(a.states[i].pos) < 5000.0) {
                    continue;
                }
                let (c, r) = a.bounds(i).unwrap_or((a.states[i].pos + Vec3::Z * 60.0, 48.0));
                bodies.push(Body { id: i as u64 + 1, centre: c, radius: r * 0.6 });
            }
            // The destructible objects near a flight are bodies of their own.
            if let Some((_, list)) = self.dest_refs.as_ref() {
                let mut taken = 0;
                for &k in list {
                    let o = &self.loose.objs[k];
                    if o.place != place || o.taken {
                        continue;
                    }
                    let (c, r) = self.loose.hit_sphere(k);
                    if at.iter().any(|p| p.distance(c) < 5000.0) && self.game.ref_enabled(o.form_id) {
                        bodies.push(Body { id: DEST_BODY + k as u64, centre: c, radius: r });
                        taken += 1;
                        if taken >= 24 {
                            break;
                        }
                    }
                }
            }
            // The mines the plugins placed are small bodies of their own.
            for (k, m) in self.map_mines.iter().flatten().enumerate() {
                if m.live && m.place == place && at.iter().any(|p| p.distance(m.pos) < 5000.0) {
                    bodies.push(Body { id: MINE_BODY + k as u64, centre: m.pos + Vec3::Z * 8.0, radius: 14.0 });
                }
            }
        }
        let scene = &self.scene;
        let land = move |x: f32, y: f32| if outside { scene.height_at(x, y) } else { None };
        let view = View { coll: std::cell::RefCell::new(&mut self.collision), land: &land, bodies };
        let mut events: Vec<(usize, Vec3, ProjEvent)> = Vec::new();
        let mut bounces: Vec<Vec3> = Vec::new();
        for (k, f) in self.flights.iter_mut().enumerate() {
            let before = Vec3::from(f.p.pos);
            let v0 = Vec3::from(f.p.vel);
            for e in f.p.step(&view, dt) {
                events.push((k, before, e));
            }
            // A lobber that struck something (its velocity turned more than its fall
            // explains) is heard bouncing.
            if f.p.motion == Motion::Lobber && f.p.alive && v0.length() > 120.0 {
                let fall = v0 - Vec3::Z * f.p.gravity * dt;
                if (Vec3::from(f.p.vel) - fall).length() > 0.4 * v0.length() && bounces.len() < 4 {
                    bounces.push(Vec3::from(f.p.pos));
                }
            }
            // A thrown thing tumbles in the air.
            if f.p.motion == Motion::Lobber && !f.p.rolling {
                f.spin += dt * 9.0;
            }
        }
        if !bounces.is_empty() {
            let files: Vec<String> = (1..=6).map(|k| format!("sound/grenade_bounce_{k}.wav")).collect();
            for at in bounces {
                self.sound.effect_at(&files, at, 100.0, 2000.0, self.eye, dir, 0.8);
            }
        }
        // Mines: one that came to rest is laid (below, where the flights are sorted); those
        // lying about wait for someone to come near, burn their fuse and go off through the
        // blast of the flight they were thrown as (`crate::gamemines`).
        let mut settled: Vec<(usize, Vec3, Vec3)> = Vec::new();
        for (k, _, e) in &events {
            if let ProjEvent::Settled { point, normal } = e {
                settled.push((*k, Vec3::from(*point), Vec3::from(*normal)));
            }
        }
        if !self.mines.is_empty() {
            let (foes, feet) = {
                let a = actors.borrow();
                let foes: Vec<Vec3> = (0..a.placed.len())
                    .filter(|&i| a.placed[i].place == place && !a.states[i].dead && !a.hidden.contains(&i) && !self.combat.peaceful.contains(&a.placed[i].form_id))
                    .map(|i| a.states[i].pos + Vec3::Z * 50.0)
                    .collect();
                (foes, self.body.pos + Vec3::Z * 40.0)
            };
            let mut keep = Vec::new();
            let mut thrown_beeps: Vec<(u32, Vec3)> = Vec::new();
            for mut m in std::mem::take(&mut self.mines) {
                if m.place != place {
                    keep.push(m);
                    continue;
                }
                let players = m.players();
                let step = m.step(dt, outside, if players { &foes } else { &[] }, if players { None } else { Some(feet) });
                if step == crate::gamemines::MineStep::Tick {
                    thrown_beeps.push((m.flight.weapon, m.pos));
                }
                if step == crate::gamemines::MineStep::Off {
                    if let Some(explosion) = m.flight.p.explosion {
                        crate::info!("A mine goes off at ({:.0}, {:.0}, {:.0})", m.pos.x, m.pos.y, m.pos.z);
                        let (k, at, n) = (self.flights.len(), m.pos, m.normal);
                        let mut fl = m.flight;
                        fl.p.alive = false;
                        self.flights.push(fl);
                        events.push((k, at, ProjEvent::Explode { explosion, point: at.into(), normal: Some(n.into()) }));
                    }
                } else {
                    keep.push(m);
                }
            }
            self.mines = keep;
            for (w, at) in thrown_beeps {
                let beep = Self::weapon_sounds_in(&mut self.npc_weapons, w, "countdown");
                self.sound.effect_at(&beep, at, 150.0, 2500.0, self.eye, dir, 1.0);
            }
        }
        // The blasts, while the world is at hand: the flights' (by flight) and the scripts'
        // (by who set them off).
        let mut blasts: Vec<(u32, Result<usize, u32>, Vec3, Vec<fnv_combat::projectile::BlastHit>)> = Vec::new();
        // The blasts' image space modifiers the eye is within the IS radius of.
        let mut blast_imods: Vec<u32> = Vec::new();
        let eye = self.eye;
        let mut seen_by_eye = |x: &fnv_combat::data::ExplosionStats, at: Vec3| {
            if let Some(m) = x.image_space_modifier.filter(|_| x.is_radius > 0.0 && eye.distance(at) <= x.is_radius) {
                blast_imods.push(m.0);
            }
        };
        for (k, _, e) in &events {
            if let ProjEvent::Explode { explosion, point, normal } = e {
                if let Some(x) = cd.forms.explosions.get(explosion) {
                    seen_by_eye(x, Vec3::from(*point));
                    self.blast_points.push((Vec3::from(*point), x.radius, x.damage));
                    blasts.push((explosion.0, Ok(*k), Vec3::from(*point), fnv_combat::projectile::blast(&view, &cd.tuning, x, *point, *normal)));
                }
            }
        }
        for &(x, at, by) in &script_blasts {
            match cd.forms.explosions.get(&fnv_sim::FormId(x)) {
                Some(e) => {
                    seen_by_eye(e, at);
                    self.blast_points.push((at, e.radius, e.damage));
                    blasts.push((x, Err(by), at, fnv_combat::projectile::blast(&view, &cd.tuning, e, at.into(), None)));
                }
                None => crate::warn!("Script explosion {x:08X}: not among the cooked explosions"),
            }
        }
        drop(view);
        let running = self.game.running();
        let mut world_impacts: Vec<(Vec3, bool)> = Vec::new();
        let mut struck_flesh: Vec<Vec3> = Vec::new();
        for (k, before, e) in &events {
            if let ProjEvent::Hit { actor, point, normal, .. } = e {
                let at = Vec3::from(*point);
                // A shot that strikes a destructible object damages it.
                if let Some(d) = actor.filter(|a| *a >= DEST_BODY) {
                    let fl = &self.flights[*k];
                    let per = cd.forms.weapons.get(&fnv_sim::FormId(fl.weapon)).map_or(10.0, |w| w.base_damage as f32) / fl.share.max(1) as f32;
                    self.dest_hits.push(((d - DEST_BODY) as usize, per, Some(fl.shooter.unwrap_or(0x14)), fl.weapon));
                    continue;
                }
                // A shot that strikes a placed mine sets it off.
                if let Some(m) = actor.filter(|a| *a >= MINE_BODY) {
                    self.mine_hits.push(((m - MINE_BODY) as usize, Some(self.flights[*k].shooter.unwrap_or(0x14))));
                    continue;
                }
                if let Some(shooter) = self.flights[*k].shooter {
                    // An actor's shot: on the player, the game's hit with its weapon; on
                    // another actor or the world, an impact.
                    match actor {
                        Some(0) => {
                            let (weapon, n) = (self.flights[*k].weapon, self.flights[*k].share);
                            self.vats_rng ^= self.vats_rng << 13;
                            self.vats_rng ^= self.vats_rng >> 17;
                            self.vats_rng ^= self.vats_rng << 5;
                            let roll = (self.vats_rng % 1_000_000) as f32 / 1_000_000.0;
                            let done = self.game.rules_hit(shooter, weapon, None, 0x14, "Torso", 1.0, n, false, false, roll, false, 1.0);
                            crate::info!("A flying shot strikes the player{}", done.map_or(String::new(), |d| format!(": -{:.0}", d.dealt)));
                            self.combat.hit_flash = self.combat.hit_flash.max(0.25);
                            struck_flesh.push(at);
                        }
                        Some(_) => struck_flesh.push(at),
                        None => world_impacts.push((at + Vec3::from(*normal) * 2.0, outside)),
                    }
                    continue;
                }
                match actor.and_then(|a| actor_of(a)) {
                    Some(i) => {
                        let fl = &self.flights[*k];
                        let d = (at - *before).normalize_or(Vec3::from(fl.p.vel).normalize_or(dir));
                        let mut a = actors.borrow_mut();
                        let (mult, part) = match self.combat.part_hit(&mut a, i, at - d * 80.0, d) {
                            Some(p) => (p.mult, p.name.clone()),
                            None => (1.0, String::new()),
                        };
                        let unaware = matches!(a.states[i].clip, nvv_render::actors::Clip::Idle | nvv_render::actors::Clip::Walk) && !self.combat.arms.hostile.contains_key(&a.placed[i].form_id);
                        let sneak = self.sneaking && unaware;
                        let n = self.flights[*k].share;
                        let damage = self.gun.def.damage * mult;
                        crate::info!("Shot strikes {} ({})", a.placed[i].name, if part.is_empty() { "body" } else { &part });
                        self.combat.queued_parts.push((damage, nvv_game::combat::PartHit { actor: i, part, mult, sneak, unaware, vats: false, projectiles: n, landed: 1, source: None }));
                        struck_flesh.push(at);
                    }
                    None => world_impacts.push((at + Vec3::from(*normal) * 2.0, outside)),
                }
            }
        }
        for m in blast_imods {
            if self.game.explosion_imod(m) {
                crate::info!("Explosion: its image space modifier {} plays (the eye within its IS radius)", self.imads.name(m));
            }
        }
        for (explosion, k, at, hits) in blasts {
            // A script's explosion has no weapon; its fireball and sound are not cooked (its
            // damage is the rules').
            let (weapon, sound, def, by) = match k {
                Ok(k) => {
                    let fl = &self.flights[k];
                    (fl.weapon, fl.explode_sound.clone(), fl.blast.clone(), fl.shooter.unwrap_or(0x14))
                }
                Err(by) => (0, Vec::new(), None, by),
            };
            self.sound.effect_at(&sound, at, 900.0, 14000.0, self.eye, dir, 1.0);
            // Its flash (the scene's one point light, a moment, twice the blast's reach)
            // and the view's shake by how near it went off [design].
            let reach = cd.forms.explosions.get(&fnv_sim::FormId(explosion)).map_or(400.0, |x| x.radius.max(100.0));
            self.blast_light = Some((at + Vec3::Z * 40.0, (reach * 2.0).clamp(400.0, 3000.0), BLAST_FLASH));
            let near = (1.0 - self.eye.distance(at) / (reach * 4.0)).clamp(0.0, 1.0);
            self.blast_shake.0 = self.blast_shake.0.max(0.035 * near * (reach / 400.0).clamp(0.5, 2.0));
            // Its fireball: the explosion's own, else (a placed charge, a script's, an
            // explosion cooked without one) the dynamite's and frag grenade's fire, the most
            // common one among the cooked weapons' explosions, at a middling size: before,
            // these went off with no fire at all (2026-12-01).
            let (tex_name, radius, grid) = match def.as_ref() {
                Some(b) if b.texture.is_some() => (b.texture.clone(), b.radius, b.grid),
                _ => (Some(FALLBACK_FIREBALL.to_string()), 400.0, (2, 2)),
            };
            let particles = self.blast_fx.play(explosion, at);
            if particles {
                // Advance one emitter quantum so sample-0 burst particles spawn immediately.
                self.blast_fx.step(1.0 / 30.0);
            }
            if let Some(tex) = (!particles && self.fireballs.len() < 12).then(|| tex_name.as_ref()).flatten()
                .and_then(|t| Self::effect_texture(&mut self.impact_tex, &mut self.renderer, t)) {
                let size = (radius * 0.7).clamp(160.0, 900.0);
                // 2.8 s in all: the flash, the fireball (its first second) and the smoke after.
                self.fireballs.push(Fireball { at: at + Vec3::Z * size * 0.25, age: 0.0, life: EXPLOSION_LIFE, size, texture: tex, grid });
            }
            let (peak, dropped) = self.blast_fx.totals();
            crate::info!("Explosion FX {explosion:08X}: {}; particle peak {peak}, budget drops {dropped}", if particles { "NIF" } else { "fallback" });
            crate::info!("Explosion at ({:.0}, {:.0}, {:.0}): {} caught", at.x, at.y, at.z, hits.len());
            if explosion != 0 {
                if let Some(l) = self.game.explosion_radiation(explosion, at.to_array()) {
                    crate::info!("{l}");
                }
            }
            for h in hits.into_iter().filter(|h| h.actor < MINE_BODY) {
                let push = Vec3::from(h.push);
                match actor_of(h.actor) {
                    None => {
                        let dealt = if running { self.game.rules_blast(by, weapon, 0x14, h.damage, 1.0, 1.0).map(|v| v.dealt) } else { None };
                        let dealt = dealt.unwrap_or_else(|| {
                            self.combat.health -= h.damage;
                            h.damage
                        });
                        crate::info!("The blast catches the player: {:.0} damage ({:.0} away)", dealt, h.distance);
                        self.combat.hit_flash = self.combat.hit_flash.max(0.3);
                    }
                    Some(i) => {
                        let form = actors.borrow().placed[i].form_id;
                        // The knockdown's roll (`Self::roll`, on its field: the actors are held).
                        let kd_roll = {
                            self.vats_rng ^= self.vats_rng << 13;
                            self.vats_rng ^= self.vats_rng >> 17;
                            self.vats_rng ^= self.vats_rng << 5;
                            (self.vats_rng % 1_000_000) as f32 / 1_000_000.0
                        };
                        let v = if running { self.game.rules_blast(by, weapon, form, h.damage, 1.0, kd_roll) } else { None };
                        if let Some(ref hr) = v {
                            if hr.dt > 0.5 && by == 0x14 {
                                self.last_enemy_dt = Some((i, hr.grazed, 5.5));
                            }
                        }
                        let mut a = actors.borrow_mut();
                        let name = a.placed[i].name.clone();
                        let s = &mut a.states[i];
                        let was_dead = s.dead;
                        match &v {
                            Some(v) => {
                                s.max_health = v.max.max(1.0);
                                s.health = v.health.max(0.0);
                                s.dead = v.died || (s.dead && v.health <= 0.0);
                            }
                            None => {
                                s.health -= h.damage;
                                s.dead = s.dead || s.health <= 0.0;
                            }
                        }
                        let (dead, pos) = (s.dead, s.pos);
                        drop(a);
                        crate::info!("Blast on {name}: {:.0} damage ({:.0} away){}", v.as_ref().map_or(h.damage, |v| v.dealt), h.distance, if dead && !was_dead { ", killed" } else { "" });
                        if let Some(xp) = v.as_ref().map(|v| v.xp).filter(|x| *x > 0.0) {
                            crate::info!("XP: +{xp:.0} for {name} (NVForever)");
                        }
                        if dead && !was_dead {
                            if by == 0x14 {
                                self.combat.kills += 1;
                            }
                            // A blast with a weapon behind it may take the part facing it.
                            if weapon != 0 {
                                let part = Self::nearest_part_name(actors, &self.combat.parts, i, at);
                                self.gore_events.push(crate::gamegore::GoreEvent { actor: i, part, bone: None, corpse: false, on_hit: crate::gamegore::weapon_on_hit(weapon), dir: Vec3::new(push.x, push.y, 0.0).normalize_or_zero(), scripted: None, by_player: by == 0x14 });
                            }
                            self.pending_rag.push(i);
                            // Thrown by it: off along the push and up [design: more for a
                            // stronger EXPL force and a nearer body].
                            let near = 1.0 - (h.distance / 600.0).clamp(0.0, 0.8);
                            let speed = (300.0 + h.force * 0.5).min(900.0) * near;
                            self.rag_blast.insert(i, Vec3::new(push.x, push.y, 0.0).normalize_or_zero() * speed + Vec3::Z * speed * 0.6);
                            if let Some(g) = self.gai.as_mut() {
                                g.drop_actor(form);
                            }
                            self.sound.creature(form, "death", pos, self.eye, dir);
                        } else if !dead && by == 0x14 {
                            // It knows who threw it (and NVForever's reaction follows).
                            self.hits_to_react.push((form, 0x14, self.body.pos.to_array()));
                            self.combat.arms.hostile.entry(form).or_insert(None);
                            self.combat.peaceful.remove(&form);
                            self.sound.creature(form, "hit", pos, self.eye, dir);
                        }
                    }
                }
            }
        }
        // The flights that ended: a mine that came to rest is laid, the rest are gone.
        let mut kept = Vec::new();
        for (k, f) in std::mem::take(&mut self.flights).into_iter().enumerate() {
            if f.p.alive {
                kept.push(f);
            } else if let Some(&(_, point, normal)) = settled.iter().find(|s| s.0 == k) {
                crate::info!("A mine is laid at ({:.0}, {:.0}, {:.0})", point.x, point.y, point.z);
                if self.mines.len() >= crate::gamemines::MAX_MINES {
                    self.mines.remove(0);
                }
                self.mines.push(crate::gamemines::Mine::new(f, place, point, normal));
            }
        }
        self.flights = kept;
        // Their models where they are.
        {
            let mut a = actors.borrow_mut();
            for f in &self.flights {
                if let Some(m) = &f.model {
                    a.objects.push(nvv_render::actors::SwapObject { place, world: f.matrix(self.eye), model: m.clone(), texture: None, shown: true });
                }
            }
        }
        for at in struck_flesh {
            self.add_impact("organic", at);
        }
        for (at, land) in world_impacts {
            self.add_impact(if land { "dirt" } else { "stone" }, at);
        }
    }

    /// An effect's texture (an explosion's fireball), read on first use.
    fn effect_texture(cache: &mut HashMap<String, Option<usize>>, renderer: &mut nvv_render::Renderer, tex: &str) -> Option<usize> {
        if let Some(t) = cache.get(tex) {
            return *t;
        }
        let bytes = nvv_cooked::read_texture(Path::new(config::cooked_dir()), tex);
        let t = bytes.and_then(|b| {
            let gl = &renderer.gl;
            renderer.textures.load_dds(gl, tex, &b, 0)
        });
        cache.insert(tex.to_string(), t);
        t
    }

    /// A uniform roll in [0, 1) from New Vitas's own small generator.
    fn roll(&mut self) -> f32 {
        self.vats_rng ^= self.vats_rng << 13;
        self.vats_rng ^= self.vats_rng >> 17;
        self.vats_rng ^= self.vats_rng << 5;
        (self.vats_rng % 1_000_000) as f32 / 1_000_000.0
    }

    /// The fight: the weapon (`armed` while it is out; `pull` the trigger pressed this
    /// frame, `reload` the reload button), creatures, the player's death and return.
    fn fight(&mut self, dir: Vec3, armed: bool, pull: bool, reload: bool, dt: f32) {
        self.flash_left = (self.flash_left - dt).max(0.0);
        for x in self.impacts.iter_mut() {
            x.2 += dt;
        }
        self.impacts.retain(|x| x.2 < x.3);
        for (at, miss) in std::mem::take(&mut self.impact_queue) {
            match miss {
                None => self.add_impact("organic", at),
                Some(d) => {
                    if let Some((p, land)) = self.ray_hit(at, d, 3000.0) {
                        self.add_impact(if land { "dirt" } else { "stone" }, p - d * 4.0);
                    }
                }
            }
        }
        self.sync_gun_if_needed();
        if let Some(cd) = crate::gamecombat::data() {
            self.kick.recover(&cd.tuning, dt);
        }
        self.nav.update(self.here(), self.body.pos, &spawn_job);
        let melee_reach = self.gun.def.melee;
        let (pull, reload) = if melee_reach.is_some() { (false, false) } else { (pull, reload) };
        let loaded = self.ammo_pool().first().copied();
        // A thrown explosive with a fuse (dynamite, a grenade) is lit by the press and held
        // while R is: its fuse burns in the hand and it leaves when R is let go, with what
        // is left of the fuse; held past the fuse, it goes off in the hand (2026-12-01: it
        // left at the press, its whole fuse to burn).
        let pull = if self.gun.def.thrown && melee_reach.is_none() {
            let fuse = self.game.flying_shot(self.gun.def.id, loaded).map_or(0.0, |(p, _)| p.alt_trigger_timer);
            let held = self.trigger_held && armed && self.combat.dead_for.is_none();
            let fresh_pull = pull && !self.gun.was_trigger_down();
            match self.cook {
                None if fresh_pull && fuse > 0.0 && self.gun.mag > 0 && self.gun.ready() => {
                    self.cook = Some(0.0);
                    crate::info!("{}: lit ({fuse:.1} s fuse); let R go to throw", self.gun.def.name);
                    false
                }
                Some(t) if held => {
                    let t = t + dt;
                    if t >= fuse {
                        crate::info!("{}: held past its fuse, it goes off in the hand", self.gun.def.name);
                        self.cook = None;
                        self.throw_cooked = Some(t);
                        true
                    } else {
                        self.cook = Some(t);
                        false
                    }
                }
                Some(t) => {
                    self.cook = None;
                    self.throw_cooked = Some(t);
                    true
                }
                None => fresh_pull && fuse <= 0.0,
            }
        } else {
            self.cook = None;
            pull
        };
        let gev = self.gun.update(pull, reload, armed && self.combat.dead_for.is_none(), self.speed, dt / self.turbo);
        self.sync_ammo();
        let mut shot = None;
        for e in &gev {
            self.sound.gun_with_silence(&self.gun.def, e, self.gun.silenced);
            match e {
                nvv_game::weapon::GunEvent::Shot => {
                    shot = Some(self.gun.def.damage);
                    let spent = self.gun.last_shot_spent();
                    self.player_shot_effects(spent);
                }
                nvv_game::weapon::GunEvent::ReloadStart => crate::info!("Reloading ({} left in reserve)", self.gun.reserve),
                nvv_game::weapon::GunEvent::Jammed => crate::info!("Weapon jammed ({})", self.gun.def.name),
                nvv_game::weapon::GunEvent::Dry => crate::info!("Out of ammunition"),
                _ => {}
            }
        }
        // A melee weapon swings (R: a swing, held: a power attack; a press during a swing
        // chains the next at its clip's `a:` key) and strikes at the clip's `Hit` key,
        // along the view within its reach.
        if let Some(reach) = melee_reach {
            shot = self.melee_frame(reach, armed && self.combat.dead_for.is_none(), dt / self.turbo);
        } else {
            self.swing = None;
        }
        // The shot leaves in the gun's spread cone (modded weapon + loaded ammo Spread Mod +
        // bloom + stance + spread perks), each projectile/pellet on its own ray, plus camera recoil kick.
        if shot.is_some() && melee_reach.is_none() {
            let moving = self.speed > 20.0;
            let running = self.speed > 0.7 * nvv_phys::RUN_SPEED;
            let airborne = !self.body.on_ground;
            let bloom = self.kick.bloom;
            if let Some(cone) = self.game.player_spread(self.gun.def.id, self.aim > 0.5, moving, running, self.sneaking, airborne, bloom, loaded) {
                let n = self.game.shot_pellets(self.gun.def.id, loaded);
                let f = dir.normalize_or(Vec3::Y);
                self.combat.pellets = (0..n)
                    .map(|_| {
                        let (u1, u2) = (self.roll(), self.roll());
                        Vec3::from(fnv_combat::spread::spread_dir([f.x, f.y, f.z], cone, u1, u2))
                    })
                    .collect();
                self.last_cone = cone;
            }
            self.since_shot = 0.0;
            if let (Some(cd), Some(w)) = (crate::gamecombat::data(), self.game.modded_weapon_stats(self.gun.def.id)) {
                let interval = (self.gun.def.delay / self.gun.attack_rate.max(0.25)).max(0.025);
                let (r1, r2) = (self.roll(), self.roll());
                let mut i = 0;
                let vk = self.kick.shot(&cd.tuning, &w, interval, &mut || {
                    let v = if i == 0 { r1 } else { r2 };
                    i += 1;
                    v
                });
                let steady = if self.aim > 0.5 { 0.7 } else { 1.0 };
                self.pitch = (self.pitch + vk.pitch_deg.to_radians() * steady).clamp(-PITCH_LIMIT, PITCH_LIMIT);
                self.yaw -= vk.yaw_deg.to_radians() * steady;
            }
            // A shot that flies (a grenade, a missile, a plasma bolt, a spear) leaves as
            // NVForever's projectiles instead of striking at once.
            if self.game.flying_shot(self.gun.def.id, loaded).is_some() {
                let lines = std::mem::take(&mut self.combat.pellets);
                self.launch(dir, lines);
                shot = None;
            }
        }
        self.fly(dir, dt);
        let rolls: Vec<f32> = (0..24).map(|_| self.roll()).collect();
        let Some(actors) = &self.actors else { return };
        let place = self.here();
        let scene = &self.scene;
        let ground = |x: f32, y: f32| if matches!(place, Place::Exterior(_)) { scene.height_at(x, y) } else { None };
        // A line of sight: over the landscape (outside) and through no collision.
        let coll = &mut self.collision;
        let outside = matches!(place, Place::Exterior(_));
        let mut sight = |a: Vec3, b: Vec3| {
            if outside {
                let n = ((b - a).length() / 256.0).ceil().max(1.0) as i32;
                for k in 1..n {
                    let p = a.lerp(b, k as f32 / n as f32);
                    if scene.height_at(p.x, p.y).is_some_and(|h| h > p.z) {
                        return false;
                    }
                }
            }
            coll.sight_clear(a, b)
        };
        let ev = if self.live.is_some() {
            // A conversation holds the fight, as NVForever's game is held behind it; the
            // actors near go on breathing (their clips would stand still otherwise).
            let mut a = actors.borrow_mut();
            for i in 0..a.placed.len() {
                if a.placed[i].place == place && !a.states[i].dead && !a.hidden.contains(&i) && a.states[i].pos.distance(self.body.pos) < nvv_render::actors::ACTOR_DISTANCE {
                    a.states[i].anim_t += dt;
                }
            }
            drop(a);
            nvv_game::combat::Events::default()
        } else {
            self.combat.update(&mut actors.borrow_mut(), place, self.eye, dir, self.body.pos, shot, dt, &ground, Some(&self.nav), &mut sight)
        };
        let mut ev = ev;
        // Actors fighting each other (NVForever's combat targets): each blow or shot that
        // reached its mark is dealt by the game's rules at a body part of the target, so a
        // kill falls, and takes its limb, as the player's do (the died loop's gore reads the
        // game's last hit) [NVForever combat-rules.md, dismemberment.md §2].
        for (k, h) in std::mem::take(&mut ev.npc_hits).into_iter().enumerate() {
            let (pick_roll, roll) = (rolls[(k * 2 + 3) % rolls.len()], rolls[(k * 2 + 4) % rolls.len()]);
            let (attacker, target, part, gun_sound, at, name, victim) = {
                let a = actors.borrow();
                let parts = self.combat.parts.get(&a.placed[h.target].skeleton).filter(|p| !p.is_empty());
                let pick = parts.map(|p| p[(pick_roll * p.len() as f32) as usize % p.len()].name.clone()).unwrap_or_else(|| "Torso".into());
                let sound = h.weapon.filter(|_| h.shot).and_then(|w| self.combat.arms.guns.get(&w)).map(|g| (g.files.clone(), g.min, g.max));
                (a.placed[h.attacker].form_id, a.placed[h.target].form_id, pick, sound, a.states[h.attacker].pos, a.placed[h.attacker].name.clone(), a.placed[h.target].name.clone())
            };
            if let Some((files, min, max)) = gun_sound {
                self.sound.effect_at(&files, at + Vec3::new(0.0, 0.0, 110.0), min, max, self.eye, dir, 1.0);
            } else {
                self.sound.creature(attacker, "attack", at, self.eye, dir);
            }
            if h.raw <= 0.0 || !self.game.running() {
                continue;
            }
            let done = h.weapon.and_then(|w| self.game.rules_hit(attacker, w, None, target, &part, 1.0, 1, false, false, roll, false, 1.0));
            let done = done.or_else(|| self.game.rules_blow_on(attacker, target, h.raw, &part));
            if let Some(r) = done {
                crate::info!("NPC fight: {name} hits {victim} ({part}) for {:.1}, health {:.0}{}", r.dealt, r.health, if r.died { ", killed" } else if r.crippled { ", crippled" } else { "" });
                let a = actors.borrow();
                let hit_at = a.bounds(h.target).map_or(a.states[h.target].pos, |b| b.0);
                drop(a);
                self.sound.creature(target, if r.died { "death" } else { "hit" }, hit_at, self.eye, dir);
            }
        }
        if self.game.running() {
            // The player's hits: NVForever's health decides who lives (and gives the XP).
            let mut a = actors.borrow_mut();
            // The game's damage formula when its rules are in (skill, condition, criticals,
            // DT and DR, the part, sneak attacks, perks); else the cooked damage.
            let rules = crate::gamecombat::data().is_some() && self.game.weapon_stats(self.gun.def.id).is_some();
            let mut views = Vec::new();
            let mut weapon_broke: Vec<(usize, u32)> = Vec::new();
            if rules {
                for (k, ph) in ev.part_hits.iter().enumerate() {
                    let r = a.placed[ph.actor].form_id;
                    // A shot at the weapon in its hand (`crate::gamedisarm`): the weapon takes
                    // the hit, the actor is not hurt; at 0 it falls.
                    if ph.part == WEAPON_PART {
                        let held = self.combat.arms.hostile.get(&r).copied().flatten().or_else(|| self.game.equipped_gun(r, &self.combat.arms.guns));
                        if let Some(w) = held {
                            let points = self.gun.def.damage * ph.landed.max(1) as f32 / ph.projectiles.max(1) as f32;
                            match self.game.npc_weapon_hit(r, w, points) {
                                Some((before, after, broke)) => {
                                    crate::info!("Hit {}'s weapon ({w:08X}) for {points:.1}: condition {:.0}% -> {:.0}%{}", a.placed[ph.actor].name, before * 100.0, after * 100.0, if broke { ", broken" } else { "" });
                                    if broke {
                                        weapon_broke.push((ph.actor, r));
                                    }
                                }
                                None => crate::info!("Hit {}'s weapon ({w:08X}): it does not wear", a.placed[ph.actor].name),
                            }
                        }
                        continue;
                    }
                    // A melee strike's power attack bonus.
                    let scale = if melee_reach.is_some() && !ph.vats { self.strike_scale } else { 1.0 };
                    let (weapon, loaded) = ph.source.unwrap_or_else(|| (self.gun.def.id, self.ammo_pool().first().copied()));
                    let mut last = None;
                    for pellet in 0..ph.landed {
                        let roll = rolls[(k + pellet as usize) % rolls.len()];
                        let Some(h) = self.game.rules_hit(0x14, weapon, loaded, r, &ph.part, ph.mult, ph.projectiles, ph.sneak, ph.vats, roll, ph.unaware, scale) else { break };
                        if h.dt > 0.5 {
                            self.last_enemy_dt = Some((ph.actor, h.grazed, 5.5));
                        }
                        if h.critical || h.sneak || h.crippled {
                            crate::info!("Hit {} ({}): {:.1} damage{}{}{} (DT {:.0}, DR {:.0})", a.placed[ph.actor].name, if ph.part.is_empty() { "body" } else { &ph.part }, h.dealt, if h.critical { ", critical" } else { "" }, if h.sneak { ", sneak attack" } else { "" }, if h.crippled { ", crippled" } else { "" }, h.dt, h.dr);
                        }
                        // The player's critical says so in the corner (NVForever's words,
                        // as its `critical_hit_note`; the original's are not in the data).
                        if h.critical && pellet == 0 {
                            let name = &a.placed[ph.actor].name;
                            let line = if h.sneak { format!("Sneak attack critical on {name}") } else { format!("Critical hit on {name}") };
                            if !self.notices.iter().any(|n| n.0 == line) && self.notices.len() < 4 {
                                self.notices.push_back((line, NOTICE_TIME));
                            }
                        }
                        let died = h.died;
                        last = Some(h);
                        if died {
                            break;
                        }
                    }
                    // A melee blow that landed: the special move's effect, then the
                    // Knockdown Chance perks (Super Slam) on one that did not kill.
                    if melee_reach.is_some() && !ph.vats && last.is_some() {
                        if let Some(mv) = self.special_move.take() {
                            self.game.special_move_lands(mv, r);
                        }
                        if last.as_ref().is_some_and(|h| !h.died) {
                            self.game.perk_knockdown(weapon, r, rolls[(k + 7) % rolls.len()]);
                        }
                    }
                    if let Some(h) = last {
                        views.push((ph.actor, crate::gameitems::HitView { health: h.health, max: h.max, died: h.died, xp: h.xp }));
                    }
                }
            } else {
                for &(i, dmg, head) in &ev.dealt {
                    let r = a.placed[i].form_id;
                    if let Some(h) = self.game.player_hit(r, self.gun.def.id, dmg, head, self.sneaking) {
                        views.push((i, h));
                    }
                }
            }
            // The hits as NVForever counts them (the log), and the living struck for its
            // reaction (below).
            let mut struck_alive: Vec<(u32, u32, [f32; 3])> = Vec::new();
            for (i, h) in &views {
                crate::info!("Hit {}: {:.0} of {:.0} health left (NVForever){}", a.placed[*i].name, h.health.max(0.0), h.max, if h.died { ", killed" } else { "" });
                if !h.died {
                    struck_alive.push((a.placed[*i].form_id, 0x14, self.body.pos.to_array()));
                }
            }
            self.hits_to_react.extend(struck_alive);
            for (i, h) in views {
                let s = &mut a.states[i];
                s.max_health = h.max.max(1.0);
                s.health = h.health.max(0.0);
                let was_dead = s.dead;
                if h.died {
                    s.dead = true;
                } else if h.health > 0.0 && s.dead {
                    // New Vitas's own count would have killed it; NVForever's health has it
                    // standing. Its fall is undone too: the fight had begun tipping it over in
                    // this very frame, and an actor part-fallen and alive counts as out cold
                    // and is left alone for good (wounded raiders stood frozen, 2026-11-30).
                    s.dead = false;
                    if !self.out_cold.contains_key(&i) {
                        s.fall = 0.0;
                    }
                    self.combat.kills = self.combat.kills.saturating_sub(1);
                }
                let dead = s.dead;
                if dead != was_dead || h.died {
                    if dead && !was_dead {
                        self.combat.kills += 1;
                        self.decal_casts.push(nvv_game::decals::Cast { at: a.states[i].pos, dir: Vec3::ZERO, marks: 1, size: 90.0 });
                    }
                    for x in ev.hit_actors.iter_mut().filter(|x| x.0 == i) {
                        x.1 = dead;
                    }
                }
                if h.xp > 0.0 {
                    crate::info!("XP: +{:.0} for {} (NVForever)", h.xp, a.placed[i].name);
                }
            }
            drop(a);
            // Carried out in `disarm_frame` (the actors are held here).
            for (_, r) in weapon_broke {
                crate::gamedisarm::note_broken(r);
            }
            // One entry per actor struck (a shotgun's pellets each struck it): a kill is
            // one death, one ragdoll and one cry (the log, 2026-12-01: a kill by seven
            // pellets fell seven times).
            let mut once: Vec<(usize, bool)> = Vec::new();
            for &(i, killed) in &ev.hit_actors {
                match once.iter_mut().find(|x| x.0 == i) {
                    Some(x) => x.1 |= killed,
                    None => once.push((i, killed)),
                }
            }
            ev.hit_actors = once;
            // The hits on the player by the game's rules: a gunman's shot with its weapon
            // and skill, a creature's blow, each through the player's armour (DT, DR);
            // while V.A.T.S.'s shots go off the player takes the game's share of a hit
            // (fVATSPlayerDamageMult; 0.75 in New Vegas when the load order sets none).
            let vats_mult = if self.vats.mode == nvv_game::vats::Mode::Firing {
                *self.vats_damage.get_or_insert_with(|| self.game.setting("fVATSPlayerDamageMult", 0.75) as f32)
            } else {
                1.0
            };
            let player_rules = crate::gamecombat::data().is_some();
            if player_rules {
                let blocking = self.block > 0.45 && self.combat.dead_for.is_none() && !self.holstered;
                let facing = [self.yaw.cos(), self.yaw.sin()];
                let mut any_blocked = false;
                let mut any_staggered = false;
                let a = actors.borrow();
                let mut flying = Vec::new();
                for (k, &(i, hit, dmg)) in ev.npc_shots.iter().enumerate() {
                    let f = a.placed[i].form_id;
                    let w = self.combat.arms.hostile.get(&f).copied().flatten();
                    let roll = rolls[(k + 7) % rolls.len()];
                    // A weapon whose shot flies: the shot leaves now and its hit, if any,
                    // is where it lands.
                    if let Some(w) = w.filter(|w| self.game.flying_shot(*w, None).is_some()) {
                        flying.push((i, f, w, NpcShot::Gun { hit, roll }));
                        continue;
                    }
                    if !hit {
                        continue;
                    }
                    let done = w.and_then(|w| self.game.rules_hit(f, w, None, 0x14, "Torso", 1.0, 1, false, false, roll, false, vats_mult));
                    if done.is_none() {
                        let from_front = fnv_combat::damage::from_front(facing, (self.body.pos - a.states[i].pos).to_array());
                        let (_, blk, stg) = self.game.rules_blow_with_block(f, dmg / nvv_game::arms::NPC_DAMAGE, blocking, from_front, false, vats_mult).unwrap_or((0.0, false, false));
                        any_blocked |= blk;
                        any_staggered |= stg;
                    }
                }
                for (k, &(i, group)) in ev.bite_actors.iter().enumerate() {
                    let raw = ev.bites.get(k).map_or(0.0, |b| b.1);
                    let from_front = fnv_combat::damage::from_front(facing, (self.body.pos - a.states[i].pos).to_array());
                    let (_, blk, stg) = self.game.creature_blow_with_block(a.placed[i].form_id, raw, group, blocking, from_front, vats_mult);
                    any_blocked |= blk;
                    any_staggered |= stg;
                }
                for (k, &(i, weapon, attack)) in ev.npc_attacks.iter().enumerate() {
                    let actor = a.placed[i].form_id;
                    match attack {
                        nvv_game::arms::Attack::Throw { .. } => flying.push((i, actor, weapon, NpcShot::Throw)),
                        nvv_game::arms::Attack::Melee { .. } => {
                            let roll = rolls[(k + 11) % rolls.len()];
                            let from_front = fnv_combat::damage::from_front(facing, (self.body.pos - a.states[i].pos).to_array());
                            if let Some((hit, blk, stg)) = self.game.rules_melee_on_player(actor, weapon, roll, blocking, from_front, vats_mult) {
                                any_blocked |= blk;
                                any_staggered |= stg;
                                crate::info!("NPC attack: {} strikes with {weapon:08X} for {:.1}{}", a.placed[i].name, hit.dealt, if blk { " (blocked)" } else if stg { " (staggered!)" } else { "" });
                            }
                        }
                    }
                }
                drop(a);
                if any_blocked {
                    self.blocked_at = self.seconds;
                    self.sound.player("menu_focus", 1, 0.75);
                    crate::info!("Block: reduced incoming close-quarters blow");
                }
                if any_staggered {
                    self.pitch = (self.pitch + 0.07).clamp(-PITCH_LIMIT, PITCH_LIMIT);
                    self.sound.player("impact_flesh", 1, 0.6);
                    crate::info!("Block: power attack staggered the player");
                }
                // Launched with the flights' next step.
                self.npc_launch.extend(flying);
            }
            // The hits on the player: NVForever's health, its maximum by its rules.
            if self.health_seen >= 0.0 && !player_rules {
                let taken = self.health_seen - self.combat.health;
                if taken > 0.0 {
                    // While V.A.T.S.'s shots go off the player takes a share of the damage
                    // (the game's fVATSPlayerDamageMult: 0.75 in FalloutNV.esm and by default).
                    self.game.hurt_player(None, taken * vats_mult);
                }
            }
            if let Some((h, m)) = self.game.player_health() {
                self.combat.max_health = m.max(1.0);
                self.combat.health = h.min(self.combat.max_health);
                if h <= 0.0 && self.combat.dead_for.is_none() {
                    self.combat.dead_for = Some(0.0);
                } else if h > 0.0 && self.combat.dead_for == Some(0.0) {
                    self.combat.dead_for = None;
                    ev.player_died = false;
                }
                // A hit taken: blood on the screen, more for a larger share of the health.
                if self.health_seen >= 0.0 && self.combat.health < self.health_seen - 0.5 && self.combat.dead_for.is_none() {
                    let lost = self.health_seen - self.combat.health;
                    if let Some(b) = self.blood.as_mut() {
                        b.hurt(lost, self.combat.max_health);
                    }
                }
                self.health_seen = self.combat.health;
            }
        }
        {
            let a = actors.borrow();
            for &(i, killed) in &ev.hit_actors {
                let at = a.bounds(i).map_or(a.states[i].pos, |b| b.0);
                self.sound.player("impact_flesh", 3, 0.5);
                self.sound.creature(a.placed[i].form_id, if killed { "death" } else { "hit" }, at, self.eye, dir);
            }
            for &(i, _) in &ev.bite_actors {
                self.sound.creature(a.placed[i].form_id, "attack", a.states[i].pos, self.eye, dir);
            }
            for &(i, hit, dmg) in &ev.npc_shots {
                if let Some(g) = self.combat.arms.gun_of(a.placed[i].form_id) {
                    let (files, min, max) = (g.files.clone(), g.min, g.max);
                    self.sound.effect_at(&files, a.states[i].pos + Vec3::new(0.0, 0.0, 110.0), min, max, self.eye, dir, 1.0);
                }
                if hit {
                    crate::info!("{} shoots: hit, -{dmg:.0}, player health {:.0}", a.placed[i].name, self.combat.health);
                }
            }
            if ev.npc_shots.iter().any(|s| s.1) {
                self.combat.hit_flash = self.combat.hit_flash.max(0.2);
            }
        }
        // The shots' impacts: blood where an actor was struck, dust or sparks where the
        // world was.
        {
            let spots: Vec<Vec3> = {
                let mut a = actors.borrow_mut();
                ev.struck
                    .iter()
                    .filter_map(|&(i, bone)| {
                        let bw = bone.and_then(|b| a.bones_world(i).and_then(|(_, bones)| bones.get(b).map(|m| m.w_axis.truncate())));
                        bw.or_else(|| a.bounds(i).map(|x| x.0))
                    })
                    .collect()
            };
            // Placed at the next frame's fight (the actors are borrowed here).
            self.impact_queue.extend(spots.into_iter().map(|at| (at, None)));
            // A shot that struck no actor may strike a loose object first (nothing solid
            // before it): the game hears of it (its OnHit / OnHitWith blocks: the
            // sarsaparilla bottles of Back in the Saddle), and one that moves is knocked
            // off along the shot.
            let mut world_misses = Vec::new();
            for d in ev.misses.iter().copied() {
                // An explosive on the line (a grenade in the air, a mine) goes off: looked
                // at in the next step's flights (`fly`; the actors are borrowed here).
                self.explosive_shots.push((self.eye, d));
                let hit = self.loose.pick(&self.loose_near, self.eye, d, 6000.0, |_| true).filter(|&(_, t, _)| t < 3.0 || self.collision.sight_clear(self.eye, self.eye + d * (t - 2.0)));
                match hit {
                    Some((k, _, at)) => self.loose_shots.push((k, d, at)),
                    None => world_misses.push(d),
                }
            }
            self.impact_queue.extend(world_misses.into_iter().map(|d| (self.eye, Some(d))));
        }
        // The killed fall as ragdolls (started after the fight, `ragdoll_frame`), shoved
        // at the part the killing hit struck.
        {
            let a = actors.borrow();
            for ph in &ev.part_hits {
                if ph.part.is_empty() {
                    continue;
                }
                let skel = &a.placed[ph.actor].skeleton;
                if let Some(p) = self.combat.parts.get(skel).and_then(|ps| ps.iter().find(|p| p.name == ph.part)) {
                    self.kill_bone.insert(ph.actor, p.bone);
                }
            }
        }
        // A kill by the player's hit may take a part, and so may a shot at a corpse.
        {
            let a = actors.borrow();
            let killed_now: std::collections::HashSet<usize> = ev.hit_actors.iter().filter(|h| h.1).map(|h| h.0).collect();
            let on_hit = crate::gamegore::weapon_on_hit(self.gun.def.id);
            let mut gored = std::collections::HashSet::new();
            for ph in &ev.part_hits {
                if killed_now.contains(&ph.actor) && gored.insert(ph.actor) {
                    self.gore_events.push(crate::gamegore::GoreEvent { actor: ph.actor, part: Some(ph.part.clone()), bone: None, corpse: false, on_hit, dir, scripted: None, by_player: true });
                }
            }
            for &(i, bone) in &ev.corpse_hits {
                if i < a.states.len() && a.states[i].dead && !killed_now.contains(&i) {
                    self.gore_events.push(crate::gamegore::GoreEvent { actor: i, part: None, bone, corpse: true, on_hit, dir, scripted: None, by_player: true });
                }
            }
        }
        self.pending_rag.extend(ev.hit_actors.iter().filter(|h| h.1).map(|h| h.0));
        let killed: Vec<u32> = {
            let a = actors.borrow();
            ev.hit_actors.iter().filter(|h| h.1).map(|h| a.placed[h.0].form_id).collect()
        };
        for id in killed {
            if self.game.running() {
                // NVForever's hit already killed it, gave the XP and ran its death.
                if let Some(g) = self.gai.as_mut() {
                    g.drop_actor(id);
                }
                continue;
            }
            // NVForever hears of it (quests that wait on a death, OnDeath scripts).
            if self.game.killed(id) {
                crate::info!("Game layer: {:08X} killed by the player", id);
            }
            if let Some(g) = self.gai.as_mut() {
                g.drop_actor(id);
            }
            let xp = self.xp_rules.worth(id);
            let up = self.xp_rules.gain(&mut self.progress, xp);
            if up > 0 {
                let int = self.xp_rules.special.get(4).copied().unwrap_or(5);
                self.progress.points += up * nvv_game::xp::points_per_level(int);
                let before = self.combat.max_health;
                self.combat.max_health = self.xp_rules.max_health(self.progress.level);
                self.combat.health += self.combat.max_health - before;
                crate::info!("Level up: level {}, health {:.0}", self.progress.level, self.combat.max_health);
                self.toast = Some((format!("Level {}!", self.progress.level), 3.0));
            } else if xp > 0 {
                self.toast = Some((format!("+{xp} XP"), 1.5));
            }
        }
        // New Vitas's own count (no rules: the rules' lines are above).
        if !self.game.running() {
            for (name, left, killed) in &ev.hits {
                crate::info!("Hit {name}: {left:.0} health left{}", if *killed { ", killed" } else { "" });
            }
        }
        let t = crate::now_us();
        let had_hits = self.hits_to_react.len();
        self.hit_reactions(&ev.cower);
        if crate::now_us().saturating_sub(t) > 12_000 {
            // Where it went (gamecombat::DETECT_PARTS), to find what is slow on the Vita.
            let mut parts = String::new();
            for (k, us) in crate::gamecombat::DETECT_US.iter().enumerate() {
                let us = us.load(std::sync::atomic::Ordering::Relaxed);
                if us >= 300 {
                    parts.push_str(&format!(" {} {:.1}", crate::gamecombat::DETECT_PARTS[k], us as f32 / 1000.0));
                }
            }
            crate::info!("Detection: {} of {} measured, {had_hits} hits, {} cower:{parts}", self.detect_done, self.detect_people.len(), ev.cower.len());
        }
        for us in &crate::gamecombat::DETECT_US {
            us.store(0, std::sync::atomic::Ordering::Relaxed);
        }
        slow_step("detection and hit reactions", t);
        for (name, dmg) in &ev.bites {
            crate::info!("{name} attacks up close: -{dmg:.0}, player health {:.0}", self.combat.health);
        }
        if ev.player_died {
            crate::info!("Player died ({} kills so far)", self.combat.kills);
        }
        if self.death_clock.is_some_and(|t| t >= self.death_shot.reload) {
            // As the original: the last save is loaded.
            if let Some(s) = nvv_game::saves::list(&saves_root()).into_iter().next() {
                crate::info!("Player died: loading {} ({})", s.meta.kind.label(), s.meta.place);
                self.relaunch(Some(&s.dir));
                return;
            }
            self.combat.respawn();
            if std::mem::take(&mut self.player_rag) {
                if let Ok(mut r) = self.ragdolls.lock() {
                    r.remove(PLAYER_RAG);
                }
                if let Some(b) = self.player_body.as_mut() {
                    b.set_mut().ragdoll.remove(&0);
                }
            }
            self.death_spin = 0.0;
            self.game.revive_player();
            self.breath.under = false;
            self.drowning_damage = 0.0;
            self.health_seen = -1.0;
            if let Some((_, mut w, ..)) = self.inside.take() {
                w.clear(&mut self.renderer);
            }
            self.switch_world(main_world());
            self.collision.set_space(nvv_phys::Space::Exterior(main_world()));
            self.body = nvv_phys::Character::new(self.start + Vec3::new(0.0, 0.0, 40.0));
            self.eye = self.body.eye();
            self.land_on_ground = true;
            crate::info!("Player back at the start");
        }
    }

    /// The HUD: crosshair, what CROSS would do, and a passing place name.
    fn hud(&mut self, dt: f32) {
        // A loading screen while an interior is still coming in, or the cells a fast travel
        // leads to (up to 12 s), as the game shows its loading screens.
        let interior_loading = self.inside.as_ref().is_some_and(|i| !i.3);
        if let Some(t) = self.travel_loading {
            let settled = match &self.scene {
                Loaded::Streamed(w, _) => w.settled(self.body.pos),
                _ => true,
            };
            if settled || t.elapsed().as_secs_f32() > 12.0 {
                self.travel_loading = None;
            }
        }
        // A new game: until the opening has moved the player (at most 60 s).
        if self.opening_wait.is_some_and(|t| t.elapsed().as_secs_f32() > 60.0) {
            crate::warn!("New game: the opening did not move the player in 60 s; the game goes on where the player is");
            self.opening_wait = None;
        }
        let loading_now = interior_loading || self.travel_loading.is_some() || self.opening_wait.is_some() || self.waiting_for_saved_game();
        if loading_now && !self.loading_was {
            let seed = (crate::now_us() / 1000) as usize;
            self.loading_art.pick(&mut self.renderer, seed);
        }
        self.loading_was = loading_now;
        let loading_now = loading_now && self.loading_art.ready();
        use nvv_render::ui::{Align, AMBER};
        // Target and health first (the borrows of the actors end before the UI's).
        let compass_marks = self.compass_marks(dt);
        self.hud_needs_in -= dt;
        if self.hud_needs_in <= 0.0 {
            self.hud_needs_in = 0.25;
            let now = self.game.hud_needs();
            if now != self.hud_needs {
                const WORDS: [&str; 5] = ["H20", "FOD", "SLP", "RAD", "LMB"];
                let shown: Vec<String> = WORDS.iter().zip(now.iter()).filter_map(|(w, l)| l.map(|l| format!("{w} {l:?}"))).collect();
                crate::info!("HUD needs: {}", if shown.is_empty() { "none".to_string() } else { shown.join(", ") });
            }
            self.hud_needs = now;
        }
        let enemy_view = self.enemy_bar_view(dt);
        if self.sneaking {
            self.sneak_check -= dt;
            if self.sneak_check <= 0.0 {
                self.sneak_check = 0.25;
                let w = if self.game.running() {
                    self.game.sneak_word()
                } else {
                    match self.combat.danger {
                        0 => nvv_game::hud::SneakWord::Hidden,
                        1 => nvv_game::hud::SneakWord::Caution,
                        _ => nvv_game::hud::SneakWord::Danger,
                    }
                };
                // New Vitas's own fight counts as the game's.
                let w = if self.combat.engaged > 0 { nvv_game::hud::SneakWord::Danger } else { w };
                if w != self.sneak_word {
                    crate::info!("HUD: sneak {}", w.text());
                }
                self.sneak_word = w;
            }
        }
        let sneak_view = (self.sneaking && self.walking).then_some(self.sneak_word);
        let target = self.combat.target.and_then(|i| {
            let a = self.actors.as_ref()?.borrow();
            let s = a.states[i];
            (!s.dead).then(|| (a.placed[i].name.clone(), s.health / s.max_health))
        });
        let (health, hit) = (self.combat.health / self.combat.max_health, self.combat.hit_flash > 0.0);
        let door = self.door.and_then(|i| self.interiors.as_ref().map(|d| d.doors[i].to));
        let door_name = door.map(|to| match to {
            Place::Interior(c) => self.interiors.as_ref().and_then(|d| d.interior(c)).map_or(String::new(), |i| if i.full.is_empty() { i.name.clone() } else { i.full.clone() }),
            Place::Exterior(_) => String::new(),
        });
        let npc_name = self.npc.and_then(|i| Some(self.actors.as_ref()?.borrow().placed[i].name.clone()));
        let npc_steal = self.sneaking
            && self.npc.and_then(|i| Some(self.actors.as_ref()?.borrow().placed[i].form_id)).is_some_and(|r| {
                // Asked once a second for the actor in reach.
                if self.steal_ok.0 != r || self.seconds - self.steal_ok.2 > 1.0 {
                    let ok = self.game.can_pickpocket(r);
                    self.steal_ok = (r, ok, self.seconds);
                }
                self.steal_ok.1
            });
        let corpse_name = self.corpse.and_then(|i| Some(self.actors.as_ref()?.borrow().placed[i].name.clone())).or_else(|| self.chest.map(|k| self.loot.containers[k].name.clone()));
        let stimpaks = self.items.stimpaks;
        // Cached ownership / lock checks for HUD target prompts.
        let item_id = self.item.filter(|_| self.holding.is_none()).map(|k| self.loose.objs[k].form_id);
        let chest_id = self.chest.filter(|_| self.corpse.is_none()).map(|k| self.loot.containers[k].id);
        let door_id = self.door.and_then(|i| self.interiors.as_ref().map(|d| d.doors[i].form_id));
        let bed_id = self.seat.and_then(|k| self.seats.get(k).filter(|t| self.seat_beds.contains(&t.0)).map(|t| t.0));
        let (item_owned, _) = item_id.map_or((false, None), |id| self.hover_owner_lock(id));
        let (chest_owned, chest_lock) = chest_id.map_or((false, None), |id| self.hover_owner_lock(id));
        let (door_owned, door_lock) = door_id.map_or((false, None), |id| self.hover_owner_lock(id));
        let bed_owned = bed_id.is_some_and(|id| self.hover_bed_owned(id));
        // The loose object the crosshair is on (an item: CROSS takes it), and where the
        // held one's grip is on the screen.
        let item_prompt = self.item.filter(|_| self.holding.is_none()).map(|k| (self.loose.objs[k].item, self.loose.name(k).trim_matches('-').to_string()));
        let held_at = self.loose_phys.grip_point().filter(|_| self.holding.is_some()).and_then(|p| {
            let c = self.last_viewproj * p.extend(1.0);
            (c.w > 1.0).then(|| ((c.x / c.w * 0.5 + 0.5) * 960.0, (1.0 - (c.y / c.w * 0.5 + 0.5)) * 544.0))
        });
        let pip_location = self.place_name(self.here());
        let wait_view = self.wait.as_ref().map(|w| (w.sleep, w.hours, w.passed, w.passing.is_some(), w.ends_at));
        let calendar = if wait_view.is_some() { self.game.calendar() } else { None };
        let clock_now = self.hour;
        // The pause menu's picked save, worked out before the interface is borrowed.
        // The pause menu's chosen save (the load page's, or the save page's under NEW SAVE;
        // on NEW SAVE what it will be), worked out before the interface is borrowed.
        let pause_details: Vec<String> = match self.pause.as_ref() {
            Some(Pause { save: Some((slots, sel)), .. }) => match sel.checked_sub(1).and_then(|k| slots.get(k)) {
                Some(s) => self.save_info(s).details,
                None => vec![format!("New save: Save {}", nvv_game::saves::next_number(&saves_root())), self.place_label(self.here())],
            },
            Some(p) => p.load.as_ref().and_then(|(slots, sel)| slots.get(*sel)).map(|s| self.save_info(s).details).unwrap_or_default(),
            None => Vec::new(),
        };
        let pip_pos = self.mojave_pos();
        let scope_nv = self.active_scope();
        let hide_for_is = self.settings.true_iron_sights && self.aim > 0.5
            && !self.third_person
            && self.hands.as_ref().is_some_and(|h| h.has_sights())
            && self.game.allows_iron_sights_anim(self.gun.def.id);
        let hotkey_slots = self.hotkey_wheel.as_ref().map(|_| self.hotkey_slots());
        let hotkey_wheel = self.hotkey_wheel.clone();
        let hotkey_picture = self.hotkey_picture(hotkey_wheel.as_ref(), hotkey_slots.as_ref());
        // The menu's pictures while it is open (about 0.1 MiB), freed when it closes.
        match (&hotkey_wheel, &mut self.hotkey_art) {
            (Some(_), art @ None) => {
                let loaded = nvv_game::hotkeys::HotkeyArt::load(&mut self.renderer, Path::new(config::cooked_dir()));
                crate::info!("Hotkeys: {} pictures read (ui/hotkeys)", loaded.count());
                *art = Some(loaded);
            }
            (None, art @ Some(_)) => {
                if let Some(mut a) = art.take() {
                    a.free(&mut self.renderer);
                }
            }
            _ => {}
        }
        let vats_style = self.vats_attack_style();
        let Some(ui) = self.ui.as_mut() else { return };
        if self.imod_fade[3] > 0.003 {
            ui.rect(0.0, 0.0, 960.0, 544.0, self.imod_fade);
        }
        // Rain (outdoors, in a Rainy weather of the game's).
        self.weather_fx.draw(ui, &self.last_viewproj, self.eye, dt);
        // The impacts, as sprites facing the view, growing and fading.
        for &(at, tex, age, life, size, tint) in &self.impacts {
            let c = self.last_viewproj * at.extend(1.0);
            if c.w <= 1.0 {
                continue;
            }
            let (sx, sy) = ((c.x / c.w * 0.5 + 0.5) * 960.0, (1.0 - (c.y / c.w * 0.5 + 0.5)) * 544.0);
            let k = age / life;
            let px = (size * (1.0 + 0.8 * k) * self.proj.y_axis.y * 272.0 / c.w).clamp(2.0, 300.0);
            ui.image(tex, sx - px * 0.5, sy - px * 0.5, px, px, [0.0, 0.0, 1.0, 1.0], [tint[0], tint[1], tint[2], (1.0 - k).clamp(0.0, 1.0)]);
        }
        // The explosions, in three layers from the fireball's flipbook, facing the view: a
        // white-hot flash (0.45 s), the fireball swelling (its first second, adding its
        // light), then dark smoke rising and spreading as it thins (to 2.8 s). One sprite
        // alone looked thin beside the original's (2026-12-01).
        for fb in &self.fireballs {
            let t = fb.age;
            let scale = self.proj.y_axis.y * 272.0;
            let place = |at: Vec3| {
                let c = self.last_viewproj * at.extend(1.0);
                (c.w > 1.0).then(|| ((c.x / c.w * 0.5 + 0.5) * 960.0, (1.0 - (c.y / c.w * 0.5 + 0.5)) * 544.0, c.w))
            };
            // Smoke first (under the fire): from 0.25 s, rising 140 units a second.
            if t > 0.25 {
                let k = ((t - 0.25) / (EXPLOSION_LIFE - 0.25)).clamp(0.0, 1.0);
                if let Some((sx, sy, w)) = place(fb.at + Vec3::Z * (140.0 * (t - 0.25))) {
                    let px = (fb.size * (0.9 + 0.9 * k) * scale / w).clamp(40.0, 1300.0);
                    let a = (0.55 * (1.0 - k) * (k * 6.0).min(1.0)).clamp(0.0, 0.55);
                    ui.image(fb.texture, sx - px * 0.5, sy - px * 0.5, px, px, fb.frame(0.99), [0.16, 0.15, 0.14, a]);
                }
            }
            if let Some((sx, sy, w)) = place(fb.at) {
                // The fireball: its flipbook over its first second.
                if t < 1.0 {
                    let k = t;
                    let px = (fb.size * (0.55 + 0.75 * k) * scale / w).clamp(36.0, 1100.0);
                    let a = ((1.0 - k) * 1.6).clamp(0.0, 1.0);
                    ui.glow(fb.texture, sx - px * 0.5, sy - px * 0.5, px, px, fb.frame(k), [1.0, 0.78, 0.5, a]);
                }
                // The flash at its heart.
                if t < 0.45 {
                    let k = t / 0.45;
                    let px = (fb.size * (0.35 + 0.35 * k) * scale / w).clamp(30.0, 700.0);
                    ui.glow(fb.texture, sx - px * 0.5, sy - px * 0.5, px, px, fb.frame(0.0), [1.0, 0.97, 0.85, (1.0 - k).clamp(0.0, 1.0)]);
                }
            }
        }
        if let Some(b) = &self.blood {
            b.draw(ui);
        }
        let rig_up = self.rig.as_ref().is_some_and(|r| r.visible());
        if self.pipboy.open || rig_up {
            let running = self.game.running();
            let inv = self.game.inventory();
            let lv = self.game.level_view();
            let nv_caps = self.game.caps().max(0) as u32;
            let nv_stims = self.game.item_count(STIMPAK).max(0) as u32;
            self.pipboy.perks = self.game.perks();
            if self.pipboy.page() == (nvv_game::pipboy::Tab::Stats, 4) {
                self.pipboy.general = self.game.general_page();
            }
            self.pipboy.notes = self.game.notes();
            self.pipboy.inv = inv
                .into_iter()
                .map(|r| nvv_game::pipboy::InvRow { tab: r.tab, id: r.id, name: r.name, count: r.count, equipped: r.equipped, weight: r.weight, value: r.value })
                .collect();
            // ITEMS: whether the selected item takes mods (the "Mod" hint).
            let picked = self.pipboy.selected_item();
            if picked != self.moddable_for.0 {
                self.moddable_for = (picked, picked.is_some_and(|id| self.game.mod_view(id).is_some()));
            }
            self.pipboy.moddable = self.moddable_for.1;
            // ITEMS: the selected item's picture and figures, the heading's Wg and DT.
            self.pipboy.card = self.pipboy.selected_item().and_then(|id| {
                let icon = self.item_icons.show(&mut self.renderer, id);
                self.game.item_facts(0x14, id).map(|f| f.card(icon))
            });
            // STATS Status: the body parts, the radiation, the effects.
            if self.pipboy.page() == (nvv_game::pipboy::Tab::Stats, 0) {
                if let Some(s) = self.game.status_page() {
                    // Logged when it changes (for checking it against the original's).
                    let o = &self.pipboy.status_page;
                    if o.limbs != s.limbs || o.rads.floor() != s.rads.floor() || o.rad_resist != s.rad_resist || o.effects != s.effects || o.counts != s.counts {
                        let limbs: Vec<String> = s.limbs.iter().map(|l| format!("{:.0}", l * 100.0)).collect();
                        crate::info!("Pip-Boy Status: limbs {} %, rads {:.0}, rad resist {:.0} %, items {:?}, effects {:?}", limbs.join("/"), s.rads, s.rad_resist, s.counts, s.effects);
                    }
                    self.pipboy.status_page = s;
                }
            }
            let pip_weight = self.game.carried();
            let pip_dt = self.game.player_dt();
            // STATS: the selected S.P.E.C.I.A.L., skill or perk's picture and description;
            // DATA: the date as its heading writes it, month first ("10.25.81, 9:29").
            // STATS' S.P.E.C.I.A.L. and Skills: the game's current values (the Vigor Tester's,
            // the tags', the traits' and perks'); New Vitas's own start values without it.
            let nv_stats = self.game.player_stats();
            let (pip_special, pip_skills) = match &nv_stats {
                Some((sp, sk)) => (sp.as_slice(), sk.as_slice()),
                None => (self.xp_rules.special.as_slice(), self.xp_rules.skills.as_slice()),
            };
            self.pipboy.stat = self.pipboy.selected_stat(pip_skills).and_then(|(kind, name)| self.item_icons.stat(&mut self.renderer, kind, &name));
            let pip_date = self.game.calendar().map_or_else(String::new, |[year, month, day, hour, _]| format!("{}.{}.{:02}, {}", month as i32 + 1, day as i32, (year as i32).rem_euclid(100), clock_text(hour)));
            let (pip_health, pip_max_health) = self.game.player_health().unwrap_or((self.combat.health, self.combat.max_health));
            let g = &self.gun;
            let pip_name = self.game.player_name().unwrap_or_else(|| nvv_cooked::game_profile::current().default_player_name().into());
            let st = nvv_game::pipboy::Status {
                name: &pip_name,
                health: pip_health,
                max_health: pip_max_health,
                kills: self.combat.kills,
                hour: self.hour,
                location: &pip_location,
                weapon: &g.def.name,
                damage: g.def.damage,
                mag: g.mag,
                clip: g.def.clip,
                reserve: g.reserve,
                ammo: &g.def.ammo,
                pos: pip_pos,
                yaw: self.yaw,
                stimpaks: if running { nv_stims } else { self.items.stimpaks },
                caps: if running { nv_caps } else { self.items.caps },
                other_ammo: self.items.ammo.iter().map(|(k, n)| (k.clone(), *n)).collect(),
                level: lv.as_ref().map_or(self.progress.level, |l| l.level.max(1) as u32),
                xp: lv.as_ref().map_or(self.progress.xp, |l| l.xp as u32),
                next_xp: match &lv {
                    Some(l) => Some(l.next as u32),
                    None => (self.progress.level < self.xp_rules.cap()).then(|| self.xp_rules.total(self.progress.level + 1)),
                },
                special: pip_special,
                skills: pip_skills,
                // With the game, its level-up screen spends the points.
                points: if nv_stats.is_some() { 0 } else { self.progress.points },
                weight: pip_weight,
                dt: pip_dt,
                ap: (self.vats.ap, self.vats.max_ap),
                date: &pip_date,
            };
            match self.rig.as_mut() {
                Some(rig) => {
                    // The world dimmed, the menu into the glass's texture, the Pip-Boy over it,
                    // the tab's button lit.
                    ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 0.45]);
                    ui.draw(&mut self.renderer);
                    let region = rig.screen_region();
                    rig.screen.begin(&self.renderer.gl, [0.0, 0.0, 0.0, 1.0], region);
                    ui.with_tint(self.settings.pip_rgb(), |ui| self.pipboy.draw(ui, &st));
                    ui.draw_to(&mut self.renderer, 1024.0, 768.0, true);
                    rig.screen.end(&self.renderer.gl);
                    rig.draw(&mut self.renderer, 960.0, 544.0);
                    if let (Some(g), true) = (rig.glow, rig.up()) {
                        let k = nvv_game::pipboy::TABS.iter().position(|t| t.0 == self.pipboy.tab).unwrap_or(0);
                        let (bx, by) = rig.layout.buttons[k];
                        ui.image(g, bx - 30.0, by - 30.0, 60.0, 60.0, [0.0, 0.0, 1.0, 1.0], [1.0, 0.75, 0.4, 1.0]);
                        ui.draw(&mut self.renderer);
                    }
                }
                None => {
                    ui.with_tint(self.settings.pip_rgb(), |ui| self.pipboy.draw(ui, &st));
                    ui.draw_to(&mut self.renderer, 1024.0, 768.0, false);
                }
            }
            return;
        }
        if loading_now {
            self.loading_art.angle += dt * 3.0;
            self.loading_art.draw(ui);
            ui.draw(&mut self.renderer);
            return;
        }
        if let Some(lu) = &self.level_up {
            draw_level_up(ui, lu);
            ui.draw(&mut self.renderer);
            return;
        }
        if let Some(m) = self.race_menu.clone() {
            // The backdrop, the face over it, the panel over that.
            ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 0.55]);
            ui.draw(&mut self.renderer);
            self.draw_race_preview(dt);
            let Some(ui) = self.ui.as_mut() else { return };
            draw_race_panel(ui, &self.creator, &m, self.preview_far);
            ui.draw(&mut self.renderer);
            return;
        }
        if let Some(c) = self.chargen.as_mut() {
            let stat = c.picked_stat().and_then(|(kind, name)| self.item_icons.stat(&mut self.renderer, kind, &name));
            crate::gamechargen::draw(ui, c, &stat);
            ui.draw(&mut self.renderer);
            return;
        }
        if let Some((m, sel)) = &self.nv_menu {
            let ok = match ui.string("sOk").trim() {
                "sOk" | "" => "OK".to_string(),
                w => w.to_string(),
            };
            let labels: Vec<&str> = if m.buttons.is_empty() { vec![ok.as_str()] } else { m.buttons.iter().map(|b| b.1.as_str()).collect() };
            nvv_game::menus::draw_message(ui, &m.title, &m.text, &labels, Some(*sel));
            ui.draw(&mut self.renderer);
            return;
        }
        if let Some(s) = &self.term {
            let v = self.game.term_view(s);
            match &s.hack {
                Some(h) => draw_hacking(ui, &v.title, h),
                None => draw_terminal(ui, s, &v),
            }
            // The CRT's scanlines over the screen: a dark line every 3 pixels, one batch of
            // rects (no texture, no extra target) [design].
            for k in 0..(544 / 3) {
                ui.rect(0.0, (k * 3) as f32, 960.0, 1.0, [0.0, 0.0, 0.0, 0.22]);
            }
            ui.draw(&mut self.renderer);
            return;
        }
        if let Some(s) = &self.casino {
            let chips = self.game.casino_chips(s);
            crate::gamecasino::draw(ui, s, chips);
            ui.draw(&mut self.renderer);
            return;
        }
        if let Some(m) = &self.act_menu {
            draw_act_menu(ui, m);
            ui.draw(&mut self.renderer);
            return;
        }
        if self.repair_svc.is_some() {
            let caps = self.game.service_caps();
            if let Some(s) = &self.repair_svc {
                crate::gamerepair::draw_service(ui, s, caps);
            }
            ui.draw(&mut self.renderer);
            return;
        }
        if self.caravan.is_some() {
            let caps = self.game.caravan_caps();
            if let Some(s) = &self.caravan {
                crate::gamecaravan::draw(ui, s, caps);
            }
            ui.draw(&mut self.renderer);
            return;
        }
        if let (Some(w), Some(slots)) = (&hotkey_wheel, &hotkey_slots) {
            let none = nvv_game::hotkeys::HotkeyArt::default();
            nvv_game::hotkeys::draw(ui, w, slots, self.hotkey_art.as_ref().unwrap_or(&none), hotkey_picture);
            ui.draw(&mut self.renderer);
            return;
        }
        if let Some(w) = &self.wheel {
            let line = if w.msg.is_empty() { self.game.wheel_line() } else { Some(w.msg.clone()) };
            let art = self.wheel_art.get_or_insert_with(|| nvv_game::wheel::WheelArt::load(&mut self.renderer, Path::new(config::cooked_dir())));
            nvv_game::wheel::draw(ui, art, &w.buttons, w.sel, w.exit, line.as_deref());
            ui.draw(&mut self.renderer);
            return;
        }
        if let Some(p) = &self.pause {
            Self::draw_pause(ui, &self.hud_art, p, &pause_details);
            if let Some(row) = p.settings {
                let left = 960.0 - 425.0 * nvv_game::mainmenu::UNIT;
                Self::draw_settings(ui, row, &self.settings, Some(self.game.hardcore()), left);
            }
            ui.draw(&mut self.renderer);
            return;
        }
        if let Some(s) = &self.craft {
            let shown = s.view.shown(s.filter);
            let sel = s.sel.min(shown.len().saturating_sub(1));
            let picked = shown.get(sel).copied();
            let card = picked.and_then(|r| r.output).and_then(|id| {
                let icon = self.item_icons.show(&mut self.renderer, id);
                self.game.item_facts(0x14, id).map(|f| f.card(icon))
            });
            draw_craft(ui, &self.hud_art, s, &shown, picked, card.as_ref());
            ui.draw(&mut self.renderer);
            return;
        }
        if let Some(s) = &self.barter {
            let v = self.game.barter_view(s);
            let rows = v.shown(&s.offers, s.side, s.cat[s.side]);
            let card = rows.get(s.sel).and_then(|r| {
                let owner = if (s.side == 1) != r.offered { 0x14 } else { s.container };
                let icon = self.item_icons.show(&mut self.renderer, r.ware.id);
                self.game.item_facts(owner, r.ware.id).map(|f| f.card(icon))
            });
            draw_barter(ui, &self.hud_art, s, &v, card.as_ref());
            ui.draw(&mut self.renderer);
            return;
        }
        if let Some(s) = &self.looting {
            let v = self.game.loot_view(s.container, s.steal);
            let picked = v.rows(s.side, s.cat[s.side]).get(s.sel).map(|r| r.id);
            let mut chances = std::collections::HashMap::new();
            if s.steal {
                for side in 0..2 {
                    for r in v.rows(side, s.cat[side]) {
                        let c = self.game.steal_chance(s.container, r.id, r.count);
                        chances.insert((side, r.id), c);
                    }
                }
            }
            let card = picked.and_then(|id| {
                let owner = if s.side == 0 { s.container } else { 0x14 };
                let icon = self.item_icons.show(&mut self.renderer, id);
                self.game.item_facts(owner, id).map(|f| f.card(icon))
            });
            crate::gameloot::draw(ui, &self.hud_art, s, &v, card.as_ref(), &chances);
            ui.draw(&mut self.renderer);
            return;
        }
        if let Some(talk) = &self.talk {
            nvv_game::dialogue::draw_box(ui, talk, self.settings.dialogue_subtitles);
            ui.draw(&mut self.renderer);
            return;
        }
        if let Some((name, sel)) = self.live.as_ref().map(|l| (l.name.clone(), l.sel)) {
            use nvv_game::dialogue::Shown;
            let shown = match self.game.talk_view() {
                Some(crate::gametalk::TalkView::Line { text, voice, .. }) => {
                    Shown::Line(if self.settings.dialogue_subtitles || voice.is_none() { text } else { String::new() })
                }
                Some(crate::gametalk::TalkView::Choices(cs)) => Shown::Choices(cs.into_iter().map(|c| (c.text, c.darkened)).collect(), sel),
                _ => Shown::Nothing,
            };
            // A tap on the band goes on while a line is said; on a choice, picks it.
            let hits = nvv_game::dialogue::draw_shown(ui, &name, &shown);
            ui.draw(&mut self.renderer);
            if let Some(lt) = self.live.as_mut() {
                lt.hits = hits;
            }
            return;
        }
        if let Some((name, text, _)) = &self.subtitle {
            nvv_game::dialogue::draw_subtitle(ui, name, text);
        }
        // The corner message, top left, as the original's (its bracket, the Vault Boy,
        // the words), fading in and out over a quarter second.
        if let Some(achievement) = self.achievement_notices.front_mut() {
            let left = achievement.left;
            let alpha = ((NOTICE_TIME - left) / NOTICE_FADE).min(left / NOTICE_FADE).clamp(0.0, 1.0);
            let icon = nvv_game::hud::draw_achievement_notice(ui, &self.hud_art, &achievement.notice.text, alpha);
            achievement.drawn = true;
            if alpha > 0.0 && !achievement.logged {
                crate::info!("HUD: achievement A{:02} presented (trophy icon: {icon})", achievement.notice.id);
                achievement.logged = true;
            }
        } else if let Some((text, left)) = self.notices.front() {
            let alpha = ((NOTICE_TIME - left) / NOTICE_FADE).min(left / NOTICE_FADE).clamp(0.0, 1.0);
            nvv_game::hud::draw_notice(ui, &self.hud_art, text, alpha);
        }
        // Scoped weapon lens overlay (under HUD brackets, hiding crosshair and 1st-person gun).
        // The weapon's own picture (MOD3) when it was cooked, else the plain lens.
        if let Some(nv) = scope_nv {
            let id = self.gun.def.id;
            if !self.scopes.draw(ui, &mut self.renderer, Path::new(config::cooked_dir()), id) {
                nvv_game::hud::draw_scope(ui, &self.hud_art, nv);
            }
            if self.scope_shown != Some(id) {
                match self.scopes.picture(id) {
                    Some(p) => crate::info!("scope: {} up ({} shapes){}", p.key, p.shapes(), if nv { ", night vision" } else { "" }),
                    None => crate::info!("scope: {id:08X} up (no picture cooked: the plain lens)"),
                }
                self.scope_shown = Some(id);
            }
        } else if self.scope_shown.take().is_some() {
            crate::info!("scope: down");
        }
        ui.set_opacity(f32::from(self.settings.hud_opacity) * 0.01);
        // The crosshair [NVForever reticle.md §3, §6]: the original's two arrows, boxed
        // (`[> <]`) over something to use, red over a hostile actor (and for a moment on a
        // hit), in the HUD's colour otherwise. The original's arrows do not spread
        // (hud.md §14.4). Hidden in V.A.T.S., through a scope and in true iron sights.
        let cross = if hit || self.cross_hostile { nvv_game::hud::HUD_ALT } else { AMBER };
        let vats_on = self.vats.mode != nvv_game::vats::Mode::Off;
        let cross = if scope_nv.is_some() || hide_for_is || vats_on || !self.settings.crosshair || self.controls_off[0] { [0.0, 0.0, 0.0, 0.0] } else { cross };
        let usable = self.npc.is_some() || self.door.is_some() || self.chest.is_some() || self.corpse.is_some() || self.activator.is_some() || self.terminal.is_some() || self.seat.is_some() || item_prompt.is_some();
        let picture = if usable { self.hud_art.crosshair_filled.or(self.hud_art.crosshair) } else { self.hud_art.crosshair };
        // Drawn texel for unit, its middle on the view's middle.
        match picture {
            Some(t) => {
                let s = 64.0 * nvv_game::mainmenu::UNIT;
                ui.image(t, 480.0 - s * 0.5, 272.0 - s * 0.5, s, s, [0.0, 0.0, 1.0, 1.0], cross);
            }
            None => {
                ui.rect(474.0, 271.0, 12.0, 2.0, cross);
                ui.rect(479.0, 266.0, 2.0, 12.0, cross);
            }
        }
        // Holding a loose object: four small corners around where it is held.
        if let (Some((hx, hy)), false) = (held_at, vats_on) {
            let (hx, hy) = (hx.clamp(20.0, 940.0), hy.clamp(20.0, 524.0));
            let faint = [AMBER[0], AMBER[1], AMBER[2], 0.8];
            for (sx, sy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let (cx, cy) = (hx + sx * 12.0, hy + sy * 12.0);
                ui.rect(if sx < 0.0 { cx } else { cx - 6.0 }, cy - 1.0, 6.0, 2.0, faint);
                ui.rect(cx - 1.0, if sy < 0.0 { cy } else { cy - 6.0 }, 2.0, 6.0, faint);
            }
        }
        // The original's HUD corners: HP and the compass at the left; AP, the weapon's
        // condition and its ammunition at the right (NVForever hud.md). Hidden while a script
        // keeps the player from moving (DisablePlayerControls' movement: the FO3 birth scene,
        // CG00 stage 0 `disableplayercontrols 1 1 1 1 1`, shows no HUD; CHOICE: movement off =
        // HUD and crosshair off, as the original's cutscenes look).
        if self.walking && !self.controls_off[0] {
            let melee = self.gun.def.melee.is_some();
            // In V.A.T.S. while marking: the AP and the rounds the marks leave.
            let aiming = self.vats.mode == nvv_game::vats::Mode::Aiming;
            let mag = if aiming {
                let reserved = nvv_game::vats::ammo_reserved(self.vats.marks.len(), self.gun.ammo_use, vats_style);
                self.gun.mag.saturating_sub(reserved)
            } else {
                self.gun.mag
            };
            let ap = if aiming { self.vats.ap_left().max(0.0) } else { self.vats.ap };
            let ammo = if melee || self.gun.def.id == nvv_game::weapon::FISTS_ID || self.gun.ammo_use == 0 {
                None
            } else if self.gun.regen_rate > 0.0 {
                Some((mag, 0))
            } else {
                Some((mag, self.gun.reserve))
            };
            let view = nvv_game::hud::HudView {
                health: health.clamp(0.0, 1.0),
                ap: (ap / self.vats.max_ap.max(1.0)).clamp(0.0, 1.0),
                ap_queued: if aiming { ((self.vats.ap - ap).max(0.0) / self.vats.max_ap.max(1.0)).clamp(0.0, 1.0) } else { 0.0 },
                heading: (90.0 - self.yaw.to_degrees()).rem_euclid(360.0),
                condition: self.hud_condition.filter(|_| self.gun.shown() || !self.holstered),
                ammo,
                ammo_label: self.hud_ammo_label.clone(),
                alpha: 1.0,
                marks: compass_marks,
                sneak: sneak_view,
                enemy: enemy_view,
                needs: self.hud_needs,
                radiation: self.hud_radiation.clone(),
                time: self.seconds,
            };
            nvv_game::hud::draw_hud(ui, &self.hud_art, &view);
        }
        let _ = target;
        // No text on the player's death: the original shows none (the user, 2026-12-02).
        let _ = stimpaks;
        if self.controls_off[0] {
            // No use prompts while a script keeps the player from moving (as the HUD above).
        } else if let (None, Some((take, name))) = (&npc_name, item_prompt) {
            let col = if take && item_owned { nvv_game::hud::HUD_ALT } else { AMBER };
            if take {
                let verb = if item_owned { "Steal".to_string() } else { ui.string("sTargetTypeTake").to_string() };
                ui.text(3, 480.0, 300.0, 1.0, col, Align::Center, &format!("X) {verb}"));
            }
            if !name.is_empty() {
                ui.text(3, 480.0, 326.0, 1.0, col, Align::Center, &name);
            }
        } else if let (None, Some(name)) = (&npc_name, corpse_name) {
            let owned_box = chest_id.is_some() && chest_owned;
            let col = if owned_box { nvv_game::hud::HUD_ALT } else { AMBER };
            let verb = if let Some(lvl) = chest_lock {
                let tag = if lvl >= 255 { "Requires Key" } else { fnv_game::lockpick::Level::of(lvl).name() };
                if owned_box { format!("Pick Lock [{tag}] (Owned)") } else { format!("Pick Lock [{tag}]") }
            } else if owned_box {
                "Steal From".to_string()
            } else {
                ui.string("sSearch").to_string()
            };
            ui.text(3, 480.0, 300.0, 1.0, col, Align::Center, &format!("X) {verb}"));
            ui.text(3, 480.0, 326.0, 1.0, col, Align::Center, if name.is_empty() { "Body" } else { &name });
        } else if let Some(name) = npc_name {
            let col = if npc_steal { nvv_game::hud::HUD_ALT } else { AMBER };
            let verb = if npc_steal { "Steal".to_string() } else { ui.string("sTargetTypeTalk").to_string() };
            ui.text(3, 480.0, 300.0, 1.0, col, Align::Center, &format!("X) {verb}"));
            ui.text(3, 480.0, 326.0, 1.0, col, Align::Center, &name);
        } else if let Some(name) = self.terminal.and_then(|k| self.terminals.get(k)).map(|t| t.3.clone()) {
            ui.text(3, 480.0, 300.0, 1.0, AMBER, Align::Center, "X) Use");
            ui.text(3, 480.0, 326.0, 1.0, AMBER, Align::Center, &name);
        } else if let Some((name, mine)) = self.activator.and_then(|k| self.activators.get(k)).map(|t| (t.3.clone(), self.mine_ids.contains(&t.0))) {
            ui.text(3, 480.0, 300.0, 1.0, AMBER, Align::Center, if mine { "X) Disarm" } else { "X) Use" });
            ui.text(3, 480.0, 326.0, 1.0, AMBER, Align::Center, &name);
        } else if let Some((name, bed)) = self.seat.and_then(|k| self.seats.get(k)).map(|t| (t.5.clone(), self.seat_beds.contains(&t.0))) {
            let owned = bed && bed_owned;
            let col = if owned { nvv_game::hud::HUD_ALT } else { AMBER };
            let verb = if owned { "Sleep (Owned)".to_string() } else if bed { ui.string("sSleep").to_string() } else { "Sit".to_string() };
            ui.text(3, 480.0, 300.0, 1.0, col, Align::Center, &format!("X) {verb}"));
            ui.text(3, 480.0, 326.0, 1.0, col, Align::Center, &name);
        } else if let Some(name) = door_name {
            let owned_lock = door_owned && door_lock.is_some();
            let col = if owned_lock { nvv_game::hud::HUD_ALT } else { AMBER };
            let verb = if let Some(lvl) = door_lock {
                let tag = if lvl >= 255 { "Requires Key" } else { fnv_game::lockpick::Level::of(lvl).name() };
                format!("Unlock [{tag}]")
            } else {
                ui.string("sTargetTypeOpenDoor").to_string()
            };
            let name = if name.is_empty() { ui.string("world").to_string() } else { name };
            ui.text(3, 480.0, 300.0, 1.0, col, Align::Center, &format!("X) {verb}"));
            ui.text(3, 480.0, 326.0, 1.0, col, Align::Center, &name);
        }
        ui.set_opacity(1.0);
        // A sleep's dark, then the Sleep / Wait menu over everything.
        if self.sleep_fade > 0.0 {
            ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, self.sleep_fade.clamp(0.0, 1.0)]);
        }
        if let Some((sleep, hours, passed, passing, ends_at)) = wait_view {
            let left = if passing { hours - passed } else { hours };
            let end = if passing { ends_at } else { clock_now + hours as f32 };
            let hours_line = format!("{left} {} ({})", if left == 1 { "hour" } else { "hours" }, clock_text(end));
            let date_line = calendar.map_or_else(String::new, |[year, month, day, hour, _]| format!("{}.{}.{:02}, {}", day as i32, month as i32 + 1, (year as i32).rem_euclid(100), clock_text(hour)));
            let question = ui.string("sHowManyWait").to_string();
            let accept = ui.string(if sleep { "sSleep" } else { "sWait" }).to_string();
            let cancel = ui.string("sCancel").to_string();
            let shown = if passing { hours.saturating_sub(passed).max(1) } else { hours };
            nvv_game::hud::draw_wait(ui, &self.hud_art, &question, shown, &hours_line, &date_line, &accept, &cancel, passing);
        }
        if let Some(why) = self.game.off_why() {
            // Without NVForever's game nothing of it works (trade, taking things, scripts):
            // said where a tester sees it.
            ui.text(1, 480.0, 18.0, 0.7, [1.0, 0.35, 0.3, 1.0], Align::Center, &format!("Game data off: {why}. Re-cook with this version's cooker."));
        }
        if let Some((name, left)) = self.toast.as_mut() {
            let a = (*left).min(1.0);
            ui.text(1, 480.0, 60.0, 1.0, [AMBER[0], AMBER[1], AMBER[2], a], Align::Center, name);
            *left -= dt;
            if *left <= 0.0 {
                self.toast = None;
            }
        }
        ui.draw(&mut self.renderer);
    }
}

impl World {
    /// The game as it is now, to save; None while dead (the last save stands).
    fn snapshot(&self) -> Option<nvv_game::save::SaveGame> {
        if self.combat.dead_for.is_some() {
            return None;
        }
        let pos = if self.walking { self.body.pos } else { self.eye - Vec3::new(0.0, 0.0, EYE_HEIGHT) };
        let mut actors = Vec::new();
        if let Some(a) = &self.actors {
            let a = a.borrow();
            for (p, st) in a.placed.iter().zip(&a.states) {
                let moved = st.pos.distance(Vec3::from(p.pos)) > 1.0;
                if st.dead || moved || st.health < st.max_health {
                    actors.push(nvv_game::save::ActorSave { form_id: p.form_id, pos: st.pos, rot_z: st.rot_z, health: st.health.max(0.0), dead: st.dead });
                }
            }
        }
        Some(nvv_game::save::SaveGame {
            place: self.here(),
            pos,
            yaw: self.yaw,
            pitch: self.pitch,
            outside: self.mojave_pos(),
            hour: self.hour,
            health: self.combat.health,
            mag: self.gun.mag,
            reserve: self.gun.reserve,
            kills: self.combat.kills,
            found: self.pipboy.found_keys(),
            items: Some((self.items.stimpaks, self.items.caps)),
            xp: Some((self.progress.xp, self.progress.level)),
            pins: Some(self.items.pins),
            skills: Some((self.progress.points, self.xp_rules.skills.iter().map(|s| s.1).collect())),
            hotkeys: self.hotkeys,
            radio: self.radio.tuned.map(|i| self.radio.stations[i].edid.clone()),
            active_quest: self.pipboy.active_quest.clone(),
            weapons: (self.gun.def.id != 0).then(|| (self.gun.def.id, self.carried.iter().map(|(id, _)| (*id, if *id == self.gun.def.id { self.gun.mag } else { self.mags.get(id).copied().unwrap_or(0) })).collect())),
            ammo: self.items.ammo.iter().map(|(k, n)| (k.clone(), *n)).collect(),
            taken: {
                let mut t: Vec<u32> = self.loot.taken.iter().copied().collect();
                t.sort();
                t
            },
            actors,
        })
    }

    /// What the load list shows of a save: its row (its name and where) and the details
    /// above the list (who, level, where, the game's hour, the time played).
    fn save_info(&self, s: &nvv_game::saves::Slot) -> nvv_game::mainmenu::SaveInfo {
        let m = &s.meta;
        let place = if m.place.is_empty() {
            nvv_game::save::SaveGame::read(&s.save_file()).map_or(String::new(), |sv| self.place_label(sv.place))
        } else {
            m.place.clone()
        };
        nvv_game::mainmenu::SaveInfo {
            row: format!("{}, {place}", m.kind.label()),
            details: vec![format!("{}, Level {}", m.name, m.level), place, format!("{}   Played {}", m.hour_text(), m.played_text())],
        }
    }

    /// A place's name for a save: an interior's, else the Mojave's.
    fn place_label(&self, p: Place) -> String {
        match p {
            Place::Exterior(_) => self.ui.as_ref().map_or(nvv_cooked::game_profile::current().main_world_name().to_string(), |u| u.string("world").to_string()),
            Place::Interior(c) => self.interiors.as_ref().and_then(|d| d.interior(c)).map_or(format!("{c:08X}"), |i| if i.full.is_empty() { i.name.clone() } else { i.full.clone() }),
        }
    }

    /// Goes into save `i` of the list (the newest is 0): its world now, its NVForever game
    /// once that is read.
    fn take_save(&mut self, i: usize) {
        self.menu = None;
        self.game_choice = Some(true);
        // A save gone into at boot (`resume.txt`, after a load from the pause menu) skips the
        // main menu, where NVForever's data starts reading: started here too, or the game
        // never ran (containers emptied at once, no quests; device log 2026-12-01).
        if matches!(self.game, crate::gamelayer::GameLayer::NotStarted) {
            self.game = crate::gamelayer::GameLayer::start(Path::new(config::cooked_dir()));
            crate::gamecombat::start_loading(Path::new(config::cooked_dir()));
        }
        let slot = self.slots.get(i).cloned();
        let sv = match (&slot, self.pending_save.take()) {
            // The one the world loaded around at boot.
            (_, Some(sv)) if i == self.resume_at.unwrap_or(0) => Some(sv),
            (Some(s), _) => nvv_game::save::SaveGame::read(&s.save_file()),
            (None, _) => None,
        };
        if let Some(s) = &slot {
            self.played = s.meta.played;
            crate::info!("Load: {} ({}, level {}, {})", s.meta.kind.label(), s.meta.name, s.meta.level, s.dir.display());
        }
        self.pending_slot = slot;
        if let Some(sv) = sv {
            self.restore(&sv);
        }
    }

    /// Writes the game into save slot `kind` (`nvv_game::saves`): New Vitas's save and
    /// NVForever's game together, on a worker when `background`. Not while dead (the game
    /// would come back dead).
    pub fn write_slot(&self, kind: nvv_game::saves::Kind, background: bool) -> bool {
        if self.combat.dead_for.is_some() || self.menu.is_some() {
            return false;
        }
        let Some(sv) = self.snapshot() else { return false };
        let game = self.game.snapshot();
        let level = self.game.level_view().map_or(self.progress.level, |l| l.level.max(1) as u32);
        let meta = nvv_game::saves::Meta {
            kind,
            name: self.game.player_name().unwrap_or_else(|| nvv_cooked::game_profile::current().default_player_name().into()),
            level,
            place: self.place_label(sv.place),
            hour: self.hour,
            played: self.played,
            written: nvv_game::saves::now_secs(),
        };
        let text = sv.to_text();
        let job = move || {
            let _one = SAVE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
            let t = std::time::Instant::now();
            let json = game.and_then(|g| serde_json::to_vec(&g).ok());
            let mut files: Vec<(&str, &[u8])> = vec![("save.txt", text.as_bytes())];
            if let Some(j) = &json {
                files.push(("nvf.json", j));
            }
            match nvv_game::saves::write(&saves_root(), &meta, &files) {
                Ok(dir) => crate::info!("Saved: {} ({}, {}) in {:.0} ms ({:.0} KiB of NVForever's game) -> {}", meta.kind.label(), meta.place, meta.hour_text(), t.elapsed().as_secs_f32() * 1000.0, json.as_ref().map_or(0, |j| j.len()) as f32 / 1024.0, dir.display()),
                Err(e) => crate::warn!("Save {} failed: {e}", meta.kind.label()),
            }
        };
        if background {
            spawn_job(Box::new(job));
        } else {
            job();
        }
        true
    }

    /// Saves now on this thread (on the way out): the autosave.
    pub fn save_now(&self) {
        self.write_slot(nvv_game::saves::Kind::Auto, false);
    }

    /// Every [`SAVE_EVERY`] seconds (and soon after a door), the autosave on a worker; not
    /// while talking, dead or flying.
    fn autosave(&mut self, dt: f32) {
        self.save_timer -= dt;
        if self.save_timer > 0.0 || self.talk.is_some() || self.live.is_some() || !self.walking || self.combat.dead_for.is_some() {
            return;
        }
        self.save_timer = SAVE_EVERY;
        self.write_slot(nvv_game::saves::Kind::Auto, true);
    }

    /// Starts the app again (`sceAppMgrLoadExec`): into save `slot` at once (`resume.txt`),
    /// or to its main menu. A clean start is how a save is loaded during a game.
    /// Imports the original game's save at place `j` of the menu's IMPORT list on a thread of
    /// its own (`nvv_fos::import` over the game's data read), into a new manual save slot.
    fn start_import(&mut self, j: usize) {
        let (Some(path), Some(state)) = (self.import_files.get(j).cloned(), self.game.state()) else { return };
        let file = path.file_name().and_then(|f| f.to_str()).unwrap_or("?").to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        let (cooked, out) = (PathBuf::from(config::cooked_dir()), saves_root());
        let spawned = std::thread::Builder::new().name("nv_import".into()).stack_size(2 * 1024 * 1024).spawn(move || {
            let t = crate::now_us();
            let r = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|bytes| {
                let cosave = std::fs::read(path.with_extension("nvse")).ok();
                nvv_fos::import(&bytes, cosave.as_deref(), state, &cooked, &out, None, &|_| 0)
            });
            crate::info!("Import: {} in {:.1} s", if r.is_ok() { "done" } else { "failed" }, (crate::now_us() - t) as f32 / 1e6);
            let _ = tx.send(r);
        });
        match spawned {
            Ok(_) => {
                crate::info!("Import: converting {file}");
                self.import_job = Some(rx);
                self.import_status = Some(format!("Importing {file}..."));
            }
            Err(e) => self.import_status = Some(format!("Not imported: no thread ({e})")),
        }
    }

    fn relaunch(&mut self, slot: Option<&Path>) {
        let marker = Path::new(config::play_data_dir()).join("resume.txt");
        match slot.and_then(|d| d.file_name()).and_then(|f| f.to_str()) {
            Some(name) => {
                let _ = std::fs::write(&marker, name);
                crate::info!("Load: starting again into {name}");
            }
            None => {
                let _ = std::fs::remove_file(&marker);
                crate::info!("Main menu: starting again");
            }
        }
        // The saves under way finish first.
        drop(SAVE_LOCK.lock().unwrap_or_else(|p| p.into_inner()));
        crate::log::shutdown();
        #[cfg(target_os = "vita")]
        unsafe {
            let r = sys::sceAppMgrLoadExec(c"app0:/eboot.bin".as_ptr(), core::ptr::null(), core::ptr::null());
            crate::log::after_shutdown(&format!("Restart: sceAppMgrLoadExec came back ({:#x}); the run ends", r as u32));
        }
        // Still here: it did not start again; the run ends.
        self.quit = true;
    }

    fn settings_frame(&mut self, row: usize, pressed: u32, touch: Option<(f32, f32)>, in_game: bool) -> Option<usize> {
        use nvv_game::mainmenu::UNIT as K;
        use nvv_game::settings::{Group, Row, ROWS};
        let right = 960.0 - 425.0 * K;
        let width = 620.0 * K;
        let left_edge = right - width;
        let item = 48.0 * K;
        let mut touch_left = false;
        let mut touch_right = false;
        let mut touch_back = false;
        if let Some((tx, ty)) = touch {
            if ty >= 496.0 && tx >= right - 140.0 * K {
                touch_back = true;
            } else if (left_edge..=right).contains(&tx) && (60.0..=100.0).contains(&ty) {
                let sec_w = width / Group::LABELS.len() as f32;
                let g_idx = (((tx - left_edge) / sec_w) as usize).min(Group::LABELS.len() - 1);
                let cur = ROWS[row].group();
                let next = cur.step(g_idx as i32 - cur as i32).first();
                if next != row {
                    self.sound.player("menu_focus", 1, 0.4);
                }
                return Some(next);
            } else if (left_edge..=right).contains(&tx) {
                let group = ROWS[row].group();
                let first = group.first();
                for (j, _) in ROWS.iter().enumerate().skip(first).take_while(|(_, r)| r.group() == group) {
                    let y = 106.0 + (j - first) as f32 * item;
                    if (y..=y + item).contains(&ty) {
                        if j != row {
                            self.sound.player("menu_focus", 1, 0.4);
                            return Some(j);
                        }
                        if tx < left_edge + width * 0.5 {
                            touch_left = true;
                        } else {
                            touch_right = true;
                        }
                        break;
                    }
                }
            }
        }
        if pressed & (SCE_CTRL_CIRCLE | SCE_CTRL_START) != 0 || touch_back {
            self.sound.player("menu_cancel", 1, 0.6);
            if let Err(e) = self.settings.save(&Path::new(config::DATA_DIR).join("settings.txt")) {
                crate::warn!("Settings: not saved: {e}");
            }
            return None;
        }
        let page_step = i32::from(pressed & SCE_CTRL_RTRIGGER != 0) - i32::from(pressed & SCE_CTRL_LTRIGGER != 0);
        let move_by = i32::from(pressed & SCE_CTRL_DOWN != 0) - i32::from(pressed & SCE_CTRL_UP != 0);
        let next = if page_step != 0 {
            ROWS[row].group().step(page_step).first()
        } else {
            (row as i32 + move_by).rem_euclid(ROWS.len() as i32) as usize
        };
        if next != row {
            self.sound.player("menu_focus", 1, 0.4);
            return Some(next);
        }
        let left = pressed & SCE_CTRL_LEFT != 0 || touch_left;
        if left || pressed & (SCE_CTRL_RIGHT | SCE_CTRL_CROSS) != 0 || touch_right {
            let selected = ROWS[row];
            if selected == Row::Hardcore {
                if in_game {
                    let on = !self.game.hardcore();
                    self.game.set_hardcore(on);
                    crate::info!("Settings: Hardcore Mode {}", if on { "on" } else { "off" });
                }
            } else {
                self.settings.step(selected, if left { -1 } else { 1 });
                match selected {
                    Row::Volume(_) => self.settings.apply_audio(&mut self.sound.mixer.lock().unwrap_or_else(|p| p.into_inner())),
                    Row::Difficulty if in_game => {
                        if let Some(l) = self.game.set_difficulty(self.settings.difficulty) {
                            crate::info!("Settings: {l}");
                        }
                    }
                    _ => {}
                }
            }
            self.sound.player("menu_focus", 1, 0.5);
        }
        Some(row)
    }

    /// The pause menu (START, as the game's): RESUME, SAVE (a new numbered save), LOAD (the
    /// saves, the app started again into the one taken), MAIN MENU (the autosave, then the
    /// main menu), QUIT (the autosave, then out). Returns the buttons left.
    fn pause_frame(&mut self, pressed: u32, touch: Option<(f32, f32)>) -> u32 {
        use nvv_game::mainmenu::UNIT as K;
        if self.pause.is_none() {
            let free = self.casino.is_none() && self.caravan.is_none() && self.repair_svc.is_none() && self.act_menu.is_none() && self.wheel.is_none() && self.chargen.is_none() && self.race_menu.is_none() && self.live.is_none() && self.talk.is_none() && self.term.is_none() && self.barter.is_none() && self.looting.is_none() && self.craft.is_none() && self.picking.is_none() && self.level_up.is_none() && self.nv_menu.is_none() && !self.pipboy.open && self.vats.mode == nvv_game::vats::Mode::Off && self.combat.dead_for.is_none();
            if free && pressed & SCE_CTRL_START != 0 {
                self.pause = Some(Pause { load: None, save: None, ask: None, sel: 0, msg: String::new(), quit: None, settings: None });
                self.sound.player("menu_ok", 1, 0.6);
                crate::info!("Pause menu");
                return 0;
            }
            return pressed;
        }
        let Some(mut p) = self.pause.take() else { return pressed };
        let (item, right) = (48.0 * K, 960.0 - 50.0 * K);
        let left = right - 375.0 * K;
        let (up, down, mut ok, mut back) = (pressed & SCE_CTRL_UP != 0, pressed & SCE_CTRL_DOWN != 0, pressed & SCE_CTRL_CROSS != 0, pressed & (SCE_CTRL_CIRCLE | SCE_CTRL_START) != 0);
        let mut delete = pressed & SCE_CTRL_SQUARE != 0;
        if p.settings.is_none() && (up || down) {
            self.sound.player("menu_focus", 1, 0.4);
        }
        // A page's question: UP/DOWN choose YES or NO (NO first), CROSS answers, CIRCLE is no.
        if let Some((ask, mut yes)) = p.ask.take() {
            if up || down {
                yes = !yes;
            }
            if let Some((tx, ty)) = touch {
                let (w, x1) = (420.0 * K, left - 10.0 * K);
                let y0 = (544.0 - item * 3.0) * 0.5;
                if (x1 - w..=x1).contains(&tx) {
                    if (y0 + item..y0 + item * 2.0).contains(&ty) {
                        if yes { ok = true; } else { yes = true; self.sound.player("menu_focus", 1, 0.4); }
                    } else if (y0 + item * 2.0..=y0 + item * 3.0).contains(&ty) {
                        if !yes { ok = true; } else { yes = false; self.sound.player("menu_focus", 1, 0.4); }
                    }
                } else {
                    back = true;
                }
            }
            if back || (ok && !yes) {
                self.sound.player("menu_cancel", 1, 0.6);
            } else if ok {
                self.sound.player("menu_ok", 1, 0.6);
                match ask {
                    Ask::Overwrite(slot) => {
                        let label = slot.meta.kind.label();
                        p.msg = if self.write_slot(slot.meta.kind, true) { format!("Saved: {label}") } else { "Cannot save now".into() };
                        crate::info!("Pause menu: {label} overwritten");
                        p.save = None;
                    }
                    Ask::Delete(slot) => {
                        let label = slot.meta.kind.label();
                        match nvv_game::saves::delete(&saves_root(), &slot) {
                            Ok(()) => crate::info!("Pause menu: {label} deleted"),
                            Err(e) => crate::warn!("Pause menu: {label} not deleted: {e}"),
                        }
                        // The page again without it.
                        if let Some((slots, sel)) = p.save.as_mut() {
                            *slots = nvv_game::saves::manual(&saves_root());
                            *sel = (*sel).min(slots.len());
                        }
                        if let Some((slots, sel)) = p.load.as_mut() {
                            *slots = nvv_game::saves::list(&saves_root());
                            *sel = (*sel).min(slots.len().saturating_sub(1));
                            if slots.is_empty() {
                                p.load = None;
                                p.msg = "No saves".into();
                            }
                        }
                    }
                }
            } else {
                p.ask = Some((ask, yes));
            }
            self.pause = Some(p);
            return 0;
        }
        // The save page: CROSS on NEW SAVE saves in a new slot, on a save asks to overwrite
        // it; SQUARE asks to delete it; CIRCLE goes back [NVForever save-load.md: the
        // overwrite question defaults to No].
        if let Some((slots, sel)) = p.save.take() {
            let n = slots.len() + 1;
            let mut sel = if up { (sel + n - 1) % n } else if down { (sel + 1) % n } else { sel };
            if let Some((tx, ty)) = touch {
                let w = 620.0 * K;
                let (x1, x0) = (left, left - w);
                let rows = 6usize;
                let first = sel.saturating_sub(rows - 1);
                let top = 40.0 + 6.0 * 24.0 + 10.0;
                if ty >= 496.0 && (x0..=x1).contains(&tx) {
                    if tx >= x1 - 120.0 * K {
                        back = true;
                    } else if sel > 0 && tx >= x1 - 280.0 * K {
                        delete = true;
                    } else {
                        ok = true;
                    }
                } else if (x0..=x1).contains(&tx) {
                    for j in (first..n).take(rows) {
                        let y = top + (j - first) as f32 * item;
                        if (y..=y + item).contains(&ty) {
                            if sel == j {
                                ok = true;
                            } else {
                                sel = j;
                                self.sound.player("menu_focus", 1, 0.4);
                            }
                            break;
                        }
                    }
                }
            }
            if back {
                self.sound.player("menu_cancel", 1, 0.6);
            } else if ok && sel == 0 {
                self.sound.player("menu_ok", 1, 0.6);
                let k = nvv_game::saves::next_number(&saves_root());
                p.msg = if self.write_slot(nvv_game::saves::Kind::Manual(k), true) { format!("Saved: Save {k}") } else { "Cannot save now".into() };
            } else if ok {
                self.sound.player("menu_ok", 1, 0.6);
                p.ask = Some((Ask::Overwrite(slots[sel - 1].clone()), false));
                p.save = Some((slots, sel));
            } else if delete && sel > 0 {
                self.sound.player("menu_ok", 1, 0.6);
                p.ask = Some((Ask::Delete(slots[sel - 1].clone()), false));
                p.save = Some((slots, sel));
            } else {
                p.save = Some((slots, sel));
            }
            self.pause = Some(p);
            return 0;
        }
        // The Settings page: UP/DOWN the row, LEFT/RIGHT or CROSS change it, CIRCLE back
        // (the values kept in settings.txt).
        if let Some(row) = p.settings {
            p.settings = self.settings_frame(row, pressed, touch, self.game.running());
            self.pause = Some(p);
            return 0;
        }
        match p.load.take() {
            Some((slots, sel)) => {
                let n = slots.len().max(1);
                let mut sel = if up { (sel + n - 1) % n } else if down { (sel + 1) % n } else { sel };
                if let Some((tx, ty)) = touch {
                    let w = 620.0 * K;
                    let (x1, x0) = (left, left - w);
                    let rows = 6usize;
                    let first = sel.saturating_sub(rows - 1);
                    let top = 40.0 + 6.0 * 24.0 + 10.0;
                    if ty >= 496.0 && (x0..=x1).contains(&tx) {
                        if tx >= x1 - 120.0 * K {
                            back = true;
                        } else if sel < slots.len() && tx >= x1 - 280.0 * K {
                            delete = true;
                        } else {
                            ok = true;
                        }
                    } else if (x0..=x1).contains(&tx) {
                        for j in (first..slots.len()).take(rows) {
                            let y = top + (j - first) as f32 * item;
                            if (y..=y + item).contains(&ty) {
                                if sel == j {
                                    ok = true;
                                } else {
                                    sel = j;
                                    self.sound.player("menu_focus", 1, 0.4);
                                }
                                break;
                            }
                        }
                    }
                }
                if back {
                    self.sound.player("menu_cancel", 1, 0.6);
                } else if delete && sel < slots.len() {
                    self.sound.player("menu_ok", 1, 0.6);
                    p.ask = Some((Ask::Delete(slots[sel].clone()), false));
                    p.load = Some((slots, sel));
                } else if ok {
                    if let Some(s) = slots.get(sel) {
                        self.sound.player("menu_ok", 1, 0.6);
                        let dir = s.dir.clone();
                        self.relaunch(Some(&dir));
                        return 0;
                    }
                } else {
                    p.load = Some((slots, sel));
                }
                self.pause = Some(p);
            }
            None if p.quit.is_some() => {
                // Quit's question: YES goes back to the main menu (the game autosaved).
                let mut yes = p.quit.unwrap_or(false);
                if up || down {
                    yes = !yes;
                }
                if let Some((tx, ty)) = touch {
                    let (w, x1) = (420.0 * K, left - 10.0 * K);
                    let y0 = (544.0 - item * 3.0) * 0.5;
                    if (x1 - w..=x1).contains(&tx) {
                        if (y0 + item..y0 + item * 2.0).contains(&ty) {
                            if yes { ok = true; } else { yes = true; self.sound.player("menu_focus", 1, 0.4); }
                        } else if (y0 + item * 2.0..=y0 + item * 3.0).contains(&ty) {
                            if !yes { ok = true; } else { yes = false; self.sound.player("menu_focus", 1, 0.4); }
                        }
                    } else {
                        back = true;
                    }
                }
                if back {
                    self.sound.player("menu_cancel", 1, 0.6);
                    p.quit = None;
                } else if ok {
                    if yes {
                        self.sound.player("menu_ok", 1, 0.6);
                        crate::info!("Pause menu: quit to the main menu");
                        self.write_slot(nvv_game::saves::Kind::Auto, false);
                        self.relaunch(None);
                        return 0;
                    }
                    p.quit = None;
                } else {
                    p.quit = Some(yes);
                }
                self.pause = Some(p);
            }
            None => {
                let n = PAUSE_ENTRIES.len();
                if up {
                    p.sel = (p.sel + n - 1) % n;
                }
                if down {
                    p.sel = (p.sel + 1) % n;
                }
                if let Some((tx, ty)) = touch {
                    let y0 = (544.0 - item * n as f32) * 0.5;
                    if (left..=right).contains(&tx) {
                        for k in 0..n {
                            let y = y0 + k as f32 * item;
                            if (y..=y + item).contains(&ty) {
                                if p.sel == k {
                                    ok = true;
                                } else {
                                    p.sel = k;
                                    self.sound.player("menu_focus", 1, 0.4);
                                }
                                break;
                            }
                        }
                    }
                }
                if back {
                    self.sound.player("menu_cancel", 1, 0.6);
                    return 0;
                }
                if ok {
                    self.sound.player("menu_ok", 1, 0.6);
                    match PAUSE_ENTRIES[p.sel] {
                        "CONTINUE" => return 0,
                        "SETTINGS" => {
                            p.msg.clear();
                            p.settings = Some(0);
                        }
                        "SAVE" => {
                            if self.combat.dead_for.is_some() {
                                p.msg = "Cannot save now".into();
                            } else {
                                p.msg.clear();
                                p.save = Some((nvv_game::saves::manual(&saves_root()), 0));
                            }
                        }
                        "LOAD" => {
                            let slots = nvv_game::saves::list(&saves_root());
                            if slots.is_empty() {
                                p.msg = "No saves".into();
                            } else {
                                p.load = Some((slots, 0));
                            }
                        }
                        _ => p.quit = Some(false),
                    }
                }
                self.pause = Some(p);
            }
        }
        0
    }

    /// Draws pause menu `p` over the game (`details`: the picked save's, on the load list).
    fn draw_settings(ui: &mut nvv_render::ui::Ui, row: usize, settings: &nvv_game::settings::Settings, hardcore: Option<bool>, right: f32) {
        use nvv_game::mainmenu::UNIT as K;
        use nvv_game::settings::{Group, Row, ROWS};
        use nvv_render::ui::{Align, AMBER};
        let dim = [AMBER[0], AMBER[1], AMBER[2], 0.5];
        let width = 620.0 * K;
        let left = right - width;
        let item = 48.0 * K;
        ui.rect(left - 30.0 * K, 0.0, width + 30.0 * K, 544.0, [0.0, 0.0, 0.0, 0.63]);
        ui.text(7, left + 10.0 * K, 40.0, K, AMBER, Align::Left, "SETTINGS");
        let group = ROWS[row].group();
        let first = group.first();
        let section_width = width / Group::LABELS.len() as f32;
        for (j, label) in Group::LABELS.into_iter().enumerate() {
            let col = if j == group as usize { AMBER } else { dim };
            ui.text(3, left + (j as f32 + 0.5) * section_width, 70.0, 0.84, col, Align::Center, label);
        }
        for (j, r) in ROWS.iter().enumerate().skip(first).take_while(|(_, r)| r.group() == group) {
            let y = 106.0 + (j - first) as f32 * item;
            if j == row {
                nvv_game::hud::highlight(ui, left, y, width - 5.0 * K, item);
            }
            let locked = *r == Row::Hardcore && hardcore.is_none();
            let col = if j == row && !locked { AMBER } else { dim };
            let value = if locked { "In game".to_string() } else { settings.value(*r, hardcore.unwrap_or(false)) };
            ui.text(7, left + 15.0 * K, y + 10.0 * K, K, col, Align::Left, r.label());
            ui.text(7, right - 20.0 * K, y + 10.0 * K, K, col, Align::Right, &value);
        }
        ui.text(3, right - 20.0 * K, 510.0, 0.78, dim, Align::Right, "L/R) Category   LEFT/RIGHT) Change   O) Back");
    }

    fn draw_pause(ui: &mut nvv_render::ui::Ui, art: &nvv_game::hud::HudArt, p: &Pause, details: &[String]) {
        use nvv_game::mainmenu::UNIT as K;
        use nvv_render::ui::{Align, AMBER};
        let dim = [AMBER[0], AMBER[1], AMBER[2], 0.5];
        nvv_game::hud::draw_pause_screen(ui, art);
        // A page open dims the column except for its entry.
        let page = p.load.is_some() || p.quit.is_some() || p.save.is_some() || p.settings.is_some();
        let entries: Vec<(&str, bool)> = PAUSE_ENTRIES.iter().map(|e| (*e, true)).collect();
        nvv_game::hud::draw_column(ui, &entries, p.sel, !page);
        let (item, right) = (48.0 * K, 960.0 - 50.0 * K);
        let left = right - 375.0 * K;
        if !p.msg.is_empty() && !page {
            ui.text(3, right - 20.0 * K, (544.0 + item * PAUSE_ENTRIES.len() as f32) * 0.5 + 8.0, 1.0, AMBER, Align::Right, &p.msg);
        }
        // A page's question, or Quit's.
        let question = match (&p.ask, p.quit) {
            (Some((Ask::Overwrite(s), yes)), _) => Some((format!("Overwrite {}?", s.meta.kind.label()), *yes)),
            (Some((Ask::Delete(s), yes)), _) => Some((format!("Delete {}?", s.meta.kind.label()), *yes)),
            (None, Some(yes)) => Some(("Quit to the main menu?".to_string(), yes)),
            _ => None,
        };
        if let Some((save_page, sel)) = &p.save {
            // The save page left of the column, as the load page: NEW SAVE over the
            // numbered saves; the chosen save's details over the list.
            let w = 620.0 * K;
            let x1 = left;
            let x0 = x1 - w;
            ui.rect(x0 - 30.0 * K, 0.0, w + 30.0 * K, 544.0, [0.0, 0.0, 0.0, 0.63]);
            for (k, d) in details.iter().enumerate() {
                ui.text(3, x0 + 10.0 * K, 40.0 + k as f32 * 24.0, 0.95, AMBER, Align::Left, d);
            }
            let rows = 6usize;
            let first = sel.saturating_sub(rows - 1);
            let top = 40.0 + 6.0 * 24.0 + 10.0;
            let labels: Vec<String> = std::iter::once("NEW SAVE".to_string())
                .chain(save_page.iter().map(|s| {
                    let place = if s.meta.place.is_empty() { String::new() } else { format!(", {}", s.meta.place) };
                    format!("{}{place}", s.meta.kind.label())
                }))
                .collect();
            for (j, label) in labels.iter().enumerate().skip(first).take(rows) {
                let y = top + (j - first) as f32 * item;
                if j == *sel && question.is_none() {
                    nvv_game::hud::highlight(ui, x0, y, w - 5.0 * K, item);
                }
                ui.text(7, x1 - 20.0 * K, y + 10.0 * K, K, if j == *sel { AMBER } else { dim }, Align::Right, label);
            }
            let hint = if *sel == 0 { "X) Save   O) Back" } else { "X) Overwrite   []) Delete   O) Back" };
            ui.text(3, x1 - 20.0 * K, 544.0 - 34.0, 0.9, dim, Align::Right, hint);
        }
        if let Some((text, yes)) = question {
            // The question left of the column, YES and NO under it.
            let (w, x1) = (420.0 * K, left - 10.0 * K);
            let y0 = (544.0 - item * 3.0) * 0.5;
            ui.rect(x1 - w - 20.0 * K, y0 - 30.0 * K, w + 40.0 * K, item * 3.0 + 60.0 * K, [0.0, 0.0, 0.0, 0.85]);
            ui.text(7, x1 - 20.0 * K, y0 + 10.0 * K, K, AMBER, Align::Right, &text);
            for (j, (label, on)) in [("YES", yes), ("NO", !yes)].into_iter().enumerate() {
                let y = y0 + (j + 1) as f32 * item;
                if on {
                    nvv_game::hud::highlight(ui, x1 - w, y, w - 5.0 * K, item);
                }
                ui.text(7, x1 - 20.0 * K, y + 10.0 * K, K, AMBER, Align::Right, label);
            }
        }
        if let Some((slots, sel)) = &p.load {
            // The load page left of the column: its dark panel, the chosen save's details
            // over the list, the list a page at a time.
            let w = 620.0 * K;
            let x1 = left;
            let x0 = x1 - w;
            ui.rect(x0 - 30.0 * K, 0.0, w + 30.0 * K, 544.0, [0.0, 0.0, 0.0, 0.63]);
            for (k, d) in details.iter().enumerate() {
                ui.text(3, x0 + 10.0 * K, 40.0 + k as f32 * 24.0, 0.95, AMBER, Align::Left, d);
            }
            let rows = 6usize;
            let first = sel.saturating_sub(rows - 1);
            let top = 40.0 + 6.0 * 24.0 + 10.0;
            for (j, s) in slots.iter().enumerate().skip(first).take(rows) {
                let y = top + (j - first) as f32 * item;
                if j == *sel {
                    nvv_game::hud::highlight(ui, x0, y, w - 5.0 * K, item);
                }
                let place = if s.meta.place.is_empty() { String::new() } else { format!(", {}", s.meta.place) };
                ui.text(7, x1 - 20.0 * K, y + 10.0 * K, K, if j == *sel { AMBER } else { dim }, Align::Right, &format!("{}{place}", s.meta.kind.label()));
            }
            ui.text(3, x1 - 20.0 * K, 544.0 - 34.0, 0.9, dim, Align::Right, "X) Load   []) Delete   O) Back");
        }
    }

    /// Puts the game back as saved (after loading, the first cells already around it).
    fn restore(&mut self, sv: &nvv_game::save::SaveGame) {
        self.objects.reshow();
        self.hour = sv.hour;
        if let Some((x, l)) = sv.xp {
            self.progress = nvv_game::xp::Progress { xp: x, level: l.max(1), points: 0 };
        }
        if let Some(p) = sv.pins {
            self.items.pins = p;
        }
        if let Some((points, values)) = &sv.skills {
            self.progress.points = *points;
            for (s, v) in self.xp_rules.skills.iter_mut().zip(values) {
                s.1 = *v;
            }
        }
        self.combat.max_health = self.xp_rules.max_health(self.progress.level);
        self.combat.health = sv.health.clamp(1.0, self.combat.max_health);
        self.combat.kills = sv.kills;
        self.pipboy.set_found(&sv.found);
        self.pipboy.active_quest = sv.active_quest.clone();
        if let Some(edid) = &sv.radio {
            let i = self.radio.stations.iter().position(|s| &s.edid == edid);
            self.radio.tune(i);
            self.game.pipboy_tuned(i.map(|i| self.radio.stations[i].reference).filter(|&r| r != 0));
        }
        if let Some((s, c)) = sv.items {
            self.items.stimpaks = s;
            self.items.caps = c;
        }
        self.items.ammo = sv.ammo.iter().cloned().collect();
        self.hotkeys = sv.hotkeys;
        nvv_game::hotkeys::free_ammo_swap(&mut self.hotkeys);
        self.loot.taken = sv.taken.iter().copied().collect();
        // The weapons carried and the one held (its magazine and rounds are `mag` and
        // `reserve`; the others' rounds are among the ammunition).
        if let Some((held, carried)) = sv.weapons.clone() {
            let dir = Path::new(config::cooked_dir());
            self.carried = carried.iter().filter_map(|(id, _)| Some((*id, nvv_game::weapon::WeaponDef::load_id(dir, *id)?.name))).collect();
            self.mags = carried.iter().copied().collect();
            if held != self.gun.def.id && self.carried.iter().any(|c| c.0 == held) {
                self.gun.mag = self.mags.get(&self.gun.def.id).copied().unwrap_or(0);
                self.gun.reserve = self.items.ammo.get(&self.gun.def.ammo).copied().unwrap_or(0);
                // At once: the lines below set the new gun's rounds (a load, behind its screen).
                self.pending_equip = None;
                self.equip_now(held);
            }
        }
        self.gun.mag = sv.mag.min(self.gun.def.clip);
        self.gun.reserve = sv.reserve;
        let mut found = 0;
        if let Some(a) = &self.actors {
            let mut a = a.borrow_mut();
            let index: std::collections::HashMap<u32, usize> = a.placed.iter().enumerate().map(|(i, p)| (p.form_id, i)).collect();
            for s in &sv.actors {
                let Some(&i) = index.get(&s.form_id) else { continue };
                let st = &mut a.states[i];
                st.pos = s.pos;
                st.rot_z = s.rot_z;
                st.health = if s.dead { 0.0 } else { s.health.max(1.0) };
                st.dead = s.dead;
                st.fall = if s.dead { 1.0 } else { 0.0 };
                st.clip = nvv_render::actors::Clip::Idle;
                found += 1;
            }
        }
        self.outside = sv.outside;
        match sv.place {
            Place::Interior(_) => self.enter(sv.place, sv.pos, 0.0),
            Place::Exterior(w) => {
                if self.world_cooked(w) {
                    self.switch_world(w);
                    self.collision.set_space(nvv_phys::Space::Exterior(w));
                }
                self.body = nvv_phys::Character::new(sv.pos);
                self.eye = self.body.eye();
            }
        }
        self.yaw = sv.yaw;
        self.pitch = sv.pitch;
        self.toast = None;
        crate::info!(
            "Save: back in {} at ({:.0}, {:.0}, {:.0}), {:02}:{:02}, health {:.0}, {}/{} rounds, {} kills, {} of {} changed actors found",
            self.place_name(sv.place),
            sv.pos.x,
            sv.pos.y,
            sv.pos.z,
            sv.hour as u32,
            (sv.hour.fract() * 60.0) as u32,
            self.combat.health,
            self.gun.mag,
            self.gun.reserve,
            sv.kills,
            found,
            sv.actors.len()
        );
    }

    /// The sounds the player makes, decoded now (the weapon, impacts, footsteps, the
    /// Stimpak); the rest decode on workers when first wanted.
    fn preload_sounds(&mut self) {
        self.sound.spawn = Some(spawn_job);
        let t = crate::now_us();
        let mut files: Vec<String> = self.gun.def.sounds.values().flatten().cloned().collect();
        files.extend((1..=4).map(|k| format!("sound/gun_fire_{k}.wav")));
        files.extend((1..=3).map(|k| format!("sound/impact_flesh_{k}.wav")));
        files.extend(["menu_focus", "menu_ok", "menu_cancel"].map(|s| format!("sound/{s}_1.wav")));
        files.extend(self.sound.footstep_files(&["Dirt", "ConcSolid"]));
        files.extend(self.loot.stimpak.sound.clone());
        files.sort();
        files.dedup();
        // On the workers: 51 files took 2.6 s of boot on the main thread (observed 2026-11-28).
        self.sound.preload_async(&files);
        crate::info!("Sound: {} player sounds being decoded on the workers (queued in {:.0} ms)", files.len(), (crate::now_us() - t) as f32 / 1000.0);
    }

    /// The Pip-Boy on the arm and its menu's pictures (`nvv-actors --pipboy`, `ui/`).
    fn load_pipboy(&mut self) {
        let dir = Path::new(config::cooked_dir());
        self.pipboy.art = nvv_game::pipboy::Art::load(&mut self.renderer, dir);
        match nvv_render::pipboy::PipBoyRig::load(&mut self.renderer, dir) {
            Ok(r) => {
                crate::info!("Pip-Boy: the 3D Pip-Boy on the arm, its screen a {}x{} texture; touch the buttons and the screen", r.screen.width, r.screen.height);
                self.rig = Some(r);
            }
            Err(e) => crate::warn!("Pip-Boy: no 3D Pip-Boy ({e}); the menu is drawn flat"),
        }
    }

    /// The Pip-Boy's world map picture (`map/`).
    fn load_map(&mut self) {
        let dir = Path::new(config::cooked_dir()).join("map");
        let corners = std::fs::read_to_string(dir.join("map.txt")).ok().and_then(|t| nvv_game::pipboy::WorldMap::corners(&t));
        let bytes = std::fs::read(dir.join("worldmap.dds")).ok();
        let (Some((nw, se)), Some(b)) = (corners, bytes) else {
            crate::warn!("Map: no map/ (nvv-cook --map)");
            return;
        };
        let gl = &self.renderer.gl;
        match self.renderer.textures.load_dds(gl, "worldmap", &b, 0) {
            Some(t) => {
                self.pipboy.map = Some(nvv_game::pipboy::WorldMap { texture: t, nw, se });
                self.maps.insert(main_world(), nvv_game::pipboy::WorldMap { texture: t, nw, se });
                crate::info!("Map: world map picture in ({} bytes), cells {nw:?} to {se:?}", b.len());
            }
            None => crate::warn!("Map: the picture did not load"),
        }
    }

    /// Hostile actors and their guns (`actors/arms.txt`): the guns go in their hands.
    fn arm_hostiles(&mut self) {
        let arms = nvv_game::arms::Arms::load(Path::new(config::cooked_dir()));
        let mut in_hand = 0;
        if let Some(a) = &self.actors {
            let mut a = a.borrow_mut();
            for i in 0..a.placed.len() {
                if let Some(g) = arms.gun_of(a.placed[i].form_id) {
                    a.held.insert(i, g.model.clone());
                    // Running with the weapon held (the weapon type's own run).
                    if let Some(r) = &g.run_clip {
                        a.placed[i].run = Some(r.clone());
                    }
                    in_hand += 1;
                }
            }
        }
        crate::info!("Hostile: {} actors attack the player (NVForever's rules), {in_hand} placed here with a gun ({} kinds)", arms.hostile.len(), arms.guns.len());
        self.combat.arms = arms;
        self.combat.creature_catalogue = nvv_game::creature_attacks::Catalogue::load(Path::new(config::cooked_dir()));
        let catalogue = &self.combat.creature_catalogue.rigs;
        crate::info!("Creature attacks: {} clips with contact timings on {} skeletons", catalogue.values().map(Vec::len).sum::<usize>(), catalogue.len());
        // The skeletons' body parts (shots by part, V.A.T.S.).
        if let Ok(rd) = std::fs::read_dir(Path::new(config::cooked_dir()).join("actors").join("bodyparts")) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().replace(".txt", ".nvb");
                if let Ok(t) = std::fs::read_to_string(e.path()) {
                    self.combat.parts.insert(name, nvv_game::vats::parse_parts(&t));
                }
            }
        }
        crate::info!("Body parts: {} skeletons (a shot's damage is its part's; the rear touch pad enters V.A.T.S.)", self.combat.parts.len());
    }

    /// Read attack data from the weapon manifests already cooked for this installation.
    /// The old arms table still supplies firearms and embedded robot weapons it knows.
    fn register_npc_weapon(&mut self, id: u32) -> bool {
        use nvv_game::arms::{Attack, NpcGun, TimedAttack};
        if let Some(g) = self.combat.arms.guns.get_mut(&id) {
            // A gun of the cooked list: its pacing from the record, once the rules have it.
            if !g.paced {
                if let Some(s) = self.game.weapon_stats(id) {
                    (g.paced, g.automatic, g.fire_rate, g.semi_delay) = (true, s.automatic, s.fire_rate, s.semi_auto_fire_delay);
                }
            }
            return true;
        }
        let (Some(cd), Some(stats)) = (crate::gamecombat::data(), self.game.weapon_stats(id)) else { return false };
        let Some(def) = self.npc_weapons.entry(id).or_insert_with(|| nvv_game::weapon::WeaponDef::load_id(Path::new(config::cooked_dir()), id)).as_ref() else { return false };
        let Some(model) = def.model.clone() else { return false };
        let attack = if let Some(reach) = def.melee {
            Some(Attack::Melee { reach: (reach * cd.rules.combat_distance + 24.0).max(55.0) })
        } else if def.thrown {
            let Some((p, chain)) = self.game.flying_shot(id, None) else { return false };
            let min = if chain.explosion.is_some() { 550.0 } else { 180.0 };
            let max = fnv_combat::vats::throw_reach(p.speed, p.fall() * nvv_game::projectiles::GRAVITY).min(1500.0);
            if !p.speed.is_finite() || p.speed <= 0.0 || max <= min {
                return false;
            }
            Some(Attack::Throw { min, max })
        } else {
            None
        };
        let clip = |key| def.clips.get(key).cloned();
        if let Some(kind) = attack {
            let contact = def.clips.get("tp_attack_hit").and_then(|s| s.parse::<f32>().ok()).filter(|t| t.is_finite());
            let duration = def.clips.get("tp_attack").and_then(|name| self.actors.as_ref()?.borrow_mut().preload_clip(name));
            let fallback = def.delay.max(contact.unwrap_or(0.0) + 0.2).max(0.55);
            self.combat.arms.attacks.insert(id, TimedAttack::new(kind, contact, duration.unwrap_or(fallback)));
        }
        self.combat.arms.guns.insert(id, NpcGun {
            model,
            damage: def.damage,
            delay: def.delay.max(0.05),
            spread: stats.min_spread,
            range: if stats.max_range > 0.0 { stats.max_range.max(300.0) } else { 2500.0 },
            min: 255.0,
            max: 2900.0,
            files: def.sounds.get("fire").cloned().unwrap_or_default(),
            aim_clip: clip("tp_aim"),
            attack_clip: clip("tp_attack"),
            run_clip: clip("tp_fastforward"),
            paced: true,
            automatic: stats.automatic,
            fire_rate: stats.fire_rate,
            semi_delay: stats.semi_auto_fire_delay,
        });
        true
    }

    /// The dead actor in reach to search (logged when it changes).
    fn find_corpse(&mut self) {
        if self.controls_off[5] {
            self.corpse = None;
            self.chest = None;
            self.terminal = None;
            self.activator = None;
            self.seat = None;
            return;
        }
        // What the activation pick touches first, as the original's crosshair: a body (its
        // bounds), else a container, a terminal, an activator, a seat (each a capsule about
        // its reference), none of them from behind or aside [NVForever physics.md: a sphere
        // of 16 swept 150 along the view].
        let (eye, view) = self.view_ray();
        let here = self.here();
        let near = match (&self.actors, self.walking && self.combat.dead_for.is_none() && self.talk.is_none()) {
            (Some(a), true) => {
                let a = a.borrow();
                self.nearby
                    .actors
                    .iter()
                    .copied()
                    .filter(|&i| i < a.placed.len() && a.placed[i].place == here && a.states[i].dead)
                    .filter_map(|i| {
                        let (c, r) = a.bounds(i)?;
                        let r = (r * 0.45).clamp(20.0, 70.0);
                        pick_capsule(eye, view, c, c, r, PICK_REACH).map(|t| (i, t))
                    })
                    .min_by(|x, y| x.1.total_cmp(&y.1))
                    .map(|(i, _)| i)
            }
            _ => None,
        };
        // A piece of a body (a severed limb, a bit of an exploded part) belongs to its actor: the
        // crosshair on it names that body, and X searches it [NVForever dismemberment.md §6].
        let near = near.or_else(|| {
            if !(self.walking && self.combat.dead_for.is_none() && self.talk.is_none()) || self.gore_bits.is_empty() {
                return None;
            }
            let actors = self.actors.as_ref()?.borrow();
            self.gore_bits
                .iter()
                .filter(|b| b.place == here)
                .filter_map(|b| {
                    let owner = b.owner.filter(|&o| o < actors.placed.len() && actors.states[o].dead)?;
                    let c = self.gore_phys.pose(b.id).or(b.rest)?.w_axis.truncate();
                    pick_capsule(eye, view, c, c, b.reach, PICK_REACH).map(|t| (owner, t))
                })
                .min_by(|x, y| x.1.total_cmp(&y.1))
                .map(|(o, _)| o)
        });
        let dir = Vec3::new(self.yaw.cos(), self.yaw.sin(), 0.0);
        let _ = dir;
        let chest = if near.is_none() && self.walking && self.talk.is_none() {
            self.nearby
                .containers
                .iter()
                .copied()
                .filter_map(|k| self.loot.containers.get(k).map(|c| (k, c)))
                .filter(|(_, c)| c.place == here && self.loot.has(c.id))
                .filter_map(|(k, c)| pick_capsule(eye, view, c.pos, c.pos + Vec3::Z * 70.0, 40.0, PICK_REACH).map(|t| (k, t)))
                .min_by(|x, y| x.1.total_cmp(&y.1))
                .map(|(k, _)| k)
        } else {
            None
        };
        // A terminal in reach (NVForever runs it): the nearest within 150 units ahead.
        let terminal = if near.is_none() && chest.is_none() && self.walking && self.game.running() {
            let (here, feet) = (self.here(), self.body.pos);
            let flat = Vec3::new(dir.x, dir.y, 0.0).normalize_or_zero();
            self.nearby
                .terminals
                .iter()
                .map(|&k| (k, &self.terminals[k]))
                .filter(|(_, t)| t.1 == here)
                .filter_map(|(k, t)| {
                    let _ = (feet, flat);
                    pick_capsule(eye, view, t.2, t.2 + Vec3::Z * 110.0, 35.0, PICK_REACH).map(|d| (k, d))
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(k, _)| k)
        } else {
            None
        };
        if terminal != self.terminal {
            if let Some(k) = terminal {
                crate::info!("In reach: terminal {} (CROSS)", self.terminals[k].3);
            }
            self.terminal = terminal;
        }
        // An activator in reach (NVForever runs its script): the nearest within 170 units
        // ahead that the game has in the world.
        let activator = if near.is_none() && chest.is_none() && terminal.is_none() && self.walking && self.game.running() {
            let (here, feet) = (self.here(), self.body.pos);
            let flat = Vec3::new(dir.x, dir.y, 0.0).normalize_or_zero();
            self.nearby
                .activators
                .iter()
                .map(|&k| (k, &self.activators[k]))
                .filter(|(_, t)| t.1 == here)
                .filter_map(|(k, t)| {
                    let _ = (feet, flat);
                    let small = self.mine_ids.contains(&t.0) || self.game.ref_base(t.0).is_some_and(|b| self.mine_items.contains(&b));
                    if small {
                        pick_capsule(eye, view, t.2, t.2 + Vec3::Z * 16.0, 22.0, PICK_REACH).map(|d| (k, d))
                    } else {
                        pick_capsule(eye, view, t.2, t.2 + Vec3::Z * 90.0, 45.0, PICK_REACH).map(|d| (k, d))
                    }
                })
                .filter(|(k, _)| self.game.ref_enabled(self.activators[*k].0))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(k, _)| k)
        } else {
            None
        };
        if activator != self.activator {
            if let Some(k) = activator {
                crate::info!("In reach: {} (CROSS)", self.activators[k].3);
            }
            self.activator = activator;
        }
        // A seat in reach: the nearest entry point within 110 units, ahead or underfoot.
        let seat = if near.is_none() && chest.is_none() && terminal.is_none() && activator.is_none() && self.walking && self.seated.is_none() && self.game.running() {
            let (here, feet) = (self.here(), self.body.pos);
            let flat = Vec3::new(dir.x, dir.y, 0.0).normalize_or_zero();
            self.nearby
                .seats
                .iter()
                .map(|&k| (k, &self.seats[k]))
                .filter(|(_, t)| t.1 == here)
                .filter_map(|(k, t)| {
                    let _ = (feet, flat);
                    pick_capsule(eye, view, t.2, t.2 + Vec3::Z * 90.0, 40.0, PICK_REACH).map(|d| (k, d))
                })
                .filter(|(k, _)| self.game.ref_enabled(self.seats[*k].0) && !self.game.seat_taken(self.seats[*k].0))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(k, _)| k)
        } else {
            None
        };
        if seat != self.seat {
            if let Some(k) = seat {
                crate::info!("In reach: {} to sit on (CROSS)", self.seats[k].5);
            }
            self.seat = seat;
        }
        if chest != self.chest {
            if let Some(k) = chest {
                crate::info!("In reach to search: {}", self.loot.containers[k].name);
            }
            self.chest = chest;
        }
        if near != self.corpse {
            if let (Some(i), Some(a)) = (near, &self.actors) {
                let a = a.borrow();
                let id = a.placed[i].form_id;
                crate::info!("In reach to search: {} ({})", a.placed[i].name, if self.loot.has(id) { "holds something" } else { "nothing left" });
            }
            self.corpse = near;
        }
    }

    /// Takes everything from body `i`.
    fn search(&mut self, i: usize) {
        let Some(a) = &self.actors else { return };
        let (id, name) = {
            let a = a.borrow();
            (a.placed[i].form_id, a.placed[i].name.clone())
        };
        if self.game.running() {
            self.open_loot(id, &name);
            return;
        }
        let got = self.loot.take(id, &self.gun.def.ammo, &mut self.gun.reserve, &mut self.items);
        let mut msg = nvv_game::loot::Loot::describe(&got);
        // The gun a gunman fought with, taken with its magazine (once).
        let gun_id = self.combat.arms.hostile.get(&id).copied().flatten();
        if let Some(g) = gun_id.filter(|g| !self.carried.iter().any(|c| c.0 == *g) && !self.loot_taken_guns.contains(&id)) {
            if let Some(def) = nvv_game::weapon::WeaponDef::load_id(Path::new(config::cooked_dir()), g) {
                self.loot_taken_guns.push(id);
                self.mags.insert(g, def.clip);
                crate::info!("Picked up {} ({} rounds of {} in it); the Pip-Boy's Weapons holds it", def.name, def.clip, def.ammo);
                msg = if msg == "Empty" { def.name.clone() } else { format!("{}, {msg}", def.name) };
                self.carried.push((g, def.name));
            }
        }
        crate::info!("Searched {name}: {msg}");
        self.toast = Some((msg, 2.5));
    }

    /// Holds carried weapon `id`: the one held goes back to the carried ones with its
    /// magazine, its rounds to the ammunition; the new one comes out with its own
    /// magazine, its ammunition's rounds, its model, sounds and clips.
    /// The held gun after a mod went on or off: its magazine as modded (the rounds over a
    /// smaller one go back to the reserve).
    fn apply_weapon_mods(&mut self) {
        let id = self.gun.def.id;
        let cooked = nvv_game::weapon::WeaponDef::load_id(Path::new(config::cooked_dir()), id);
        if let Some((model, sighting)) = cooked.as_ref().map(|d| d.with_mods(self.game.weapon_mods_on(id))) {
            if model != self.gun.def.model {
                crate::info!("Weapon: {} looks modded now ({:?} -> {:?})", self.gun.def.name, self.gun.def.model, model);
                self.gun.def.model = model;
                self.gun.def.sighting = sighting;
                let g = &self.gun;
                if let Some(h) = self.hands.as_mut() {
                    h.set_weapon(&mut self.renderer, g.def.model.as_deref(), &g.def.clips, g.def.sighting);
                }
                if let Some(b) = self.player_body.as_mut() {
                    b.set_weapon(&mut self.renderer, g.def.model.as_deref(), &g.def.clips);
                }
            }
        }
        let base = cooked.map_or(self.gun.def.clip, |d| d.clip);
        let clip = self.game.modded_clip(id).unwrap_or(base);
        if clip != self.gun.def.clip {
            crate::info!("Weapon: {} magazine {} -> {clip}", self.gun.def.name, self.gun.def.clip);
            self.gun.def.clip = clip;
            if self.gun.mag > clip {
                self.gun.reserve += self.gun.mag - clip;
                self.gun.mag = clip;
            }
        }
        self.gun_synced_for = None;
        self.sync_gun_if_needed();
        self.hud_check = 0.0;
    }

    /// Asks for carried weapon `id` in hand. The held one stays until the new one's files
    /// (its model and textures, its first- and third-person clips) are read on a worker;
    /// then [`World::equip_now`] swaps them from memory (2026-12-01: read on the main
    /// thread, a change held the frame 2.9 s).
    fn equip(&mut self, id: u32) {
        if id == self.gun.def.id || self.pending_equip.as_ref().is_some_and(|p| p.0 == id) {
            return;
        }
        let dir = Path::new(config::cooked_dir()).to_path_buf();
        let Some(def) = nvv_game::weapon::WeaponDef::load_id(&dir, id) else {
            crate::warn!("Weapon {id:08X}: no weapon/{id:08X}.txt");
            return;
        };
        let mut models: Vec<String> = def.with_mods(self.game.weapon_mods_on(id)).0.into_iter().collect();
        models.extend(def.muzzle.as_ref().map(|m| m.0.clone()));
        // A fist weapon's hand model worn over the first-person arms is a model, not a clip.
        models.extend(def.clips.get("fp_worn").cloned());
        let clips: Vec<String> = def.clips.iter().filter(|(k, _)| k.as_str() != "fp_worn").map(|(_, v)| v.clone()).collect();
        let gen = nvv_cooked::texpak::begin_prefetch();
        let (tx, rx) = std::sync::mpsc::channel();
        rayon::spawn(move || {
            let t = crate::now_us();
            let mut n = 0;
            for m in &models {
                if nvv_cooked::texpak::prefetch_generation() != gen {
                    return;
                }
                if nvv_cooked::texpak::prefetch_gen(&dir, "models", m, gen) {
                    n += 1;
                    // The model's textures too.
                    if let Some(f) = nvv_cooked::texpak::read_actor_file(&dir, "models", m).and_then(|b| nvv_cooked::actors::ModelFile::from_bytes(&b).ok()) {
                        for tex in &f.textures {
                            if nvv_cooked::texpak::prefetch_generation() != gen {
                                return;
                            }
                            n += nvv_cooked::texpak::prefetch_gen(&dir, nvv_cooked::TEXTURE_DIR, tex, gen) as usize;
                        }
                    }
                }
            }
            for c in &clips {
                if nvv_cooked::texpak::prefetch_generation() != gen {
                    return;
                }
                n += nvv_cooked::texpak::prefetch_gen(&dir, "anims", c, gen) as usize;
            }
            let _ = tx.send((n, crate::now_us() - t));
        });
        crate::info!("Weapon: {} asked for; its files are read on a worker, the held one stays meanwhile", def.name);
        self.pending_equip = Some((id, rx, crate::now_us()));
    }

    /// A weapon asked for whose files are read: in hand now.
    fn equip_frame(&mut self) {
        let Some((id, rx, since)) = self.pending_equip.take() else { return };
        match rx.try_recv() {
            Ok((files, read_us)) => {
                crate::info!("Weapon: {files} files read ahead in {:.0} ms (asked {:.0} ms ago)", read_us as f32 / 1000.0, (crate::now_us() - since) as f32 / 1000.0);
                self.equip_now(id);
                nvv_cooked::texpak::clear_prefetched();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => self.pending_equip = Some((id, rx, since)),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.equip_now(id),
        }
    }

    fn equip_now(&mut self, id: u32) {
        if id == self.gun.def.id {
            return;
        }
        let dir = Path::new(config::cooked_dir());
        let Some(def) = nvv_game::weapon::WeaponDef::load_id(dir, id) else {
            crate::warn!("Weapon {id:08X}: no weapon/{id:08X}.txt");
            return;
        };
        let t = crate::now_us();
        let old = &self.gun;
        self.mags.insert(old.def.id, old.mag);
        if !old.def.ammo.is_empty() {
            *self.items.ammo.entry(old.def.ammo.clone()).or_insert(0) = old.reserve;
        }
        let mut def = def;
        // Its look with its mods on (a scope, a longer barrel: the WEAP's MWD models).
        (def.model, def.sighting) = def.with_mods(self.game.weapon_mods_on(id));
        // Its mods' magazine (Extended Magazines) [NVForever WeaponStats::modded].
        if let Some(c) = self.game.modded_clip(id) {
            def.clip = c;
        }
        let mut g = nvv_game::weapon::Gun::new(def);
        g.reserve = self.items.ammo.remove(&g.def.ammo).unwrap_or(0);
        g.mag = self.mags.get(&id).copied().unwrap_or(0).min(g.def.clip);
        let model = g.def.model.clone();
        let t_model = crate::now_us();
        if self.hands.is_none() {
            match (&mut self.in_hand, model.as_deref()) {
                (Some(vm), Some(m)) => {
                    if vm.set_model(&mut self.renderer, dir, m).is_err() {
                        if let Some(old) = self.in_hand.take() {
                            old.free(&mut self.renderer);
                        }
                    }
                }
                (None, Some(m)) => {
                    self.in_hand = nvv_render::actors::ViewModel::load(&mut self.renderer, dir, m).ok();
                }
                (Some(_), None) => {
                    if let Some(old) = self.in_hand.take() {
                        old.free(&mut self.renderer);
                    }
                }
                (None, None) => {}
            }
        } else if let Some(old) = self.in_hand.take() {
            old.free(&mut self.renderer);
        }
        let t_model = crate::now_us() - t_model;
        crate::info!(
            "Weapon clips for {} ({}): aim {:?}, attack {:?}, reload {:?}, equip {:?}; body aim {:?}",
            g.def.name,
            g.def.prefix,
            g.def.clips.get("fp_aim"),
            g.def.clips.get("fp_attack"),
            g.def.clips.get("fp_reload"),
            g.def.clips.get("fp_equip"),
            g.def.clips.get("tp_aim")
        );
        let t_hands = crate::now_us();
        if let Some(h) = self.hands.as_mut() {
            h.set_weapon(&mut self.renderer, model.as_deref(), &g.def.clips, g.def.sighting);
            h.set_muzzle(&mut self.renderer, g.def.muzzle.as_ref().map(|(m, _, t)| (m.clone(), Mat4::from_cols_array(t))));
        }
        let t_hands = crate::now_us() - t_hands;
        let t_body = crate::now_us();
        if let Some(b) = self.player_body.as_mut() {
            b.set_weapon(&mut self.renderer, model.as_deref(), &g.def.clips);
        }
        let t_body = crate::now_us() - t_body;
        crate::info!("Weapon: swap took model {:.0} ms, first-person {:.0} ms, third-person {:.0} ms", t_model as f32 / 1000.0, t_hands as f32 / 1000.0, t_body as f32 / 1000.0);
        let files: Vec<String> = g.def.sounds.values().flatten().cloned().collect();
        self.sound.preload_async(&files);
        crate::info!(
            "Weapon: {} in hand ({} damage, {}/{} rounds, {} left of {}, type {}) in {:.0} ms",
            g.def.name,
            g.def.damage,
            g.mag,
            g.def.clip,
            g.reserve,
            if g.def.ammo.is_empty() { "-" } else { &g.def.ammo },
            g.def.prefix,
            (crate::now_us() - t) as f32 / 1000.0
        );
        self.toast = Some((g.def.name.clone(), 1.5));
        self.gun = g;
        self.game.sync_equipped_weapon(id);
        self.kick = Default::default();
        self.draw_clips_for = None;
        self.gun_synced_for = None;
        self.sync_gun_if_needed();
        if self.gun.regen_rate > 0.0 && !self.mags.contains_key(&id) {
            self.gun.mag = self.gun.def.clip;
        }
        self.hud_check = 0.0;
    }

    /// Uses a Stimpak (if any, and not at full health).
    fn use_stimpak(&mut self) {
        if self.combat.dead_for.is_some() || self.pipboy.open {
            return;
        }
        self.use_stimpak_now();
    }

    /// Uses a Stimpak now (also from the Pip-Boy's Aid).
    fn use_stimpak_now(&mut self) {
        self.use_stimpak_on(None)
    }

    /// [`Self::use_stimpak_now`] on limb `limb` (CND's order, 0 head .. 5 right leg), which
    /// then takes its whole restore; none spreads it over the body.
    fn use_stimpak_on(&mut self, limb: Option<usize>) {
        if self.combat.dead_for.is_some() {
            return;
        }
        if self.game.running() {
            // NVForever's Stimpak: from its inventory, its own healing.
            if self.game.item_count(STIMPAK) == 0 {
                self.toast = Some(("No Stimpaks".to_string(), 1.5));
            } else if let Some(l) = self.game.use_item_on(STIMPAK, limb.map(|k| 25 + k as u16)) {
                let l = match limb {
                    Some(k) => format!("{l} ({})", nvv_game::pipboy::LIMB_NAMES[k]),
                    None => l,
                };
                crate::info!("{l}");
                self.toast = Some((l, 1.5));
            }
            return;
        }
        if self.items.stimpaks == 0 {
            self.toast = Some(("No Stimpaks".to_string(), 1.5));
            return;
        }
        if self.combat.health >= self.combat.max_health && self.healing.left <= 0.0 {
            self.toast = Some(("Health is full".to_string(), 1.5));
            return;
        }
        self.items.stimpaks -= 1;
        let s = self.loot.stimpak.clone();
        self.healing.left += s.heal * s.seconds;
        self.healing.rate = s.heal;
        if let Some(f) = &s.sound {
            self.sound.effect(std::slice::from_ref(f), 0.8);
        }
        crate::info!("Stimpak used: +{:.0} health over {:.0} s, {} left", s.heal * s.seconds, s.seconds, self.items.stimpaks);
        self.toast = Some((format!("Stimpak ({} left)", self.items.stimpaks), 1.5));
    }

    /// Pip-Boy buttons: TRIANGLE opens it on foot (not talking or dead); while open it takes
    /// every press (returns the presses left for the game: none while open).
    /// CIRCLE with the Pip-Boy down: a tap opens it (on release), a hold of
    /// [`PIPBOY_LIGHT_HOLD`] switches its light on or off. The press goes on to the
    /// Pip-Boy's own input only as a tap.
    fn pipboy_button(&mut self, pressed: u32, down: bool, dt: f32) -> u32 {
        let free = !self.pipboy.open
            && self.hotkey_wheel.is_none()
            && self.walking
            && self.talk.is_none()
            && self.live.is_none()
            && self.wheel.is_none()
            && self.looting.is_none()
            && self.craft.is_none()
            && self.barter.is_none()
            && self.term.is_none()
            && self.picking.is_none()
            && self.pause.is_none()
            // The Wait menu's CIRCLE closes it (2026-12-01: taken here first, it opened the
            // Pip-Boy over the Wait menu and neither could be left).
            && self.wait.is_none()
            && !self.wait_asked
            && self.level_up.is_none()
            && self.nv_menu.is_none()
            && self.chargen.is_none()
            && self.race_menu.is_none()
            && self.combat.dead_for.is_none();
        let mut p = pressed;
        match self.circle_held {
            None if free && p & SCE_CTRL_CIRCLE != 0 => {
                self.circle_held = Some(0.0);
                p &= !SCE_CTRL_CIRCLE;
            }
            Some(t) if down => {
                let t2 = t + dt.min(0.1);
                if t < PIPBOY_LIGHT_HOLD && t2 >= PIPBOY_LIGHT_HOLD && self.game.player_has(0x0001_5038) {
                    self.pipboy_light = !self.pipboy_light;
                    self.sound.player("menu_ok", 1, 0.5);
                    crate::info!("Pip-Boy light {}", if self.pipboy_light { "on" } else { "off" });
                }
                self.circle_held = Some(t2);
                p &= !SCE_CTRL_CIRCLE;
            }
            Some(t) => {
                self.circle_held = None;
                if t < PIPBOY_LIGHT_HOLD && free {
                    p |= SCE_CTRL_CIRCLE;
                }
            }
            None => {}
        }
        p
    }

    /// The Pip-Boy's light on `l` while it is on: around the player's eye.
    fn with_pipboy_light(&self, l: nvv_render::Lighting) -> nvv_render::Lighting {
        pipboy_lit(self.pipboy_light, self.eye, self.blast_light, l)
    }

    fn pipboy_input(&mut self, pressed: u32) -> u32 {
        use nvv_game::pipboy::Buttons;
        let moving = self.rig.as_ref().is_some_and(|r| r.visible() && !r.up());
        if !self.pipboy.open {
            if moving {
                return 0; // being lowered
            }
            // Only with the Pip-Boy on the wrist (ARMO 00015038: the opening takes it off and
            // Doc Mitchell gives it back as he says goodbye, INFO 001057E4).
            let other_menu = self.hotkey_wheel.is_some() || self.wheel.is_some() || self.casino.is_some() || self.caravan.is_some() || self.repair_svc.is_some() || self.act_menu.is_some() || self.live.is_some() || self.looting.is_some() || self.craft.is_some() || self.barter.is_some() || self.term.is_some() || self.picking.is_some() || self.pause.is_some() || self.level_up.is_some() || self.nv_menu.is_some() || self.chargen.is_some() || self.race_menu.is_some()
                // The Wait menu's CIRCLE closes it (2026-12-02: counted out here, the press
                // opened the Pip-Boy and never reached `wait_frame`).
                || self.wait.is_some() || self.wait_asked;
            if pressed & SCE_CTRL_CIRCLE != 0 && !other_menu && self.walking && self.talk.is_none() && self.combat.dead_for.is_none() && !self.controls_off[1] && self.game.player_has(0x0001_5038) {
                self.pipboy.toggle();
                if let Some(r) = self.rig.as_mut() {
                    r.open();
                }
                crate::info!("Pip-Boy open ({} of {} locations found)", self.pipboy.found_count(), self.pipboy.markers.len());
                return 0;
            }
            return pressed;
        }
        if moving {
            return 0; // being raised
        }
        let items_main = self.pipboy.tab == nvv_game::pipboy::Tab::Items && self.pipboy.mods.is_none() && self.pipboy.repair.is_none();
        let b = Buttons {
            tab_left: pressed & SCE_CTRL_LTRIGGER != 0,
            tab_right: pressed & SCE_CTRL_RTRIGGER != 0,
            sub_left: pressed & SCE_CTRL_LEFT != 0,
            sub_right: pressed & SCE_CTRL_RIGHT != 0,
            up: pressed & SCE_CTRL_UP != 0,
            down: pressed & SCE_CTRL_DOWN != 0,
            accept: pressed & SCE_CTRL_CROSS != 0,
            close: pressed & if items_main { SCE_CTRL_CIRCLE } else { SCE_CTRL_CIRCLE | SCE_CTRL_TRIANGLE } != 0,
            square: pressed & SCE_CTRL_SQUARE != 0,
            select: pressed & SCE_CTRL_SELECT != 0,
            drop_item: items_main && pressed & SCE_CTRL_TRIANGLE != 0,
            hotkey_bind: items_main && pressed & SCE_CTRL_START != 0,
        };
        // CROSS on a note in DATA > Notes plays it, when it is a holotape.
        if b.accept && self.pipboy.page() == (nvv_game::pipboy::Tab::Data, 3) && !self.pipboy.notes.is_empty() {
            let sel = self.pipboy.selection().min(self.pipboy.notes.len() - 1);
            self.play_note(sel);
        }
        let a = self.pipboy.input(b);
        self.pipboy_action(a);
        0
    }

    /// What a Pip-Boy action does (from the buttons or a touch).
    fn pipboy_action(&mut self, a: nvv_game::pipboy::Action) {
        use nvv_game::pipboy::Action;
        if !self.pipboy.open {
            if let Some(r) = self.rig.as_mut() {
                r.close();
            }
        }
        match a {
            Action::Travel(i) => self.fast_travel(i),
            Action::Repair(id) => {
                self.pipboy.msg = match self.game.repair_view(id) {
                    None => "That cannot be repaired".into(),
                    Some(v) if v.condition >= crate::gamerepair::FULL => format!("{} is in full condition", v.name),
                    Some(v) if v.parts.is_empty() => format!("Nothing to repair {} with", v.name),
                    Some(v) => {
                        crate::info!("Pip-Boy: repair {} ({:.0}%), {} parts, Repair {:.0}", v.name, v.condition * 100.0, v.parts.len(), v.skill);
                        self.pipboy.repair = Some(repair_list(&v, 0));
                        String::new()
                    }
                };
                self.sound.player("menu_ok", 1, 0.6);
            }
            Action::Mods(id) => {
                match self.game.mod_view(id) {
                    Some(v) => {
                        crate::info!("Pip-Boy: mods of {} ({} offered)", v.name, v.choices.len());
                        self.pipboy.mods = Some(mod_list(&v, 0));
                        self.pipboy.msg.clear();
                    }
                    None => self.pipboy.msg = "That weapon takes no mods".into(),
                }
                self.sound.player("menu_ok", 1, 0.6);
            }
            Action::ModToggle(k) => {
                let Some((weapon, item, sel)) = self.pipboy.mods.as_ref().and_then(|m| m.rows.get(k).map(|r| (m.weapon, r.item, m.sel))) else { return };
                match self.game.mod_toggle(weapon, item) {
                    Some(l) => {
                        crate::info!("Pip-Boy: {l}");
                        self.pipboy.msg = l;
                        self.sound.player("menu_ok", 1, 0.8);
                        if self.gun.def.id == weapon {
                            self.apply_weapon_mods();
                        }
                    }
                    None => {
                        self.pipboy.msg = "Not changed".into();
                        self.sound.player("menu_cancel", 1, 0.6);
                    }
                }
                self.pipboy.mods = self.game.mod_view(weapon).map(|v| mod_list(&v, sel));
                self.refresh_carried();
            }
            Action::RepairWith(k) => {
                let Some((item, part, cond, sel)) = self.pipboy.repair.as_ref().and_then(|r| r.parts.get(k).map(|p| (r.item, p.id, p.condition, r.sel))) else { return };
                match self.game.repair_with(item, part, cond) {
                    Some((before, after)) => {
                        let view = self.game.repair_view(item);
                        let name = view.as_ref().map_or(String::new(), |v| v.name.clone());
                        crate::info!("Pip-Boy: repaired {name} {:.0}% -> {:.0}% with {part:08X}", before * 100.0, after * 100.0);
                        self.pipboy.msg = format!("{name} {:.0}% > {:.0}%", before * 100.0, after * 100.0);
                        self.sound.player("menu_ok", 1, 0.8);
                        // The list stays on the item while it can be repaired more.
                        self.pipboy.repair = view.filter(|v| v.condition < crate::gamerepair::FULL && !v.parts.is_empty()).map(|v| repair_list(&v, sel));
                        self.refresh_carried();
                    }
                    None => {
                        self.pipboy.msg = "Not repaired".into();
                        self.sound.player("menu_cancel", 1, 0.6);
                    }
                }
            }
            Action::SetActiveQuest(name) => {
                crate::info!("Pip-Boy: {name} is the active quest");
                self.sound.player("menu_ok", 1, 0.6);
                // Its targets on the compass at once.
                self.quest_check = 0.0;
            }
            Action::Close => crate::info!("Pip-Boy closed"),
            Action::UseStimpak => {
                self.toast = None;
                // On CND, the limb chosen there takes it whole.
                let limb = self.pipboy.limb.filter(|_| self.pipboy.page() == (nvv_game::pipboy::Tab::Stats, 0));
                self.use_stimpak_on(limb);
                // Said on the page too (the corner is hidden under the Pip-Boy).
                if let Some((t, _)) = &self.toast {
                    self.pipboy.msg = t.clone();
                }
            }
            Action::AddSkill(k) => {
                // With the game its level-up screen spends the points (the page shows its values).
                if self.progress.points > 0 && !self.game.running() {
                    if let Some(s) = self.xp_rules.skills.get_mut(k) {
                        if s.1 < 100 {
                            s.1 += 1;
                            self.progress.points -= 1;
                            crate::info!("Skill: {} {} ({} points left)", s.0, s.1, self.progress.points);
                        }
                    }
                }
            }
            Action::Equip(k) => {
                if let Some(&(id, _)) = self.carried.get(k) {
                    self.equip(id);
                }
            }
            Action::Item(id) => {
                let was_active = id == self.gun.def.id;
                if let Some(l) = self.game.use_item(id) {
                    crate::info!("Pip-Boy: {l}");
                    self.pipboy.msg = l.clone();
                    self.toast = Some((l, 1.5));
                }
                // A gun New Vitas has cooked, now held in NVForever's inventory: in hand; or unequipped -> Fists.
                if self.game.is_equipped(id) && nvv_game::weapon::WeaponDef::load_id(Path::new(config::cooked_dir()), id).is_some() {
                    self.equip(id);
                } else if was_active && !self.game.is_equipped(id) && id != nvv_game::weapon::FISTS_ID {
                    self.equip_now(nvv_game::weapon::FISTS_ID);
                }
                self.refresh_player_layers(false);
                self.mobility_in = 0.0;
            }
            Action::Drop(id) => {
                let was_active = id == self.gun.def.id;
                match self.game.drop_item(id) {
                    Ok(msg) => {
                        crate::info!("Pip-Boy: {msg}");
                        self.pipboy.msg = msg.clone();
                        self.toast = Some((msg, 1.5));
                        self.sound.player("menu_ok", 1, 0.6);
                        if was_active && self.game.item_count(id) <= 0 {
                            self.equip_now(nvv_game::weapon::FISTS_ID);
                        }
                        self.refresh_carried();
                        self.refresh_player_layers(false);
                        self.mobility_in = 0.0;
                    }
                    Err(why) => {
                        self.pipboy.msg = why;
                        self.sound.player("menu_cancel", 1, 0.6);
                    }
                }
            }
            Action::BindHotkey(id) => {
                let name = self.game.item_name(id).unwrap_or_else(|| format!("{id:08X}"));
                self.pipboy.open = false;
                if let Some(r) = self.rig.as_mut() {
                    r.close();
                }
                self.hotkeys_pull();
                let icon = self.game.hotkey_icon(id);
                self.hotkey_wheel = Some(nvv_game::hotkeys::HotkeyWheel::bind(id, name, icon, &self.hotkeys));
                self.sound.player("menu_ok", 1, 0.6);
            }
            Action::Tune(k) => {
                let heard = self.radio_listed();
                let st = k.and_then(|k| heard.get(k).copied());
                self.radio.tune(st);
                self.game.pipboy_tuned(st.map(|i| self.radio.stations[i].reference).filter(|&r| r != 0));
                crate::info!("Radio: {}", st.map_or("off".to_string(), |i| format!("tuned to {}", self.radio.stations[i].name)));
            }
            Action::None => {}
        }
    }

    /// NVForever's reaction to the player's hits (`GameLayer::react_to_hits`): the victim
    /// turns on the player and its allies and comrades near take it up, as in the
    /// original; who fights the player now joins New Vitas's fight with the gun it holds,
    /// a cowardly one or a child flees instead, and `cower` (fleeing ones far enough off)
    /// get the idle tree's cower.
    fn hit_reactions(&mut self, cower: &[usize]) {
        for (k, d, at) in std::mem::take(&mut self.loose_shots) {
            self.shoot_loose(k, d, at);
        }
        if self.actors.is_none() {
            return;
        }
        let feet = self.body.pos;
        if !cower.is_empty() {
            let list: Vec<(u32, String)> = {
                let a = self.actors.as_ref().unwrap().borrow();
                cower.iter().map(|&i| (a.placed[i].form_id, a.placed[i].skeleton.clone())).collect()
            };
            for (r, skel) in list {
                let folder = self.idles.folder_of(&skel).unwrap_or("characters\\_male").to_string();
                if let Some(l) = self.game.cower(r, &folder) {
                    crate::info!("{l}");
                }
            }
        }
        // A detection round every DETECT_EVERY seconds (NVForever's engine measures every
        // 0.25 s): its actors measure the player DETECT_SLICE a frame, then it settles. A hit
        // settles at once, on the measures kept, or when none are kept measures all at once.
        self.detect_in -= self.last_dt;
        if !self.game.running() {
            return;
        }
        let hit = !self.hits_to_react.is_empty();
        let stale = self.seconds - self.detect_measured_at > DETECT_KEPT;
        // A round's measures, then its settling on a frame of its own (the one after its
        // last measures), unless a hit wants it all at once.
        let measuring = self.detect_done < self.detect_people.len() || !self.detect_settled;
        let start = !measuring && (self.detect_in <= 0.0 || (hit && stale));
        if !measuring && !start && !hit {
            return;
        }
        if start {
            self.detect_in = DETECT_EVERY;
            self.detect_settled = false;
            self.begin_detect_round();
        }
        let mut finished = false;
        if self.detect_done < self.detect_people.len() {
            let all = hit && stale;
            self.detect_slice(if all { DETECT_MAX } else { DETECT_SLICE });
            finished = all;
        } else if !self.detect_settled {
            finished = true;
        }
        if finished {
            self.detect_settled = true;
            self.detect_measured_at = self.seconds;
            self.combat.detect.clear();
            self.combat.detect.extend(self.detect_bands.iter().copied());
            self.combat.detect_live = true;
        }
        if !(finished || hit) {
            return;
        }
        let mut hits = std::mem::take(&mut self.hits_to_react);
        let fighting = self.game.detection_settle(&self.detect_people, &hits, &self.combat.fleeing, &mut self.detect_log);
        hits.clear();
        self.hits_to_react = hits;
        for l in self.detect_log.drain(..) {
            crate::info!("{l}");
        }
        for (r, flees) in fighting {
            let Some(&i) = self.ai_index.get(&r) else { continue };
            let (name, distance) = {
                let a = self.actors.as_ref().unwrap().borrow();
                (a.placed[i].name.clone(), (a.states[i].pos - feet).truncate().length())
            };
            if flees {
                if self.combat.fleeing.insert(r, false).is_none() {
                    self.combat.arms.hostile.remove(&r);
                    self.combat.peaceful.insert(r);
                    if let Some(ai) = self.gai.as_mut() {
                        ai.drop_actor(r);
                    }
                    crate::info!("NPCs: {name} flees from the player (NVForever: cowardly)");
                }
                continue;
            }
            self.npc_takes_up_fight(r, i, &name, distance);
        }
    }

    /// A detection round begins: the actors nearest the player within the game's reach
    /// (at most DETECT_MAX), and the shots heard since the last round.
    fn begin_detect_round(&mut self) {
        let t = crate::now_us();
        self.detect_gather();
        crate::gamecombat::detect_us(11, t);
    }

    fn detect_gather(&mut self) {
        self.detect_people.clear();
        self.detect_bands.clear();
        self.detect_done = 0;
        self.detect_shot = std::mem::take(&mut self.shot_noise);
        self.sync_actors_here();
        let Some(actors) = self.actors.as_ref() else { return };
        let here = self.here();
        let feet = self.body.pos;
        let exterior = self.inside.is_none();
        let reach = self.game.detection_reach(exterior).max(1000.0);
        let people: Vec<crate::gamecombat::Seen> = {
            // The near list (NEAR_ACTORS, kept by refresh_nearby) when it covers the reach:
            // all the place's actors were thousands outdoors, 3 ms a round at 500 MHz
            // (device log 2026-12-02).
            let here_list = if reach + 500.0 <= NEAR_ACTORS && self.nearby.place == Some(here) {
                self.nearby.actors.as_slice()
            } else {
                self.actors_here.as_ref().map_or(&[][..], |h| h.2.as_slice())
            };
            let a = actors.borrow();
            let mut v: Vec<(f32, crate::gamecombat::Seen)> = here_list
                .iter()
                .copied()
                .filter(|&i| a.placed[i].place == here && !a.states[i].dead && !a.hidden.contains(&i))
                .filter_map(|i| {
                    let s = &a.states[i];
                    let d = s.pos.distance(feet);
                    (d < reach).then(|| {
                        let person = self.idles.folder_of(&a.placed[i].skeleton).is_some_and(|f| f.starts_with("characters"));
                        let eye = if person { 118.0 * a.placed[i].scale } else { a.bounds(i).map_or(60.0, |(c, r)| (c.z - s.pos.z + r * 0.4).max(20.0)) };
                        let seen = crate::gamecombat::Seen { id: a.placed[i].form_id, feet: s.pos.to_array(), eyes: [s.pos.x, s.pos.y, s.pos.z + eye], facing: [s.rot_z.sin(), s.rot_z.cos()], clear: false };
                        (d, seen)
                    })
                })
                .collect();
            v.sort_by(|x, y| x.0.total_cmp(&y.0));
            v.truncate(DETECT_MAX);
            v.into_iter().map(|(_, s)| s).collect()
        };
        self.detect_people.extend(people);
        let people = &self.detect_people;
        self.sight_kept.retain(|id, _| people.iter().any(|p| p.id == *id));
    }

    /// Up to `n` more of the round's actors measure the player, as the player is now.
    fn detect_slice(&mut self, n: usize) {
        let feet = self.body.pos;
        let me = crate::gamecombat::PlayerSense {
            feet: feet.to_array(),
            moving: self.move_sense.0,
            running: self.move_sense.1,
            sneaking: self.sneaking,
            swimming: self.body.swimming,
            in_air: !self.body.swimming && !self.body.on_ground,
            exterior: self.inside.is_none(),
            light: self.light_level,
            shot: self.detect_shot,
        };
        let len = self.detect_people.len();
        let (from_k, to) = (self.detect_done, (self.detect_done + n).min(len));
        // Lines of sight under a budget (SIGHT_RAYS a round, shared by its frames): a pair
        // that has not moved keeps its answer, the oldest answers are cast first, the rest
        // keep their last answer (none yet: blocked) and grow older until their turn [as
        // NVForever's engine, detection.rs `SIGHT_BUDGET`].
        let chest = feet + Vec3::Z * 88.0;
        let head = feet + Vec3::Z * 118.0;
        let frames = len.div_ceil(DETECT_SLICE).max(1) as u32;
        let mut budget = if to - from_k >= len { SIGHT_RAYS } else { SIGHT_RAYS.div_ceil(frames) };
        let rays_from = crate::now_us();
        let kept_sight = &self.sight_kept;
        self.detect_people[from_k..to].sort_by_key(|p| std::cmp::Reverse(kept_sight.get(&p.id).map_or(u32::MAX, |s| s.3)));
        for k in from_k..to {
            let p = &mut self.detect_people[k];
            let from = Vec3::from(p.eyes);
            let kept = self.sight_kept.get(&p.id).copied();
            let still = kept.is_some_and(|(f, t, _, _)| f.distance(from) < 30.0 && t.distance(chest) < 30.0);
            if still || budget == 0 {
                let (f, t, c, age) = kept.unwrap_or((from, chest, false, 0));
                p.clear = c;
                self.sight_kept.insert(p.id, (f, t, c, age.saturating_add(1)));
                continue;
            }
            budget -= 1;
            let mut c = self.collision.sight_clear(from, chest);
            if !c && budget > 0 {
                budget -= 1;
                c = self.collision.sight_clear(from, head);
            }
            p.clear = c;
            self.sight_kept.insert(p.id, (from, chest, c, 0));
        }
        crate::gamecombat::detect_us(10, rays_from);
        self.game.detection_measure(&me, &self.detect_people[from_k..to], &mut self.detect_bands, &mut self.detect_log);
        self.detect_done = to;
        for l in self.detect_log.drain(..) {
            crate::info!("{l}");
        }
    }

    /// NPC `r` (actor `i`, `distance` from the player) fights the player: the weapon it
    /// takes up (a throw within its range, else the one it holds), or its natural attack.
    fn npc_takes_up_fight(&mut self, r: u32, i: usize, name: &str, distance: f32) {
        {
            if !self.combat.delay_mult.contains_key(&r) {
                let mult = self.game.semi_auto_delay_mult(r);
                self.combat.delay_mult.insert(r, mult);
            }
            if self.combat.committed_weapon(r).is_some() {
                return;
            }
            let (held, explosive) = self.game.npc_gear(r, (550.0..=1500.0).contains(&distance));
            let throw = explosive.filter(|&id| {
                self.register_npc_weapon(id) && matches!(self.combat.arms.attacks.get(&id),
                    Some(nvv_game::arms::TimedAttack { kind: nvv_game::arms::Attack::Throw { min, max }, .. })
                        if (*min..=*max).contains(&distance))
            });
            let gun = throw.or_else(|| held.filter(|&id| self.register_npc_weapon(id)));
            let was = self.combat.arms.hostile.get(&r).copied();
            self.combat.peaceful.remove(&r);
            if let Some(a) = &self.actors {
                let mut a = a.borrow_mut();
                if let Some(weapon) = gun.and_then(|id| self.combat.arms.guns.get(&id)) {
                    if a.held.get(&i) != Some(&weapon.model) {
                        a.held.insert(i, weapon.model.clone());
                    }
                } else {
                    a.held.remove(&i);
                    let p = &a.placed[i];
                    if let Some(attack) = self.game.natural_attack(r, self.idles.folder_of(&p.skeleton), p.scale) {
                        self.combat.natural_attacks.insert(r, attack);
                    }
                }
            }
            if was != Some(gun) {
                self.combat.arms.hostile.insert(r, gun);
                let attack = gun.map_or_else(|| "unarmed or natural attack".into(), |w| format!("weapon {w:08X}"));
                crate::info!("NPCs: {name} fights the player with {attack}");
            }
        }
    }

    /// The fingers on the Pip-Boy's map page: one drags it, two pinch it closer or farther
    /// about their middle (and move it with their middle); a short touch that hardly moved
    /// is a tap when it lifts (a marker picked, or travelled to). True while the map holds
    /// the touch (the tap then is not the page's).
    fn map_gesture(&mut self) -> bool {
        use nvv_game::pipboy::MAP_RECT;
        let Some(layout) = self.rig.as_ref().filter(|r| r.up() && self.pipboy.open).map(|r| r.layout) else {
            self.map_touch = None;
            return false;
        };
        let Some(local) = self.pipboy.on_map() else {
            self.map_touch = None;
            return false;
        };
        let to_canvas = |p: Option<(f32, f32)>| p.and_then(|(x, y)| layout.to_canvas(x, y));
        let (f0, f1) = (to_canvas(self.touch_fingers[0]), to_canvas(self.touch_fingers[1]));
        let (x, y, w, h) = MAP_RECT;
        let in_map = |c: (f32, f32)| c.0 >= x && c.0 <= x + w && c.1 >= y && c.1 <= y + h;
        let mid = |a: (f32, f32), b: (f32, f32)| ((a.0 + b.0) * 0.5, (a.1 + b.1) * 0.5);
        let dist = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).hypot(a.1 - b.1);
        let Some(mut mt) = self.map_touch.take() else {
            return match f0 {
                Some(c) if in_map(c) => {
                    self.map_touch = Some(MapTouch { since: crate::now_us(), start: c, last: [Some(c), f1], moved: 0.0 });
                    true
                }
                _ => false,
            };
        };
        match (f0, f1, mt.last[0], mt.last[1]) {
            // Two fingers then and now: the pinch, and the move of their middle.
            (Some(a), Some(b), Some(pa), Some(pb)) => {
                let (d, d0) = (dist(a, b), dist(pa, pb));
                if d0 > 20.0 && d > 20.0 {
                    self.pipboy.map_pinch(local, d / d0, mid(a, b));
                }
                let (m, m0) = (mid(a, b), mid(pa, pb));
                self.pipboy.map_drag(local, m.0 - m0.0, m.1 - m0.1);
                mt.moved = f32::MAX;
            }
            // One finger then and now: the drag.
            (Some(a), None, Some(pa), None) => {
                self.pipboy.map_drag(local, a.0 - pa.0, a.1 - pa.1);
                mt.moved += dist(a, pa);
            }
            // Lifted: a tap when it was short and still.
            (None, None, ..) => {
                let short = crate::now_us().saturating_sub(mt.since) < 400_000;
                if short && mt.moved < 14.0 {
                    let a = self.pipboy.touch(mt.start.0, mt.start.1);
                    self.pipboy_action(a);
                }
                return true;
            }
            // A finger added or taken away: no jump; on from where they are.
            _ => mt.moved = f32::MAX,
        }
        mt.last = [f0, f1];
        self.map_touch = Some(mt);
        true
    }

    /// A tap on the front touch screen (960 × 544 points) while the Pip-Boy is up: its three
    /// buttons change tab, the glass is the menu (`PipBoy::touch`).
    fn pipboy_touch(&mut self, x: f32, y: f32) {
        let Some(r) = self.rig.as_ref().filter(|r| r.up() && self.pipboy.open) else { return };
        let layout = r.layout;
        if let Some(k) = layout.button_at(x, y) {
            self.pipboy.set_tab(nvv_game::pipboy::TABS[k].0);
            crate::info!("Pip-Boy: {} (touch)", nvv_game::pipboy::TABS[k].1);
        } else if let Some((cx, cy)) = layout.to_canvas(x, y) {
            let a = self.pipboy.touch(cx, cy);
            self.pipboy_action(a);
        }
    }

    /// Fast travel to map marker `i`: not with enemies near; out of an interior first; the
    /// clock moves on by the walk's time [hypothesis: distance at the run speed, at the
    /// timescale].
    fn fast_travel(&mut self, i: usize) {
        self.trip = true;
        if !self.body.on_ground && !self.body.swimming {
            self.toast = Some(("You cannot fast travel while jumping or falling.".to_string(), 3.0));
            crate::info!("Fast travel refused: in air");
            return;
        }
        if self.combat.engaged > 0 || self.wait_refusal(false, None).is_some() {
            self.toast = Some(("You cannot fast travel when enemies are nearby.".to_string(), 3.0));
            crate::info!("Fast travel refused: enemies near");
            return;
        }
        if let Some(why) = self.game.fast_travel_refusal(self.inside.is_some(), self.world) {
            crate::info!("Fast travel refused: {why}");
            self.toast = Some((why, 3.0));
            return;
        }
        let m = self.pipboy.markers[i].clone();
        let from = self.mojave_pos();
        if let Some((_, mut w, ..)) = self.inside.take() {
            w.clear(&mut self.renderer);
        }
        let to_world = if self.world_cooked(m.world) { m.world } else { main_world() };
        self.switch_world(to_world);
        self.collision.set_space(nvv_phys::Space::Exterior(to_world));
        let hours = from.truncate().distance(m.map.truncate()) / nvv_phys::RUN_SPEED * config::TIMESCALE / 3600.0;
        self.hour = (self.hour + hours).rem_euclid(24.0);
        self.body = nvv_phys::Character::new(m.pos + Vec3::new(0.0, 0.0, 40.0));
        self.eye = self.body.eye();
        self.land_on_ground = true;
        self.door = None;
        self.outside = m.map;
        if self.settings.save_on_travel {
            self.save_timer = self.save_timer.min(1.0);
        }
        crate::info!("Fast travel to {} ({:.0}, {:.0}), {:.1} h on the road", m.name, m.pos.x, m.pos.y, hours);
        self.travel_loading = Some(std::time::Instant::now());
        self.toast = Some((m.name, 2.5));
    }

    /// Every half second outside: map markers near the player are found.
    fn discover(&mut self, dt: f32) {
        self.discover_in -= dt;
        if self.discover_in > 0.0 || self.inside.is_some() || !self.walking {
            return;
        }
        self.discover_in = 0.5;
        for index in self.pipboy.discover_markers(self.world, self.body.pos) {
            let marker = &self.pipboy.markers[index];
            self.game.discover_marker(marker.world, marker.pos);
            let name = &marker.name;
            crate::info!("Location found: {name}");
            self.toast = Some((format!("{name} discovered"), 3.0));
        }
    }

    /// Where the camera is: an interior, or the worldspace outside.
    fn here(&self) -> Place {
        match &self.inside {
            Some((cell, ..)) => Place::Interior(*cell),
            None => Place::Exterior(self.world),
        }
    }

    /// Where the player is, or was last, in the Mojave's open air (the Pip-Boy's map, the
    /// radio's reach, the weather, fast travel's walk).
    fn mojave_pos(&self) -> Vec3 {
        if self.inside.is_none() {
            self.to_mojave(self.world, self.body.pos)
        } else {
            self.outside
        }
    }

    /// A position of worldspace `w` in the Mojave's terms (its projection onto the Mojave's
    /// map: the Strip's streets are where the Strip is on the map).
    fn to_mojave(&self, w: u32, p: Vec3) -> Vec3 {
        match self.worlds.iter().find(|i| i.id == w).filter(|_| w != main_world()) {
            Some(i) => {
                let (x, y) = i.to_map(p.x, p.y);
                Vec3::new(x, y, p.z)
            }
            None => p,
        }
    }

    /// The map the player is on: the root of the worldspace outside (the Mojave's, or an
    /// add-on's: the Sierra Madre's, Zion's, Big MT's, the Divide's).
    fn family(&self) -> u32 {
        self.worlds.iter().find(|i| i.id == self.world).map_or(main_world(), |i| i.root)
    }

    /// The stations the Pip-Boy lists here: those heard here and, with the game layer
    /// running, whose placed reference the game has enabled (a disabled station "cannot be
    /// selected", radio.md §8: the NCR Emergency Radio and the add-ons' broadcasts appear when
    /// their quests enable them); without it, those with a cooked programme.
    /// The Pip-Boy radio follows the game's when a script changed it (`PipBoyRadio`,
    /// `PipBoyRadioOff`; NVForever radio.md §8): a tuning asked for is done when the station
    /// is received here (a disabled or out-of-range one "cannot be selected"), off turns
    /// it off, on with nothing tuned tunes to the station it had, else the first received.
    fn pipboy_script_radio(&mut self) {
        let Some((on, station, tune)) = self.game.pipboy_radio_wanted() else { return };
        if let Some(t) = tune {
            let listed = self.radio_listed();
            match self.radio.by_reference(t).filter(|i| listed.contains(i)) {
                Some(i) => {
                    self.radio.tune(Some(i));
                    self.game.pipboy_tuned(Some(t));
                    crate::info!("Radio: a script tuned the Pip-Boy to {}", self.radio.stations[i].name);
                    return;
                }
                None => crate::info!("Radio: a script asked for station {t:08X}, not received here"),
            }
        }
        if !on && self.radio.tuned.is_some() {
            self.radio.tune(None);
            crate::info!("Radio: a script turned the Pip-Boy radio off");
        } else if on && self.radio.tuned.is_none() {
            let listed = self.radio_listed();
            let pick = station.and_then(|s| self.radio.by_reference(s)).filter(|i| listed.contains(i)).or_else(|| listed.first().copied());
            if let Some(i) = pick {
                self.radio.tune(Some(i));
                let r = self.radio.stations[i].reference;
                self.game.pipboy_tuned((r != 0).then_some(r));
                crate::info!("Radio: a script turned the Pip-Boy radio on, {}", self.radio.stations[i].name);
            }
        }
    }

    fn radio_listed(&self) -> Vec<usize> {
        let (pos, outside, running) = (self.radio_pos(), self.inside.is_none(), self.game.running());
        let r = &self.radio;
        r.audible(pos, outside).into_iter().filter(|&i| if running && r.stations[i].reference != 0 { self.game.ref_enabled(r.stations[i].reference) } else { r.has_programme(i) }).collect()
    }

    /// Where the radio is heard from: the Mojave's stations reach only its own map.
    fn radio_pos(&self) -> Vec3 {
        if self.family() == main_world() {
            self.mojave_pos()
        } else {
            Vec3::new(1.0e9, 1.0e9, 0.0)
        }
    }

    /// The Pip-Boy shows the map of family `root` (its picture loaded once).
    fn show_map_of(&mut self, root: u32) {
        if self.pipboy.family == root && self.pipboy.map.is_some() {
            return;
        }
        self.pipboy.family = root;
        if let Some(m) = self.maps.get(&root) {
            self.pipboy.map = Some(*m);
            return;
        }
        let dir = Path::new(config::cooked_dir()).join("map");
        let (txt, dds) = if root == main_world() { ("map.txt".to_string(), "worldmap.dds".to_string()) } else { (format!("{root:08X}.txt"), format!("{root:08X}.dds")) };
        let corners = std::fs::read_to_string(dir.join(&txt)).ok().and_then(|t| nvv_game::pipboy::WorldMap::corners(&t));
        let bytes = std::fs::read(dir.join(&dds)).ok();
        self.pipboy.map = None;
        let (Some((nw, se)), Some(b)) = (corners, bytes) else {
            crate::warn!("Map: no picture for {root:08X}");
            return;
        };
        if root != main_world() {
            let old_keys: Vec<u32> = self.maps.keys().copied().filter(|&k| k != main_world() && k != root).collect();
            for k in old_keys {
                if let Some(old) = self.maps.remove(&k) {
                    self.renderer.textures.free(&self.renderer.gl, old.texture);
                }
            }
        }
        let gl = &self.renderer.gl;
        if let Some(t) = self.renderer.textures.load_dds(gl, &format!("worldmap_{root:08X}"), &b, 0) {
            let m = nvv_game::pipboy::WorldMap { texture: t, nw, se };
            self.maps.insert(root, m);
            self.pipboy.map = Some(m);
            crate::info!("Map: the {root:08X} map picture in ({} bytes)", b.len());
        }
    }

    /// Whether worldspace `w` is cooked (the Mojave always).
    fn world_cooked(&self, w: u32) -> bool {
        w == main_world() || self.worlds.iter().any(|c| c.id == w)
    }

    /// The name the game shows for worldspace `w` ("Freeside", "The Strip").
    fn world_name(&self, w: u32) -> String {
        match self.worlds.iter().find(|c| c.id == w) {
            Some(c) if w != main_world() && !c.name.is_empty() => c.name.clone(),
            _ => self.ui.as_ref().map_or(nvv_cooked::game_profile::current().main_world_name().to_string(), |u| u.string("world").to_string()),
        }
    }

    /// Streams worldspace `w` outside in place of the one there (its cells, the distant LOD
    /// only in the Mojave's); the loading screen stays up until its first cells are in.
    fn switch_world(&mut self, w: u32) {
        if w == self.world {
            return;
        }
        crate::info!("World: {:08X} -> {:08X} ({})", self.world, w, self.world_name(w));
        if let Loaded::Streamed(cw, lod) = &mut self.scene {
            cw.clear(&mut self.renderer);
            if let Some(l) = lod {
                l.clear(&mut self.renderer);
            }
            *cw = CookedWorld::new(Path::new(config::cooked_dir()), w, scene_stream());
            *lod = (w == main_world() && Path::new(config::cooked_dir()).join(nvv_cooked::DISTANT_DIR).is_dir())
                .then(|| CookedWorld::new_lod(Path::new(config::cooked_dir()), main_world(), lod_stream()));
        }
        self.world = w;
        self.scene_unloaded_seen = 0;
        self.trim_timer = 0.0;
        if let Some(actors) = &self.actors {
            actors.borrow_mut().trim_away(&mut self.renderer, Place::Exterior(w), self.eye);
        }
        self.renderer.textures.prune_all_unused(&self.renderer.gl);
        self.travel_loading = Some(std::time::Instant::now());
        self.apply_climate(w);
    }

    /// Worldspace `w`'s own climate (its sunrise, sunset and weathers), the weather rolled
    /// at once.
    fn apply_climate(&mut self, w: u32) {
        if let Some(sky) = self.sky.as_mut() {
            let mojave = self.mojave_climate.get_or_insert_with(|| (sky.data.sunrise, sky.data.sunset, sky.data.climate.clone())).clone();
            let own = std::fs::read_to_string(Path::new(config::cooked_dir()).join("sky").join(format!("climate_{w:08X}.txt"))).ok().and_then(|t| nvv_cooked::sky::SkyData::read(&t).ok());
            match own.filter(|d| !d.climate.is_empty()) {
                Some(d) => {
                    sky.data.sunrise = d.sunrise;
                    sky.data.sunset = d.sunset;
                    sky.data.climate = d.climate;
                }
                None => {
                    sky.data.sunrise = mojave.0;
                    sky.data.sunset = mojave.1;
                    sky.data.climate = mojave.2;
                }
            }
            crate::info!("Sky: {} weathers in {:08X}'s climate", sky.data.climate.len(), w);
        }
        if let Some(ws) = self.weather_sys.as_mut() {
            ws.reset();
        }
    }

    fn place_name(&self, p: Place) -> String {
        match p {
            Place::Exterior(w) => self.world_name(w),
            Place::Interior(c) => self.interiors.as_ref().and_then(|d| d.interior(c)).map_or(format!("{c:08X}"), |i| i.name.clone()),
        }
    }

    /// Finds the door in reach (logs it when it changes) and goes through it on `open`.
    fn check_doors(&mut self, open: bool) {
        let Some(data) = &self.interiors else { return };
        if self.controls_off[5] {
            self.door = None;
            return;
        }
        let here = self.here();
        let feet = self.eye - Vec3::new(0.0, 0.0, EYE_HEIGHT);
        // The door the activation pick touches (a capsule from its reference up a door's
        // height), as the original's crosshair; not the nearest one behind or aside.
        let (eye, view) = self.view_ray();
        let _ = feet;
        let near = data
            .doors
            .iter()
            .enumerate()
            .filter(|(_, d)| d.at == here && Vec3::from(d.pos).distance(eye) < DOOR_REACH + 200.0 && !self.game.ref_destroyed(d.form_id))
            .filter_map(|(i, d)| {
                let p = Vec3::from(d.pos);
                pick_capsule(eye, view, p, p + Vec3::Z * 180.0, 55.0, PICK_REACH).map(|t| (i, t))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i);
        if near != self.door {
            if let Some(i) = near {
                let to = data.doors[i].to;
                crate::info!("Door in reach: to {} (CROSS)", self.place_name(to));
            }
            self.door = near;
        }
        if let (true, Some(i)) = (open, near) {
            let d = data.doors[i].clone();
            if self.game.running() {
                // The game uses the door: its script runs (GSDocMitchellDoorScript notes the
                // player left), a destroyed or locked one stays shut, and one that opens
                // takes the player through in the game, which New Vitas follows
                // (`GameLayer::sync_player`).
                let before = self.game.player_place();
                match self.game.activate_ref(d.form_id) {
                    Ok(r) => {
                        if self.game.player_place() != before {
                            self.trip = true;
                            crate::info!("Door {:08X}: through to {}", d.form_id, self.place_name(d.to));
                            if self.settings.save_on_travel {
                                self.save_timer = self.save_timer.min(1.0);
                            }
                        } else {
                            crate::info!("Door {:08X} stays shut: {}", d.form_id, r.chars().take(120).collect::<String>());
                            if r.contains("\"locked\"") {
                                match self.game.lock_opening(d.form_id) {
                                    Ok(Some((level, pins))) => {
                                        self.start_lockpick(Pick::Door(d.clone()), level, pins);
                                    }
                                    Ok(None) => {}
                                    Err(why) => self.toast = Some((why, 2.5)),
                                }
                            }
                        }
                    }
                    Err(e) => {
                        crate::info!("Door {:08X}: {e}", d.form_id);
                        self.toast = Some((e, 2.0));
                    }
                }
            } else {
                self.go_through(&d);
            }
        }
    }

    fn go_through(&mut self, d: &nvv_cooked::interiors::Door) {
        if self.inside.is_none() {
            self.outside = self.to_mojave(self.world, self.body.pos);
        }
        self.enter(d.to, Vec3::from(d.dest_pos), d.dest_rot_z);
        // Saved a moment after arriving.
        if self.settings.save_on_travel {
            self.save_timer = self.save_timer.min(1.0);
        }
    }

    /// Puts the player at `pos` (feet) facing `rot_z` (the game's z rotation) in `to`: an
    /// interior is streamed in, the one left is freed.
    fn enter(&mut self, to: Place, pos: Vec3, rot_z: f32) {
        self.vats_origin = None;
        self.vats_throw = None;
        self.body_motion = nvv_render::thirdperson::Locomotion::default();
        self.body_legs = nvv_render::thirdperson::Legs::Idle;
        self.blast_fx.clear();
        self.fireballs.clear();
        self.still_room = false;
        let t = std::time::Instant::now();
        if let Some((_, mut w, ..)) = self.inside.take() {
            w.clear(&mut self.renderer);
        }
        match to {
            Place::Interior(cell) => {
                let dir = Path::new(config::cooked_dir());
                let size = std::fs::metadata(dir.join("interiors").join(nvv_cooked::interiors::file_name(cell))).map_or(0, |m| m.len());
                if size > BIG_INTERIOR_BYTES {
                    // Room on the GPU for a big interior: the exterior streams back on the way out.
                    if let Loaded::Streamed(w, lod) = &mut self.scene {
                        w.clear(&mut self.renderer);
                        if let Some(l) = lod {
                            l.clear(&mut self.renderer);
                        }
                    }
                }
                if size == 0 {
                    // A room only scripts reach (the endings' and the add-ons' slide rooms,
                    // no door leads there): black, its slide board drawn (`swap_objects`),
                    // the player held where the script put them.
                    if self.swap_objects.is_empty() {
                        self.swap_objects_frame();
                    }
                    if self.swap_objects.iter().any(|o| o.1 == to) {
                        crate::info!("Entering the slide room {cell:08X} (not cooked: black, its slide board drawn)");
                        self.inside = Some((cell, CookedWorld::new_interior(dir, cell, StreamConfig { radius: 0, unload_radius: 1000, upload_budget_ms: 1.0, max_in_flight: 1 }), std::time::Instant::now(), true));
                        self.still_room = true;
                    } else {
                        crate::error!("Interior {cell:08X}: no cooked file");
                        return;
                    }
                } else {
                crate::info!(
                    "Entering {} ({:.1} MiB){}",
                    self.place_name(to),
                    size as f32 / MIB as f32,
                    if size > BIG_INTERIOR_BYTES { "; exterior freed to make room" } else { "" }
                );
                let cfg = StreamConfig { radius: 0, unload_radius: 1000, upload_budget_ms: config::UPLOAD_BUDGET_MS * 2.0, max_in_flight: 1 };
                self.inside = Some((cell, CookedWorld::new_interior(dir, cell, cfg), std::time::Instant::now(), false));
                }
                let shown = self.interiors.as_ref().and_then(|d| d.interior(cell)).map(|i| if i.full.is_empty() { i.name.clone() } else { i.full.clone() });
                self.toast = shown.map(|n| (n, 2.5));
            }
            Place::Exterior(w) => {
                let other = w != self.world;
                self.switch_world(w);
                crate::info!("{} in {:.0} ms", if other { format!("Out into {}", self.world_name(w)) } else { "Back outside".to_string() }, t.elapsed().as_secs_f32() * 1000.0);
                self.toast = Some((self.world_name(w), 2.5));
            }
        }
        self.eye = pos + Vec3::new(0.0, 0.0, EYE_HEIGHT);
        self.body = nvv_phys::Character::new(pos + Vec3::new(0.0, 0.0, 4.0));
        self.entry_point = Some((to, pos));
        if let Some(actors) = &self.actors {
            actors.borrow_mut().trim_away(&mut self.renderer, to, pos);
        }
        self.renderer.textures.prune_all_unused(&self.renderer.gl);
        self.collision.set_space(match to {
            Place::Interior(c) => nvv_phys::Space::Interior(c),
            Place::Exterior(w) => nvv_phys::Space::Exterior(w),
        });
        // Game z rotation turns clockwise from north (+y); yaw here turns anticlockwise from +x.
        self.yaw = std::f32::consts::FRAC_PI_2 - rot_z;
        self.pitch = 0.0;
        self.door = None;
    }
}

/// Reads `actors/limb_sounds.txt` (`<EXPL id> <near> <far> <files>`).
fn load_limb_sounds(dir: &Path) -> HashMap<u32, (f32, f32, Vec<String>)> {
    std::fs::read_to_string(dir.join("actors").join("limb_sounds.txt"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let id = u32::from_str_radix(f.first()?, 16).ok()?;
            Some((id, (f.get(1)?.parse().ok()?, f.get(2)?.parse().ok()?, f.get(3)?.split(',').map(str::to_string).collect())))
        })
        .collect()
}

/// The cooked map markers (`places.txt`: `x y z name` lines), else the built-in PLACES.
/// The worldspace's map markers with their height, for the Pip-Boy.
fn load_markers() -> Vec<(String, Vec3)> {
    std::fs::read_to_string(Path::new(config::cooked_dir()).join("places.txt"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut f = l.splitn(4, ' ');
            let x = f.next()?.parse().ok()?;
            let y = f.next()?.parse().ok()?;
            let z = f.next()?.parse().ok()?;
            Some((f.next()?.to_string(), Vec3::new(x, y, z)))
        })
        .collect()
}

fn load_places() -> Vec<(String, f32, f32)> {
    let mut v: Vec<(String, f32, f32)> = std::fs::read_to_string(Path::new(config::cooked_dir()).join("places.txt"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut f = l.splitn(4, ' ');
            let x = f.next()?.parse().ok()?;
            let y = f.next()?.parse().ok()?;
            let _z: f32 = f.next()?.parse().ok()?;
            Some((f.next()?.to_string(), x, y))
        })
        .collect();
    if v.is_empty() {
        v = match nvv_cooked::game_profile::current() {
            nvv_cooked::game_profile::Game::Fnv => PLACES.iter().map(|(n, x, y, _)| (n.to_string(), *x, *y)).collect(),
            g => {
                let (x, y) = g.start_cell();
                vec![(g.start_place_name().to_string(), x as f32 * 4096.0 + 2048.0, y as f32 * 4096.0 + 2048.0)]
            }
        };
    } else {
        crate::info!("Places: {} map markers; CIRCLE (flying) jumps to the next one", v.len());
    }
    v
}

impl World {
    /// A quick check at boot of what a first run on the Vita has to show works, timed, logged
    /// as `Selftest ...` lines (about a second): music decoding and mixing, a voice decoded
    /// whole, paths over the navmesh around the player, lines of sight through the collision,
    /// and a saved game written and read back.
    pub fn selftest(&mut self) {
        let dir = Path::new(config::cooked_dir());
        let ms = |t: u64| (crate::now_us() - t) as f32 / 1000.0;
        // Music: one second of an MP3, decoded and mixed here.
        let mp3 = std::fs::read_dir(dir.join("music")).ok().and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "mp3")));
        match mp3.and_then(|p| std::fs::read(&p).ok()) {
            Some(bytes) => {
                let mut m = nvv_audio::Mixer::new();
                let ok = m.play_stream(bytes.into(), "mp3", 1.0, false).is_ok();
                let mut buf = vec![0i16; 1024];
                let t = crate::now_us();
                for _ in 0..94 {
                    m.mix(&mut buf);
                }
                crate::info!("Selftest music: {} one second of MP3 decoded and mixed in {:.1} ms (a stream may take up to ~300 ms of it with three stems, a battle and a voice besides)", if ok { "OK" } else { "FAIL (does not decode)" }, ms(t));
            }
            None => crate::warn!("Selftest music: no MP3 in cooked/music"),
        }
        // Radio: one second of a song joined two minutes in (as on tuning in), mixed here.
        let song = std::fs::read_dir(dir.join("radio")).ok().and_then(|rd| {
            // The smallest stereo MP3 longer than two minutes and a bit (reading the biggest,
            // 7 MiB, cost 8 s of boot, observed 2026-11-28).
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "mp3"))
                .filter_map(|p| Some((std::fs::metadata(&p).ok()?.len(), p)))
                .filter(|(n, _)| *n > 4_000_000)
                .min_by_key(|(n, _)| *n)
                .map(|(_, p)| p)
        });
        match song.and_then(|p| Some((std::fs::read(&p).ok()?, if p.extension().is_some_and(|e| e == "mp3") { "mp3" } else { "ogg" }))) {
            Some((bytes, ext)) => {
                let mut m = nvv_audio::Mixer::new();
                let t = crate::now_us();
                let ok = m.play_stream_from(bytes.into(), ext, 1.0, 120.0).is_ok();
                let join = ms(t);
                let mut buf = vec![0i16; 1024];
                let t = crate::now_us();
                for _ in 0..94 {
                    m.mix(&mut buf);
                }
                crate::info!("Selftest radio: {} joined a song ({ext}) 120 s in in {join:.1} ms, one second decoded and mixed in {:.1} ms", if ok { "OK" } else { "FAIL" }, ms(t));
            }
            None => crate::warn!("Selftest radio: no songs in cooked/radio (nvv-radio)"),
        }
        // Voice: one Ogg decoded whole (loose file, else the first entry in voices.idx).
        let ogg_bytes = std::fs::read_dir(dir.join("voice"))
            .ok()
            .and_then(|rd| {
                rd.flatten()
                    .filter(|e| e.path().is_dir())
                    .find_map(|d| std::fs::read_dir(d.path()).ok()?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "ogg")))
            })
            .and_then(|p| std::fs::read(&p).ok())
            .or_else(|| {
                use std::io::{Read, Seek, SeekFrom};
                let idx = std::fs::read(dir.join("voice").join("voices.idx")).ok()?;
                let header = 12 + 257 * 4;
                let entry = idx.get(header..header + 20)?;
                if &idx[..4] != b"NVVP" || u32::from_le_bytes(idx[4..8].try_into().ok()?) != 2 {
                    return None;
                }
                let part = u16::from_le_bytes(entry[8..10].try_into().ok()?);
                let off = u32::from_le_bytes(entry[12..16].try_into().ok()?);
                let len = u32::from_le_bytes(entry[16..20].try_into().ok()?) as usize;
                let mut f = std::fs::File::open(dir.join("voice").join(format!("voices.{part:03}"))).ok()?;
                f.seek(SeekFrom::Start(off as u64)).ok()?;
                let mut buf = vec![0u8; len];
                f.read_exact(&mut buf).ok()?;
                Some(buf)
            });
        match ogg_bytes {
            Some(bytes) => {
                let t = crate::now_us();
                match nvv_audio::decode(bytes, "ogg") {
                    Ok(snd) => crate::info!("Selftest voice: OK {:.1} s of voice decoded in {:.1} ms", snd.data.len() as f32 / snd.channels.max(1) as f32 / snd.rate.max(1) as f32, ms(t)),
                    Err(e) => crate::warn!("Selftest voice: FAIL {e}"),
                }
            }
            None => crate::warn!("Selftest voice: no Ogg in cooked/voice"),
        }
        // Navmesh: paths from the player to 12 points 2,500 units around.
        let mut nav = nvv_game::nav::NavWorld::new(dir);
        nav.sync = true;
        let t = crate::now_us();
        nav.update(self.here(), self.body.pos, &|_| {});
        let load = ms(t);
        let mut start = self.body.pos;
        if let Some(h) = [0.0f32, 100.0, 200.0, -100.0, 400.0].iter().find_map(|dz| nav.height_at(start + Vec3::new(0.0, 0.0, *dz))) {
            start.z = h;
        }
        let (mut found, mut tried, mut worst) = (0, 0, 0f32);
        for k in 0..12 {
            let a = k as f32 * std::f32::consts::TAU / 12.0;
            let mut goal = start + Vec3::new(a.cos(), a.sin(), 0.0) * 2500.0;
            let Some(h) = [0.0f32, 300.0, -300.0, 800.0, -800.0].iter().find_map(|dz| nav.height_at(goal + Vec3::new(0.0, 0.0, *dz))) else { continue };
            goal.z = h;
            tried += 1;
            let t = crate::now_us();
            if nav.path(start, goal).is_some() {
                found += 1;
            }
            worst = worst.max(ms(t));
        }
        crate::info!(
            "Selftest navmesh: {} {} cells, {} triangles read in {load:.1} ms; {found} of {tried} paths found, slowest {worst:.2} ms",
            if nav.triangle_count() > 0 { "OK" } else { "FAIL (no navmesh here)" },
            nav.cell_count(),
            nav.triangle_count()
        );
        // Lines of sight: wait (up to 3 s) for the collision around the player, then 48 rays.
        let t = crate::now_us();
        while !self.collision.ready(self.body.pos) && ms(t) < 3000.0 {
            self.collision.update(self.body.pos, &spawn_job);
            unsafe { sys::sceKernelDelayThread(2000) };
        }
        let wait = ms(t);
        let eye = self.body.pos + Vec3::new(0.0, 0.0, 110.0);
        let t = crate::now_us();
        let mut clear = 0;
        for k in 0..48 {
            let a = k as f32 * std::f32::consts::TAU / 48.0;
            if self.collision.segment_clear(eye, eye + Vec3::new(a.cos(), a.sin(), 0.0) * 1500.0) {
                clear += 1;
            }
        }
        crate::info!("Selftest sight: collision {} after {wait:.0} ms, {} triangles; 48 rays of 1,500 units in {:.1} ms, {clear} clear", if self.collision.ready(self.body.pos) { "ready" } else { "NOT ready" }, self.collision.triangle_count(), ms(t));
        // Saved game: written beside the real one and read back.
        match self.snapshot() {
            Some(sv) => {
                let f = Path::new(config::DATA_DIR).join("save_selftest.txt");
                let t = crate::now_us();
                let back = nvv_game::save::SaveGame::write_text(&f, &sv.to_text()).ok().and_then(|_| nvv_game::save::SaveGame::read(&f));
                let ok = back.as_ref().is_some_and(|b| b.place == sv.place && b.actors.len() == sv.actors.len() && b.found == sv.found);
                let _ = std::fs::remove_file(&f);
                crate::info!("Selftest save: {} written and read back in {:.1} ms ({} bytes)", if ok { "OK" } else { "FAIL" }, ms(t), sv.to_text().len());
            }
            None => crate::info!("Selftest save: skipped (dead)"),
        }
    }
}

/// The game's own art for the loading screen, read from the player's install by the cooker (`ui/menu_bg.dds`: `textures\interface\loading\loading_background.dds`,
/// `ui/menu_logo.dds`: `textures\interface\credits\falloutlogo.dds`).
#[derive(Clone, Copy, Default)]
pub struct MenuArt {
    back: Option<usize>,
    logo: Option<usize>,
}

impl MenuArt {
    fn load(r: &mut Renderer) -> MenuArt {
        let mut load = |file: &str, name: &str| {
            let bytes = std::fs::read(Path::new(config::cooked_dir()).join("ui").join(file)).ok()?;
            let gl = &r.gl;
            r.textures.load_dds(gl, name, &bytes, 0)
        };
        MenuArt { back: load("menu_bg.dds", "menu_bg"), logo: load("menu_logo.dds", "menu_logo") }
    }

    fn free(&mut self, r: &mut Renderer) {
        let gl = &r.gl;
        for id in [self.back.take(), self.logo.take()].into_iter().flatten() {
            r.textures.free(gl, id);
        }
    }

    /// The background over the whole screen and the logo, top left.
    fn draw_back(&self, ui: &mut nvv_render::ui::Ui) {
        match self.back {
            Some(t) => ui.image(t, 0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 1.0, 1.0], [1.0, 1.0, 1.0, 1.0]),
            None => ui.rect(0.0, 0.0, 960.0, 544.0, [0.05, 0.04, 0.02, 1.0]),
        }
        if let Some(t) = self.logo {
            ui.image(t, 40.0, 40.0, 512.0, 128.0, [0.0, 0.0, 1.0, 1.0], [1.0, 1.0, 1.0, 1.0]);
        }
    }
}

/// One frame of the loading screen (the art, a line, a bar at `progress` 0..1), presented
/// at once: called between the steps of the load.
fn loading_screen(r: &mut Renderer, ui: Option<&mut nvv_render::ui::Ui>, art: &MenuArt, la: &mut LoadingArt, text: &str, progress: f32) {
    use nvv_render::ui::{Align, AMBER};
    let Some(ui) = ui else { return };
    unsafe {
        sys::glClearColor(0.0, 0.0, 0.0, 1.0);
        sys::glClear(sys::GL_COLOR_BUFFER_BIT | sys::GL_DEPTH_BUFFER_BIT);
    }
    if la.ready() {
        // The game's loading screen; the symbol turns a step at each stage of the load.
        la.angle += 0.9;
        la.draw(ui);
    } else {
        art.draw_back(ui);
    }
    // Above the roulette (at 500): the stage's line and a thin bar.
    ui.text(3, 480.0, 448.0, 0.9, [AMBER[0], AMBER[1], AMBER[2], 0.7], Align::Center, text);
    ui.rect(330.0, 467.0, 300.0, 3.0, [AMBER[0], AMBER[1], AMBER[2], 0.25]);
    ui.rect(330.0, 467.0, 300.0 * progress.clamp(0.0, 1.0), 3.0, AMBER);
    ui.draw(r);
    crate::gfx::present();
}

/// A cooked list of placed references (`actors/<file>`: `<REF> <W|I><space> <x> <y> <z>
/// <name>` a line, as `nvv-actors --loot` writes the terminals and activators).
fn read_placed_list(file: &str) -> Vec<(u32, Place, Vec3, String)> {
    std::fs::read_to_string(Path::new(config::cooked_dir()).join("actors").join(file))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 6 {
                return None;
            }
            let id = u32::from_str_radix(f[0], 16).ok()?;
            let place = match f[1].split_at(1) {
                ("W", h) => Place::Exterior(u32::from_str_radix(h, 16).ok()?),
                ("I", h) => Place::Interior(u32::from_str_radix(h, 16).ok()?),
                _ => return None,
            };
            let pos = Vec3::new(f[2].parse().ok()?, f[3].parse().ok()?, f[4].parse().ok()?);
            Some((id, place, pos, f[5..].join(" ").replace('_', " ")))
        })
        .collect()
}

/// Every skeleton's ragdoll (`actors/ragdolls/*.txt`, 34 files, 0.4 MiB), read at boot:
/// read at the first death it cost a frame of 38 ms on the Vita (2026-11-28).
/// The Mysterious Stranger or Miss Fortune come for a V.A.T.S. attack.
struct VatsHelper {
    who: fnv_game::vats::Helper,
    reference: u32,
    weapon: u32,
    at: Vec3,
    target: u32,
    part: String,
    mult: f32,
    age: f32,
    fired: bool,
}

/// A V.A.T.S. helper's draw before the shot, stay, and eye [NVForever vats_mode.rs].
const VATS_HELPER_DRAW: f32 = 0.3;
const VATS_HELPER_STAY: f32 = 1.2;
const VATS_HELPER_EYE: f32 = 110.0;

/// The ragdoll id of the player's own body (the actors' are their index).
const PLAYER_RAG: u32 = u32::MAX - 7;

fn preload_ragdolls() -> HashMap<String, Option<std::sync::Arc<nvv_ragdoll::RagdollDef>>> {
    let dir = Path::new(config::cooked_dir()).join("actors").join("ragdolls");
    let mut out = HashMap::new();
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(stem) = name.strip_suffix(".txt") else { continue };
        let def = std::fs::read_to_string(e.path()).ok().map(|t| std::sync::Arc::new(nvv_ragdoll::RagdollDef::parse(&t))).filter(|d| !d.bodies.is_empty());
        out.insert(format!("{stem}.nvb"), def);
    }
    crate::info!("Ragdolls: {} skeletons' bodies read", out.len());
    out
}

/// The game's loading screens (`nvv-loading`: `cooked/ui/loading`): a picture of the
/// Mojave, one of the loading screens' texts and the turning symbol, shown while the game
/// loads (the boot, an interior, a fast travel).
#[derive(Default)]
pub struct LoadingArt {
    screens: usize,
    icon: Option<usize>,
    /// The roulette the game turns while it loads (`ui/loading/roulette_*.dds`): its
    /// wheel, ball and side bars.
    roulette: Option<(usize, usize, usize)>,
    tips: Vec<String>,
    /// Single reusable texture slot for the loading screen picture (replaced in place).
    screen_tex: Option<usize>,
    /// The picture (texture) and text shown now.
    shown: Option<(usize, String)>,
    angle: f32,
}

impl LoadingArt {
    fn load(r: &mut Renderer) -> LoadingArt {
        let dir = Path::new(config::cooked_dir()).join("ui").join("loading");
        let screens = (1..=30).take_while(|i| dir.join(format!("screen{i:02}.dds")).exists()).count();
        let icon = std::fs::read(dir.join("icon.dds")).ok().and_then(|b| {
            let gl = &r.gl;
            r.textures.load_dds(gl, "loading_icon", &b, 0)
        });
        let tips: Vec<String> = std::fs::read_to_string(dir.join("tips.txt")).unwrap_or_default().lines().map(str::to_string).filter(|t| !t.is_empty()).collect();
        let mut part = |name: &str| {
            let b = std::fs::read(dir.join(format!("roulette_{name}.dds"))).ok()?;
            let gl = &r.gl;
            // Decoded and given a mip chain: the 256-texel wheel is drawn about 50 pixels
            // wide, and its one compressed level broke up there.
            r.textures.load_dds_smooth(gl, &format!("loading_roulette_{name}"), &b)
        };
        let roulette = match (part("wheel"), part("ball"), part("bars")) {
            (Some(w), Some(b), Some(s)) => Some((w, b, s)),
            _ => None,
        };
        crate::info!("Loading screens: {screens} pictures, {} texts, roulette {}", tips.len(), roulette.is_some());
        LoadingArt { screens, icon, roulette, tips, screen_tex: None, shown: None, angle: 0.0 }
    }

    fn ready(&self) -> bool {
        self.shown.is_some()
    }

    /// A picture and a text for the next loading screen (`seed` picks them).
    fn pick(&mut self, r: &mut Renderer, seed: usize) {
        if self.screens == 0 {
            return;
        }
        let k = seed % self.screens + 1;
        let tex = std::fs::read(Path::new(config::cooked_dir()).join("ui").join("loading").join(format!("screen{k:02}.dds"))).ok().and_then(|b| {
            let gl = &r.gl;
            match self.screen_tex {
                Some(slot) if r.textures.replace_dds(gl, slot, &b, 0) => Some(slot),
                Some(slot) => Some(slot),
                None => {
                    let id = r.textures.load_dds(gl, "loading_screen_slot", &b, 0)?;
                    self.screen_tex = Some(id);
                    Some(id)
                }
            }
        });
        let tip = if self.tips.is_empty() { String::new() } else { self.tips[(seed / 7 + seed) % self.tips.len()].clone() };
        self.shown = tex.map(|t| (t, tip));
    }

    /// The loading screen over the whole screen.
    fn draw(&self, ui: &mut nvv_render::ui::Ui) {
        use nvv_render::ui::{Align, AMBER};
        ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 1.0]);
        if let Some((tex, tip)) = &self.shown {
            // The 2:1 picture filling the screen's height, its sides cut.
            let cut = (1.0 - 960.0 / 1088.0) * 0.5;
            ui.image(*tex, 0.0, 0.0, 960.0, 544.0, [cut, 0.0, 1.0 - cut, 1.0], [1.0, 1.0, 1.0, 1.0]);
            ui.rect(0.0, 370.0, 960.0, 174.0, [0.0, 0.0, 0.0, 0.55]);
            let lines = nvv_game::dialogue::wrap(ui, 3, 0.9, 760.0, tip);
            for (k, l) in lines.iter().take(3).enumerate() {
                ui.text(3, 480.0, 380.0 + k as f32 * 22.0, 0.9, AMBER, Align::Center, l);
            }
        }
        self.draw_roulette(ui);
    }

    /// The game's loading roulette (the loading menu's `loading_pinwheel`,
    /// `loading01.nif`): centred at the bottom, 90 % down the screen, 54 interface units
    /// wide (a little bigger here to read on the Vita's screen); its wheel turns once in
    /// 5.33 s and its ball goes round the rim twice the other way in that time, the bars
    /// beside it pointing out [observed: the model's Idle sequence and its quads]. Without
    /// the cooked roulette, the old turning symbol.
    fn draw_roulette(&self, ui: &mut nvv_render::ui::Ui) {
        use nvv_render::ui::AMBER;
        let Some((wheel, ball, bars)) = self.roulette else {
            if let Some(icon) = self.icon {
                ui.image_rotated(icon, 880.0, 500.0, 96.0, 48.0, self.angle, AMBER);
            }
            return;
        };
        let t = (crate::now_us() % 1_000_000_000) as f32 / 1_000_000.0;
        nvv_game::mainmenu::draw_roulette(ui, (wheel, ball, bars), t);
    }
}

/// A conversation run by NVForever (phase 3).
pub struct LiveTalk {
    actor: usize,
    npc: u32,
    name: String,
    sel: usize,
    /// The NPC's last line (shown above the choices), the choices' touch zones as last
    /// drawn, and how many choices were last offered (for the log).
    said: String,
    hits: Vec<([f32; 4], usize)>,
    offered: usize,
}

/// NVForever's Stimpak (ALCH 00015169).
const STIMPAK: u32 = 0x0001_5169;

/// The level-up screen: the skills with their values and the points left, or the perks
/// offered (dim when the player does not meet them yet).
fn draw_level_up(ui: &mut nvv_render::ui::Ui, lu: &crate::gameitems::LevelUp) {
    use nvv_render::ui::{Align, AMBER};
    let dim = [AMBER[0], AMBER[1], AMBER[2], 0.45];
    ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 0.7]);
    ui.rect(120.0, 30.0, 720.0, 484.0, [0.02, 0.03, 0.02, 0.9]);
    ui.rect(120.0, 30.0, 720.0, 2.0, AMBER);
    ui.text(1, 480.0, 42.0, 1.2, AMBER, Align::Center, &format!("LEVEL {}", lu.level));
    let rows_from = 100.0;
    let row_h = 26.0;
    if !lu.on_perks {
        ui.text(3, 480.0, 72.0, 0.9, AMBER, Align::Center, &format!("Skill points left: {}   (RIGHT/LEFT, X when done)", lu.skills.remaining()));
        for (i, name) in lu.skill_names.iter().enumerate() {
            let y = rows_from + i as f32 * row_h;
            if i == lu.sel {
                ui.rect(150.0, y - 2.0, 660.0, row_h, [AMBER[0], AMBER[1], AMBER[2], 0.2]);
            }
            let gained = lu.skills.value(i) - lu.skills.start[i];
            ui.text(3, 170.0, y, 0.95, AMBER, Align::Left, name);
            let v = if gained > 0 { format!("{} (+{gained})", lu.skills.value(i)) } else { lu.skills.value(i).to_string() };
            ui.text(3, 718.0, y, 0.95, AMBER, Align::Right, &v);
            ui.text(3, 750.0, y, 0.9, AMBER, Align::Center, "[-]");
            ui.text(3, 792.0, y, 0.9, AMBER, Align::Center, "[+]");
        }
        if lu.skills.complete() {
            ui.rect(650.0, 472.0, 160.0, 28.0, [AMBER[0], AMBER[1], AMBER[2], 0.16]);
            ui.text(3, 730.0, 477.0, 0.95, AMBER, Align::Center, "Done (X)");
        }
    } else if let Some(p) = &lu.perks {
        ui.text(3, 480.0, 72.0, 0.9, AMBER, Align::Center, &format!("{}   (X takes, O back)", fnv_game::levelup::perk_counter(p.left())));
        let fit = 15usize;
        let start = lu.sel.saturating_sub(fit - 1);
        for (k, i) in (start..lu.perk_names.len()).take(fit).enumerate() {
            let y = rows_from + k as f32 * row_h;
            if i == lu.sel {
                ui.rect(150.0, y - 2.0, 660.0, row_h, [AMBER[0], AMBER[1], AMBER[2], 0.2]);
            }
            let (name, min) = &lu.perk_names[i];
            let ok = p.available.get(i).copied().unwrap_or(false);
            let chosen = p.perks.get(i).is_some_and(|id| p.chosen.contains(id));
            ui.text(3, 170.0, y, 0.95, if ok { AMBER } else { dim }, Align::Left, &format!("{}{name}", if chosen { "> " } else { "" }));
            ui.text(3, 790.0, y, 0.95, if ok { AMBER } else { dim }, Align::Right, &format!("level {min}"));
        }
        ui.text(3, 150.0, 477.0, 0.9, AMBER, Align::Left, "Back: Skills (O)");
    }
}

/// A menu NVForever opened (a script's message box, a tutorial): its title, text and
/// buttons, the picked one lit.
/// A terminal's screen: its name, welcome text, the last result, its menu items (the picked
/// one lit); a note it shows covers it.
/// The hacking screen's layout: the left edge of each column (its address first), the
/// first row's top, a row's height, a character's width (font 3 at 0.9 is the game's
/// monospaced Monofonto).
fn hack_layout(ui: &nvv_render::ui::Ui) -> ([f32; 2], f32, f32, f32) {
    let cw = ui.measure(3, 0.9, "W").max(8.0);
    let col_w = cw * (7.0 + fnv_game::hacking::ROW_CHARS as f32);
    ([40.0, 40.0 + col_w + 24.0], 132.0, 21.0, cw)
}

/// The dump character under a tap, if any.
fn hack_char_at(ui: Option<&nvv_render::ui::Ui>, x: f32, y: f32) -> Option<usize> {
    use fnv_game::hacking::{Puzzle, ROWS, ROW_CHARS};
    let (cols, top, rh, cw) = hack_layout(ui?);
    let row = ((y - top) / rh).floor();
    if row < 0.0 || row >= ROWS as f32 {
        return None;
    }
    for (c, x0) in cols.iter().enumerate() {
        let start = x0 + cw * 7.0;
        let col = ((x - start) / cw).floor();
        if col >= 0.0 && col < ROW_CHARS as f32 {
            return Some(Puzzle::index(c, row as usize, col as usize));
        }
    }
    None
}

/// The hacking game, as the original's screen lays it out: the terminal's header, the
/// attempts left as blocks, two columns of 17 rows (address, 12 characters), the word or
/// symbol under the cursor lit, and the log at the right, newest at the bottom.
fn draw_hacking(ui: &mut nvv_render::ui::Ui, title: &str, h: &crate::gameterm::HackSession) {
    use fnv_game::hacking::{COLUMNS, ROWS, ROW_CHARS};
    use nvv_render::ui::Align;
    let green = [0.45, 1.0, 0.55, 1.0];
    let dim = [0.45, 1.0, 0.55, 0.55];
    let p = &h.puzzle;
    ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.03, 0.01, 0.95]);
    ui.text(3, 40.0, 24.0, 0.9, green, Align::Left, title);
    let state = match p.state {
        fnv_game::hacking::State::Guessing => "Password required",
        fnv_game::hacking::State::Granted => fnv_game::hacking::words::GRANTED,
        fnv_game::hacking::State::LockedOut => "Locked out",
    };
    ui.text(3, 40.0, 52.0, 0.9, green, Align::Left, state);
    let attempts = format!("{} attempt(s) left: {}", p.attempts, "# ".repeat(p.attempts as usize));
    ui.text(3, 40.0, 92.0, 0.9, green, Align::Left, &attempts);
    let (cols, top, rh, cw) = hack_layout(ui);
    let lit = p.span(p.target(h.cursor));
    for (c, x0) in cols.iter().enumerate().take(COLUMNS) {
        for row in 0..ROWS {
            let y = top + row as f32 * rh;
            ui.text(3, *x0, y, 0.9, dim, Align::Left, &format!("0x{:04X}", p.row_address(c, row)));
            let start = x0 + cw * 7.0;
            for col in 0..ROW_CHARS {
                let i = fnv_game::hacking::Puzzle::index(c, row, col);
                let x = start + col as f32 * cw;
                let on = lit.contains(&i);
                if on {
                    ui.rect(x, y - 1.0, cw, rh - 2.0, green);
                }
                let ch = p.chars[i].to_string();
                ui.text(3, x, y, 0.9, if on { [0.0, 0.05, 0.02, 1.0] } else { green }, Align::Left, &ch);
            }
        }
    }
    // The log, newest at the bottom, with the pick under the cursor last.
    let x = cols[1] + cw * (7.0 + ROW_CHARS as f32) + 24.0;
    let bottom = top + (ROWS as f32 - 1.0) * rh;
    ui.text(3, x, bottom, 0.9, green, Align::Left, &format!(">{}", p.text(p.target(h.cursor))));
    let lines: Vec<&String> = p.log.iter().rev().take(15).collect();
    for (k, l) in lines.iter().enumerate() {
        ui.text(3, x, bottom - (k + 1) as f32 * rh, 0.9, green, Align::Left, l);
    }
    ui.text(3, 920.0, 512.0, 0.8, dim, Align::Right, "D-pad move  L/R column  X pick  O leave");
}

fn terminal_menu_top(ui: &nvv_render::ui::Ui, s: &crate::gameterm::TermSession, v: &crate::gameterm::TermView) -> f32 {
    let mut y = 64.0 + nvv_game::dialogue::wrap(ui, 3, 0.9, 840.0, &v.text).len().min(6) as f32 * 24.0;
    if !s.result.is_empty() {
        y += 6.0 + nvv_game::dialogue::wrap(ui, 3, 0.9, 840.0, &s.result).len().min(4) as f32 * 24.0;
    }
    y + 10.0
}

fn draw_terminal(ui: &mut nvv_render::ui::Ui, s: &crate::gameterm::TermSession, v: &crate::gameterm::TermView) {
    use nvv_render::ui::{Align, AMBER};
    let green = [0.45, 1.0, 0.55, 1.0];
    let dim = [0.45, 1.0, 0.55, 0.55];
    ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.03, 0.01, 0.95]);
    let mut y = 24.0;
    ui.text(1, 480.0, y, 1.0, green, Align::Center, &v.title);
    y += 40.0;
    if let Some((name, text)) = &s.note {
        ui.text(3, 60.0, y, 1.0, green, Align::Left, name);
        y += 32.0;
        for l in nvv_game::dialogue::wrap(ui, 3, 0.9, 840.0, text).iter().take(16) {
            ui.text(3, 60.0, y, 0.9, green, Align::Left, l);
            y += 24.0;
        }
        ui.text(3, 900.0, 510.0, 0.85, dim, Align::Right, "X / O: back");
        return;
    }
    for l in nvv_game::dialogue::wrap(ui, 3, 0.9, 840.0, &v.text).iter().take(6) {
        ui.text(3, 60.0, y, 0.9, green, Align::Left, l);
        y += 24.0;
    }
    if !s.result.is_empty() {
        y += 6.0;
        for l in nvv_game::dialogue::wrap(ui, 3, 0.9, 840.0, &s.result).iter().take(4) {
            ui.text(3, 60.0, y, 0.9, dim, Align::Left, l);
            y += 24.0;
        }
    }
    let mut y = terminal_menu_top(ui, s, v);
    for (k, (_, label)) in v.items.iter().enumerate() {
        if y > 480.0 {
            break;
        }
        if k == s.sel {
            ui.rect(50.0, y - 2.0, 860.0, 26.0, [0.45, 1.0, 0.55, 0.2]);
        }
        ui.text(3, 70.0, y, 1.0, if k == s.sel { green } else { dim }, Align::Left, &format!("> {label}"));
        y += 28.0;
    }
    let _ = AMBER;
    ui.text(3, 900.0, 510.0, 0.85, dim, Align::Right, "UP/DOWN, X: choose    O: back");
}

/// The barter screen: the merchant's wares on the left, the player's on the right (the side
/// picked lit), each with its count and price, both sides' caps, the last message.
/// The recipe menu as the original lays it out (`nvv_game::menus::draw_recipe_menu`): the
/// recipes (dimmer when they cannot be made now), the chosen one's skill and ingredients,
/// its output's picture and figures, Accept and Exit, the quantity prompt over it all.
fn draw_craft(ui: &mut nvv_render::ui::Ui, art: &nvv_game::hud::HudArt, s: &crate::gamecraft::CraftSession, shown: &[&crate::gamecraft::RecipeRow], picked: Option<&crate::gamecraft::RecipeRow>, card: Option<&nvv_game::menus::Card>) {
    use nvv_game::menus::{draw_quantity, draw_recipe_menu, Pad, RecipeMenu, Row};
    let word = |ui: &nvv_render::ui::Ui, key: &str, default: &str| -> String {
        let w = ui.string(key).trim().to_string();
        if w.is_empty() || w == key {
            default.to_string()
        } else {
            w
        }
    };
    let rows: Vec<Row> = shown.iter().map(|r| Row { name: r.label.clone(), count: 1, dim: !r.can, ..Row::default() }).collect();
    let title = match s.view.filter_name(s.filter) {
        Some(sub) => sub.to_uppercase(),
        None => word(ui, "sRecipes", "Recipes").to_uppercase(),
    };
    let skill = picked.and_then(|r| r.skill.as_ref()).map(|(n, have, need)| (format!("{n} ({have}/{need})"), have >= need));
    let ingredients: Vec<(String, bool)> = picked.map_or_else(Vec::new, |r| r.ingredients.iter().map(|(n, have, need)| (format!("{n} ({have}/{need})"), have >= need)).collect());
    let made_at = if s.view.made_at.is_empty() { word(ui, "sMadeAt", "Made At") } else { s.view.made_at.clone() };
    let (skill_word, ingredients_word) = (word(ui, "sSkillRequirement", "Skill"), word(ui, "sIngredients", "Ingredients"));
    let (accept, exit) = (word(ui, "sAccept", "Accept"), word(ui, "sExit", "Exit"));
    let m = RecipeMenu {
        title: &title,
        rows: &rows,
        sel: (!rows.is_empty()).then_some(s.sel.min(rows.len().saturating_sub(1))),
        scroll: &s.scroll,
        made_at: &made_at,
        skill_word: &skill_word,
        ingredients_word: &ingredients_word,
        skill,
        ingredients: &ingredients,
        card,
        buttons: [(&accept, Pad::Cross, picked.is_some_and(|r| r.can)), (&exit, Pad::Circle, true)],
        subtitle: &s.msg,
    };
    draw_recipe_menu(ui, art, &m);
    if let Some((_, amount, most)) = s.quantity {
        let (how, ok, cancel) = (word(ui, "sHowMany", "How many?"), word(ui, "sOk", "OK"), word(ui, "sCancel", "Cancel"));
        draw_quantity(ui, art, &how, &ok, &cancel, amount, most);
    }
}

/// The barter menu as the original lays it out (`nvv_game::menus`): the player's half at
/// the left and the merchant's at the right, each with its caps in the heading and its
/// prices, the offers first in the other half with an open square, the caps the trade
/// moves between the halves, Accept and Exit, the quantity prompt over it all.
fn draw_barter(ui: &mut nvv_render::ui::Ui, art: &nvv_game::hud::HudArt, s: &crate::gamebarter::BarterSession, v: &crate::gamebarter::BarterView, card: Option<&nvv_game::menus::Card>) {
    use nvv_game::menus::{draw_item_menu, draw_quantity, Flow, Half, ItemMenu, Pad, Row, CATEGORIES};
    let word = |ui: &nvv_render::ui::Ui, key: &str, default: &str| -> String {
        let w = ui.string(key).trim().to_string();
        if w.is_empty() || w == key {
            default.to_string()
        } else {
            w
        }
    };
    let rows = |side: usize| -> Vec<Row> {
        v.shown(&s.offers, side, s.cat[side])
            .into_iter()
            .map(|r| Row { name: r.ware.name, count: r.ware.count, price: Some(crate::gamebarter::price_text(r.ware.price)), equipped: false, offered: r.offered, dim: false })
            .collect()
    };
    let (player, merchant) = (rows(1), rows(0));
    let caps = word(ui, "sInventoryCaps", "Caps");
    let items = word(ui, "sInventoryItems", "Items").to_uppercase();
    let title = |side: usize, all: &str| -> String { if s.cat[side] == 0 { all.to_string() } else { CATEGORIES[s.cat[side]].to_uppercase() } };
    let (left_title, right_title) = (title(1, &items), title(0, &s.name));
    // "Caps   900": the word, three spaces, the purse [observed: NVForever barter-menu.md §9].
    let (left_fig, right_fig) = (format!("{caps}   {}", v.player_caps), format!("{caps}   {}", v.merchant_caps));
    let balance = v.balance(&s.offers);
    let flow = match balance {
        0 => Flow::None,
        b if b > 0 => Flow::Caps { amount: b, to_player: false, afford: v.player_caps >= b },
        b => Flow::Caps { amount: (-b).min(v.merchant_caps), to_player: true, afford: v.merchant_caps >= -b },
    };
    let picked = if s.side == 0 { merchant.get(s.sel) } else { player.get(s.sel) };
    let (accept, exit) = (word(ui, "sAccept", "Accept"), word(ui, "sExit", "Exit"));
    let m = ItemMenu {
        barter: true,
        left: Half { title: &left_title, figure: &left_fig, rows: &player, sel: (s.side == 1).then_some(s.sel), scroll: &s.scroll[1] },
        right: Half { title: &right_title, figure: &right_fig, rows: &merchant, sel: (s.side == 0).then_some(s.sel), scroll: &s.scroll[0] },
        focus: if s.side == 1 { 0 } else { 1 },
        card: picked.and(card),
        flow,
        buttons: [(&accept, Pad::Square, !s.offers.is_empty()), (&exit, Pad::Circle, true)],
        subtitle: &s.msg,
    };
    draw_item_menu(ui, art, &m);
    if let Some(q) = &s.quantity {
        let (how, ok, cancel) = (word(ui, "sHowMany", "How many?"), word(ui, "sOk", "OK"), word(ui, "sCancel", "Cancel"));
        draw_quantity(ui, art, &how, &ok, &cancel, q.amount, q.most);
    }
}


/// Where a person sits on furniture entered at `entry` facing `heading` (clockwise from
/// north) by entry point `marker`: its feet on the seat and the way it faces, from the root
/// travel and turn of the getting-on clips [observed: NVForever furniture.md §4: chairs 11
/// and 12 (`chair_leftenter`, `chair_rightenter`) carry the root (0.1, 50.7) and end
/// turned -3.13 and 0.02, 13 and 14 (`chair_backenter`, `chair_forwardenter`) (0, 55.4)
/// and -1.55, the seated loop turned 1.59; stools (15) (-19.0, 47.2), no turn; the seat's
/// heading as `fnv_actor::furniture::UseFrames::new`]. Others: on the entry point.
fn seat_frame(entry: Vec3, heading: f32, marker: u8) -> (Vec3, f32) {
    let ((x, y), stop, looped) = match marker {
        11 => ((0.1, 50.7), -3.13, 1.59),
        12 => ((0.1, 50.7), 0.02, 1.59),
        13 | 14 => ((0.0, 55.4), -1.55, 1.59),
        15 => ((-19.0, 47.2), 1.58, 1.58),
        _ => ((0.0, 0.0), 0.0, 0.0),
    };
    let (sn, cs) = heading.sin_cos();
    let at = entry + Vec3::new(x * cs + y * sn, -x * sn + y * cs, 0.0);
    (at, (heading - (stop - looped)).rem_euclid(std::f32::consts::TAU))
}

/// The opening's player camera clips (`actors/opening_camera.txt`).
fn read_opening_clips() -> HashMap<String, (f32, Vec<(Vec3, Vec3)>)> {
    let text = std::fs::read_to_string(Path::new(config::cooked_dir()).join("actors").join("opening_camera.txt")).unwrap_or_default();
    let mut out: HashMap<String, (f32, Vec<(Vec3, Vec3)>)> = HashMap::new();
    let mut cur: Option<String> = None;
    for l in text.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.first() == Some(&"clip") && f.len() >= 3 {
            let fps: f32 = f[2].parse().unwrap_or(30.0);
            out.insert(f[1].to_string(), (fps, Vec::new()));
            cur = Some(f[1].to_string());
            continue;
        }
        let n: Vec<f32> = f.iter().filter_map(|x| x.parse().ok()).collect();
        if let (Some(c), 6) = (&cur, n.len()) {
            if let Some(e) = out.get_mut(c) {
                e.1.push((Vec3::new(n[0], n[1], n[2]), Vec3::new(n[3], n[4], n[5])));
            }
        }
    }
    out
}

fn parse_place(s: &str) -> Option<Place> {
    match s.split_at(1) {
        ("W", h) => Some(Place::Exterior(u32::from_str_radix(h, 16).ok()?)),
        ("I", h) => Some(Place::Interior(u32::from_str_radix(h, 16).ok()?)),
        _ => None,
    }
}

/// A placed reference's world matrix: translation, rotation Rx(-x)·Ry(-y)·Rz(-z), uniform
/// scale (as the actors' and the cells' placements).
fn placement_of(pos: [f32; 3], rot: [f32; 3], scale: f32) -> Mat4 {
    let (sx, cx) = (-rot[0]).sin_cos();
    let (sy, cy) = (-rot[1]).sin_cos();
    let (sz, cz) = (-rot[2]).sin_cos();
    let rx = glam::Mat3::from_cols(Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, cx, sx), Vec3::new(0.0, -sx, cx));
    let ry = glam::Mat3::from_cols(Vec3::new(cy, 0.0, -sy), Vec3::new(0.0, 1.0, 0.0), Vec3::new(sy, 0.0, cy));
    let rz = glam::Mat3::from_cols(Vec3::new(cz, sz, 0.0), Vec3::new(-sz, cz, 0.0), Vec3::new(0.0, 0.0, 1.0));
    let r = rx * ry * rz * scale;
    Mat4::from_cols(r.x_axis.extend(0.0), r.y_axis.extend(0.0), r.z_axis.extend(0.0), Vec3::from(pos).extend(1.0))
}


/// What is being picked: a container (index into the loot's containers) or a door.
#[derive(Clone)]
enum Pick {
    Container(usize),
    Door(nvv_cooked::interiors::Door),
    /// A door that opens in place (or another locked activator): its reference and name.
    Ref(u32, String),
}


/// The pause menu: its entries' picked one, a message, and the load list when open (the
/// saves and the one picked).
pub struct Pause {
    load: Option<(Vec<nvv_game::saves::Slot>, usize)>,
    /// The save page: the numbered saves (newest first) under NEW SAVE (row 0), the row
    /// chosen.
    save: Option<(Vec<nvv_game::saves::Slot>, usize)>,
    /// A question over a page (overwrite or delete that save), whether YES is chosen.
    ask: Option<(Ask, bool)>,
    sel: usize,
    msg: String,
    /// Quit's question up ("Quit to the main menu?"): whether YES is chosen.
    quit: Option<bool>,
    /// The Settings page: the row chosen.
    settings: Option<usize>,
}

/// The companion wheel while up: its buttons (refreshed four times a second), the picked one
/// or the hub's Exit, a line for a refused command.
struct WheelSession {
    buttons: Vec<nvv_game::wheel::Button>,
    sel: Option<usize>,
    exit: bool,
    refresh: f32,
    msg: String,
}

/// The Pip-Boy's mod list from the game's view of it, row `sel` chosen.
fn mod_list(v: &crate::gamemods::ModView, sel: usize) -> nvv_game::pipboy::ModList {
    nvv_game::pipboy::ModList {
        weapon: v.weapon,
        name: v.name.clone(),
        rows: v.choices.iter().map(|c| nvv_game::pipboy::ModRow { item: c.item, name: c.name.clone(), count: c.count, attached: c.attached, effect: c.effect.clone().unwrap_or_default() }).collect(),
        sel: sel.min(v.choices.len().saturating_sub(1)),
    }
}

/// The Pip-Boy's repair list from the game's view of it, row `sel` chosen.
fn repair_list(v: &crate::gamerepair::RepairView, sel: usize) -> nvv_game::pipboy::RepairList {
    nvv_game::pipboy::RepairList {
        item: v.item,
        name: v.name.clone(),
        condition: v.condition,
        parts: v.parts.iter().map(|p| nvv_game::pipboy::RepairRow { id: p.id, name: p.name.clone(), condition: p.condition, count: p.count, after: p.after }).collect(),
        sel: sel.min(v.parts.len().saturating_sub(1)),
    }
}

/// What a page's question asks of a save.
enum Ask {
    Overwrite(nvv_game::saves::Slot),
    Delete(nvv_game::saves::Slot),
}

/// The original's pause menu column [NVForever pause.rs: Continue, Save, Load, Settings,
/// Quit; observed on the original's screenshots]. Settings is not built (greyed).
const PAUSE_ENTRIES: [&str; 5] = ["CONTINUE", "SAVE", "LOAD", "SETTINGS", "QUIT"];

/// `l` with the Pip-Boy's light at `eye` when `on`; a blast's flash (`blast`: where, radius,
/// time left) takes the one point light while it lasts.
fn pipboy_lit(on: bool, eye: Vec3, blast: Option<(Vec3, f32, f32)>, mut l: nvv_render::Lighting) -> nvv_render::Lighting {
    if let Some((at, radius, left)) = blast {
        let k = (left / BLAST_FLASH).clamp(0.0, 1.0);
        l.point = [at.x, at.y, at.z, radius];
        l.point_col = Vec3::new(2.4, 1.6, 0.7) * k;
        return l;
    }
    if on {
        l.point = [eye.x, eye.y, eye.z - 30.0, PIPBOY_LIGHT.0];
        l.point_col = Vec3::from(PIPBOY_LIGHT.1);
    }
    l
}

/// How long a blast's flash lights the scene, seconds [design].
const BLAST_FLASH: f32 = 0.35;

/// Seconds CIRCLE is held to switch the Pip-Boy's light [design].
const PIPBOY_LIGHT_HOLD: f32 = 0.5;
/// The Pip-Boy's light: radius, colour [observed: FalloutNV.esm LIGH PipboyLight640
/// 0002923E: radius 768, colour (194, 245, 209), fade 1.2].
const PIPBOY_LIGHT: (f32, [f32; 3]) = (768.0, [194.0 / 255.0 * 1.2, 245.0 / 255.0 * 1.2, 209.0 / 255.0 * 1.2]);

/// One save written at a time (an autosave and a save made at once wrote one folder twice).
static SAVE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Where the saves are.
/// V.A.T.S.'s touch targets besides the parts (`vats_hits`): Accept is `usize::MAX`.
const VATS_HIT_LEFT: usize = usize::MAX - 1;
const VATS_HIT_RIGHT: usize = usize::MAX - 2;
const VATS_HIT_RETURN: usize = usize::MAX - 3;
const VATS_HIT_UNDO: usize = usize::MAX - 4;

fn saves_root() -> PathBuf {
    Path::new(config::play_data_dir()).join("saves")
}


/// A corpse's stored pose: the reference's position, angles and drawn scale, and its
/// skeleton's ragdoll bodies (position, angles, node name).
type CorpsePose = (Vec3, [f32; 3], f32, Vec<([f32; 3], [f32; 3], String)>);

/// Reads `actors/poses.txt` (`nvv-actors`): `pose <REF> x y z ax ay az scale`, then a
/// `body x y z ax ay az <node name>` line a body.
fn read_corpse_poses() -> HashMap<u32, CorpsePose> {
    let text = std::fs::read_to_string(Path::new(config::cooked_dir()).join("actors").join("poses.txt")).unwrap_or_default();
    let mut out: HashMap<u32, CorpsePose> = HashMap::new();
    let mut cur: Option<u32> = None;
    for l in text.lines() {
        let f: Vec<&str> = l.splitn(8, ' ').collect();
        let n = |k: usize| f.get(k).and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
        match f.first().copied() {
            Some("pose") if f.len() >= 8 => {
                let Ok(r) = u32::from_str_radix(f[1], 16) else { continue };
                let rest: Vec<f32> = l.split_whitespace().skip(2).filter_map(|v| v.parse().ok()).collect();
                if rest.len() < 7 {
                    continue;
                }
                out.insert(r, (Vec3::new(rest[0], rest[1], rest[2]), [rest[3], rest[4], rest[5]], rest[6], Vec::new()));
                cur = Some(r);
            }
            Some("body") if f.len() >= 8 => {
                if let Some(p) = cur.and_then(|r| out.get_mut(&r)) {
                    p.3.push(([n(1), n(2), n(3)], [n(4), n(5), n(6)], f[7].to_string()));
                }
            }
            _ => {}
        }
    }
    out
}

/// A loose object a finger holds: which, how far along the finger's ray it is held, and
/// whether it is heavy enough to slow the player to a walk.
struct Held {
    k: usize,
    dist: f32,
    heavy: bool,
}

use nvv_game::pick::{capsule as pick_capsule, PICK_REACH};

/// The near lists' reach: actors within this of the player (the would-attack checks, the
/// triggers' actors, talking, searching, looking), refreshed this often; objects
/// (containers, activators, seats, terminals) within NEAR_OBJECTS, refreshed when the player
/// has gone NEAR_MOVE [design: each well over the searches' reach plus the way covered
/// before the next refresh].
const NEAR_ACTORS: f32 = 6000.0;
const NEAR_ACTORS_EVERY: f32 = 0.5;
const NEAR_OBJECTS: f32 = 1200.0;
const NEAR_MOVE: f32 = 400.0;
/// Actors whose presence and death are checked a frame (all of them every couple of
/// seconds), and would-attack checks a frame among those near (within ATTACK_RANGE).
const STATUS_BATCH: usize = 120;
const ATTACK_CHECKS: usize = 6;
const ATTACK_RANGE: f32 = 5000.0;

/// The id a placed mine has as a body a flying shot can strike (the actors' are their
/// index plus one, the player's 0): the mine's index in the list is added to it.
const MINE_BODY: u64 = 1 << 40;

/// The same for a destructible loose object (its index in the list is added).
const DEST_BODY: u64 = 1 << 41;

/// What lies near the player (`World::refresh_nearby`): indices into the actors, the
/// loot's containers, the activators, the seats and the terminals.
#[derive(Default)]
struct Nearby {
    place: Option<Place>,
    at: Vec3,
    age: f32,
    actors: Vec<usize>,
    containers: Vec<usize>,
    activators: Vec<usize>,
    seats: Vec<usize>,
    terminals: Vec<usize>,
}

/// A corner message's time on screen, its fades included: the commonest Display Time of
/// the game's messages, 2 s, and a quarter second's fade at each end [NVForever
/// corner-messages.md §5].
const NOTICE_TIME: f32 = 2.5;

struct AchievementToast {
    notice: crate::gameachievements::UnlockNotice,
    left: f32,
    drawn: bool,
    logged: bool,
}
const NOTICE_FADE: f32 = 0.25;

/// Seconds of real time an hour of a wait or a sleep takes [NVForever wait-menu.md §7:
/// its engineering choice, a day in twelve seconds].
const HOUR_SECONDS: f32 = 0.5;

/// The Sleep / Wait menu open: a sleep (in `bed`) or a wait, the hours set, how many
/// passed, seconds into the hour passing (once started), and the hour it ends at.
struct WaitMenu {
    sleep: bool,
    bed: Option<u32>,
    hours: u32,
    passed: u32,
    passing: Option<f32>,
    ends_at: f32,
}

/// `h` hours as the menu writes a time of day: `8:34`.
fn clock_text(h: f32) -> String {
    let m = (h.rem_euclid(24.0) * 60.0).round() as u32 % (24 * 60);
    format!("{}:{:02}", m / 60, m % 60)
}


/// A melee strike's reach is measured from the eye; the body it strikes from stands about
/// this far behind the eye's reach [design].
const MELEE_EYE_MARGIN: f32 = 30.0;

/// The arms' pose for a swing clip kind (`attack`, `attackleft`, `attackpower`).
fn swing_pose(kind: &str) -> nvv_render::firstperson::Pose {
    use nvv_render::firstperson::Pose;
    match kind {
        "attackleft" => Pose::AttackLeft,
        "attackpower" => Pose::AttackPower,
        _ => Pose::Attack,
    }
}

/// Seconds between two detection rounds [design: NVForever's engine measures every 0.25 s;
/// the Vita every 0.4 s].
const DETECT_EVERY: f32 = 0.4;
/// The actors nearest the player that measure it in a round.
const DETECT_MAX: usize = 24;
/// The actors that measure the player in one frame: a round of 24 takes 8 frames and its
/// settling a ninth, within DETECT_EVERY at 30 FPS [design: the whole round in one frame
/// took 12-54 ms at 500 MHz, six a frame still 13 ms, device logs 2026-12-02].
const DETECT_SLICE: usize = 3;
/// A hit settles at once on the measures kept while a round finished its measures within
/// this (NVForever forgets them after 1 s); otherwise the hit measures everyone at once.
const DETECT_KEPT: f32 = 0.9;
/// The Pip-Boy light at the player's chest in the detection light: PipboyLight640's
/// brightest channel, 245 of 255 [NVForever detection.md §9: the light counts].
const PIPBOY_DETECT_LIGHT: f64 = 245.0 / 255.0 * 100.0;

/// A radio station's conversation is heard within this of its reference (game units)
/// [design: about a receiver's reach; the original's station ranges differ].
const RADIO_HEARD: f32 = 3000.0;
/// Lines of sight cast at most in one detection round (about 0.4 ms each on the Vita).
const SIGHT_RAYS: u32 = 6;

/// Logs a step of the frame that took longer than 60 ms (what held a frame); the time now
/// back, for the next step.
fn slow_step(what: &str, since: u64) -> u64 {
    let now = crate::now_us();
    let ms = now.saturating_sub(since) as f32 / 1000.0;
    if ms > 12.0 {
        crate::info!("Slow: {what} took {ms:.0} ms in one frame");
    }
    now
}

/// The Reflectron's rows: where the first is and how tall each is.
/// The Reflectron's panel at the right [NVForever character-creator.md §4]: the title and
/// the look's name, the rows of the tab (a list row its value between arrows, a slider its
/// label over a bar with its ends' words, a centre mark, the race's tick and the knob), the
/// six tabs, the four buttons with their keys; the confirmation over it.
const RACE_PANEL_X: f32 = 500.0;
const RACE_PANEL_W: f32 = 440.0;
const RACE_ROW_TOP: f32 = 84.0;
const RACE_ROW_H: f32 = 40.0;
/// How many rows the panel shows at once (the rest scroll).
const RACE_VISIBLE: usize = 9;
const RACE_TABS_Y: f32 = 450.0;
const RACE_BUTTONS_Y: f32 = 486.0;
const RACE_BAR_X: f32 = RACE_PANEL_X + 40.0;
const RACE_BAR_W: f32 = RACE_PANEL_W - 80.0;
const RACE_CONFIRM_Y: f32 = 200.0;

/// The first row shown when the cursor is on `row` of `n`.
fn race_window(row: usize, n: usize) -> usize {
    (row + 1).saturating_sub(RACE_VISIBLE).min(n.saturating_sub(RACE_VISIBLE))
}

fn draw_race_panel(ui: &mut nvv_render::ui::Ui, c: &nvv_game::creator::Creator, m: &nvv_game::creator::RaceMenu, far: bool) {
    use nvv_game::creator::{Row, TABS};
    use nvv_render::ui::{Align, AMBER};
    let a = |t: f32| [AMBER[0], AMBER[1], AMBER[2], t];
    let lit = a(0.22);
    let (x0, w) = (RACE_PANEL_X, RACE_PANEL_W);
    let p = &m.pick;
    ui.rect(x0, 16.0, w, 512.0, [0.01, 0.015, 0.01, 0.92]);
    ui.rect(x0, 16.0, w, 2.0, AMBER);
    ui.rect(x0, 526.0, w, 2.0, AMBER);
    ui.text(1, x0 + 16.0, 26.0, 1.0, AMBER, Align::Left, "APPEARANCE");
    let race = c.races_of(p.female).get(p.race).map(|r| r.3.clone()).unwrap_or_default();
    ui.text(3, x0 + w - 16.0, 30.0, 0.8, a(0.8), Align::Right, &format!("{} {race}", if p.female { "Female" } else { "Male" }));
    ui.rect(x0 + 12.0, 64.0, w - 24.0, 1.0, a(0.18));
    let rows = c.tab_rows(m);
    let n = rows.len();
    let first = race_window(m.row, n);
    for k in first..(first + RACE_VISIBLE).min(n) {
        let y = RACE_ROW_TOP + (k - first) as f32 * RACE_ROW_H;
        let r = rows[k];
        if k == m.row {
            ui.rect(x0 + 8.0, y, w - 24.0, RACE_ROW_H - 4.0, lit);
            ui.rect(x0 + 12.0, y + 14.0, 6.0, 6.0, AMBER);
        }
        let label: String = c.row_label(m, r).chars().take(30).collect();
        match c.row_fraction(p, r) {
            Some(f) => {
                ui.text(3, x0 + 24.0, y + 1.0, 0.72, AMBER, Align::Left, &label);
                let value = c.row_value(m, r);
                let (low, high) = value.split_once(" / ").map(|(l, h)| (l.to_string(), h.to_string())).unwrap_or((String::new(), value.clone()));
                if matches!(r, Row::Slider(_)) && !low.is_empty() {
                    ui.text(3, x0 + w - 20.0, y + 1.0, 0.6, a(0.6), Align::Right, &format!("{low} / {high}").chars().take(26).collect::<String>());
                } else {
                    ui.text(3, x0 + w - 20.0, y + 1.0, 0.72, a(0.8), Align::Right, &high);
                }
                let by = y + 26.0;
                ui.text(3, RACE_BAR_X - 16.0, by - 8.0, 0.7, a(0.8), Align::Center, "<");
                ui.text(3, RACE_BAR_X + RACE_BAR_W + 16.0, by - 8.0, 0.7, a(0.8), Align::Center, ">");
                ui.rect(RACE_BAR_X, by, RACE_BAR_W, 2.0, a(0.45));
                ui.rect(RACE_BAR_X + RACE_BAR_W * 0.5 - 1.0, by - 4.0, 2.0, 10.0, a(0.45));
                if let Some(t) = c.race_fraction(p, r) {
                    ui.rect(RACE_BAR_X + RACE_BAR_W * t - 1.0, by + 3.0, 2.0, 6.0, [0.85, 0.75, 0.5, 0.9]);
                }
                let kx = RACE_BAR_X + RACE_BAR_W * f;
                let mid = RACE_BAR_X + RACE_BAR_W * 0.5;
                ui.rect(mid.min(kx), by - 1.0, (kx - mid).abs(), 4.0, a(0.7));
                ui.rect(kx - 3.0, by - 6.0, 6.0, 14.0, AMBER);
            }
            None => {
                ui.text(3, x0 + 24.0, y + 9.0, 0.82, AMBER, Align::Left, &label);
                ui.text(3, x0 + 236.0, y + 9.0, 0.82, a(0.8), Align::Center, "<");
                ui.text(3, x0 + w - 24.0, y + 9.0, 0.82, a(0.8), Align::Center, ">");
                if r == Row::HairColour {
                    let cc = p.colour.map(|v| v as f32 / 255.0);
                    ui.rect(x0 + 270.0, y + 8.0, 110.0, RACE_ROW_H - 18.0, [cc[0], cc[1], cc[2], 1.0]);
                } else {
                    let v: String = c.row_value(m, r).chars().take(18).collect();
                    ui.text(3, x0 + 326.0, y + 9.0, 0.78, AMBER, Align::Center, &v);
                }
            }
        }
    }
    // A scrollbar when the tab has more rows than fit.
    if n > RACE_VISIBLE {
        let track = RACE_VISIBLE as f32 * RACE_ROW_H;
        ui.rect(x0 + w - 8.0, RACE_ROW_TOP, 2.0, track, a(0.2));
        let th = track * RACE_VISIBLE as f32 / n as f32;
        ui.rect(x0 + w - 9.0, RACE_ROW_TOP + track * first as f32 / n as f32, 4.0, th, a(0.8));
    }
    // The tabs (those its limit leaves out dimmed).
    let tw = w / TABS.len() as f32;
    let open = c.menu_tabs(m);
    for (i, t) in TABS.iter().enumerate() {
        let tx = x0 + tw * i as f32;
        let on = i == m.tab;
        if on {
            ui.rect(tx + 4.0, RACE_TABS_Y + 26.0, tw - 8.0, 2.0, AMBER);
        }
        let col = if on {
            AMBER
        } else if open.contains(&i) {
            a(0.5)
        } else {
            a(0.15)
        };
        ui.text(3, tx + tw * 0.5, RACE_TABS_Y + 4.0, 0.62, col, Align::Center, t);
    }
    // The buttons.
    let bw = w / 4.0;
    for (i, (t, k)) in [("RANDOM", "[]"), ("UNDO", "O"), ("RESET", "START"), ("DONE", "/\\")].iter().enumerate() {
        let bx = x0 + bw * i as f32;
        ui.rect(bx + 4.0, RACE_BUTTONS_Y, bw - 8.0, 34.0, if i == 3 { a(0.3) } else { a(0.12) });
        if i == 3 {
            ui.rect(bx + 4.0, RACE_BUTTONS_Y, bw - 8.0, 1.0, AMBER);
            ui.rect(bx + 4.0, RACE_BUTTONS_Y + 33.0, bw - 8.0, 1.0, AMBER);
        }
        ui.text(3, bx + bw * 0.5, RACE_BUTTONS_Y + 2.0, 0.66, AMBER, Align::Center, t);
        ui.text(3, bx + bw * 0.5, RACE_BUTTONS_Y + 18.0, 0.5, a(0.6), Align::Center, &format!("{k})"));
    }
    // The hints at the picture's foot.
    ui.text(3, 24.0, 500.0, 0.6, a(0.7), Align::Left, &format!("L/R) Tabs   RSTICK) Turn (or drag)   SELECT) {}", if far { "Face" } else { "Body" }));
    if m.confirm {
        ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 0.6]);
        ui.rect(300.0, RACE_CONFIRM_Y, 360.0, 124.0, [0.01, 0.015, 0.01, 0.97]);
        ui.rect(300.0, RACE_CONFIRM_Y, 360.0, 2.0, AMBER);
        ui.rect(300.0, RACE_CONFIRM_Y + 122.0, 360.0, 2.0, AMBER);
        ui.text(3, 480.0, RACE_CONFIRM_Y + 22.0, 0.85, AMBER, Align::Center, "Are you sure you want to finish?");
        for (i, (t, yes)) in [("YES  X)", true), ("NO  O)", false)].iter().enumerate() {
            let bx = 330.0 + 160.0 * i as f32;
            let on = m.yes == *yes;
            ui.rect(bx, RACE_CONFIRM_Y + 70.0, 140.0, 40.0, if on { a(0.3) } else { a(0.1) });
            ui.text(3, bx + 70.0, RACE_CONFIRM_Y + 80.0, 0.8, AMBER, Align::Center, t);
        }
    }
}

/// A piece to throw: its model (cooked about its centre), where its centre starts, its half
/// sizes, its start speed, its scale and mass, and whether its model was made for it.
struct BitSpawn {
    model: String,
    at: Vec3,
    half: Vec3,
    vel: Vec3,
    scale: f32,
    mass: f32,
    made: bool,
    /// The actor it came off.
    owner: usize,
}

impl World {
    /// The name of the part of actor `i` whose bone is nearest `point` (a blast's centre).
    fn nearest_part_name(actors: &std::cell::RefCell<nvv_render::actors::ActorSet>, parts: &HashMap<String, Vec<nvv_game::vats::Part>>, i: usize, point: Vec3) -> Option<String> {
        let (skel, bones) = actors.borrow_mut().bones_world(i)?;
        let parts = parts.get(&skel)?;
        parts.iter().filter_map(|p| Some((bones.get(p.bone)?.w_axis.truncate().distance(point), p.name.clone()))).min_by(|x, y| x.0.total_cmp(&y.0)).map(|x| x.1)
    }

    /// Dismemberment and gore, a frame: the hits and kills that may take a part are judged,
    /// bodies that lost parts in the game (a save, a script) are cut as they lie, and the
    /// pieces thrown about move on.
    fn gore_frame(&mut self, dt: f32) {
        for (i, rf) in std::mem::take(&mut self.respawn_pending) {
            self.respawn_visuals(i, rf);
        }
        if self.gore.is_empty() {
            self.gore_events.clear();
            return;
        }
        for ev in std::mem::take(&mut self.gore_events) {
            self.gore_resolve(ev);
        }
        self.gore_check -= dt;
        if self.gore_check <= 0.0 {
            self.gore_check = 1.5;
            self.gore_restore();
        }
        if !self.gore_phys.is_empty() {
            let (rested, _) = self.gore_phys.step(dt);
            for id in rested {
                if let Some(m) = self.gore_phys.pose(id) {
                    if let Some(b) = self.gore_bits.iter_mut().find(|b| b.id == id) {
                        b.rest = Some(m);
                    }
                }
                self.gore_phys.remove(id);
            }
        }
    }

    /// One hit or kill: whether it takes a part (NVForever's rule on the actor's body part
    /// data, `fnv_combat::dismember`), and if it does, the game is told and the body cut.
    fn gore_resolve(&mut self, ev: crate::gamegore::GoreEvent) {
        use fnv_combat::dismember::{self, Blow, Fate};
        let Some(actors) = self.actors.as_ref() else { return };
        let (rf, name, max_health, skel) = {
            let a = actors.borrow();
            if ev.actor >= a.placed.len() {
                return;
            }
            (a.placed[ev.actor].form_id, a.placed[ev.actor].name.clone(), a.states[ev.actor].max_health, a.placed[ev.actor].skeleton.clone())
        };
        let Some(base) = self.game.ref_base(rf) else { return };
        let Some(data) = self.gore.of_base(base).cloned() else { return };
        // The part: a script's location, the part struck by its name, or by its bone.
        let named: Option<String> = ev.part.clone().filter(|n| !n.is_empty()).or_else(|| {
            let b = ev.bone?;
            self.combat.parts.get(&skel)?.iter().find(|p| p.bone == b).map(|p| p.name.clone())
        });
        let (hit, scripted) = match ev.scripted {
            Some((loc, explode)) => {
                let Some((idx, fate)) = dismember::scripted(&data, loc) else { return };
                (idx, Some((fate, explode)))
            }
            None => (nvv_game::gore::part_named(&data, named.as_deref().unwrap_or("")).or_else(|| data.parts.iter().position(|p| p.location() == 0)).unwrap_or(0), None),
        };
        // A part that is gone cannot go again.
        let loc = data.parts.get(hit).map_or(-1, |p| p.location());
        if self.game.limbs_gone(rf).iter().any(|(l, _)| *l == loc) {
            return;
        }
        let fates: Vec<(usize, Fate)> = match scripted {
            Some((fate, explode)) => {
                let fate = match explode {
                    Some(true) => Fate::Explode,
                    Some(false) => Fate::Sever,
                    None => fate,
                };
                dismember::parts_gone(&data, hit, fate)
            }
            None => {
                let bloody = ev.by_player && self.game.player_bloody_mess();
                let roll = self.roll();
                let blow = Blow { on_hit: ev.on_hit, corpse: ev.corpse, crippled: ev.corpse, overkill: 0.0, max_health, bloody_mess: bloody, sole_part: data.parts.len() == 1 };
                nvv_game::gore::resolve(&data, hit, &blow, &self.gore.settings, roll)
            }
        };
        if fates.is_empty() {
            return;
        }
        let pairs: Vec<(i32, bool)> = fates.iter().map(|(pi, f)| (data.parts[*pi].location(), *f == Fate::Explode)).collect();
        let new = self.game.dismember(rf, &pairs, ev.by_player);
        if new.is_empty() {
            return;
        }
        crate::info!(
            "Dismember: {name}: {} ({}){}",
            new.iter().map(|(l, x)| format!("{} {}", data.parts.iter().find(|p| p.location() == *l).and_then(|p| p.name.clone()).unwrap_or_else(|| l.to_string()), if *x { "exploded" } else { "severed" })).collect::<Vec<_>>().join(", "),
            if ev.corpse { "a shot corpse" } else { "the killing blow" },
            if ev.scripted.is_some() { ", by a script" } else { "" }
        );
        self.gore_apply(ev.actor, &data, &new, ev.dir, true);
    }

    /// Parts gone from actor `i`: its models cut (the triangles of what is gone left off,
    /// the caps of it drawn), and, with `spawn`, what a body gives up: a severed limb flying
    /// off with its skin, the bits of an exploded part, the blood. False when its models are
    /// not up yet (asked again later).
    fn gore_apply(&mut self, i: usize, data: &fnv_combat::data::BodyPartData, new: &[(i32, bool)], dir: Vec3, spawn: bool) -> bool {
        let Some(actors) = self.actors.as_ref() else { return false };
        let Some(pose) = actors.borrow_mut().skin_pose(i) else { return false };
        let group = nvv_game::gore::group_of(data, new, &pose.names, &pose.parents);
        let mut groups = self.gore_groups.get(&i).cloned().unwrap_or_default();
        groups.push(group);
        let gi = groups.len() - 1;
        let Some(pieces) = nvv_game::gore::cut_actor(&mut self.renderer, &mut actors.borrow_mut(), i, &groups, spawn.then_some(gi), Path::new(config::cooked_dir()), &mut self.gore_serial) else { return false };
        self.gore_groups.insert(i, groups);
        self.gore_cut.insert(i);
        if !spawn {
            return true;
        }
        let place = actors.borrow().placed[i].place;
        let mut seed = self.vats_rng ^ (i as u32).wrapping_mul(2_654_435_761) | 1;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed % 100_000) as f32 / 100_000.0
        };
        let mut spawns: Vec<BitSpawn> = Vec::new();
        let mut blood: Vec<Vec3> = Vec::new();
        let mut limb_sounds: Vec<(u32, Vec3)> = Vec::new();
        let mut burst: Vec<Vec3> = Vec::new();
        let flat = Vec3::new(dir.x, dir.y, 0.0).normalize_or_zero();
        // What a severed part takes with it: flung along the blow.
        for p in pieces {
            let vel = flat * (150.0 + rnd() * 120.0) + Vec3::Z * (110.0 + rnd() * 90.0);
            blood.push(p.centre);
            spawns.push(BitSpawn { model: p.model, at: p.centre, half: p.half, vel, scale: 1.0, mass: 6.0, made: true, owner: i });
        }
        // The parts that exploded: the replacement model's pieces and the debris, from the gore bone.
        for &(loc, exploded) in new {
            let Some(part) = data.parts.iter().find(|p| p.location() == loc) else { continue };
            let bone = part.gore_target_bone.as_deref().or(part.node.as_deref()).and_then(|n| pose.names.iter().position(|x| x.eq_ignore_ascii_case(n)));
            let Some(bone) = bone else { continue };
            let m = pose.bone_world[bone];
            let origin = m.w_axis.truncate();
            let cut = m.transform_point3(Vec3::from(part.gore_translate));
            blood.push(cut);
            // The part's explosion: its sound where it went (a pop of flesh, bug, robot...).
            if let Some(e) = if exploded { part.explodable_explosion } else { part.severable_explosion } {
                limb_sounds.push((e.0, cut));
            }
            if !exploded {
                continue;
            }
            burst.push(cut);
            let add = |model: &str, centre: Vec3, half: Vec3, scale: f32, spawns: &mut Vec<BitSpawn>, rnd: &mut dyn FnMut() -> f32| {
                let off = centre * scale;
                let out = off.normalize_or_zero();
                let vel = out * 140.0 + flat * (120.0 + rnd() * 160.0) + Vec3::Z * (100.0 + rnd() * 150.0);
                spawns.push(BitSpawn { model: model.to_string(), at: origin + off, half: half * scale, vel, scale, mass: 0.5, made: false, owner: i });
            };
            if let Some(path) = part.limb_replacement_model.as_deref().filter(|m| !m.trim().is_empty()) {
                let scale = if part.limb_replacement_scale > 0.0 { part.limb_replacement_scale } else { 1.0 };
                for pc in self.gore.pieces_of(path) {
                    add(&pc.model, pc.centre, pc.half, scale, &mut spawns, &mut rnd);
                }
            }
            if let Some(deb) = part.explodable_debris {
                let list = self.gore.debris_of(deb.0);
                let scale = if part.explodable_debris_scale > 0.0 { part.explodable_debris_scale } else { 1.0 };
                for _ in 0..part.explodable_debris_count.min(6) {
                    // Each model by its chance [NVForever dismemberment.md §2.3].
                    let r = rnd() * 100.0;
                    let Some(m) = list.iter().find(|m| r < f32::from(m.percent)).or(list.first()) else { break };
                    let ps = self.gore.pieces_of(&m.model);
                    if ps.is_empty() {
                        continue;
                    }
                    let pc = &ps[(rnd() * ps.len() as f32) as usize % ps.len()];
                    add(&pc.model, Vec3::ZERO, pc.half, scale, &mut spawns, &mut rnd);
                }
            }
        }
        for sp in spawns {
            self.gore_bit(place, &sp);
        }
        // The pop of the parts that went, where they went, and a burst of blood where one
        // exploded.
        let (ear, fwd) = self.view_ray();
        {
            let sounds = self.limb_sounds.get_or_insert_with(|| load_limb_sounds(Path::new(config::cooked_dir())));
            for (e, at) in limb_sounds {
                if let Some((near, far, files)) = sounds.get(&e) {
                    self.sound.effect_at(files, at, *near, *far, ear, fwd, 1.0);
                }
            }
        }
        for at in burst {
            for k in 0..5 {
                let o = Vec3::new((k as f32 - 2.0) * 9.0, (2.0 - k as f32) * 6.0, (k % 3) as f32 * 8.0);
                self.impact_queue.push((at + o, None));
            }
        }
        // The blood: sprays about the cuts, and marks on the floor and the wall.
        for at in blood {
            self.decal_casts.push(nvv_game::decals::Cast { at, dir: flat, marks: 3, size: 70.0 });
            for k in 0..3 {
                let o = Vec3::new((k as f32 - 1.0) * 6.0, (k as f32 - 1.0) * -4.0, k as f32 * 5.0);
                self.impact_queue.push((at + o, None));
            }
        }
        true
    }

    /// A piece thrown: a body of its own in the gore physics, drawn where it is; the oldest
    /// pieces go when there are too many.
    fn gore_bit(&mut self, place: Place, sp: &BitSpawn) {
        while self.gore_bits.len() >= crate::gamegore::MAX_BITS {
            let old = self.gore_bits.remove(0);
            self.gore_phys.remove(old.id);
            if old.made {
                if let Some(a) = self.actors.as_ref() {
                    a.borrow_mut().drop_model(&mut self.renderer, &old.model);
                }
            }
        }
        let id = self.gore_next;
        self.gore_next += 1;
        self.vats_rng ^= self.vats_rng << 13;
        self.vats_rng ^= self.vats_rng >> 17;
        self.vats_rng ^= self.vats_rng << 5;
        let r = self.vats_rng;
        let spin = Vec3::new(((r >> 3) % 1000) as f32 / 1000.0 - 0.5, ((r >> 13) % 1000) as f32 / 1000.0 - 0.5, ((r >> 22) % 1000) as f32 / 1000.0 - 0.5) * 18.0;
        let q = glam::Quat::from_euler(glam::EulerRot::XYZ, ((r >> 5) % 628) as f32 / 100.0, ((r >> 11) % 628) as f32 / 100.0, ((r >> 17) % 628) as f32 / 100.0);
        let pose = Mat4::from_scale_rotation_translation(Vec3::splat(sp.scale), q, sp.at);
        if !self.gore_phys.wake(id, pose, Vec3::ZERO, sp.half, sp.mass) {
            return;
        }
        // The ground under it, gathered once for the pieces thrown about the same place.
        if self.gore_phys.ground_centre().is_none_or(|g| g.distance(sp.at) > 200.0) {
            let outside = self.inside.is_none();
            let tris = Self::ragdoll_ground(&mut self.collision, &self.scene, outside, sp.at);
            self.gore_phys.set_ground(&tris, sp.at);
        }
        self.gore_phys.shove(id, sp.vel);
        self.gore_phys.spin(id, spin);
        self.gore_bits.push(crate::gamegore::GoreBit { id, model: sp.model.clone(), place, scale: sp.scale, rest: None, made: sp.made, owner: Some(sp.owner), reach: sp.half.max_element() * sp.scale.max(1.0) + 14.0 });
    }

    /// Bodies that lost parts in the game (a save loaded, a script's KillActor): cut as they
    /// lie, near the player, with no pieces thrown (those flew when it happened).
    fn gore_restore(&mut self) {
        let Some(actors) = self.actors.as_ref() else { return };
        let here = self.here();
        let list: Vec<(usize, u32)> = {
            let a = actors.borrow();
            self.nearby.actors.iter().copied().filter(|&i| i < a.placed.len() && a.placed[i].place == here && a.states[i].dead && !self.gore_cut.contains(&i)).map(|i| (i, a.placed[i].form_id)).collect()
        };
        for (i, rf) in list {
            let gone = self.game.limbs_gone(rf);
            if gone.is_empty() {
                continue;
            }
            let Some(base) = self.game.ref_base(rf) else { continue };
            let Some(data) = self.gore.of_base(base).cloned() else { continue };
            if self.gore_apply(i, &data, &gone, Vec3::Z, false) {
                crate::info!("Dismember: a body lies with parts gone ({} of them), cut as the game has it", gone.len());
            }
        }
    }
}

/// The list of choices the player's perks add to activating something, while it is up.
struct ActMenu {
    target: u32,
    /// The perks' labels, then the default action (Talk, Search) or, with none, a button
    /// that closes the list.
    labels: Vec<String>,
    sel: usize,
}

fn draw_act_menu(ui: &mut nvv_render::ui::Ui, m: &ActMenu) {
    use nvv_render::ui::{Align, AMBER};
    let h = 70.0 + m.labels.len() as f32 * 40.0;
    let y0 = 272.0 - h * 0.5;
    ui.rect(300.0, y0, 360.0, h, [0.02, 0.03, 0.02, 0.92]);
    ui.rect(300.0, y0, 360.0, 2.0, AMBER);
    ui.rect(300.0, y0 + h - 2.0, 360.0, 2.0, AMBER);
    for (k, l) in m.labels.iter().enumerate() {
        let y = y0 + 20.0 + k as f32 * 40.0;
        if k == m.sel {
            ui.rect(312.0, y - 4.0, 336.0, 34.0, [AMBER[0], AMBER[1], AMBER[2], 0.25]);
        }
        ui.text(3, 480.0, y + 2.0, 1.0, AMBER, Align::Center, l);
    }
    ui.text(3, 480.0, y0 + h + 10.0, 0.8, [AMBER[0], AMBER[1], AMBER[2], 0.7], Align::Center, "UP/DOWN) Choose  X) Select  O) Back");
}

impl World {
    /// The player presses X on something: when their perks add choices for it (Devour on a
    /// body, Murder on a sleeper, Deactivate on a robot) the list opens and the activation
    /// waits for it. False: not now. True: the activation goes on as it always did.
    fn activate_gate(&mut self, item_near: bool) -> bool {
        if self.act_default.take().is_some() {
            return true;
        }
        if !self.game.running() || self.act_menu.is_some() {
            return true;
        }
        let Some(actors) = self.actors.as_ref() else { return true };
        let (target, default) = {
            let a = actors.borrow();
            if let Some(i) = self.npc {
                (a.placed[i].form_id, Some("Talk"))
            } else if let Some(i) = self.corpse {
                (a.placed[i].form_id, Some("Search"))
            } else if !item_near && self.chest.is_none() {
                // A creature or a robot with nothing to say, within reach: the choices only.
                match self.combat.target.filter(|&i| i < a.placed.len() && !a.states[i].dead && a.states[i].pos.distance(self.body.pos) < 170.0) {
                    Some(i) => (a.placed[i].form_id, None),
                    None => return true,
                }
            } else {
                return true;
            }
        };
        match self.game.open_activate_choices(target, default.is_none()) {
            Some(mut labels) => {
                crate::info!("Activate: {:08X}: the perks add {} choices {labels:?}", target, labels.len());
                labels.push(default.unwrap_or("Cancel").to_string());
                self.sound.player("menu_ok", 1, 0.5);
                self.act_menu = Some(ActMenu { target, labels, sel: 0 });
                false
            }
            None => true,
        }
    }

    /// The choice list while it is up: UP/DOWN choose, X takes the choice (its script runs;
    /// the default action goes on as E does it), CIRCLE puts it away.
    fn act_menu_frame(&mut self, pressed: u32, touch: Option<(f32, f32)>) -> u32 {
        use crate::gameact::ActPick;
        let Some(mut m) = self.act_menu.take() else { return pressed };
        let n = m.labels.len().max(1);
        if pressed & SCE_CTRL_UP != 0 {
            m.sel = (m.sel + n - 1) % n;
            self.sound.player("menu_focus", 1, 0.4);
        }
        if pressed & SCE_CTRL_DOWN != 0 {
            m.sel = (m.sel + 1) % n;
            self.sound.player("menu_focus", 1, 0.4);
        }
        let mut touch_ok = false;
        let mut touch_cancel = false;
        if let Some((tx, ty)) = touch {
            let h = 70.0 + m.labels.len() as f32 * 40.0;
            let y0 = 272.0 - h * 0.5;
            if tx < 300.0 || tx > 660.0 || ty < y0 || ty > y0 + h {
                touch_cancel = true;
            } else {
                for k in 0..m.labels.len() {
                    let y = y0 + 20.0 + k as f32 * 40.0;
                    if (y - 4.0..=y + 30.0).contains(&ty) {
                        if m.sel == k {
                            touch_ok = true;
                        } else {
                            m.sel = k;
                            self.sound.player("menu_focus", 1, 0.4);
                        }
                        break;
                    }
                }
            }
        }
        if pressed & SCE_CTRL_CROSS != 0 || touch_ok {
            self.sound.player("menu_ok", 1, 0.5);
            match self.game.pick_activate(m.sel) {
                Some(ActPick::Choice(label)) => {
                    crate::info!("Activate: {:08X}: chose {label}", m.target);
                    self.toast = Some((label, 2.0));
                }
                Some(ActPick::Default(t)) => self.act_default = Some(t),
                Some(ActPick::Closed) | None => {}
            }
            return 0;
        }
        if pressed & SCE_CTRL_CIRCLE != 0 || touch_cancel {
            self.game.cancel_activate();
            self.sound.player("menu_cancel", 1, 0.5);
            return 0;
        }
        self.act_menu = Some(m);
        0
    }

    /// A body NVForever brought back with a cell reset gets up where it was authored (its
    /// place, position and heading as the game has them now), whole: what was cut from it
    /// is back, it is no ragdoll, and the AI takes it up again.
    fn respawn_visuals(&mut self, i: usize, rf: u32) {
        let now = self.game.ref_now(rf);
        if let Some(actors) = self.actors.as_ref() {
            let mut a = actors.borrow_mut();
            if let Some((place, pos, rot)) = now {
                a.placed[i].place = place;
                a.states[i].pos = pos;
                a.states[i].rot_z = rot;
                self.actors_here = None;
            }
            a.cut_end(&mut self.renderer, i);
            a.ragdoll.remove(&i);
            a.states[i].fall = 0.0;
        }
        self.gore_groups.remove(&i);
        self.gore_cut.remove(&i);
        self.ragdolled.retain(|&k| k != i);
        self.rag_pushed.remove(&i);
        self.kill_bone.remove(&i);
        let aggression = self.actors.as_ref().map_or(0, |a| a.borrow().placed[i].aggression);
        if let (Some(gai), Some(g)) = (self.gai.as_mut(), self.game.game_mut()) {
            if aggression == 0 {
                gai.add_actor(g, rf);
            }
        }
        crate::info!("Cell reset: {rf:08X} stands again where it was placed");
    }

    /// A script changed an actor's race or sex (AgeRace, SexChange, SetPCYoung). The player's
    /// body follows the game's look again; with SexChange's reset it takes the race's first
    /// starting face for the new sex. No script of the masters does it to anyone else.
    fn appearance_changed(&mut self, actor: u32, reset: bool) {
        if actor != 0x14 {
            crate::info!("Appearance: {} changed race or sex (not drawn anew: no script of the masters does it)", self.game.ref_name(actor));
            return;
        }
        if reset {
            if let Some((race, female, ..)) = self.game.player_look() {
                let ri = self.creator.races_of(female).iter().position(|r| r.0 == race);
                if let Some(pick) = ri.and_then(|ri| self.creator.pick_of(female, ri, 0)) {
                    if let Some(look) = self.creator.look(&pick) {
                        self.game.apply_player_look(look);
                    }
                    self.player_pick = Some(pick);
                }
            }
        } else {
            self.player_pick = None;
        }
        crate::info!("Appearance: the player's race or sex changed{}", if reset { " (the race's first starting face)" } else { "" });
        self.refresh_player_layers(true);
    }
}

/// A clip that gets the player on or off furniture (`on`/`off` lines of
/// `actors/player_furniture.txt`; NVForever furniture.md §4).
#[derive(Clone)]
struct FurnitureMove {
    clip: String,
    len: f32,
    /// The body's turn (`Bip01 NonAccum`) at the clip's start and stop.
    turns: (f32, f32),
    /// The getting-on clip's first `Bip01` place, in the clips' own space.
    start: [f32; 2],
    /// The sounds its text keys name, by time.
    sounds: Vec<(f32, String)>,
    /// `Bip01` every tenth of a second against the getting-on clip's start.
    travel: Vec<[f32; 2]>,
}

impl FurnitureMove {
    /// A line: by marker, whether it gets off, and whether it is a woman's.
    fn parse(l: &str) -> Option<((u8, bool, bool), FurnitureMove)> {
        let f: Vec<&str> = l.split_whitespace().collect();
        let (off, female) = match f.first().copied()? {
            "on" => (false, false),
            "off" => (true, false),
            "onf" => (false, true),
            "offf" => (true, true),
            _ => return None,
        };
        if f.len() < 9 {
            return None;
        }
        let pair = |s: &str| -> Option<[f32; 2]> {
            let (a, b) = s.split_once(',')?;
            Some([a.parse().ok()?, b.parse().ok()?])
        };
        let sounds = if f[7] == "-" {
            Vec::new()
        } else {
            f[7].split(';')
                .filter_map(|x| {
                    let (t, n) = x.split_once('@')?;
                    Some((t.parse().ok()?, n.to_string()))
                })
                .collect()
        };
        Some((
            (f[1].parse().ok()?, off, female),
            FurnitureMove {
                clip: f[2].to_string(),
                len: f[3].parse().ok()?,
                turns: (f[4].parse().ok()?, f[5].parse().ok()?),
                start: pair(f[6])?,
                sounds,
                travel: f[8..].iter().filter_map(|s| pair(s)).collect(),
            },
        ))
    }

    /// `Bip01` at `t` against the getting-on clip's start.
    fn at(&self, t: f32) -> [f32; 2] {
        let n = self.travel.len();
        if n == 0 {
            return [0.0; 2];
        }
        let f = (t * 10.0).clamp(0.0, (n - 1) as f32);
        let k = f.floor() as usize;
        let k1 = (k + 1).min(n - 1);
        let u = f - k as f32;
        let (a, b) = (self.travel[k], self.travel[k1]);
        [a[0] + (b[0] - a[0]) * u, a[1] + (b[1] - a[1]) * u]
    }
}

/// The player getting on or off furniture.
struct SeatMove {
    off: bool,
    t: f32,
    /// The entry point and its heading (clockwise from +y): the clips' frame.
    entry: Vec3,
    heading: f32,
    marker: u8,
    /// The clip's sounds played so far.
    sounds: usize,
    /// Which way the body faces when it ends (in the loop, or standing).
    facing: f32,
    #[allow(dead_code)]
    start_turn: f32,
    /// A woman's clips.
    female: bool,
}

/// A getting-on or getting-off clip by marker (a woman's where there is one).
fn pick_move(moves: &HashMap<(u8, bool, bool), FurnitureMove>, marker: u8, off: bool, female: bool) -> Option<FurnitureMove> {
    female.then(|| moves.get(&(marker, off, true))).flatten().or_else(|| moves.get(&(marker, off, false))).cloned()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SeatPhase {
    On,
    Loop,
    Off,
}

/// An NPC on furniture.
struct NpcSeat {
    /// The furniture reference and the seat entry (`World::seats`) it uses.
    r: u32,
    k: usize,
    phase: SeatPhase,
    /// Seconds into getting on or off.
    t: f32,
    female: bool,
    /// The human skeleton (the cooked clips are its).
    human: bool,
    /// The clip's sounds played so far.
    sounds: usize,
}

/// A disarmed actor going for a weapon on the ground.
struct Fetching {
    /// The weapon's loose object, reference and base, and where it lies.
    k: usize,
    r: u32,
    base: u32,
    at: Vec3,
    /// Seconds on the way, and standing at it for the pick-up.
    since: f32,
    standing: f32,
}

/// The name of the V.A.T.S. part that is an actor's held weapon.
const WEAPON_PART: &str = "Weapon";

/// The parts V.A.T.S. offers on actor `i`: its skeleton's, then, while it fights with a
/// weapon in its hand, that weapon (New Vegas lets an armed actor's weapon be targeted;
/// a hit there wears the weapon and leaves the actor unhurt, `crate::gamedisarm`). The
/// weapon's base chance and size are [design]; it deals the actor nothing (multiplier 0).
fn target_parts(combat: &nvv_game::combat::Combat, a: &mut nvv_render::actors::ActorSet, i: usize) -> Option<Vec<nvv_game::vats::Part>> {
    let p = a.placed.get(i)?;
    let (skeleton, form) = (p.skeleton.clone(), p.form_id);
    let mut parts = combat.parts.get(&skeleton)?.clone();
    if a.held.contains_key(&i) && combat.arms.hostile.get(&form).is_some_and(|g| g.is_some()) && !parts.iter().any(|p| p.name == WEAPON_PART) {
        if let Some(bone) = a.bone_index(i, "Weapon") {
            parts.push(nvv_game::vats::Part { bone, mult: 0.0, head: false, name: WEAPON_PART.to_string(), to_hit: 30.0, size: 0.6 });
        }
    }
    Some(parts)
}

fn vats_part_point(part: &nvv_game::vats::Part, bones: &[Mat4]) -> Option<Vec3> {
    let index = if part.bone == nvv_game::vats::WHOLE_BODY { 0 } else { part.bone };
    bones.get(index).map(|m| m.w_axis.truncate())
}
