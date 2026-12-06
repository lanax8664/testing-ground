//! The player's shots that fly: grenades, missiles, plasma bolts, spears. NVForever's
//! `fnv_combat::projectile` moves them (a missile straight under its gravity, a lobber
//! thrown, bouncing and rolling to its fuse, the range, the timer) through a world New
//! Vitas gives it here ([`View`]: the cell's collision, the landscape outside, the living
//! actors as spheres and the player); where one strikes an actor the hit is the game's
//! (`newvitas`'s `gamecombat`), and where it goes off its explosion's blast (`projectile::blast`,
//! the EXPL's radius, falloff, line of sight and force) reaches who it catches.
//!
//! The projectile's model is drawn where it flies (along its flight, a lobber tumbling),
//! and an explosion as its fireball's flipbook over the view, with its sound.

use fnv_combat::projectile::{ActorId, CombatWorld, Projectile, WorldHit};
use fnv_combat::vec::V3;
use glam::{Mat4, Vec3};
use std::cell::RefCell;

/// The player in the projectiles' world; actor `i` is `i + 1`.
pub const PLAYER: ActorId = 0;

/// The actor index of a handle, None for the player.
pub fn actor_of(id: ActorId) -> Option<usize> {
    id.checked_sub(1).map(|i| i as usize)
}

/// The world's gravity, units/s²: 9.81 m/s² at 70 units a metre (NVForever's physics).
pub const GRAVITY: f32 = 686.7;

/// Projectiles in flight at most (the oldest goes) [design].
pub const MAX_FLYING: usize = 24;

/// A shot in flight.
pub struct Flight {
    pub p: Projectile,
    pub weapon: u32,
    pub model: Option<String>,
    /// What it sets off (the weapon's, for the fireball and the sound).
    pub blast: Option<crate::weapon::Blast>,
    pub explode_sound: Vec<String>,
    /// Its tumble (a lobber's turn about its side), radians.
    pub spin: f32,
    /// Projectiles in its shot (the shot's damage is shared among them).
    pub share: u32,
    /// Its model is a flat sprite turned to the view.
    pub billboard: bool,
    /// Who fired it: an actor (its reference), or the player (None).
    pub shooter: Option<u32>,
}

impl Flight {
    /// Where its model is drawn: its +Y along the flight, +Z up, a lobber turned over by
    /// its tumble [hypothesis: the game's projectile models point along +Y as its actors
    /// face].
    pub fn matrix(&self, eye: Vec3) -> Mat4 {
        let at = Vec3::from(self.p.pos);
        if self.billboard {
            // Its face (+Z) to the eye, its +Y up the screen.
            let z = (eye - at).normalize_or(Vec3::Y);
            let x = Vec3::Z.cross(z).normalize_or(Vec3::X);
            let y = z.cross(x);
            return Mat4::from_cols(x.extend(0.0), y.extend(0.0), z.extend(0.0), at.extend(1.0));
        }
        let v = Vec3::from(self.p.vel);
        let f = if v.length_squared() > 1.0 { v.normalize() } else { Vec3::Y };
        let r = f.cross(Vec3::Z).normalize_or(Vec3::X);
        let u = r.cross(f);
        let basis = Mat4::from_cols(r.extend(0.0), f.extend(0.0), u.extend(0.0), at.extend(1.0));
        basis * Mat4::from_rotation_x(self.spin)
    }
}

/// An explosion's fireball over the view.
pub struct Fireball {
    pub at: Vec3,
    pub age: f32,
    pub life: f32,
    /// Across, units.
    pub size: f32,
    pub texture: usize,
    pub grid: (u32, u32),
}

impl Fireball {
    /// The frame's corners in the flipbook (u0, v0, u1, v1) at its age.
    pub fn uv(&self) -> [f32; 4] {
        self.frame(self.age / self.life.max(0.01))
    }

    /// The flipbook's frame `k` of the way through it (0 to 1).
    pub fn frame(&self, k: f32) -> [f32; 4] {
        let (c, r) = (self.grid.0.max(1), self.grid.1.max(1));
        let n = c * r;
        let k = (k.clamp(0.0, 1.0) * n as f32) as u32;
        let k = k.min(n - 1);
        let (x, y) = (k % c, k / c);
        let (w, h) = (1.0 / c as f32, 1.0 / r as f32);
        [x as f32 * w, y as f32 * h, (x + 1) as f32 * w, (y + 1) as f32 * h]
    }
}

/// A body in the projectiles' world: its centre and the sphere it is struck in.
#[derive(Clone, Copy, Debug)]
pub struct Body {
    pub id: ActorId,
    pub centre: Vec3,
    pub radius: f32,
}

/// What a projectile meets: the loaded collision, the landscape (outside), the bodies.
pub struct View<'a> {
    pub coll: RefCell<&'a mut nvv_phys::CollisionWorld>,
    pub land: &'a dyn Fn(f32, f32) -> Option<f32>,
    pub bodies: Vec<Body>,
}

