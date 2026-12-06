//! NVForever's game layer, resident on the Vita: its game data built on the PC
//! (`nvv-gamesnap`, `cooked/game.snap`) streamed in on a thread of its own while the world
//! loads (14 s on the Vita, observed 2026-11-28), then kept for the app's life (leaked: the
//! game borrows it) and NVForever's game run one frame per frame (2.6 ms on the Vita).
//!
//! What the game layer decides is brought into New Vitas a system at a time; the quests
//! (the Pip-Boy's Quests page) first.

use fnv_sim::FormId;
use std::sync::mpsc::{channel, Receiver};

type State = (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData);

/// The game's data once read (leaked, kept for the app's life): read-only, so the main
/// menu's IMPORT converts over it on a thread of its own even with a game running on it.
static STATE: std::sync::OnceLock<&'static State> = std::sync::OnceLock::new();

pub enum GameLayer {
    /// Not started yet: it reads once the boot is over (read alongside the boot, it slowed
    /// both: the world's load nearly twice as long, the snapshot 31.7 s instead of 14.3,
    /// observed 2026-11-28).
    NotStarted,
    /// Being read on its thread.
    Loading { rx: Receiver<Result<State, String>>, since: u64 },
    /// Read, waiting for the main menu's choice (a new game, or the saved one).
    Ready(&'static State, f32),
    Running(Box<fnv_game::Game<'static>>, Sync, std::sync::Arc<crate::gametalk::Voices>),
    /// No game.snap, or it did not read.
    Off,
}

/// What the game layer was last told of the player.
#[derive(Default)]
pub struct Sync {
    cell: Option<u32>,
    /// Where New Vitas last put the player in NVForever's world (feet, cell): a script that
    /// moves the player (MoveTo, the opening's start) shows as a change from it.
    written: Option<([f32; 3], Option<u32>)>,
    /// Follow NVForever's place for the player at the next sync (a new game: the opening
    /// put the player in Doc Mitchell's house).
    follow: bool,
    /// What the HUD shows in its corner (phase 8): quests added and completed, new
    /// objectives, items added or removed, XP, reputation, a script's notification.
    pub notices: Vec<String>,
    achievements: crate::gameachievements::Achievements,
    menu_answer: Option<crate::gamequestevents::MenuAnswer>,
    achievement_notices: Vec<crate::gameachievements::UnlockNotice>,
    markers: std::collections::HashMap<u32, Vec<(glam::Vec2, FormId)>>,
    reputation: crate::gamecrime::Reputation,
    /// The player's XP when last looked at.
    xp_seen: Option<f64>,
    /// Quests announced (their first objective shown).
    announced: std::collections::HashSet<u32>,
    script_issues: std::collections::HashMap<String, std::collections::HashSet<String>>,
}

/// Why the game layer is off, said on screen (2026-12-03: with game.snap unread nothing
/// of the game's works: no trade, nothing taken, scripted actors missing).
static OFF_WHY: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

fn off(why: String) -> GameLayer {
    crate::warn!("Game layer: {why}: off");
    if let Ok(mut w) = OFF_WHY.lock() {
        *w = why;
    }
    GameLayer::Off
}


/// Where a script moved the player: an interior (or the Mojave), the feet, the turn
/// (radians clockwise from north, as placements).
pub struct Moved {
    pub interior: Option<u32>,
    /// The worldspace when outside (the Mojave, Freeside, The Strip, ...).
    pub world: u32,
    pub feet: glam::Vec3,
    pub rot_z: f32,
}

/// A quest as the Pip-Boy shows it: its name, its objectives shown (text, done).
pub struct QuestView {
    pub name: String,
    pub objectives: Vec<(String, bool)>,
    pub completed: bool,
}

impl GameLayer {
    /// Starts reading `cooked/game.snap` on a thread of its own (it would hold a worker for
    /// 14 s).
    pub fn start(dir: &std::path::Path) -> GameLayer {
        let path = dir.join("game.snap");
        let Ok(file) = std::fs::File::open(&path) else {
            return off("no cooked/game.snap".into());
        };
        let (tx, rx) = channel();
        let spawned = std::thread::Builder::new().name("nv_gamelayer".into()).stack_size(1024 * 1024).spawn(move || {
            // On a core of its own: left where the kernel put it, it shared core 0 with the boot
            // and each took as long as both together (device log 2026-11-30 18:40: 45 s for 13.5).
            if !crate::cpu::pin_current_thread(3) {
                crate::cpu::pin_current_thread(1);
            }
            crate::info!("Game layer: reading on core {}", crate::cpu::current_core());
            let r = fnv_snap::from_reader::<State>(file).map_err(|e| e.to_string());
            let _ = tx.send(r);
        });
        match spawned {
            Ok(_) => {
                crate::info!("Game layer: reading game.snap on its own thread");
                GameLayer::Loading { rx, since: crate::now_us() }
            }
            Err(e) => {
                off(format!("no thread ({e})"))
            }
        }
    }

    /// Poll the snapshot reader, or advance the running game and collect its events.
    /// When paused, collect events from input and AI without advancing the clock.
    pub fn frame(&mut self, tick: bool, loading: bool) -> Option<String> {
        match self {
            GameLayer::Loading { rx, since } => {
                let r = rx.try_recv().ok()?;
                let read_ms = (crate::now_us() - *since) as f32 / 1000.0;
                match r {
                    Ok(state) => {
                        // Kept for the app's life: the game borrows it.
                        let state: &'static State = Box::leak(Box::new(state));
                        let _ = STATE.set(state);
                        *self = GameLayer::Ready(state, read_ms);
                        Some(format!("Game layer: game.snap read in {read_ms:.0} ms on its thread"))
                    }
                    Err(e) => {
                        *self = off(format!("game.snap did not read ({e})"));
                        None
                    }
                }
            }
            GameLayer::Running(g, sync, _) => {
                crate::gamequestevents::frame(g, tick, loading, &mut sync.menu_answer);
                notices_from_events(g, sync);
                sync.achievements.collect(&g.player.achievements, true, &mut sync.achievement_notices);
                None
            }
            GameLayer::Off | GameLayer::NotStarted | GameLayer::Ready(..) => None,
        }
    }

    /// Starts NVForever's game once its data is read: the saved one (`save`, written by
    /// [`GameLayer::save`]) when there is one and it reads, else a new game past character
    /// creation. Returns a line for the log; None while still reading.
    pub fn begin(&mut self, save: Option<&std::path::Path>) -> Option<String> {
        let GameLayer::Ready(state, _) = *self else { return None };
        let t = crate::now_us();
        // Packages chosen every 10 s for the actors around the player (phase 4: NVForever's AI
        // carries them out, `crate::gameai`).
        let cfg = || fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, package_interval: Some(10.0), quest_scripts_per_frame: Some(16), ..Default::default() };
        let world = || fnv_sim::World::new(&state.0, &state.1, fnv_sim::SimConfig { seed: 1, player_level: 1, ..Default::default() });
        // The lines last as long as their cooked voices (`crate::gametalk::Voices`).
        let voices = std::sync::Arc::new(crate::gametalk::Voices::new(&state.2, std::path::Path::new(crate::config::cooked_dir())));
        let achievements = crate::gameachievements::Achievements::load();
        let mut markers = std::collections::HashMap::<u32, Vec<_>>::new();
        for placed in state.1.refs.values().filter(|placed| placed.map_marker.is_some()) {
            if let Some(world) = placed.cell.and_then(|cell| state.1.world_of(cell)) {
                markers.entry(world.0).or_default().push((glam::Vec2::new(placed.pos[0], placed.pos[1]), placed.id));
            }
        }
        // A save this build cannot read is said in the log, not taken quietly for a new game.
        let saved = save.and_then(|p| std::fs::read(p).ok()).and_then(|b| match serde_json::from_slice::<fnv_game::game::GameSnapshot>(&b) {
            Ok(s) => Some(s),
            Err(e) => {
                crate::warn!("Game layer: the saved game cannot be read by this build ({e}); a new game");
                None
            }
        });
        if let Some(snap) = saved {
            // The world as saved (its references, inventories, globals, the player's place),
            // then the game on it: a fresh world lost all of that on every Continue (the
            // clock back at 12:00, the inventory as new; found 2026-11-29 by the save probe).
            let restored = fnv_sim::World::restore(&state.0, &state.1, &snap.sim).map_err(|e| format!("{e:?}")).and_then(|w| fnv_game::Game::restore(&state.2, w, cfg(), &snap));
            match restored {
                Ok(mut g) => {
                    g.voice = Some(voices.clone());
                    g.ui.special_book_menu = nvv_cooked::game_profile::current() == nvv_cooked::game_profile::Game::Fo3;
                    let line = format!("Game layer: NVForever's saved game restored in {:.0} ms; {} quests running", (crate::now_us() - t) as f32 / 1000.0, g.quests.values().filter(|q| q.running).count());
                    let mut sync = Sync { achievements, markers, reputation: crate::gamecrime::Reputation::new(&g), ..Sync::default() };
                    sync.achievements.collect(&g.player.achievements, false, &mut sync.achievement_notices);
                    *self = GameLayer::Running(Box::new(g), sync, voices);
                    return Some(line);
                }
                Err(e) => crate::warn!("Game layer: the saved game did not restore ({e}); a new game"),
            }
        }
        {
            {
                {
                        let mut g = fnv_game::Game::new(&state.2, world(), cfg());
                        g.voice = Some(voices.clone());
                        g.new_game();
                        // The game's own opening (@GP02, `Game::new_game_script`): New Vegas'
                        // player in Doc Mitchell's house at the start marker and the
                        // character-generation quest started as the New Game menu does
                        // (`Game::start_chargen_quest`, VCG00 by the original's defaults):
                        // Doc Mitchell wakes the player, then the name, the Vigor Tester,
                        // the tag skills and the traits (`crate::gamechargen`). Fallout 3:
                        // CG00, the birth (its stage 0 moves the player), then CG01-CG04.
                        // @GP03 With `config::DEBUG_START_FILE` on the card: the debug start
                        // (`Game::debug_start_script`, Fallout 3 at the Vault 101 exit), no
                        // chargen quest.
                        let game = nvv_cooked::game_profile::current();
                        let debug = std::path::Path::new(crate::config::DEBUG_START_FILE).exists() && !game.debug_start_script().is_empty();
                        g.ui.special_book_menu = game == nvv_cooked::game_profile::Game::Fo3;
                        let ctx = fnv_game::game::RunCtx { self_ref: Some(fnv_sim::FormId::PLAYER_REF), action_ref: None, quest: None };
                        for line in if debug { game.debug_start_script() } else { game.new_game_script() } {
                            if let Err(e) = g.run_source(line, ctx) {
                                crate::warn!("Game layer: the opening's `{line}`: {e}");
                            }
                        }
                        let chargen = game.chargen_quest().filter(|_| !debug).and_then(|q| state.2.quests.iter().find(|(_, d)| d.edid.as_deref() == Some(q)).map(|(id, _)| *id));
                        let started = chargen.is_some_and(|q| g.start_chargen_quest(q));
                        for _ in 0..10 {
                            g.tick();
                        }
                        let at = g.world.peek(fnv_sim::FormId::PLAYER_REF).map(|p| (p.cell, p.pos));
                        crate::info!("Game layer: the opening ({game:?}, chargen quest started: {started}, debug start: {debug}); the player at {at:?}");
                        let line = format!(
                            "Game layer: NVForever's new game running (in {:.0} ms); {} quests, {} running",
                            (crate::now_us() - t) as f32 / 1000.0,
                            state.2.quests.len(),
                            g.quests.values().filter(|q| q.running).count()
                        );
                        crate::input::anchor("new");
                        let sync = Sync { follow: true, achievements, markers, reputation: crate::gamecrime::Reputation::new(&g), ..Sync::default() };
                        *self = GameLayer::Running(Box::new(g), sync, voices);
                        Some(line)
                }
            }
        }
    }

    /// Writes NVForever's game (its own save, `Game::snapshot`, as JSON: 0.1 MiB after a new
    /// game on the PC) to `path` on a thread of its own (through a temporary file).
    pub fn save(&self, path: &std::path::Path) {
        let GameLayer::Running(g, ..) = self else { return };
        let snap = g.snapshot();
        let (path, tmp) = (path.to_path_buf(), path.with_extension("tmp"));
        let _ = std::thread::Builder::new().name("nv_gamesave".into()).stack_size(256 * 1024).spawn(move || {
            let t = crate::now_us();
            let ok = serde_json::to_vec(&snap).ok().and_then(|b| std::fs::write(&tmp, &b).ok().map(|_| b.len())).and_then(|n| std::fs::rename(&tmp, &path).ok().map(|_| n));
            match ok {
                Some(n) => crate::info!("Game layer: saved ({:.0} KiB) in {:.0} ms", n as f32 / 1024.0, (crate::now_us() - t) as f32 / 1000.0),
                None => crate::warn!("Game layer: the save was not written"),
            }
        });
    }

    /// NVForever's game as it is now, for a save (serialised off the main thread).
    pub fn snapshot(&self) -> Option<fnv_game::game::GameSnapshot> {
        let GameLayer::Running(g, ..) = self else { return None };
        Some(g.snapshot())
    }

    /// Match a cooked Pip-Boy marker to its placed reference, then run the discovery challenges.
    pub fn discover_marker(&mut self, world: u32, pos: glam::Vec3) {
        let Self::Running(g, sync, _) = self else { return };
        let Some(markers) = sync.markers.get(&world) else { return };
        let nearest = markers.iter()
            .map(|(at, id)| (at.distance_squared(pos.truncate()), *id))
            .filter(|(distance, _)| *distance < 4.0)
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, marker)) = nearest {
            if g.player.found_markers.insert(marker) {
                g.challenge_marker_found(marker);
            }
        }
    }

    /// The player's name, once character creation gave one.
    pub fn player_name(&self) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.player.name.clone().filter(|n| !n.trim().is_empty())
    }

    /// NVForever's game while it runs.
    /// The sounds scripts asked for since the last call (`PlaySound`, `PlaySound3D`): the
    /// SOUN and where it is (its node's point, else its reference's place; none for one
    /// not placed).
    pub fn take_sound_requests(&mut self) -> Vec<(u32, Option<[f32; 3]>)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let reqs = std::mem::take(&mut g.sound_requests);
        reqs.into_iter().map(|r| (r.sound.0, r.point.or_else(|| r.at.and_then(|a| g.world.peek(a)).map(|s| s.pos)))).collect()
    }

    /// The explosions scripts set off since the last call (PlaceAtMe of an EXPL): the
    /// explosion, where, and the reference that set it off. The other requests the rules
    /// leave for whoever draws the world (FireWeapon, dismembering, destruction stages, the
    /// console, the repair and caravan menus asked by scripts...) are counted into `unseen`
    /// and dropped: nothing reads them here yet, and they grew for the whole run.
    pub fn take_explosions(&mut self, unseen: &mut std::collections::BTreeMap<&'static str, usize>, fires: &mut Vec<(u32, u32, Option<[f32; 3]>)>, dismembers: &mut Vec<(u32, i32, Option<bool>)>, detonators: &mut Vec<u32>) -> Vec<(u32, [f32; 3], Option<u32>)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        use fnv_game::combat::CombatRequest;
        let mut out = Vec::new();
        for r in std::mem::take(&mut g.combat_requests) {
            match r {
                CombatRequest::Explode { explosion, at, source } => out.push((explosion.0, at, source.map(|s| s.0))),
                CombatRequest::Fire { from, weapon, muzzle } => fires.push((from.0, weapon.0, muzzle)),
                CombatRequest::Detonate(a) => detonators.push(a.0),
                CombatRequest::Dismember { actor, location, explode, .. } => dismembers.push((actor.0, location, explode)),
                #[allow(unreachable_patterns)]
                _ => *unseen.entry("other combat requests").or_default() += 1,
            }
        }
        let mut drop_all = |name: &'static str, n: usize| {
            if n > 0 {
                *unseen.entry(name).or_default() += n;
            }
        };
        drop_all("console commands", std::mem::take(&mut g.console_requests).len());
        drop_all("console lines", std::mem::take(&mut g.console_out).len());
        drop_all("menu taps", std::mem::take(&mut g.ui_taps).len());
        // Knockouts are followed by their state (`World::knockouts_frame`).
        g.knockout_news.clear();
        out
    }

    /// The animation groups scripts asked of objects since the last call (`PlayGroup`, an
    /// activator's Open and Close: NVForever `ObjectAnims::requests`): (reference, group
    /// code, sequence name, start flag), and the references a script reset
    /// (`Reset3DState`). From the first call on, the game counts a group as playing until
    /// New Vitas says otherwise (`ObjectAnims::driven`).
    pub fn take_anim_requests(&mut self) -> (Vec<(u32, u16, Option<String>, i32)>, Vec<u32>) {
        let GameLayer::Running(g, ..) = self else { return (Vec::new(), Vec::new()) };
        g.anims.driven = true;
        let reqs = std::mem::take(&mut g.anims.requests).into_iter().map(|r| (r.on.0, r.group, r.name, r.start.flag())).collect();
        let resets = std::mem::take(&mut g.anims.resets).into_iter().map(|r| r.0).collect();
        (reqs, resets)
    }

    /// What object `r` plays now (`None`: nothing, or a group played once has ended).
    pub fn set_anim_playing(&mut self, r: u32, group: Option<u16>) {
        if let GameLayer::Running(g, ..) = self {
            g.anims.set_playing(FormId(r), group);
        }
    }

    /// Object `r`'s model has no sequence `name`: not what it shows when drawn again.
    pub fn anim_not_in_model(&mut self, r: u32, name: &str) {
        if let GameLayer::Running(g, ..) = self {
            g.anims.not_in_model(FormId(r), name);
        }
    }

    /// The last group the game asked of object `r` (code, sequence name), until a reset.
    pub fn anim_asked(&self, r: u32) -> Option<(u16, String)> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.anims.asked(FormId(r)).map(|(c, n)| (c, n.to_string()))
    }

    /// Whether the game has door `r` open (GetOpenState); `default` when the game is not
    /// running or does not know it.
    pub fn ref_open(&self, r: u32, default: bool) -> bool {
        let GameLayer::Running(g, ..) = self else { return default };
        g.world.peek(FormId(r)).map_or(default, |s| s.open)
    }

    /// The actors' alpha set by their scripts (`SetActorAlpha`, below 1 only) when it has
    /// changed since `generation` (NVForever counts the changes): the new count and the
    /// (reference, alpha) pairs.
    pub fn script_alpha(&self, generation: u64) -> Option<(u64, Vec<(u32, f32)>)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let looks = &g.script_looks;
        (looks.generation != generation).then(|| (looks.generation, looks.alpha.iter().map(|(r, &a)| (r.0, a)).collect()))
    }

    /// What the face menu the game opened may change: ShowRaceMenu all, ShowBarberMenu
    /// the hair, ShowPlasticSurgeonMenu (the Auto-Doc) the face.
    pub fn race_menu_limit(&self) -> nvv_game::creator::Limit {
        use nvv_game::creator::Limit;
        let GameLayer::Running(g, ..) = self else { return Limit::All };
        match g.race_menu {
            fnv_game::game::RaceMenu::Creator => Limit::All,
            fnv_game::game::RaceMenu::Barber => Limit::Barber,
            fnv_game::game::RaceMenu::Surgeon => Limit::Surgeon,
        }
    }

    /// Whether the game's scripts moved, turned or resized an object in its latest tick
    /// (SetPos, SetAngle, Rotate, SetScale: NVForever's `Game::turned`, kept until the
    /// next tick).
    pub fn objects_placed_by_script(&self) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        !g.turned.is_empty()
    }

    pub fn game_mut(&mut self) -> Option<&mut fnv_game::Game<'static>> {
        match self {
            GameLayer::Running(g, ..) => Some(g),
            _ => None,
        }
    }

    /// New Vitas killed `r` (the player's shot): NVForever's death (its dead flag, OnDeath
    /// blocks, quest stages that wait on it, the dead count).
    pub fn killed(&mut self, r: u32) -> bool {
        match self {
            GameLayer::Running(g, ..) => g.kill(fnv_sim::FormId(r), Some(fnv_sim::FormId::PLAYER_REF)),
            _ => false,
        }
    }

    pub fn ready(&self) -> bool {
        matches!(self, GameLayer::Ready(..))
    }

    /// The game's data once read (the main menu's IMPORT converts an original game's save
    /// over it).
    pub fn state(&self) -> Option<&'static State> {
        STATE.get().copied()
    }

    /// While the main menu is up: the data read is taken in (the game starts) but no game
    /// frame runs.
    pub fn frame_loading_only(&mut self) -> Option<String> {
        match self {
            GameLayer::Loading { .. } => self.frame(false, false),
            _ => None,
        }
    }

    /// Why the game layer is off, when it is.
    pub fn off_why(&self) -> Option<String> {
        matches!(self, GameLayer::Off).then(|| OFF_WHY.lock().map(|w| w.clone()).unwrap_or_default())
    }

    pub fn running(&self) -> bool {
        matches!(self, GameLayer::Running(..))
    }

    /// Tells the game layer where the player is: in interior `interior` or outside, at
    /// `feet` facing `yaw` (radians anticlockwise from east). Entering a cell loads it there
    /// (its scripts, its actors' AI). Returns a line when the player changed cell.
    pub fn sync_player(&mut self, interior: Option<u32>, world: u32, feet: glam::Vec3, yaw: f32) -> (Option<String>, Option<Moved>) {
        let GameLayer::Running(g, sync, _) = self else { return (None, None) };
        // A script moved the player since New Vitas last wrote the place (MoveTo, the
        // opening's start): New Vitas follows it (to an interior, or in the Mojave).
        if let Some(p) = g.world.peek(fnv_sim::FormId::PLAYER_REF) {
            let (now, cell) = (p.pos, p.cell.map(|c| c.0));
            let moved = match sync.written {
                Some((w, wc)) => wc != cell || glam::Vec3::from(w).distance_squared(glam::Vec3::from(now)) > 0.01,
                None => sync.follow,
            };
            if moved && cell.is_some() {
                sync.follow = false;
                let world = cell.and_then(|c| g.world.placed.world_of(fnv_sim::FormId(c)));
                // New Vitas goes there when it has the place cooked (`World::enter`).
                let to = match world {
                    None => Some(Moved { interior: cell, world: nvv_cooked::game_profile::current().main_world(), feet: glam::Vec3::from(now), rot_z: p.rot[2] }),
                    Some(w) => Some(Moved { interior: None, world: w.0, feet: glam::Vec3::from(now), rot_z: p.rot[2] }),
                };
                sync.written = Some((now, cell));
                if let Some(to) = to {
                    return (Some(format!("Game layer: a script moved the player to {:08X} ({:.0}, {:.0}, {:.0})", cell.unwrap_or(0), now[0], now[1], now[2])), Some(to));
                }
            }
        }
        let pos = [feet.x, feet.y, feet.z];
        let cell = match interior {
            Some(c) => Some(fnv_sim::FormId(c)),
            None => g.world.placed.world_cell_at(fnv_sim::FormId(world), pos),
        };
        let id = cell.map(|c| c.0);
        let entered = id != sync.cell;
        sync.cell = id;
        sync.written = Some((pos, id));
        // Placements turn clockwise from north.
        crate::gamequestevents::player_pose(g, pos, std::f32::consts::FRAC_PI_2 - yaw, cell, entered);
        let line = entered.then(|| format!("Game layer: the player entered cell {:08X}", id.unwrap_or(0)));
        (line, None)
    }

    pub fn answer_script_menu(&mut self, menu: u16, button: usize) -> Result<(), String> {
        let Self::Running(g, sync, _) = self else { return Err("game layer is not running".into()) };
        sync.menu_answer = Some(crate::gamequestevents::MenuAnswer::queue(g, menu, button)?);
        Ok(())
    }

    pub fn script_answer_pending(&self) -> bool {
        matches!(self, Self::Running(_, sync, _) if sync.menu_answer.is_some())
    }

    pub fn take_exit_game(&mut self) -> bool {
        self.game_mut().is_some_and(crate::gamequestevents::take_exit_game)
    }

    /// The quests to show: those running, then those completed; each with its name and
    /// the objectives NVForever has shown (in the quest's order).
    pub fn quests(&self) -> Vec<QuestView> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let mut out: Vec<(bool, QuestView)> = Vec::new();
        for (id, st) in &g.quests {
            if !(st.running || st.completed) {
                continue;
            }
            let Some(def) = g.data.quests.get(id) else { continue };
            let Some(name) = def.name.clone().filter(|n| !n.trim().is_empty()) else { continue };
            let order: Vec<i32> = if def.objective_order.is_empty() { def.objectives.keys().copied().collect() } else { def.objective_order.clone() };
            let objectives: Vec<(String, bool)> = order
                .iter()
                .filter_map(|k| {
                    let s = st.objectives.get(k)?;
                    if !s.displayed {
                        return None;
                    }
                    Some((def.objectives.get(k)?.text.clone()?, s.completed))
                })
                .collect();
            // As the game's Pip-Boy: a quest shows once one of its objectives has (most
            // running quests are dialogue and background ones with none).
            if objectives.is_empty() {
                continue;
            }
            out.push((st.completed, QuestView { name, objectives, completed: st.completed }));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.name.cmp(&b.1.name)));
        out.into_iter().map(|(_, q)| q).collect()
    }

    /// Quests running and those of them with an objective shown (for the log).
    pub fn quest_counts(&self) -> (usize, usize) {
        let GameLayer::Running(g, ..) = self else { return (0, 0) };
        let running = g.quests.values().filter(|q| q.running).count();
        (running, self.quests().len())
    }
}

