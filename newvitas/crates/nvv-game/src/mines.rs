//! The mines the plugins place in the world (PGRE): what one does each step, by NVForever's
//! rules (`fnv_combat::mine`, combat-rules.md section 11a): an actor within the trigger radius
//! starts its fuse, the fuse burns down, a shot or a blast sets it off at once.

use fnv_combat::data::ProjectileStats;
use fnv_combat::mine::{Fuse, FuseStep, MineRules};
use glam::Vec3;
use nvv_cooked::interiors::Place;

/// How far from the player a placed mine is looked after.
pub const NEAR: f32 = 4500.0;

/// The distance from a point to an actor's upright body, feet to head.
fn body_distance(p: Vec3, feet: Vec3, height: f32) -> f32 {
    let z = p.z.clamp(feet.z, feet.z + height.max(0.0));
    p.distance(Vec3::new(feet.x, feet.y, z))
}

/// A mine the plugins placed (PGRE), as NVForever has it in the world.
#[derive(Clone)]
pub struct MapMine {
    pub r: u32,
    pub base: u32,
    pub place: Place,
    pub pos: Vec3,
    pub rot: [f32; 3],
    /// What the player reads over it (the weapon it becomes: "Frag Mine").
    pub name: String,
    fuse: Option<Fuse>,
    /// Who set it off.
    pub by: Option<u32>,
    /// The game has it in the world (not taken, not disabled), as of the last look.
    pub live: bool,
}

/// What one step of a placed mine did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MineStep {
    Quiet,
    /// Its fuse ticked (the countdown sound).
    Tick,
    /// It goes off.
    Off,
}

impl MapMine {
    pub fn new(r: u32, base: u32, place: Place, pos: Vec3, rot: [f32; 3], name: String) -> MapMine {
        MapMine { r, base, place, pos, rot, name, fuse: None, by: None, live: true }
    }

    /// Whether its fuse burns.
    pub fn lit(&self) -> bool {
        self.fuse.is_some()
    }

    /// Set off at once (a shot, a blast, a failed disarm).
    pub fn set_off(&mut self, by: Option<u32>) {
        if self.fuse.is_none() {
            self.fuse = Some(Fuse::new(0.0));
            self.by = by;
        }
    }

    /// Put out: the fuse stops (DisableAllMines, a disarm).
    pub fn put_out(&mut self) {
        self.fuse = None;
    }

    /// One step. `bodies` are the live actors that count (id, feet, height); `skill` is an
    /// actor's Explosives; `spares` whether an actor's perks keep the mine from going off.
    #[allow(clippy::too_many_arguments)]
    pub fn step(&mut self, dt: f32, rules: &MineRules, p: &ProjectileStats, outside: bool, bodies: &[(u32, Vec3, f32)], skill: &mut dyn FnMut(u32) -> f32, spares: &mut dyn FnMut(u32) -> bool) -> MineStep {
        if self.fuse.is_none() {
            let radius = rules.trigger_radius(p, outside);
            let near = bodies.iter().find(|&&(a, feet, h)| body_distance(self.pos, feet, h) <= radius && !spares(a));
            if let Some(&(a, ..)) = near {
                let secs = rules.fuse(p, skill(a));
                self.fuse = Some(Fuse::new(secs));
                self.by = Some(a);
            }
        }
        match self.fuse.as_mut().map(|f| f.step(dt)) {
            Some(FuseStep::Done) => MineStep::Off,
            Some(FuseStep::Tick) => MineStep::Tick,
            _ => MineStep::Quiet,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fnv_combat::mine::MineRules;

    fn mine() -> MapMine {
        MapMine { r: 1, base: 2, place: Place::Interior(3), pos: Vec3::new(0.0, 0.0, 0.0), rot: [0.0; 3], name: "Frag Mine".into(), fuse: None, by: None, live: true }
    }

    fn proj() -> ProjectileStats {
        ProjectileStats { alt_trigger_proximity: 100.0, alt_trigger_timer: 2.0, ..Default::default() }
    }

    #[test]
    fn someone_near_starts_the_fuse_and_it_goes_off() {
        let (rules, p) = (MineRules::default(), proj());
        let mut m = mine();
        let far = [(0x14u32, Vec3::new(500.0, 0.0, 0.0), 120.0)];
        assert!(matches!(m.step(0.1, &rules, &p, false, &far, &mut |_| 50.0, &mut |_| false), MineStep::Quiet));
        assert!(!m.lit());
        let near = [(0x14u32, Vec3::new(60.0, 0.0, 0.0), 120.0)];
        m.step(0.1, &rules, &p, false, &near, &mut |_| 50.0, &mut |_| false);
        assert!(m.lit() && m.by == Some(0x14));
        // 2 s x (0.35 + 0.65 x 0.5) = 1.35 s of fuse, 0.1 s of it burnt by the first step.
        let mut off_at = 0.0;
        while off_at < 3.0 {
            off_at += 0.05;
            if matches!(m.step(0.05, &rules, &p, false, &[], &mut |_| 50.0, &mut |_| false), MineStep::Off) {
                break;
            }
        }
        assert!((1.2..1.3).contains(&off_at), "{off_at}");
    }

    #[test]
    fn light_step_and_the_exterior_radius() {
        let (rules, p) = (MineRules::default(), proj());
        let mut m = mine();
        let near = [(0x14u32, Vec3::new(60.0, 0.0, 0.0), 120.0)];
        m.step(0.1, &rules, &p, false, &near, &mut |_| 50.0, &mut |_| true);
        assert!(!m.lit(), "an actor whose perks spare it does not set it off");
        // Out of doors the radius is 1.6 times: 140 units are inside it, not indoors.
        let edge = [(0x14u32, Vec3::new(140.0, 0.0, 0.0), 120.0)];
        m.step(0.1, &rules, &p, false, &edge, &mut |_| 50.0, &mut |_| false);
        assert!(!m.lit());
        m.step(0.1, &rules, &p, true, &edge, &mut |_| 50.0, &mut |_| false);
        assert!(m.lit());
    }

    #[test]
    fn a_shot_sets_it_off_at_once() {
        let (rules, p) = (MineRules::default(), proj());
        let mut m = mine();
        m.set_off(Some(0x14));
        assert!(matches!(m.step(0.016, &rules, &p, false, &[], &mut |_| 50.0, &mut |_| false), MineStep::Off));
    }
}