impl View<'_> {
    /// Where the segment goes into the landscape (the fraction of the way) and the
    /// ground's normal there.
    fn land_hit(&self, a: Vec3, b: Vec3) -> Option<(f32, Vec3)> {
        let under = |p: Vec3| (self.land)(p.x, p.y).is_some_and(|h| h > p.z);
        let len = (b - a).length();
        let n = (len / 48.0).ceil().clamp(1.0, 256.0) as i32;
        let mut prev = 0.0;
        for k in 1..=n {
            let t = k as f32 / n as f32;
            if under(a.lerp(b, t)) {
                let (mut lo, mut hi) = (prev, t);
                for _ in 0..8 {
                    let m = (lo + hi) * 0.5;
                    if under(a.lerp(b, m)) {
                        hi = m;
                    } else {
                        lo = m;
                    }
                }
                let p = a.lerp(b, lo);
                let h = |x: f32, y: f32| (self.land)(x, y).unwrap_or(p.z);
                let nrm = Vec3::new(h(p.x - 8.0, p.y) - h(p.x + 8.0, p.y), h(p.x, p.y - 8.0) - h(p.x, p.y + 8.0), 16.0).normalize_or(Vec3::Z);
                return Some((lo, nrm));
            }
            prev = t;
        }
        None
    }
}

