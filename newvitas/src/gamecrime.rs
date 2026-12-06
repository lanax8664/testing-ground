//! Player actions that carry NVForever's ownership and reputation consequences.

use fnv_game::game::ActMode;
use fnv_game::trace::EventKind;
use fnv_game::Game;
use fnv_sim::FormId;
use std::collections::BTreeMap;

pub fn activate(g: &mut Game, target: FormId) -> Result<serde_json::Value, String> {
    let first_event = g.events.len();
    let result = g.activate(FormId::PLAYER_REF, target, ActMode::Hand)?;
    // A scripted OnActivate can delegate to the default action. Its trace still gives
    // the pickup outcome, unlike the outer activation's "script" result.
    let taken = g.events.iter().skip(first_event).find_map(|event| match &event.kind {
        EventKind::Activated { reference, by: FormId::PLAYER_REF, outcome: Some(outcome) }
            if *reference == target && outcome["result"] == "picked_up" => {
                let item = outcome["item"].as_str()?.parse::<FormId>().ok()?;
                let count = i32::try_from(outcome["count"].as_i64()?).ok()?;
                Some((item, count))
            }
        _ => None,
    });
    if let Some((item, count)) = taken {
        g.player_stole(Some(target), None, item, count);
    }
    Ok(result)
}

pub fn loot_move(g: &mut Game, from: FormId, to: FormId, item: FormId, count: i32) -> i32 {
    let moved = g.world.remove_item(from, item, count.max(0)).unwrap_or(0);
    if moved <= 0 {
        return 0;
    }
    if g.world.add_item(to, item, moved).is_err() {
        let _ = g.world.add_item(from, item, moved);
        return 0;
    }
    // Corpse inventories do not inherit the cell's ownership. Pickpocketing has its own hook.
    if to == FormId::PLAYER_REF && !g.world.placed.get(from).is_some_and(|p| matches!(&p.sig, b"ACHR" | b"ACRE")) {
        g.player_stole(None, Some(from), item, moved);
    }
    moved
}

pub fn lock_opened(g: &mut Game, reference: FormId, level: fnv_game::lockpick::Level, picked: bool) {
    if !g.world.lock_of(reference).is_some_and(|lock| lock.locked) {
        return;
    }
    fnv_game::lockpick::opened(g, reference, level, picked);
    if g.world.lock_of(reference).is_some_and(|lock| !lock.locked) {
        g.player_opened_lock(reference);
    }
}

#[derive(Default)]
pub struct Reputation(BTreeMap<FormId, [f64; 2]>);

impl Reputation {
    pub fn new(g: &Game) -> Self {
        Self(g.data.reputation_names.keys().map(|&id| (id, fnv_game::functions::reputation_real(g, id))).collect())
    }

    pub fn changes(&mut self, g: &Game, mut changed: impl FnMut(FormId, &'static str, f64)) {
        for (&id, before) in &mut self.0 {
            let now = fnv_game::functions::reputation_real(g, id);
            for (axis, name) in ["infamy", "fame"].into_iter().enumerate() {
                let delta = now[axis] - before[axis];
                if delta.abs() > 1e-9 {
                    changed(id, name, delta);
                }
            }
            *before = now;
        }
    }
}
