//! Phase 10: terminals run by NVForever (`fnv_game::terminal`). X on a terminal in reach
//! opens it when NVForever says it opens (unlocked, hacked before, or the player holds its
//! password note): its welcome text, the menu items its conditions list, what choosing one
//! does (its result text, its result script, the note it shows, its sub menu). A locked one
//! says how hard it is (the hacking game is not on the Vita yet).

use crate::gamelayer::GameLayer;
use fnv_game::terminal::{self, Opening};
use fnv_sim::FormId;

/// A terminal being used: the reference, the menus opened (bases, the top one last), the
/// last result, the note shown, the item picked.
pub struct TermSession {
    pub reference: u32,
    pub name: String,
    pub stack: Vec<FormId>,
    pub result: String,
    pub note: Option<(String, String)>,
    pub sel: usize,
    /// The hacking game while the terminal is locked (`fnv_game::hacking`), and how long
    /// it has shown "granted" before the menu comes up.
    pub hack: Option<HackSession>,
}

/// One game of hacking: NVForever's puzzle (its rules: the dump, the words, likeness,
/// bracket pairs, attempts), the character under the cursor.
pub struct HackSession {
    pub puzzle: fnv_game::hacking::Puzzle,
    pub cursor: usize,
    pub granted_for: Option<f32>,
    rng: Xor,
}

/// What a pick in the hacking game did.
pub enum HackPick {
    /// The password: the terminal opens (the XP it gave).
    Granted(f64),
    /// The last attempt failed: locked for good.
    LockedOut,
    /// Anything else (a wrong word, a dud removed, the attempts back).
    Other,
}

/// A small generator for the puzzle (xorshift).
struct Xor(u64);

impl rand_core::RngCore for Xor {
    fn next_u32(&mut self) -> u32 {
        self.next_u64() as u32
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn fill_bytes(&mut self, dst: &mut [u8]) {
        for c in dst.chunks_mut(8) {
            let v = self.next_u64().to_le_bytes();
            c.copy_from_slice(&v[..c.len()]);
        }
    }
}

/// The game's own word list (`menusalloutdict.txt`, cooked to `ui/falloutdict.txt`),
/// read once.
fn dictionary() -> Option<&'static fnv_game::hacking::Dictionary> {
    static DICT: std::sync::OnceLock<Option<fnv_game::hacking::Dictionary>> = std::sync::OnceLock::new();
    DICT.get_or_init(|| {
        let t = std::fs::read_to_string(std::path::Path::new(crate::config::cooked_dir()).join("ui").join("falloutdict.txt")).ok()?;
        let d = fnv_game::hacking::Dictionary::parse(&t);
        crate::info!("Hacking: {} words in the game's list", d.len());
        (!d.is_empty()).then_some(d)
    })
    .as_ref()
}

/// What the terminal screen shows now.
pub struct TermView {
    pub title: String,
    pub text: String,
    /// (item index, label).
    pub items: Vec<(usize, String)>,
}

impl GameLayer {
    /// The player uses terminal `r`: a session when it opens, else why not.
    /// The player activates placed reference `r` by hand (an activator: its script's
    /// OnActivate runs, the Vit-o-matic opens the S.P.E.C.I.A.L. menu). A line for the log.
    pub fn activate_ref(&mut self, r: u32) -> Result<String, String> {
        let GameLayer::Running(g, ..) = self else { return Err("the game is not running".into()) };
        crate::gamecrime::activate(g, FormId(r)).map(|v| v.to_string())
    }

    /// A disabled trigger reports no leave. If its cell unloads, only the player leaves it.
    pub fn trigger_leaves(&self, trigger: u32, actor: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let trigger = FormId(trigger);
        g.present(trigger) && (actor == FormId::PLAYER_REF.0 || g.cell_of(trigger).is_some_and(|cell| g.loaded_cells.contains(&cell)))
    }

    /// Sends Enter (0), OnTrigger (1), or Leave (2) for an actor touching this volume.
    /// `first`: the first OnTrigger run of this trigger this frame (the others count no
    /// time, `Game::trigger_again`).
    pub fn trigger_event_by(&mut self, t: u32, code: u8, actor: u32, first: bool) -> bool {
        use fnv_game::game::event;
        let GameLayer::Running(g, ..) = self else { return false };
        let (t, p) = (FormId(t), FormId(actor));
        let ev = match code {
            0 => event::ON_TRIGGER_ENTER,
            1 => {
                if first {
                    g.trigger_frame(t);
                } else {
                    g.trigger_again(t);
                }
                event::ON_TRIGGER
            }
            _ => event::ON_TRIGGER_LEAVE,
        };
        g.ref_event(t, ev, Some(fnv_script::vm::Value::Ref(p.0)), Some(p))
    }