/// The frame's events (`Game::events`, cleared here: nothing else reads them, and they
/// grew for the whole session before) turned into the HUD's notices.
fn notices_from_events(g: &mut fnv_game::Game<'static>, sync: &mut Sync) {
    use fnv_game::trace::EventKind as E;
    use fnv_sim::FormId;
    let quest_name = |g: &fnv_game::Game<'static>, q: FormId| g.data.quests.get(&q).and_then(|d| d.name.clone()).filter(|n| !n.trim().is_empty());
    let item_name = |g: &fnv_game::Game<'static>, i: FormId| g.world.forms.get(i).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty());
    let events = std::mem::take(&mut g.events);
    for e in &events {
        let line = match &e.kind {
            // A quest is announced when its first objective shows (as the game's HUD: the
            // new game starts dozens of background quests at once, 67 announced, 2026-11-28).
            E::QuestStarted { .. } => None,
            E::StageSet { quest, stage, entries } => {
                let name = g.data.quests.get(quest).and_then(|q| q.edid.as_deref()).unwrap_or("unknown");
                crate::info!("Quest script: {name} ({quest}) stage {stage}, entries {entries:?}");
                crate::input::anchor(&format!("{name}:{stage}"));
                None
            }
            E::StageIgnored { quest, stage, reason: "undefined_stage" } => {
                script_issue(sync, &quest.to_string(), format!("undefined stage {stage}"));
                None
            }
            E::ScriptError { unit, error } => {
                script_issue(sync, unit, format!("VM error: {error}"));
                None
            }
            E::Unhandled { name, opcode, unit } | E::Stub { name, opcode, unit, .. } => {
                script_issue(sync, unit, format!("unsupported {name} ({opcode})"));
                None
            }
            E::Skipped { unit, what } => {
                script_issue(sync, unit, format!("skipped: {what}"));
                None
            }
            E::CallFailed { name, unit, error, .. } => {
                script_issue(sync, unit, format!("{name} failed: {error}"));
                None
            }
            E::QuestCompleted { quest } => quest_name(g, *quest).map(|n| format!("Quest completed: {n}")),
            E::QuestFailed { quest } => quest_name(g, *quest).map(|n| format!("Quest failed: {n}")),
            E::ObjectiveDisplayed { quest, index, on: true } => {
                let text = g.data.quests.get(quest).and_then(|d| d.objectives.get(index)).and_then(|o| o.text.clone());
                if let (true, Some(n)) = (sync.announced.insert(quest.0), quest_name(g, *quest)) {
                    sync.notices.push(format!("Quest added: {n}"));
                }
                text.map(|t| format!("> {t}"))
            }
            E::ItemAdded { to, item, count, silent: false } if *to == FormId::PLAYER_REF => item_name(g, *item).map(|n| if *count > 1 { format!("{n} ({count}) added") } else { format!("{n} added") }),
            E::ItemRemoved { from, item, count, silent: false } if *from == FormId::PLAYER_REF => item_name(g, *item).map(|n| if *count > 1 { format!("{n} ({count}) removed") } else { format!("{n} removed") }),
            E::MessageShown { message, text: Some(t), buttons, .. } if buttons.is_empty() && !g.data.messages.get(message).is_some_and(|d| d.message_box) && !t.trim().is_empty() => Some(vita_controls(t)),
            _ => None,
        };
        if let Some(l) = line {
            sync.notices.push(l);
        }
    }
    let xp = g.player.xp;
    if let Some(before) = sync.xp_seen {
        if xp > before + 0.5 {
            sync.notices.push(format!("+{:.0} XP", xp - before));
        }
    }
    sync.xp_seen = Some(xp);
    crime_notices(g, &mut sync.notices);
    // The challenges' steps and completions [NVForever challenges.md §4: the corner message,
    // "<challenge> <progress>/<threshold>", "Challenge completed: <challenge>"].
    for n in g.take_challenge_notices() {
        use fnv_game::challenges::Notice;
        let title = |c: FormId| g.data.challenge_defs.get(&c).map_or_else(|| g.data.name(c), |d| d.title(g));
        let text = match n {
            Notice::Progress { challenge, progress, threshold } => format!("{} {progress}/{threshold}", title(challenge)),
            Notice::Completed { challenge } => format!("Challenge completed: {}", title(challenge)),
        };
        crate::info!("Challenge: {text}");
        sync.notices.push(text);
    }
    sync.reputation.changes(g, |id, axis, delta| {
        let name = &g.data.reputation_names[&id];
        let direction = if delta > 0.0 { "gained" } else { "lost" };
        crate::info!("Reputation: {name} {axis} {delta:+}");
        sync.notices.push(format!("{name}: {axis} {direction}"));
    });
}

