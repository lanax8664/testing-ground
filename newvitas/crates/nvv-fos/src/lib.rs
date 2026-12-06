//! An original game's save (`.fos`, the player's own, from the PC) as a New Vitas save slot:
//! on the PC (`nvv-fosimport`) and on the Vita (the main menu's IMPORT, the `.fos` files put
//! in `ux0:data/newvitas/import/`).
//!
//! NVForever's clean-room converter (`fnv_game::fos_convert`) turns the `.fos` (and its
//! `.nvse` co-save beside it, when there is one) into its game (quests, globals, inventories,
//! the world's references, the player's actor values, the NPCs' outfits) over the same data the
//! Vita reads (`cooked/game.snap`); New Vitas's own part (`save.txt`: the place, the view, the
//! level, the skills, the weapons carried, the map markers found) is then read off that game.
//! The `.fos` is only read.

use fnv_game::actor_values as av;
use fnv_save::{PluginEntry, SaveKind};
use fnv_sim::FormId;
use nvv_cooked::interiors::Place;
use std::path::{Path, PathBuf};

/// NVForever's game data as `nvv-gamesnap` writes it (`cooked/game.snap`).
pub type State = (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData);

/// The load order New Vitas cooks and the Vita's game runs (`nvv-cooker`'s LOAD_ORDER).
pub const LOAD_ORDER: [&str; 10] = [
    "FalloutNV.esm",
    "DeadMoney.esm",
    "HonestHearts.esm",
    "OldWorldBlues.esm",
    "LonesomeRoad.esm",
    "GunRunnersArsenal.esm",
    "ClassicPack.esm",
    "MercenaryPack.esm",
    "TribalPack.esm",
    "CaravanPack.esm",
];
/// WastelandNV, the Mojave's worldspace.
const WASTELAND_NV: u32 = 0x000D_A726;
const CAPS: FormId = FormId(0x0000_000F);
const STIMPAK: FormId = FormId(0x0001_5169);
const BOBBY_PINS: FormId = FormId(0x0000_000A);
/// The skills in New Vitas's order (`actors/xp.txt`, nvv-hostility).
const SKILLS: [u16; 13] = [
    av::BARTER,
    av::ENERGY_WEAPONS,
    av::EXPLOSIVES,
    av::GUNS,
    av::LOCKPICK,
    av::MEDICINE,
    av::MELEE_WEAPONS,
    av::REPAIR,
    av::SCIENCE,
    av::SNEAK,
    av::SPEECH,
    av::SURVIVAL,
    av::UNARMED,
];

/// What the save was, read off its header (cheap: for a list before importing).
pub struct Header {
    pub name: String,
    pub level: u32,
    pub location: String,
    pub play_time: String,
}

/// Reads only what a list shows of a `.fos`.
pub fn header(bytes: &[u8]) -> Result<Header, String> {
    let fos = fnv_save::fos::Fos::parse(bytes).map_err(|e| format!("not a save New Vitas can read ({})", e.0))?;
    Ok(Header { name: fos.header.player_name.clone(), level: fos.header.level as u32, location: fos.header.location.clone(), play_time: fos.header.play_time.clone() })
}

/// The slot written, and what the import did, a line each (for the log or the console).
pub struct Imported {
    pub dir: PathBuf,
    pub lines: Vec<String>,
}

