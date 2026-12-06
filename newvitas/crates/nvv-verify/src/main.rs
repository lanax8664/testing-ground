//! `nvv-verify <cooked dir> [<saves dir>]`: reads what the Vita reads with this build's
//! types, strictly (no defaults filled in), and says what is stale: a field NVForever
//! added after the data was cooked once left the Vita's whole fight without rules
//! (2026-12-02). `copy-to-card.ps1` runs it first and stops on a failure.
//!
//! Checks: `combat/rules.json` (rules, tuning), each `combat/*.jsonl` by its type,
//! `actors/creature_attacks.txt` (present and read), `game.snap` (read whole), and each
//! save's `nvf.json` (NVForever's game) under the saves folder when given.

use fnv_combat::data::{AmmoEffect, AmmoStats, ArmorStats, BodyPartData, DebrisModel, ExplosionStats, ProjectileStats, WeaponStats};
use fnv_combat::tuning::{CombatTuning, Rules};
use serde::de::DeserializeOwned;
use std::path::Path;

type State = (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData);

fn jsonl<T: DeserializeOwned>(path: &Path, required: bool, bad: &mut Vec<String>) {
    let Ok(text) = std::fs::read_to_string(path) else {
        if required {
            bad.push(format!("{}: missing", path.display()));
        }
        return;
    };
    let (mut n, mut first) = (0, None);
    for l in text.lines() {
        let Some((id, json)) = l.split_once(' ') else { continue };
        if let Err(e) = serde_json::from_str::<T>(json) {
            n += 1;
            first.get_or_insert(format!("{id}: {e}"));
        }
    }
    if n > 0 {
        bad.push(format!("{}: {n} lines this build cannot read (first {})", path.display(), first.unwrap_or_default()));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cooked) = args.first().map(Path::new) else {
        eprintln!("usage: nvv-verify <cooked dir> [<saves dir>]");
        std::process::exit(2);
    };
    let mut bad = Vec::new();
    let combat = cooked.join("combat");
    match std::fs::read_to_string(combat.join("rules.json")).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).map_err(|e| e.to_string())) {
        Ok(v) => {
            if let Err(e) = serde_json::from_value::<Rules>(v["rules"].clone()) {
                bad.push(format!("combat/rules.json rules: {e} (re-cook: --only weapons)"));
            }
            if let Err(e) = serde_json::from_value::<CombatTuning>(v["tuning"].clone()) {
                bad.push(format!("combat/rules.json tuning: {e} (re-cook: --only weapons)"));
            }
        }
        Err(e) => bad.push(format!("combat/rules.json: {e}")),
    }
    jsonl::<WeaponStats>(&combat.join("weapons.jsonl"), true, &mut bad);
    jsonl::<ArmorStats>(&combat.join("armor.jsonl"), true, &mut bad);
    jsonl::<AmmoStats>(&combat.join("ammo.jsonl"), true, &mut bad);
    jsonl::<AmmoEffect>(&combat.join("ammo_effects.jsonl"), false, &mut bad);
    jsonl::<ProjectileStats>(&combat.join("projectiles.jsonl"), true, &mut bad);
    jsonl::<ExplosionStats>(&combat.join("explosions.jsonl"), true, &mut bad);
    jsonl::<Vec<fnv_sim::FormId>>(&combat.join("form_lists.jsonl"), false, &mut bad);
    jsonl::<BodyPartData>(&combat.join("body_parts.jsonl"), true, &mut bad);
    jsonl::<Vec<DebrisModel>>(&combat.join("debris.jsonl"), false, &mut bad);
    let attacks = nvv_game::creature_attacks::Catalogue::load(cooked);
    if attacks.rigs.is_empty() {
        bad.push("actors/creature_attacks.txt: missing or empty (re-cook: --only creatureattacks, then texpak)".into());
    }
    let snap = cooked.join("game.snap");
    match std::fs::File::open(&snap) {
        Ok(f) => {
            if let Err(e) = fnv_snap::from_reader::<State>(std::io::BufReader::new(f)) {
                bad.push(format!("game.snap: {e} (re-cook: --only gamesnap)"));
            }
        }
        Err(e) => bad.push(format!("game.snap: {e}")),
    }
    let mut saves = 0;
    if let Some(dir) = args.get(1).map(Path::new) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let p = e.path().join("nvf.json");
            let Ok(b) = std::fs::read(&p) else { continue };
            saves += 1;
            if let Err(e) = serde_json::from_slice::<fnv_game::game::GameSnapshot>(&b) {
                bad.push(format!("{}: this build cannot read it: {e}", p.display()));
            }
        }
    }
    if bad.is_empty() {
        println!("nvv-verify: OK ({} creature rigs, {saves} saves)", attacks.rigs.len());
    } else {
        for b in &bad {
            println!("STALE {b}");
        }
        std::process::exit(1);
    }
}