fn script_issue(sync: &mut Sync, unit: &str, detail: String) {
    let issues = sync.script_issues.entry(unit.to_string()).or_default();
    if issues.len() < 8 && !issues.contains(&detail) {
        crate::warn!("Quest/script {unit}: {detail}");
        issues.insert(detail);
    }
}

fn crime_notices(g: &mut fnv_game::Game, notices: &mut Vec<String>) {
    use fnv_game::crime::Note;
    for note in g.crimes.take_notes() {
        match note {
            Note::Karma { change, now, why } if change != 0.0 => {
                crate::info!("Karma: {change:+} for {why}, now {now}");
                let major = change.abs() >= g.crime_settings().killing_evil.abs();
                let (setting, fallback) = match (change > 0.0, major) {
                    (true, true) => ("skarmamajorgained", "You gained Karma"),
                    (true, false) => ("skarmaminorgained", "You gained Karma"),
                    (false, true) => ("skarmamajorlost", "You lost Karma"),
                    (false, false) => ("skarmaminorlost", "You lost Karma"),
                };
                let text = match g.world.forms.settings.get(setting) {
                    Some(fnv_sim::settings::Setting::Str(text)) if !text.trim().is_empty() => text.as_str(),
                    _ => fallback,
                };
                notices.push(text.to_string());
            }
            Note::Karma { .. } | Note::Infamy { .. } => {}
            Note::Crime { kind, victim, seen_by, hostile } => {
                crate::info!("Crime: {} against {victim:?}, witnesses {seen_by:?}, hostile {hostile:?}", kind.name());
            }
            Note::Warned { actor, level } => {
                let name = g.data.name(actor);
                crate::info!("Crime: {name} warned the player about trespassing ({level})");
                notices.push(format!("{name} warns you to leave"));
            }
            note => crate::info!("Crime: {note:?}"),
        }
    }
}