/// Converts the `.fos` in `bytes` (with its `.nvse` co-save's bytes, if any) into a manual
/// save slot under `out` (`slot`, or the next free number). `cooked` is the cooked folder
/// (the weapons' magazines); `plugin_size` gives a plugin's size for the report (0: unknown).
pub fn import(bytes: &[u8], cosave: Option<&[u8]>, state: &State, cooked: &Path, out: &Path, slot: Option<u32>, plugin_size: &dyn Fn(&str) -> u64) -> Result<Imported, String> {
    let mut lines = Vec::new();
    let fos = fnv_save::fos::Fos::parse(bytes).map_err(|e| format!("not a save New Vitas can read ({})", e.0))?;
    lines.push(format!("save: {} (level {}, {}, played {})", fos.header.player_name, fos.header.level, fos.header.location, fos.header.play_time));

    // Only the base game and its add-ons: a save made with mods holds forms the Vita has not.
    let known: Vec<String> = LOAD_ORDER.iter().map(|s| s.to_ascii_lowercase()).collect();
    let extra: Vec<&String> = fos.plugins.iter().filter(|p| !known.contains(&p.to_ascii_lowercase())).collect();
    if !extra.is_empty() {
        lines.push(format!("warning: the save was made with plugins New Vitas does not have; what they added is left out: {extra:?}"));
    }
    let cosave = match cosave.map(fnv_save::nvse::NvseCosave::parse) {
        Some(Ok(c)) => Some(c),
        Some(Err(e)) => {
            lines.push(format!("warning: the .nvse co-save did not read ({e:?}); left out"));
            None
        }
        None => None,
    };

    let plugins: Vec<PluginEntry> = LOAD_ORDER.iter().map(|n| PluginEntry { name: n.to_string(), size: plugin_size(n) }).collect();
    let opts = fnv_game::fos_convert::ConvertOptions { kind: SaveKind::Manual, plugins, include_thumbnail: false, cosave_present: cosave.is_some() };
    let converted = fnv_game::fos_convert::convert_fos_with_cosave(&fos, cosave.as_ref(), &state.2, &state.0, &state.1, &opts).map_err(|e| format!("conversion: {e}"))?;
    let r = &converted.report;
    let total = |m: &std::collections::BTreeMap<String, usize>| m.values().sum::<usize>();
    lines.push(format!("converted: {} parts, {} left out, {} warnings", total(&r.converted), total(&r.skipped), r.warnings.len()));
    let mut left: Vec<(&String, &usize)> = r.skipped.iter().collect();
    left.sort_by(|a, b| b.1.cmp(a.1));
    for (what, n) in left.iter().take(8) {
        lines.push(format!("  left out: {n} {what}"));
    }
    for w in r.warnings.iter().take(10) {
        lines.push(format!("  warning: {w}"));
    }
    let snapshot = converted.body.game;
    snapshot.check().map_err(|e| format!("the converted game does not hold together: {e}"))?;

    // The game as the Vita will restore it, to read New Vitas's part off it.
    let world = fnv_sim::World::restore(&state.0, &state.1, &snapshot.sim).map_err(|e| format!("world: {e:?}"))?;
    let cfg = fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, ..Default::default() };
    let mut g = fnv_game::Game::restore(&state.2, world, cfg, &snapshot).map_err(|e| format!("game: {e}"))?;

    let player = g.world.peek(FormId::PLAYER_REF).cloned().ok_or("the save has no player")?;
    let feet = glam::Vec3::from(player.pos);
    let place = match player.cell {
        Some(c) => match state.1.world_of(c) {
            Some(w) => Place::Exterior(w.0),
            None => Place::Interior(c.0),
        },
        None => return Err("the player's cell is not known".into()),
    };
    // Where the player is in the Mojave's open air, or the door out of this interior.
    let outside = match place {
        Place::Exterior(_) => feet,
        Place::Interior(cell) => state
            .1
            .refs
            .values()
            .filter(|r| r.cell == Some(FormId(cell)))
            .filter_map(|r| r.teleport.as_ref())
            .find(|t| state.1.refs.get(&t.door).and_then(|d| d.cell).and_then(|c| state.1.world_of(c)) == Some(FormId(WASTELAND_NV)))
            .map_or(feet, |t| glam::Vec3::from(t.pos)),
    };
    let yaw = std::f32::consts::FRAC_PI_2 - player.rot[2];
    let hour = g.world.forms.global_by_edid(fnv_sim::clock::GAME_HOUR).and_then(|id| g.world.global(id.0).ok()).unwrap_or(12.0);
    let (health, _) = g.health_of(FormId::PLAYER_REF);
    let standing = fnv_game::experience::standing(&g);
    let skills: Vec<u32> = SKILLS.iter().map(|&c| g.base_actor_value(FormId::PLAYER_REF, c).unwrap_or(0.0).max(0.0) as u32).collect();
    let count = |g: &mut fnv_game::Game, item: FormId| g.world.item_count(FormId::PLAYER_REF, item).unwrap_or(0).max(0) as u32;
    let (caps, stimpaks) = (count(&mut g, CAPS), count(&mut g, STIMPAK));
    // The weapons carried, and the one in hand (its magazine is filled on the Vita).
    let inv = player.inventory.clone().unwrap_or_default();
    let is_weapon = |id: FormId| state.0.item(id).is_some_and(|i| i.kind == fnv_sim::forms::ItemKind::Weapon);
    let mut carried: Vec<u32> = inv.free_iter().map(|(id, _)| id).chain(inv.equipped()).filter(|&id| is_weapon(id)).map(|id| id.0).collect();
    carried.sort_unstable();
    carried.dedup();
    let held = inv.equipped().into_iter().find(|&id| is_weapon(id)).map(|id| id.0);
    // Each gun's magazine full from the rounds carried (the .fos keeps no magazine New
    // Vitas reads; the Vita counts a magazine's rounds out of the inventory's).
    let mut rounds_of = |w: u32| -> (u32, u32) {
        let Some(def) = nvv_game::weapon::WeaponDef::load_id(cooked, w) else { return (0, 0) };
        if def.melee.is_some() || def.clip == 0 {
            return (0, 0);
        }
        let rounds = def.ammo_ids.iter().map(|&a| count(&mut g, FormId(a))).find(|&n| n > 0).unwrap_or(0);
        (rounds.min(def.clip), rounds)
    };
    let mags: Vec<(u32, u32)> = carried.iter().map(|&w| (w, rounds_of(w).0)).collect();
    let (held_mag, held_rounds) = held.map_or((0, 0), &mut rounds_of);
    let loaded = mags.iter().filter(|m| m.1 > 0).count();
    lines.push(format!("ammunition: {loaded} of {} weapons loaded; in hand {held_mag} in the magazine, {} more", carried.len(), held_rounds - held_mag));
    // The map markers found, by their rounded place (`Pipboy::set_found`).
    let remap = fnv_save::PluginRemap::new(&fos.plugins.iter().map(|n| PluginEntry { name: n.clone(), size: 0 }).collect::<Vec<_>>(), &LOAD_ORDER.iter().map(|n| PluginEntry { name: n.to_string(), size: 0 }).collect::<Vec<_>>());
    let mut found: Vec<(i32, i32)> = fos
        .map_markers()
        .into_iter()
        .flatten()
        .filter(|m| m.flags & 0x01 != 0)
        .filter_map(|m| remap.map(m.form))
        .filter_map(|id| state.1.refs.get(&FormId(id)))
        .map(|r| (r.pos[0].round() as i32, r.pos[1].round() as i32))
        .collect();
    found.sort_unstable();
    found.dedup();
    let pins = count(&mut g, BOBBY_PINS);

    let sv = nvv_game::save::SaveGame {
        place,
        pos: feet,
        yaw,
        pitch: 0.0,
        outside,
        hour,
        health: health as f32,
        mag: held_mag,
        reserve: held_rounds - held_mag,
        kills: 0,
        found: found.clone(),
        items: Some((stimpaks, caps)),
        xp: Some((standing.xp.max(0.0) as u32, standing.level.max(1) as u32)),
        radio: None,
        active_quest: None,
        weapons: held.map(|h| (h, mags.clone())),
        pins: Some(pins),
        skills: Some((0, skills)),
        hotkeys: [None; 8],
        ammo: Vec::new(),
        taken: Vec::new(),
        actors: Vec::new(),
    };
    let json = serde_json::to_vec(&snapshot).map_err(|e| format!("json: {e}"))?;
    let number = slot.unwrap_or_else(|| nvv_game::saves::next_number(out));
    let meta = nvv_game::saves::Meta {
        kind: nvv_game::saves::Kind::Manual(number),
        name: if fos.header.player_name.trim().is_empty() { "Courier".into() } else { fos.header.player_name.clone() },
        level: standing.level.max(1) as u32,
        place: fos.header.location.clone(),
        hour,
        played: fos.header.play_seconds().unwrap_or(0.0) as f32,
        written: nvv_game::saves::now_secs(),
    };
    let text = sv.to_text();
    let dir = nvv_game::saves::write(out, &meta, &[("save.txt", text.as_bytes()), ("nvf.json", &json)]).map_err(|e| format!("{}: {e}", out.display()))?;
    let place_text = match place {
        Place::Exterior(w) => format!("worldspace {w:08X}"),
        Place::Interior(c) => format!("interior {c:08X}"),
    };
    lines.push(format!(
        "written: {} ({}), {place_text} at ({:.0}, {:.0}, {:.0}), {:02}:{:02}, level {}, {:.0} health, {caps} caps, {stimpaks} Stimpaks, {} weapons, {} places found, {:.0} KiB of NVForever's game",
        dir.display(),
        meta.kind.label(),
        feet.x,
        feet.y,
        feet.z,
        hour as u32,
        (hour.fract() * 60.0) as u32,
        meta.level,
        health,
        carried.len(),
        found.len(),
        json.len() as f32 / 1024.0
    ));
    Ok(Imported { dir, lines })
}
