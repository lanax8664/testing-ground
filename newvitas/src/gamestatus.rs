//! The Pip-Boy's STATS Status page from NVForever's game [NVForever docs/spec-notes/
//! pipboy.md, Status]: each body part's condition (CND), the radiation (RAD), the effects
//! taking hold of the player (EFF), and the items its hints use.

use crate::gamelayer::GameLayer;
use fnv_game::data::{MagicEffectDef, ARCHETYPE_VALUE_MODIFIER};
use fnv_game::functions as gf;
use fnv_game::item_text::{changes_text, Change};
use fnv_sim::FormId;
use nvv_game::pipboy::StatusPage;

/// Head, torso, left arm, right arm, left leg, right leg (actor values 25–30) [NVForever
/// pipboy.md: "actor values 25–30, current over permanent"].
const LIMBS: [u16; 6] = [25, 26, 27, 28, 29, 30];
/// The hints' items: Stimpak, Doctor's Bag, RadAway, Rad-X [NVForever pipboy.md: "else the
/// Editor IDs `Stimpak`, `NVDoctorBag`, `RadAway`, `RadX`"].
const HINT_ITEMS: [&str; 4] = ["Stimpak", "NVDoctorBag", "RadAway", "RadX"];
/// The player's rads (actor value 54) and Rad Resistance (20).
const RADS: u16 = 54;
const RAD_RESIST: u16 = 20;

