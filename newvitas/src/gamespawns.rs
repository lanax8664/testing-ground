//! Actors the game creates while it runs (`PlaceAtMe` of an NPC or a creature: the Hoover
//! Dam battle's troops, the ambient scavenger spawns, Rex's summons...). NVForever makes
//! them as references of their own (`fnv_sim::World::created`); they have no cooked
//! placement, so `nvv-actors` cooks the actor bases scripts create as templates (`actors/
//! actors.txt`, placed in `nvv_actors::spawns::TEMPLATE_CELL`, keyed by their base) and
//! New Vitas draws each created reference as a copy of its base's template, where the game
//! put it.

use crate::gamelayer::GameLayer;
use nvv_cooked::interiors::Place;

/// The place the templates are cooked in (`nvv-actors` `spawns.rs`).
pub const TEMPLATE_CELL: u32 = 0xFFFF_FFF0;

/// The most actors drawn that the game created, at once (memory and CPU on the Vita).
pub const MAX_BORN: usize = 48;

/// The most created things drawn at once.
pub const MAX_PROPS: usize = 64;

/// An actor the game created, as it stands.
#[derive(Clone, Debug)]
pub struct Born {
    pub r: u32,
    pub base: u32,
    pub place: Place,
    pub pos: [f32; 3],
    pub rot_z: f32,
}

/// A thing the game created that is only seen (`actors/props.txt`): an ash pile, a mine.
#[derive(Clone, Debug)]
pub struct Prop {
    pub base: u32,
    pub place: Place,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: f32,
}

/// Reads `actors/props.txt` (`nvv-actors --spawns`): `<base> <model> <scale>` a line.
pub fn read_props(dir: &std::path::Path) -> std::collections::HashMap<u32, (String, f32)> {
    let text = std::fs::read_to_string(dir.join("actors").join("props.txt")).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let mut f = l.split(' ');
            let base = u32::from_str_radix(f.next()?, 16).ok()?;
            let model = f.next()?.to_string();
            let scale = f.next().and_then(|v| v.parse().ok()).unwrap_or(1.0);
            Some((base, (model, scale)))
        })
        .collect()
}

impl GameLayer {
    /// The things of `bases` the game created that are in the world now (not taken, not
    /// deleted, enabled), where they are: at most [`MAX_PROPS`].
    pub fn created_props(&mut self, bases: &std::collections::HashMap<u32, (String, f32)>) -> Vec<Prop> {
        let Some(g) = self.game_mut() else { return Vec::new() };
        let mut out = Vec::new();
        for (_, s) in g.world.created() {
            if !bases.contains_key(&s.base.0) || s.deleted() || !s.enabled() {
                continue;
            }
            let Some(c) = s.cell else { continue };
            let place = match g.world.placed.world_of(c) {
                Some(w) => Place::Exterior(w.0),
                None => Place::Interior(c.0),
            };
            out.push(Prop { base: s.base.0, place, pos: s.pos, rot: s.rot, scale: s.scale.filter(|v| *v > 0.0).unwrap_or(1.0) });
            if out.len() >= MAX_PROPS {
                break;
            }
        }
        out
    }

    /// The actors the game's scripts created that are in the world now (not deleted,
    /// enabled, not culled), where they are.
    pub fn created_actors(&mut self) -> Vec<Born> {
        let Some(g) = self.game_mut() else { return Vec::new() };
        let ids = g.created_actors();
        let mut out = Vec::new();
        for id in ids {
            if !g.present(id) || g.culled(id) {
                continue;
            }
            let Some(s) = g.world.peek(id) else { continue };
            let place = match s.cell {
                Some(c) => match g.world.placed.world_of(c) {
                    Some(w) => Place::Exterior(w.0),
                    None => Place::Interior(c.0),
                },
                None => continue,
            };
            out.push(Born { r: id.0, base: s.base.0, place, pos: s.pos, rot_z: s.rot[2] });
        }
        out
    }
}