    /// The image space modifiers NVForever's scripts have on screen: (IMAD, seconds since
    /// applied).
    /// The player's death as the data has it: the death camera's shot `PlayerDeathDefault`
    /// (CAMS: the world's time multiplier, how long it plays, its image space modifier) and
    /// `fPlayerDeathReloadTime` [documented: GECK wiki, default 5; NVForever
    /// player-death-recovery.md]. FalloutNV.esm: ×0.5 for 2.5 s, VATScamNoDOF.
    pub fn death_shot(&self) -> DeathShot {
        let mut d = DeathShot::default();
        let GameLayer::Running(g, ..) = self else { return d };
        if let Some(s) = g.data.camera_shots.iter().find(|(id, _)| g.data.edid_of.get(id).is_some_and(|e| e.eq_ignore_ascii_case("PlayerDeathDefault"))).map(|(_, s)| s) {
            if s.time_global > 0.0 {
                d.time = s.time_global;
            }
            if s.max_time > 0.0 {
                d.seconds = s.max_time;
            }
            d.imod = s.imod.map(|m| m.0);
        }
        if let Some(r) = g.world.setting_f32("fPlayerDeathReloadTime").filter(|r| r.is_finite() && *r >= 0.0) {
            d.reload = r;
        }
        d
    }

    /// Plays image space modifier `id` (ApplyImageSpaceModifier's way).
    pub fn apply_imod(&mut self, id: u32) {
        if let GameLayer::Running(g, ..) = self {
            if g.data.image_modifiers.contains_key(&FormId(id)) {
                g.apply_image_modifier(FormId(id));
            }
        }
    }

    /// An explosion's image space modifier for an eye within its IS radius: played from its
    /// start, a second one restarting it; one that is not animatable is left out (it would
    /// stay until removed) [NVForever explosion-effects.md §5].
    pub fn explosion_imod(&mut self, id: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let m = FormId(id);
        if !g.data.image_modifiers.get(&m).is_some_and(|d| d.animatable) {
            return false;
        }
        g.image_modifiers.retain(|a| a.modifier != m);
        g.apply_image_modifier(m);
        true
    }