impl GameLayer {
    /// The notices gathered since the last call.
    pub fn take_notices(&mut self) -> Vec<String> {
        match self {
            GameLayer::Running(_, sync, _) => std::mem::take(&mut sync.notices),
            _ => Vec::new(),
        }
    }

    pub fn take_achievement_notices(&mut self) -> Vec<crate::gameachievements::UnlockNotice> {
        match self {
            GameLayer::Running(_, sync, _) => std::mem::take(&mut sync.achievement_notices),
            _ => Vec::new(),
        }
    }

    /// The perks and traits the player has, with their ranks, in the order taken (the
    /// traits picked at Doc Mitchell's among them: `nvv_game::pipboy::perk_rows`).
    pub fn perks(&self) -> Vec<String> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let p = &g.player;
        // The order taken, then any the order does not hold (a script's AddPerk, an old save).
        let ids = p.perk_order.iter().filter(|id| p.perks.contains_key(id)).chain(p.perks.keys().filter(|id| !p.perk_order.contains(id)));
        let mut seen = std::collections::BTreeSet::new();
        let entries: Vec<nvv_game::pipboy::PerkEntry> = ids
            .filter(|id| seen.insert(**id))
            .filter_map(|id| {
                let d = g.perk_def(*id)?;
                Some(nvv_game::pipboy::PerkEntry { name: d.name.clone(), rank: p.perks.get(id).copied().unwrap_or(1), ranks: d.ranks, hidden: d.hidden })
            })
            .collect();
        nvv_game::pipboy::perk_rows(&entries)
    }

    /// The notes the player has (holotapes and paper): name and text.
    pub fn notes(&self) -> Vec<(String, String)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.player
            .notes
            .iter()
            .filter_map(|id| {
                let d = g.data.notes.get(id)?;
                Some((d.name.clone().unwrap_or_else(|| g.data.name(*id)), d.text.clone().map(|t| g.expand_codes(&t)).unwrap_or_default()))
            })
            .collect()
    }
}

