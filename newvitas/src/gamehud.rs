//! What the HUD reads from NVForever's game: the active quest's targets for the compass
//! (each where it is, or the door towards it in another place) and the sneak word (from the
//! actors' detection and awareness of the player) [NVForever docs/spec-notes/hud.md §9, §11].

use crate::gamelayer::GameLayer;
use fnv_game::quest_targets::{DoorGraph, Place as QuestPlace};
use fnv_sim::FormId;

impl GameLayer {
    /// The active quest's marked targets, as world positions in the player's place
    /// (`interior`, else the Mojave): a target here where it is, one elsewhere at the first
    /// door of the shortest way to it. The active quest is the Pip-Boy's (the first running
    /// one with an objective shown, by name); `doors` keeps the door graph between calls.
    pub fn quest_marks(&mut self, interior: Option<u32>, world: u32, active: Option<&str>, doors: &mut Option<DoorGraph>) -> Vec<[f32; 3]> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        let mut running: Vec<(String, FormId)> = g
            .quests
            .iter()
            .filter(|(_, st)| st.running && !st.completed && st.objectives.values().any(|o| o.displayed))
            .filter_map(|(id, _)| Some((g.data.quests.get(id)?.name.clone()?, *id)))
            .filter(|(n, _)| !n.trim().is_empty())
            .collect();
        running.sort();
        // The one the player made active while it runs, else the first.
        let Some(&(_, quest)) = active.and_then(|a| running.iter().find(|(n, _)| n == a)).or_else(|| running.first()) else { return Vec::new() };
        let checks = g.check_quest_targets(quest);
        let here = match interior {
            Some(c) => QuestPlace::Interior(FormId(c)),
            None => QuestPlace::World(FormId(world)),
        };
        let refs = g.world.placed;
        let graph = doors.get_or_insert_with(|| DoorGraph::build(refs));
        let mut out = Vec::new();
        for c in checks.iter().filter(|c| c.shown) {
            let at = match g.world.peek(c.target) {
                Some(s) => s.cell.map(|cell| (cell, s.pos)),
                None => refs.get(c.target).and_then(|p| Some((p.cell?, p.pos))),
            };
            let Some((cell, pos)) = at else { continue };
            let there = QuestPlace::of_cell(refs, cell);
            if there == here {
                out.push(pos);
                continue;
            }
            if let Some(door) = graph.first_door(&g.world, here, there, c.ignores_locks) {
                if let Some(p) = g.world.peek(door).map(|s| s.pos).or_else(|| refs.get(door).map(|d| d.pos)) {
                    out.push(p);
                }
            }
        }
        out
    }

    /// The sneak word: Danger when an actor fights the player, Caution when one is alert to
    /// (or searching for) the player, Detected when one has the player in its detected band,
    /// else Hidden; companions count for none [NVForever hud.md §9].
    pub fn sneak_word(&self) -> nvv_game::hud::SneakWord {
        use fnv_game::awareness::State;
        use nvv_game::hud::SneakWord;
        let GameLayer::Running(g, ..) = self else { return SneakWord::Hidden };
        let me = FormId::PLAYER_REF;
        let companion = |d: FormId| g.is_teammate(d) || g.with_player(d);
        let mut word = SneakWord::Hidden;
        for (&who, w) in &g.awareness.actors {
            if !w.targets.contains_key(&me) || companion(who) {
                continue;
            }
            match w.state {
                State::Combat => return SneakWord::Danger,
                State::Alert | State::Lost => word = SneakWord::Caution,
                _ => {}
            }
        }
        if word == SneakWord::Hidden && !g.detection.detected_by(me, |d| !companion(d)).is_empty() {
            word = SneakWord::Detected;
        }
        word
    }

    /// Whether world reference `r` is owned by someone other than the player (taking/opening
    /// it would be a crime).
    pub fn is_owned_by_other(&self, r: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.owned_by_other(FormId(r)).is_some()
    }

    /// Locked level (`0..=100`, or `255` Requires Key) when `r` has an active lock.
    pub fn lock_prompt(&self, r: u32) -> Option<u8> {
        let GameLayer::Running(g, ..) = self else { return None };
        g.world.lock_of(FormId(r)).filter(|l| l.locked).map(|l| l.level)
    }
}