    pub fn active_imods(&self) -> Vec<(u32, f32)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.image_modifiers.iter().map(|m| (m.modifier.0, m.elapsed as f32)).collect()
    }

    /// The editor ID of the package a script gave the player (AddScriptPackage), if any:
    /// the opening keeps the player in Doc Mitchell's bed with `VCG01PlayerSection0`
    /// (lying, VCG01 stage 0) and `VCG01PlayerSection1` ("player tries to get up", stage 5).
    pub fn player_script_package(&self) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let p = g.extra.get(&FormId::PLAYER_REF)?.script_package?;
        g.data.edid_of.get(&p).cloned()
    }

    /// Tells the game the player sits on furniture `r` by entry point `marker`, or got up
    /// (`None`): GetSitting, IsCurrentFurnitureRef (the opening's couch:
    /// VCG01DocMitchellCouchTriggerSCRIPT starts the psych test once the player is on it).
    pub fn set_player_furniture(&mut self, seat: Option<(u32, u8)>) {
        self.set_player_furniture_state(seat, 3);
    }

    /// Whether actor `r` is a woman now (`u32::MAX`: the player), as GetIsSex sees it.
    pub fn actor_female(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.actor_female(if r == u32::MAX { FormId::PLAYER_REF } else { FormId(r) })
    }

    /// As [`Self::set_player_furniture`], with GetSitting's value: [`GETTING_ON`], 3 on it,
    /// [`GETTING_OFF`] (NVForever furniture.md §3).
    pub fn set_player_furniture_state(&mut self, seat: Option<(u32, u8)>, state: u8) {
        let GameLayer::Running(g, ..) = self else { return };
        g.set_furniture_use(FormId::PLAYER_REF, seat.map(|(r, m)| fnv_game::game::FurnitureUse { reference: FormId(r), marker_id: m, state }));
    }

    /// A locked door or container the player uses (NVForever's lockpicking rules,
    /// `fnv_game::lockpick`): Ok(Some((level 0-100, pins))) to pick it, Ok(None) when it
    /// is not locked (a key the player carries opened it), Err(why) refused (the skill,
    /// no bobby pins, only its key, broken).
    pub fn lock_opening(&mut self, r: u32) -> Result<Option<(u8, i32)>, String> {
        use fnv_game::lockpick::{self as lp, Opening as O, Refusal};
        let GameLayer::Running(g, ..) = self else { return Ok(None) };
        let skill = lp::skill(g);
        match lp::opening(g, FormId(r), skill) {
            O::Pick { level, pins, .. } => Ok(Some((level.required_skill().unwrap_or(100.0) as u8, pins))),
            O::NotLocked => Ok(None),
            O::Refused(Refusal::RequiresKey) => Err("Requires a key".into()),
            O::Refused(Refusal::Broken) => Err("The lock is broken".into()),
            O::Refused(Refusal::Skill { needed }) => Err(format!("Lockpick {needed:.0} needed ({skill:.0})")),
            O::Refused(Refusal::NoPins) => Err("No bobby pins".into()),
        }
    }

    /// A bobby pin broke in a lock: one fewer in the game's inventory.
    pub fn lock_pin_broke(&mut self) {
        if let GameLayer::Running(g, ..) = self {
            fnv_game::lockpick::pin_broke(g);
        }
    }

    /// The lock of `r` (level 0-100) was picked: unlocked for good and its XP given.
    pub fn lock_opened(&mut self, r: u32, level: fnv_game::lockpick::Level, picked: bool) {
        if let GameLayer::Running(g, ..) = self {
            crate::gamecrime::lock_opened(g, FormId(r), level, picked);
        }
    }

    /// The game's clock (the global GameHour as it is now; the game layer does not move it
    /// by itself: the engine does).
    pub fn game_hour(&self) -> Option<f32> {
        let GameLayer::Running(g, ..) = self else { return None };
        let id = g.world.forms.global_by_edid(fnv_sim::clock::GAME_HOUR)?.0;
        g.world.global(id).ok()
    }

    /// Moves the game's clock to `hour` (New Vitas's day passing), not as a script would.
    pub fn set_game_hour(&mut self, hour: f32) {
        let GameLayer::Running(g, ..) = self else { return };
        if let Some((id, _)) = g.world.forms.global_by_edid(fnv_sim::clock::GAME_HOUR) {
            let _ = g.world.set_global(id, hour);
        }
    }

    /// Whether a script has reference `r` destroyed (SetDestroyed): it cannot be used (Doc
    /// Mitchell's front door from VCG01 stage 0 until his farewell).
    pub fn ref_destroyed(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.extra.get(&FormId(r)).is_some_and(|e| e.destroyed)
    }

    /// Where the game has the player: cell and feet.
    pub fn player_place(&self) -> Option<(Option<u32>, [f32; 3])> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.peek(FormId::PLAYER_REF).map(|p| (p.cell.map(|c| c.0), p.pos))
    }

    /// Whether the player carries item `item` in the game (the Pip-Boy: taken off at the
    /// opening's start, given back by Doc Mitchell).
    pub fn player_has(&self, item: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return true };
        g.world.peek(FormId::PLAYER_REF).and_then(|p| p.inventory.as_ref()).is_some_and(|inv| inv.iter().any(|(i, n)| i.0 == item && n > 0))
    }

    /// The player's heading in the game (its z rotation, clockwise from north).
    pub fn player_rot_z(&self) -> Option<f32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.peek(FormId::PLAYER_REF).map(|p| p.rot[2])
    }

    /// The texture a script swapped onto reference `r` (SwapTexture), the last one, as a
    /// game path (`textures\...dds`).
    pub fn swapped_texture(&self, r: u32) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.texture_swaps.by_ref.get(&FormId(r)).and_then(|l| l.last()).map(|(_, t)| t.clone())
    }

    /// The reference a script has actor `r` look at (Look), if any.
    pub fn script_look(&self, r: u32) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.script_look(FormId(r)).map(|l| l.target.0)
    }

    /// Whether an actor other than the player is on furniture `r` (Doc Mitchell in his
    /// chair): not offered to sit on.
    pub fn seat_taken(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.furniture_used_by_other(FormId::PLAYER_REF, FormId(r))
    }

    /// The weather scripts asked for (SetWeather, ForceWeather) and whether one called
    /// ReleaseWeatherOverride, taken.
    pub fn take_weather(&mut self) -> (Option<nvv_game::weather::Request>, bool) {
        let GameLayer::Running(g, ..) = self else { return (None, false) };
        let req = g.take_weather_request().map(|r| nvv_game::weather::Request { weather: r.weather.0, instant: r.instant, hold: r.hold });
        (req, g.take_weather_release())
    }

    /// The weather the sky shows, told to the game (IsRaining, GetIsCurrentWeather).
    pub fn report_weather(&mut self, weather: u32) {
        if let GameLayer::Running(g, ..) = self {
            g.set_shown_weather(fnv_sim::FormId(weather), false);
        }
    }

    /// A global's value now (a weather list's gate, `VNight`), when the game runs.
    pub fn global_value(&self, id: u32) -> Option<f32> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.global(fnv_sim::FormId(id)).ok()
    }

    /// The music types scripts asked for (PlayMusic), taken.
    pub fn take_music(&mut self) -> Vec<u32> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        std::mem::take(&mut g.music_requests).into_iter().map(|m| m.0).collect()
    }

    /// The films the game's scripts asked for (PlayBink): their paths under `Data`, taken.
    pub fn take_films(&mut self) -> Vec<String> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        std::mem::take(&mut g.ui.films).into_iter().map(|f| f.path).collect()
    }

    /// Scripts' TriggerScreenSplatter calls since the last look (count, duration, size,
    /// opacity), and how many ClearScreenSplatter calls there have been in all.
    pub fn take_splatter(&mut self) -> (Vec<(u32, Option<f32>, f32, f32)>, u32) {
        let GameLayer::Running(g, ..) = self else { return (Vec::new(), 0) };
        let t = std::mem::take(&mut g.ui.splatter.triggers).into_iter().map(|t| (t.count, t.duration, t.size, t.opacity)).collect();
        (t, g.ui.splatter.clears as u32)
    }

    /// What sizes the player (@VA05): race, female, SetPCYoung, the reference's scale
    /// (SetScale: FO3's baby is 0.4).
    pub fn player_size_parts(&self) -> Option<(u32, bool, bool, f32)> {
        let GameLayer::Running(g, ..) = self else { return None };
        let p = FormId::PLAYER_REF;
        let race = g.actor_race(p)?.0;
        let scale = g.world.peek(p).and_then(|s| s.scale).unwrap_or(1.0);
        Some((race, g.actor_female(p), g.pc_young(), scale))
    }

    /// The control groups the game's scripts have turned off (DisablePlayerControls):
    /// movement, Pip-Boy, fighting, point of view, looking, rollover text (using things),
    /// sneaking. The opening keeps the player in bed while Doc Mitchell talks.
    pub fn controls_off(&self) -> [bool; 7] {
        let GameLayer::Running(g, ..) = self else { return [false; 7] };
        g.player.controls_disabled
    }

    /// The player now holds reference `r` (a loose object grabbed) or nothing: the
    /// released one's OnRelease and the grabbed one's OnGrab blocks run (the opening's
    /// brahmin skull moves the CGTutorial quest on with them). Returns which ran.
    pub fn set_player_grab(&mut self, r: Option<u32>) -> (bool, bool) {
        let GameLayer::Running(g, ..) = self else { return (false, false) };
        g.set_player_grab(r.map(FormId))
    }

    /// Where NVForever has reference `r` now: its position and angles.
    pub fn ref_pose(&self, r: u32) -> Option<([f32; 3], [f32; 3])> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.peek(FormId(r)).map(|s| (s.pos, s.rot))
    }

    /// Reference `r` came to rest at `pos`, turned by `rot` (a loose object moved by the
    /// player): NVForever keeps it there, in its saves too.
    pub fn set_ref_pose(&mut self, r: u32, pos: [f32; 3], rot: [f32; 3]) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        match g.world.get(FormId(r)) {
            Ok(s) => {
                s.pos = pos;
                s.rot = rot;
                true
            }
            Err(_) => false,
        }
    }

    /// The Sleep / Wait menu opens or closes in NVForever's game: while it is open the
    /// scripts run their `MenuMode 1012` blocks (a bed's script sees the player sleeping
    /// there and casts Well Rested when the game goes on, wait-menu.md §8).
    pub fn wait_menu(&mut self, open: bool) {
        let GameLayer::Running(g, ..) = self else { return };
        let code = fnv_game::game::menus::SLEEP_WAIT;
        if open {
            g.open_menu(code);
        } else if g.menu == Some(code) {
            g.close_menu();
        }
    }

    /// Accepted hours start passing (`sleep`: in a bed) or stop: IsPCSleeping and
    /// IsTimePassing answer from it.
    pub fn rest_begin(&mut self, sleep: bool, hours: u32) {
        if let GameLayer::Running(g, ..) = self {
            g.rest.begin(sleep, hours);
        }
    }

    pub fn rest_end(&mut self) {
        if let GameLayer::Running(g, ..) = self {
            g.rest.end();
        }
    }

    /// What scripts asked of the Sleep / Wait menu (ShowSleepWaitMenu, SetPCSleepHours,
    /// WakeUpPC), taken.
    pub fn take_rest_requests(&mut self) -> Vec<fnv_game::rest::RestRequest> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.rest.take_requests()
    }

    /// The game's calendar: year, month (from 0), day, hour, days passed.
    pub fn calendar(&self) -> Option<[f32; 5]> {
        let GameLayer::Running(g, ..) = self else { return None };
        let c = g.world.calendar().ok()?;
        Some([c.year, c.month, c.day, c.hour, c.days_passed])
    }

    /// One hour of a wait or a sleep passes (wait-menu.md §7, as NVForever's engine): the
    /// calendar moves on an hour (GameHour, GameDaysPassed, the date) and every actor the
    /// periodic choice covers picks its package for the new hour. Returns the calendar.
    pub fn pass_hour(&mut self) -> Option<[f32; 5]> {
        let GameLayer::Running(g, ..) = self else { return None };
        let c = g.world.advance_hours(1.0).ok()?;
        g.choose_packages_now();
        Some([c.year, c.month, c.day, c.hour, c.days_passed])
    }

    /// The first of `actors` hostile to the player (the menu's "enemies are nearby"
    /// refusal, `fnv_game::rest::hostile_to_player`): its name.
    pub fn hostile_among(&mut self, actors: &[u32]) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let a = actors.iter().copied().map(FormId).find(|&a| fnv_game::rest::hostile_to_player(g, a))?;
        Some(g.data.name(a))
    }

    /// Who owns bed `bed`, when it is not the player's to sleep in.
    pub fn bed_owner(&mut self, bed: u32) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let o = fnv_game::rest::bed_owned_by_another(g, FormId(bed))?;
        Some(g.data.name(o))
    }

    /// Whether reference `r` is in the world as NVForever has it: `Some(false)` taken,
    /// deleted or disabled, `None` when NVForever does not know it yet (its cell not
    /// loaded there: the caller's cooked default stands; entering the school the game had
    /// not read its cell yet and 66 objects went missing for a second, 2026-11-29).
    pub fn ref_shown(&self, r: u32) -> Option<bool> {
        let GameLayer::Running(g, ..) = self else { return None };
        let id = FormId(r);
        if g.world.peek(id).is_some_and(|s| s.deleted()) {
            return Some(false);
        }
        g.world.is_enabled(id).ok()
    }

    /// Whether NVForever has placed reference `r` in the world (not disabled).
    pub fn ref_enabled(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return true };
        g.present(FormId(r))
    }

    pub fn term_open(&mut self, r: u32, name: &str) -> Result<TermSession, String> {
        let GameLayer::Running(g, ..) = self else { return Err("the game layer is not running".into()) };
        let reference = FormId(r);
        let base = g.world.get(reference).map(|s| s.base).map_err(|e| e.to_string())?;
        let sci = terminal::science(g);
        match terminal::opening(g, reference, base, sci) {
            Some(Opening::Menu) => Ok(TermSession { reference: r, name: name.to_string(), stack: vec![base], result: String::new(), note: None, sel: 0, hack: None }),
            Some(Opening::Hack { difficulty, words }) => {
                let dict = dictionary().ok_or_else(|| "Locked: no word list (ui/falloutdict.txt)".to_string())?;
                let mut rng = Xor((crate::now_us() as u64 ^ 0x9E37_79B9_7F4A_7C15) | 1);
                let mut puzzle = fnv_game::hacking::Puzzle::new(dict, difficulty, words, &mut rng).ok_or_else(|| format!("Locked ({}): no words to make the puzzle", difficulty.name()))?;
                puzzle.rules = fnv_game::hacking::HackRules::from_tweaks(&g.tweaks);
                let cursor = puzzle.words.first().map_or(0, |w| w.start);
                crate::info!("Terminal: hacking {} ({} words of {} letters)", difficulty.name(), puzzle.words.len(), puzzle.password().len());
                Ok(TermSession { reference: r, name: name.to_string(), stack: vec![base], result: String::new(), note: None, sel: 0, hack: Some(HackSession { puzzle, cursor, granted_for: None, rng }) })
            }
            Some(Opening::Refused(why)) => Err(format!("Locked: {why:?}")),
            Some(Opening::LockedOut) => Err("Locked out".to_string()),
            None => Err("not a terminal".to_string()),
        }
    }

    /// The hacking game's pick at the cursor ([`fnv_game::hacking::Puzzle::choose`]); a
    /// win or a lock-out goes to the game ([`terminal::hacked`]: the XP, or locked for
    /// good).
    pub fn term_hack_pick(&mut self, s: &mut TermSession) -> HackPick {
        let GameLayer::Running(g, ..) = self else { return HackPick::Other };
        let Some(h) = s.hack.as_mut() else { return HackPick::Other };
        let picked = h.puzzle.text(h.puzzle.target(h.cursor));
        let out = h.puzzle.choose(h.cursor, &mut h.rng);
        crate::info!("Terminal: hacking picked \"{picked}\": {out:?}");
        match out {
            fnv_game::hacking::Outcome::Granted => {
                h.granted_for = Some(0.0);
                HackPick::Granted(terminal::hacked(g, FormId(s.reference), true))
            }
            fnv_game::hacking::Outcome::LockedOut => {
                terminal::hacked(g, FormId(s.reference), false);
                HackPick::LockedOut
            }
            _ => HackPick::Other,
        }
    }

    /// The screen of the session's menu on top.
    pub fn term_view(&mut self, s: &TermSession) -> TermView {
        let GameLayer::Running(g, ..) = self else { return TermView { title: String::new(), text: String::new(), items: Vec::new() } };
        let Some(&base) = s.stack.last() else { return TermView { title: String::new(), text: String::new(), items: Vec::new() } };
        let def = g.data.terminals.get(&base);
        let title = def.and_then(|d| d.name.clone()).unwrap_or_else(|| s.name.clone());
        let text = def.map(|d| g.expand_codes(&d.welcome)).unwrap_or_default();
        let shown = terminal::items(g, FormId(s.reference), base);
        let items = shown.into_iter().filter_map(|i| terminal::item(g, base, i).map(|it| (i, g.expand_codes(&it.text)))).collect();
        TermView { title, text, items }
    }

    /// The player chooses item `i` of the menu on top: its result text, its note, its sub
    /// menu; ForceTerminalBack goes back a level. Returns false when the terminal closed.
    pub fn term_choose(&mut self, s: &mut TermSession, i: usize) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        let Some(&base) = s.stack.last() else { return false };
        let Some(c) = terminal::choose(g, FormId(s.reference), base, i) else { return true };
        s.result = g.expand_codes(&c.result);
        if let Some(n) = c.note {
            let d = g.data.notes.get(&n);
            s.note = Some((d.and_then(|d| d.name.clone()).unwrap_or_default(), d.and_then(|d| d.text.clone()).map(|t| g.expand_codes(&t)).unwrap_or_default()));
        }
        if let Some(sub) = c.submenu {
            s.stack.push(sub);
            s.sel = 0;
        }
        if c.back {
            s.stack.pop();
            s.sel = 0;
        }
        !s.stack.is_empty()
    }
}

/// GetSitting while getting on furniture (NVForever `fnv_actor::furniture::state`).
pub const GETTING_ON: u8 = 2;
/// GetSitting while getting off furniture.
pub const GETTING_OFF: u8 = 4;

/// The player's death camera's numbers ([`GameLayer::death_shot`]).
#[derive(Clone, Copy, Debug)]
pub struct DeathShot {
    /// The world's time multiplier while the shot plays.
    pub time: f32,
    /// How long the shot plays, real seconds.
    pub seconds: f32,
    /// Its image space modifier.
    pub imod: Option<u32>,
    /// Real seconds from the death to the reload of the last save.
    pub reload: f32,
}

impl Default for DeathShot {
    fn default() -> Self {
        DeathShot { time: 0.5, seconds: 2.5, imod: None, reload: 5.0 }
    }
}