/// The game's text with its control codes (`&sUActnMenumode;`, `&-sUActnForward;`…, the
/// keys the original's settings name: "press" and the key, or the key alone with `-`)
/// written as the Vita's controls in New Vitas [design: the original draws the PC key
/// or the pad's button there]. Runs of the four movement codes read as the left stick, and
/// the PC text's "The mouse" as the right stick. Unknown codes are left as written.
pub fn vita_controls(text: &str) -> String {
    if !text.contains("UActn") {
        return text.to_string();
    }
    let key = |name: &str| -> Option<&'static str> {
        Some(match name {
            "forward" | "back" | "sldleft" | "sldright" | "slideleft" | "slideright" => "the left stick",
            "activate" => "X",
            "grab" => "a finger held on the screen",
            "attack" => "R",
            "aim" | "block" => "L",
            "jump" => "TRIANGLE",
            "readyweapon" | "ready" => "SQUARE (hold)",
            "reload" => "SQUARE",
            "sneak" | "crouch" => "DOWN",
            "menumode" | "pipboy" => "CIRCLE",
            // The rear touch pad: drawn as the touch pad button (`TOUCH)`, nvv-render ui.rs).
            "vats" => "TOUCH)",
            "togglepov" | "pov" => "SELECT",
            "run" | "togglerun" | "alwaysrun" => "the left stick pushed all the way",
            "wait" | "rest" => "START",
            "quickkeys" | "hotkeys" => "the D-pad",
            _ => return None,
        })
    };
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut last_stick = false;
    while let Some(at) = rest.find('&') {
        let tail = &rest[at + 1..];
        let Some(end) = tail.find(';') else { break };
        let code = &tail[..end];
        let dash = code.starts_with('-');
        let name = code.trim_start_matches('-').to_ascii_lowercase();
        let Some(action) = name.strip_prefix("suactn").and_then(key) else {
            out.push_str(&rest[..at + 1]);
            rest = tail;
            last_stick = false;
            continue;
        };
        out.push_str(&rest[..at]);
        let stick = action == "the left stick";
        // The four movement keys in a row are one stick.
        if !(stick && last_stick && rest[..at].is_empty()) {
            if !dash && action.contains("pushed all the way") {
                out.push_str("push the left stick all the way");
            } else {
                if !dash && !stick && !action.starts_with("the ") {
                    out.push_str("press ");
                } else if !dash && action.starts_with("the ") {
                    out.push_str("use ");
                }
                out.push_str(action);
            }
        }
        last_stick = stick;
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out.replace("The mouse turns you", "The right stick turns you")
}