impl GameLayer {
    /// The Status page's figures, or None without NVForever's game.
    pub fn status_page(&mut self) -> Option<StatusPage> {
        let GameLayer::Running(g, ..) = self else { return None };
        let me = FormId::PLAYER_REF;
        // What the page shows (base, permanent and temporary modifiers, less damage) and
        // the permanent value (base and permanent modifier).
        let mut value = |code: u16| -> Option<(f64, f64)> {
            let [b, m, d] = gf::actor_value_parts(g, me, code).ok()?;
            let t = gf::actor_value_temporary(g, me, code);
            Some((b + m + t - d, b + m))
        };
        let mut s = StatusPage::default();
        for (i, &code) in LIMBS.iter().enumerate() {
            if let Some((v, max)) = value(code).filter(|v| v.1 > 0.0) {
                s.limbs[i] = (v / max).clamp(0.0, 1.0) as f32;
            }
        }
        s.rad_resist = value(RAD_RESIST).map_or(0.0, |v| v.0 as f32);
        s.rads = value(RADS).map_or(0.0, |v| v.0.max(0.0) as f32);
        let forms = g.world.forms;
        let name_of = |id: FormId| forms.get(id).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty());
        let inv = g.world.peek(me).and_then(|p| p.inventory.as_ref());
        for (k, edid) in HINT_ITEMS.iter().enumerate() {
            let id = forms.by_edid(edid);
            s.items[k] = id.map(|i| i.0);
            s.counts[k] = id.and_then(|i| inv.map(|v| v.count(i))).unwrap_or(0);
            s.names[k] = id.and_then(name_of).unwrap_or_else(|| ["Stimpak", "Doctor's Bag", "RadAway", "Rad-X"][k].to_string());
        }
        s.hardcore = g.hardcore();
        // Hardcore's needs and the stages reached; the radiation's stage.
        let stage_name = |g: &fnv_game::Game, code: u16, what: &str| -> String {
            let Some(held) = g.player.need_stages.get(&code) else { return String::new() };
            let Some(list) = g.data.need_stages.get(&code) else { return String::new() };
            let mut sorted: Vec<&fnv_game::data::NeedStage> = list.iter().collect();
            sorted.sort_by_key(|s| s.threshold);
            let words = ["Minor", "Advanced", "Critical", "Deadly", "Fatal"];
            sorted.iter().position(|s| s.stage == *held).map_or(String::new(), |k| format!("{} {what}", words.get(k).copied().unwrap_or("Fatal")))
        };
        let codes = [fnv_game::aid::DEHYDRATION, fnv_game::aid::HUNGER, fnv_game::aid::SLEEP_DEPRIVATION];
        for (k, code) in codes.into_iter().enumerate() {
            s.needs[k] = gf::actor_value(g, me, code).unwrap_or(0.0).max(0.0) as f32;
        }
        let g: &fnv_game::Game = g;
        for (k, (code, what)) in codes.into_iter().zip(["Dehydration", "Hunger", "Sleep Deprivation"]).enumerate() {
            s.need_stages[k] = stage_name(g, code, what);
        }
        s.rad_stage = stage_name(g, fnv_game::aid::RAD_LEVEL, "Radiation Poisoning");
        // EFF: the worn apparel's enchantments taking hold now, one line each, named by the
        // enchantment, else the item; their Value Modifier effects at the amounts the game
        // applied (inactive and dispelled ones are not listed).
        let modifier = |effect: FormId| g.magic_effect_def(effect).filter(|m| m.archetype == ARCHETYPE_VALUE_MODIFIER);
        let mut worn: Vec<((FormId, FormId), Vec<Change>)> = Vec::new();
        for e in g.effects.iter().filter(|e| e.target == me && !e.inactive) {
            let (Some(item), Some(c)) = (e.worn, e.change) else { continue };
            let Some(m) = modifier(e.effect) else { continue };
            let ch = Change { value: g.av_short_name(c.code), amount: c.amount.abs(), detrimental: m.has(MagicEffectDef::DETRIMENTAL) };
            match worn.iter_mut().find(|(k, _)| *k == (item, e.source)) {
                Some((_, v)) => v.push(ch),
                None => worn.push(((item, e.source), vec![ch])),
            }
        }
        for ((item, ench), changes) in worn {
            if let Some(name) = name_of(ench).or_else(|| name_of(item)) {
                s.effects.push((name, changes_text(&changes)));
            }
        }
        // Then the aid items taking hold (ALCH sources): their value changes, then the
        // effects shown by name (Psycho's "Damage +25%").
        let mut seen: Vec<FormId> = Vec::new();
        for e in g.effects.iter().filter(|e| e.target == me && !e.inactive && e.worn.is_none()) {
            if seen.contains(&e.source) || g.data.sig(e.source) != Some(*b"ALCH") {
                continue;
            }
            seen.push(e.source);
            let mut changes: Vec<Change> = Vec::new();
            let mut named: Vec<String> = Vec::new();
            for x in g.effects.iter().filter(|x| x.target == me && x.source == e.source && !x.inactive) {
                let Some(m) = g.magic_effect_def(x.effect) else { continue };
                if let Some(c) = x.change.filter(|c| c.kind == fnv_game::aid::ChangeKind::PerSecond && !c.suspended && !x.permanent) {
                    let left = (x.duration - x.elapsed).max(0.0).ceil();
                    named.push(format!("{} {:+.0}/s ({left:.0}s)", g.av_short_name(c.code), c.amount));
                    continue;
                }
                if m.archetype == ARCHETYPE_VALUE_MODIFIER {
                    let listed = g.data.effect_items.get(&e.source).and_then(|l| l.get(x.index));
                    let Some(code) = x.change.map(|c| c.code).or_else(|| listed.and_then(|l| l.actor_value).or(m.actor_value)) else { continue };
                    let amount = x.change.map_or(f64::from(x.magnitude), |c| c.amount.abs());
                    changes.push(Change { value: g.av_short_name(code), amount, detrimental: m.has(MagicEffectDef::DETRIMENTAL) });
                } else if m.shows_name() {
                    if let Some(n) = name_of(x.effect).filter(|n| !named.contains(n)) {
                        named.push(n);
                    }
                }
            }
            let mut text = changes_text(&changes);
            for n in named {
                if !text.is_empty() {
                    text += ", ";
                }
                text += &n;
            }
            if !text.is_empty() {
                s.effects.push((name_of(e.source).unwrap_or_else(|| g.data.name(e.source)), text));
            }
        }
        Some(s)
    }

    /// The HUD's need words (H20, FOD, SLP in Hardcore; RAD; LMB), each by the stage the
    /// game holds for it, or by the crippled limbs [NVForever hud.md §13].
    pub fn hud_needs(&mut self) -> [Option<nvv_game::hud::NeedLook>; 5] {
        use nvv_game::hud::NeedLook;
        let GameLayer::Running(g, ..) = self else { return [None; 5] };
        let me = FormId::PLAYER_REF;
        let look = |g: &fnv_game::Game, code: u16| -> Option<NeedLook> {
            let held = g.player.need_stages.get(&code)?;
            let mut list: Vec<u32> = g.data.need_stages.get(&code)?.iter().map(|s| s.threshold).collect();
            list.sort_unstable();
            let t = g.data.need_stages.get(&code)?.iter().find(|s| s.stage == *held)?.threshold;
            let k = list.iter().position(|x| *x == t)?;
            Some(NeedLook::of_stage(k, list.len()))
        };
        let hardcore = g.hardcore();
        let mut out = [None; 5];
        if hardcore {
            for (k, code) in [fnv_game::aid::DEHYDRATION, fnv_game::aid::HUNGER, fnv_game::aid::SLEEP_DEPRIVATION].into_iter().enumerate() {
                out[k] = look(g, code);
            }
        }
        out[3] = look(g, fnv_game::aid::RAD_LEVEL);
        let crippled = LIMBS.iter().filter(|&&c| gf::actor_value(g, me, c).is_ok_and(|v| v <= 0.0)).count();
        out[4] = NeedLook::of_limbs(crippled);
        out
    }

    /// Whether Hardcore mode is on.
    pub fn hardcore(&self) -> bool {
        matches!(self, GameLayer::Running(g, ..) if g.hardcore())
    }

    /// Hardcore mode on or off (SetHardcore: its needs; off clears them).
    pub fn set_hardcore(&mut self, on: bool) {
        if let GameLayer::Running(g, ..) = self {
            g.set_hardcore(on);
        }
    }

    /// The difficulty (0 Very Easy … 4 Very Hard); the line the game gives.
    pub fn set_difficulty(&mut self, level: u8) -> Option<String> {
        let GameLayer::Running(g, ..) = self else { return None };
        let d = fnv_game::difficulty::LEVELS[level.min(4) as usize];
        Some(g.set_difficulty(d))
    }
}