impl CombatWorld for View<'_> {
    fn ray(&self, from: V3, to: V3, ignore: &[ActorId]) -> Option<WorldHit> {
        let (a, b) = (Vec3::from(from), Vec3::from(to));
        let d = b - a;
        let len = d.length();
        if len < 1e-4 {
            return None;
        }
        let dir = d / len;
        let mut best: Option<(f32, Vec3, Option<ActorId>)> = self.coll.borrow_mut().segment_first(a, b).map(|(k, n)| (k, n, None));
        if let Some((k, n)) = self.land_hit(a, b) {
            if best.is_none_or(|x| k < x.0) {
                best = Some((k, n, None));
            }
        }
        for body in &self.bodies {
            if ignore.contains(&body.id) {
                continue;
            }
            let oc = a - body.centre;
            let bq = oc.dot(dir);
            let c = oc.length_squared() - body.radius * body.radius;
            let disc = bq * bq - c;
            if disc < 0.0 {
                continue;
            }
            let t = -bq - disc.sqrt();
            let t = if t >= 0.0 {
                t
            } else if c <= 0.0 {
                0.0
            } else {
                continue;
            };
            if t > len {
                continue;
            }
            let k = t / len;
            if best.is_none_or(|x| k < x.0) {
                let p = a + dir * t;
                best = Some((k, (p - body.centre).normalize_or(-dir), Some(body.id)));
            }
        }
        let (k, n, actor) = best?;
        Some(WorldHit { point: (a + d * k).into(), normal: n.into(), distance: len * k, actor, part: None, object: None, small_transparent: false, material: None })
    }

    fn actors_near(&self, point: V3, radius: f32) -> Vec<(ActorId, V3)> {
        let p = Vec3::from(point);
        self.bodies.iter().filter(|b| b.centre.distance(p) <= radius + b.radius * 0.5).map(|b| (b.id, b.centre.into())).collect()
    }

    /// Its top and bottom besides its centre: a big body reaches into a blast by them.
    fn aim_points(&self, actor: ActorId) -> Vec<V3> {
        let Some(b) = self.bodies.iter().find(|b| b.id == actor) else { return Vec::new() };
        let up = Vec3::Z * b.radius * 0.7;
        vec![(b.centre + up).into(), (b.centre - up).into()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flipbook_runs_its_frames_over_its_life() {
        let mut f = Fireball { at: Vec3::ZERO, age: 0.0, life: 1.0, size: 1.0, texture: 0, grid: (2, 2) };
        assert_eq!(f.uv(), [0.0, 0.0, 0.5, 0.5]);
        f.age = 0.6;
        assert_eq!(f.uv(), [0.0, 0.5, 0.5, 1.0]);
        f.age = 2.0;
        assert_eq!(f.uv(), [0.5, 0.5, 1.0, 1.0]);
    }

    /// The frag grenade as the game has it (GrenadeFragProjectile, GrenadeFragExplosion:
    /// cooked `combat/projectiles.jsonl` and `explosions.jsonl`).
    fn frag() -> (fnv_combat::data::ProjectileStats, fnv_combat::data::ExplosionStats) {
        let p = fnv_combat::data::ProjectileStats {
            kind: Some("Lobber".into()),
            flags: vec!["Explosion".into(), "Alt. Trigger".into()],
            gravity: 1.0,
            speed: 1200.0,
            range: 10000.0,
            alt_trigger_timer: 2.5,
            bouncy_mult: 1.0,
            explosion: Some(fnv_sim::FormId(0x179DA)),
            ..Default::default()
        };
        let e = fnv_combat::data::ExplosionStats { force: 375.0, damage: 125.0, radius: 900.0, ..Default::default() };
        (p, e)
    }

    #[test]
    fn a_thrown_grenade_lands_rolls_and_goes_off_on_its_fuse() {
        let (p, e) = frag();
        let t = fnv_combat::tuning::CombatTuning::default();
        let mut coll = nvv_phys::CollisionWorld::new(std::path::Path::new("no-such-collision"), nvv_phys::Space::Interior(0));
        let flat = |_: f32, _: f32| Some(0.0);
        // A raider standing off the grenade's line, near where it ends up (it lands about
        // 1,620 ahead and rolls on, NVForever's roll on flat ground: 2,403).
        let raider = Body { id: 5, centre: Vec3::new(250.0, 2300.0, 60.0), radius: 40.0 };
        let view = View { coll: RefCell::new(&mut coll), land: &flat, bodies: vec![Body { id: PLAYER, centre: Vec3::new(0.0, 0.0, 60.0), radius: 36.0 }, raider] };
        // Thrown from the hand at 20 degrees up.
        let d = Vec3::new(0.0, 20f32.to_radians().cos(), 20f32.to_radians().sin());
        let mut g = Projectile::spawn(&p, p.explodes(), [0.0, 20.0, 110.0], d.into(), Some(PLAYER), GRAVITY, &t);
        let mut boom = None;
        let mut landed_at = None;
        for k in 0..200 {
            for ev in g.step(&view, 1.0 / 30.0) {
                if let fnv_combat::projectile::ProjEvent::Explode { point, normal, .. } = ev {
                    boom = Some((k, point, normal));
                }
            }
            if landed_at.is_none() && g.pos[2] < 5.0 {
                landed_at = Some(g.pos[1]);
            }
            if boom.is_some() {
                break;
            }
        }
        let (k, point, normal) = boom.expect("it went off");
        // On its fuse (2.5 s), not on the first touch.
        assert!((70..=80).contains(&k), "went off at frame {k}");
        assert!(point[2] < 20.0, "on the ground: {point:?}");
        let land = landed_at.expect("it came down");
        // 1200 units/s at 20 degrees from 110 up under 686.7: down about 1,620 ahead.
        assert!((land - 1620.0).abs() < 60.0, "came down {land} ahead");
        // The raider is caught, the player who threw it far off is not.
        let hits = fnv_combat::projectile::blast(&view, &t, &e, point, normal);
        let raider_hit = hits.iter().find(|h| h.actor == 5).unwrap_or_else(|| panic!("the raider is caught: went off at {point:?} (frame {k}), caught {hits:?}"));
        assert!(raider_hit.damage > 0.0 && raider_hit.damage <= 125.0, "{raider_hit:?}");
        assert!(!hits.iter().any(|h| h.actor == PLAYER), "{hits:?}");
    }

    #[test]
    fn a_missile_strikes_the_first_body_in_its_way() {
        let p = fnv_combat::data::ProjectileStats { kind: Some("Missile".into()), flags: vec!["Explosion".into()], speed: 1550.0, range: 10000.0, explosion: Some(fnv_sim::FormId(0x5F9CD)), ..Default::default() };
        let t = fnv_combat::tuning::CombatTuning::default();
        let mut coll = nvv_phys::CollisionWorld::new(std::path::Path::new("no-such-collision"), nvv_phys::Space::Interior(0));
        let none = |_: f32, _: f32| None;
        let view = View { coll: RefCell::new(&mut coll), land: &none, bodies: vec![Body { id: 9, centre: Vec3::new(0.0, 2000.0, 100.0), radius: 40.0 }] };
        let mut m = Projectile::spawn(&p, p.explodes(), [0.0, 0.0, 100.0], [0.0, 1.0, 0.0], Some(PLAYER), GRAVITY, &t);
        let mut went_off = None;
        for _ in 0..120 {
            for ev in m.step(&view, 1.0 / 30.0) {
                if let fnv_combat::projectile::ProjEvent::Explode { point, .. } = ev {
                    went_off = Some(point);
                }
            }
            if went_off.is_some() {
                break;
            }
        }
        let at = went_off.expect("it struck");
        assert!((at[1] - 1960.0).abs() < 5.0, "at the body's front: {at:?}");
    }

    #[test]
    fn the_model_points_along_the_flight() {
        let p = fnv_combat::data::ProjectileStats { speed: 100.0, ..Default::default() };
        let fl = Flight { p: Projectile::spawn(&p, None, [0.0; 3], [1.0, 0.0, 0.0], Some(PLAYER), GRAVITY, &Default::default()), weapon: 0, model: None, blast: None, explode_sound: Vec::new(), spin: 0.0, share: 1, billboard: false, shooter: None };
        let y = fl.matrix(Vec3::new(0.0, -100.0, 0.0)).transform_vector3(Vec3::Y);
        assert!(y.x > 0.99, "{y}");
    }
}
