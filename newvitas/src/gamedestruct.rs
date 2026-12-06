//! Destructible objects (DEST on a base: stages that explode, burn, disable the object or swap
//! its model for a hulk), by NVForever's rules (`Game::damage_object`, `destruction_tick`,
//! `destruction_model`; docs/spec-notes/destruction-stages.md and combat-rules.md step C7).
//! The world gives the game the damage shots and blasts do; this hands back what the stages
//! asked for.

use crate::gamelayer::GameLayer;
use fnv_game::combat::HitInfo;
use fnv_sim::FormId;

/// What damage did to an object: the explosions its new stages set off, whether it is
/// destroyed or taken away, and the debris it throws.
#[derive(Clone, Debug, Default)]
pub struct Destroyed {
    pub before: i32,
    pub after: i32,
    pub explosions: Vec<u32>,
    pub destroyed: bool,
    pub disabled: bool,
    pub debris: Vec<(u32, i32)>,
}

impl From<fnv_game::combat::DestructionChange> for Destroyed {
    fn from(c: fnv_game::combat::DestructionChange) -> Destroyed {
        Destroyed { before: c.before, after: c.after, explosions: c.explosions.iter().map(|e| e.0).collect(), destroyed: c.destroyed, disabled: c.disabled, debris: c.debris.iter().map(|d| (d.0 .0, d.1)).collect() }
    }
}

impl GameLayer {
    /// Whether base form `base` has destruction data worth hitting: health and stages.
    pub fn base_destructible(&self, base: u32) -> bool {
        let GameLayer::Running(g, ..) = self else { return false };
        g.destruction(FormId(base)).is_some_and(|d| d.health > 0 && !d.stages.is_empty())
    }

    /// A shot or a blast `amount` strong reaches object `r`: its OnHit blocks run, then it
    /// takes the damage. `None` when nothing changed hands.
    pub fn hit_destructible(&mut self, r: u32, amount: f32, attacker: Option<u32>, weapon: Option<u32>, explosion: bool) -> Option<Destroyed> {
        let GameLayer::Running(g, ..) = self else { return None };
        let id = FormId(r);
        if !g.present(id) {
            return None;
        }
        let info = HitInfo { attacker: attacker.map(FormId), weapon: weapon.map(FormId), location: -1, explosion, ..HitInfo::default() };
        g.hit_object(id, info);
        g.damage_object(id, f64::from(amount)).map(Destroyed::from)
    }

    /// The objects burning down toward a stage (a car on fire) move on `dt` seconds.
    pub fn tick_destruction(&mut self, dt: f64) -> Vec<(u32, Destroyed)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.destruction_tick(dt).into_iter().map(|(r, c)| (r.0, c.into())).collect()
    }

    /// The objects that have taken damage and the replacement model each is drawn with
    /// (its path as the record names it), if any.
    pub fn damaged_models(&self) -> Vec<(u32, Option<String>)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        g.damaged_refs().map(|r| (r.0, g.destruction_model(r).map(str::to_string))).collect()
    }

    /// Drains destruction stage changes raised by scripts (`DamageObject`, `SetDestroyed`)
    /// since the last call.
    pub fn take_script_destruction(&mut self) -> Vec<(u32, Destroyed)> {
        let GameLayer::Running(g, ..) = self else { return Vec::new() };
        std::mem::take(&mut g.destruction_changes).into_iter().map(|(r, c)| (r.0, c.into())).collect()
    }
}
