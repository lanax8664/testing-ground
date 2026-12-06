//! nvv-hostility: which cooked actors attack the player at the start of a new game, and with
//! what weapon. NVForever's game layer is started headless (`fnv_game::Game::new_game`) and
//! asked, for every actor in `actors/actors.txt`, `Game::hostility_reason(actor, player)`
//! (Aggression against the faction relation, the factions' enemy flags, …; NVForever
//! awareness.rs) and `Game::weapon_equipped`.
//!
//! Usage: nvv-hostility <Data dir> <ESM schema dir> <cooked dir> <plugin>...
//! Writes `actors/hostile.txt`: `<REF> <weapon FormID|-> <why>` for each hostile actor; and
//! `actors/xp.txt`: the player's experience and health rules and what each kill is worth:
//! - `health <max at level 1> <per level>`: `Game::max_health(player)` at the start, and
//!   `fAVDHealthLevelMult`
//! - `level <n> <total XP>` for 2 up to the level cap (`experience::xp_for_level`)
//! - `<REF> <XP>`: `Game::kill_xp` (the target's level picks the reward class)
//! - `special <S> <P> <E> <C> <I> <A> <L>` and `skill <name> <value>`: the player's at the
//!   start (`functions::actor::actor_value`)

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_sim::FormId;
use serde_json::Value;
use std::time::Instant;

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 4 {
        eprintln!("usage: nvv-hostility <Data dir> <ESM schema dir> <cooked dir> <plugin>...");
        std::process::exit(2);
    }
    let t = Instant::now();
    let data = std::path::PathBuf::from(&args[0]);
    let schema_dir = std::path::PathBuf::from(&args[1]);
    let out_dir = std::path::PathBuf::from(&args[2]);
    let names: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();
    let plugins: Vec<Plugin> = names.iter().map(|n| Plugin::open(data.join(n)).expect("plugin")).collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    let tp = schema_dir.join("..").join("script").join("functions.json");
    let fjson: Value = serde_json::from_str(&std::fs::read_to_string(&tp).expect("functions.json")).expect("functions.json");
    let table = fnv_script::FunctionTable::load_for_schema(&tp, &schema_dir).expect("function table");
    let forms = fnv_sim::FormStore::build(&lo, &schema);
    let refs = fnv_sim::RefTable::build(&lo, &schema);
    let gd = fnv_game::GameData::build(&lo, &schema, table, &fjson, &refs);
    let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig { seed: 1, player_level: 1, ..Default::default() });
    let mut g = fnv_game::Game::new(&gd, world, fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, ..Default::default() });
    g.new_game();
    println!("game started in {:.1} s", t.elapsed().as_secs_f32());

    let actors = std::fs::read_to_string(out_dir.join("actors").join("actors.txt")).expect("actors.txt");
    let (mut text, mut n, mut armed) = (String::new(), 0, 0);
    let mut why_count: std::collections::BTreeMap<String, usize> = Default::default();
    for l in actors.lines() {
        let Some(r) = l.split_whitespace().next().and_then(|r| u32::from_str_radix(r, 16).ok()) else { continue };
        let Some(why) = g.hostility_reason(FormId(r), FormId::PLAYER_REF) else { continue };
        let weapon = g.weapon_equipped(FormId(r));
        let kind = format!("{why:?}").split([' ', '{']).next().unwrap_or("?").to_string();
        *why_count.entry(kind.clone()).or_default() += 1;
        n += 1;
        if weapon.is_some() {
            armed += 1;
        }
        text += &format!("{r:08X} {} {kind}\n", weapon.map_or("-".to_string(), |w| format!("{:08X}", w.0)));
    }
    std::fs::write(out_dir.join("actors").join("hostile.txt"), &text).expect("hostile.txt");

    // Experience.
    let combat = fnv_combat::CombatForms::build(&lo, &schema);
    let per_level = combat.setting("fAVDHealthLevelMult").unwrap_or(5.0);
    let max_health = g.max_health(FormId::PLAYER_REF);
    let cap = fnv_game::experience::max_level(&g);
    let mut xp = format!("health {max_health:.0} {per_level:.1}\n");
    for n in 2..=cap {
        xp += &format!("level {n} {:.0}\n", fnv_game::experience::xp_for_level(&g, n));
    }
    use fnv_game::actor_values as av;
    let value = |g: &mut fnv_game::Game, code: u16| g.base_actor_value(FormId::PLAYER_REF, code).unwrap_or(0.0);
    let special: Vec<String> = (av::STRENGTH..=av::LUCK).map(|c| format!("{:.0}", value(&mut g, c))).collect();
    xp += &format!("special {}\n", special.join(" "));
    let skills = [
        ("Barter", av::BARTER), ("Energy_Weapons", av::ENERGY_WEAPONS), ("Explosives", av::EXPLOSIVES), ("Guns", av::GUNS), ("Lockpick", av::LOCKPICK), ("Medicine", av::MEDICINE),
        ("Melee_Weapons", av::MELEE_WEAPONS), ("Repair", av::REPAIR), ("Science", av::SCIENCE), ("Sneak", av::SNEAK), ("Speech", av::SPEECH), ("Survival", av::SURVIVAL), ("Unarmed", av::UNARMED),
    ];
    for (name, code) in skills {
        xp += &format!("skill {name} {:.0}\n", value(&mut g, code));
    }
    let mut worth = 0usize;
    for l in actors.lines() {
        let Some(r) = l.split_whitespace().next().and_then(|r| u32::from_str_radix(r, 16).ok()) else { continue };
        let v = g.kill_xp(FormId(r));
        if v > 0.0 {
            worth += 1;
            xp += &format!("{r:08X} {v:.0}\n");
        }
    }
    std::fs::write(out_dir.join("actors").join("xp.txt"), &xp).expect("xp.txt");
    println!("experience: player health {max_health:.0} (+{per_level} a level), level cap {cap}, level 2 at {:.0} XP; {worth} actors worth XP", fnv_game::experience::xp_for_level(&g, 2));
    println!("{n} hostile to the player ({armed} with a weapon equipped): {why_count:?}, in {:.1} s", t.elapsed().as_secs_f32());
}