impl crate::gamelayer::GameLayer {
    /// The radiation the player takes now (NVForever's rule, `fnv_game::radiation`): the
    /// place's level (the Geiger counter's band), the level after Rad Resistance (the HUD
    /// meter's number) and the rads a second taken; none outside a running game.
    pub fn radiation_now(&self) -> Option<(f64, f64, f64)> {
        let crate::gamelayer::GameLayer::Running(g, ..) = self else { return None };
        let e = g.radiation();
        Some((e.level, e.resisted, e.rate))
    }

    /// The water the player swims or wades in, by its WATR editor ID (`water/water.txt`),
    /// for its rads [NVForever radiation.md §3]; none out of the water.
    pub fn set_player_water(&mut self, water: Option<(&str, bool)>) {
        let crate::gamelayer::GameLayer::Running(g, ..) = self else { return };
        let contact = water.and_then(|(edid, swimming)| {
            let id = g.data.by_edid(edid)?;
            Some(fnv_game::radiation::WaterContact { water: id, swimming })
        });
        g.set_player_water(contact);
    }
}

impl crate::gamelayer::GameLayer {
    /// A record's FormID by its editor ID, in a running game.
    pub fn form_by_edid(&self, edid: &str) -> Option<u32> {
        let crate::gamelayer::GameLayer::Running(g, ..) = self else { return None };
        g.data.by_edid(edid).map(|f| f.0)
    }
}

impl crate::gamelayer::GameLayer {
    /// How fast the world runs for Turbo [NVForever magic-archetypes.md §2]: 0.5 while the
    /// player's Turbo actor value is above 0 (the player keeps full speed), else 1.
    pub fn turbo_scale(&mut self) -> f32 {
        let crate::gamelayer::GameLayer::Running(g, ..) = self else { return 1.0 };
        g.turbo_time_scale() as f32
    }
}

impl crate::gamelayer::GameLayer {
    /// An explosion went off at `at`: the radiation zone it leaves, if any (a mini nuke's;
    /// EXPL radiation level, radius and dissipation) [NVForever radiation.md: the zones
    /// add to the rads the player takes while inside, fading away]. A line for the log.
    pub fn explosion_radiation(&mut self, explosion: u32, at: [f32; 3]) -> Option<String> {
        let crate::gamelayer::GameLayer::Running(g, ..) = self else { return None };
        let z = g.add_explosion_radiation_zone(fnv_sim::FormId(explosion), at)?;
        Some(format!("Radiation: the blast leaves a zone of {:.0} rads/s, {:.0} units across", z.level_now(), z.radius * 2.0))
    }
}
