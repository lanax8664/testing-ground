//! Loose objects in motion: one held by the player, dropped or thrown, falling and coming
//! to rest. Each is one dynamic box (the model's bounds) in a small rapier world of its
//! own (metres, 70 game units a metre), against the ground triangles around it; at rest it
//! leaves the world and its pose is kept by the caller. Nothing here moves while nothing
//! is held or falling.
//!
//! The hold follows NVForever's `fnv_phys::grab` (docs/spec-notes/grab.md §3, every value
//! [hypothesis] there): before each fixed step the held body's velocity is set so its
//! grip point closes [`HoldParams::stiffness`] of the gap a second, no faster than
//! [`HoldParams::max_speed`], with the step's fall given back and the change of velocity
//! bounded by [`HoldParams::max_force`] over the mass; its spin dies away to
//! [`HoldParams::spin_kept`] a second. It stays a dynamic body, so walls and floors stop
//! it. A long frame takes at most [`MAX_STEPS`] steps, so a dropped frame never flings it.
//!
//! Objects meet one another: those in motion collide with each other, and with the boxes of
//! the objects lying near them ([`LooseWorld::set_statics`]: the heavy ones and those the
//! game shows and hides stand fast; the light ones the caller wakes when one in motion
//! reaches them).

use crate::K;
use glam::{Mat4, Quat, Vec3};
use rapier3d::math::{Pose, Rotation, Vector};
use rapier3d::prelude::*;
use std::collections::HashMap;

const STEP: f32 = 1.0 / 60.0;
/// The most physics steps one frame takes.
pub const MAX_STEPS: usize = 3;
/// Objects moving at once; the oldest one not held comes to rest where it is to make room.
pub const MAX_MOVING: usize = 10;
/// Settled: slower than this (game units a second) and turning slower than [`REST_SPIN`]
/// for [`REST_TIME`] seconds, or moving for [`MAX_SECONDS`] after it was let go.
pub const REST_SPEED: f32 = 3.0;
pub const REST_SPIN: f32 = 0.3;
pub const REST_TIME: f32 = 0.4;
pub const MAX_SECONDS: f32 = 8.0;
/// Let go when the grip point stays this far from where it is wanted (caught on
/// something), game units [NVForever grab.md §3: 90], for [`DROP_AFTER`] seconds [design:
/// a quick swipe of the finger moves the target farther than that for a frame or two].
pub const DROP_GAP: f32 = 90.0;
pub const DROP_AFTER: f32 = 0.25;
/// A throw: this impulse (kg × game units a second) over the mass, at most
/// [`THROW_MAX_SPEED`] [NVForever grab.md §3: 2500, 600].
pub const THROW_IMPULSE: f32 = 2500.0;
pub const THROW_MAX_SPEED: f32 = 600.0;

/// How a held body follows its target [NVForever `fnv_phys::grab::HoldParams`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoldParams {
    pub stiffness: f32,
    pub max_speed: f32,
    pub max_force: f32,
    pub spin_kept: f32,
}

impl Default for HoldParams {
    fn default() -> Self {
        HoldParams { stiffness: 12.0, max_speed: 700.0, max_force: 100_000.0, spin_kept: 0.05 }
    }
}

struct Moving {
    body: RigidBodyHandle,
    /// The box's centre in the object's frame (model units, scale applied), and the scale.
    centre: Vec3,
    scale: f32,
    /// Its mass, kg (the model's, not the box's volume's).
    mass: f32,
    age: f32,
    still: f32,
    held: bool,
}

struct Grip {
    id: u32,
    /// The grip point in the body's frame, metres.
    local: Vector,
    mass: f32,
    target: Vec3,
    params: HoldParams,
    /// Seconds the grip point has been farther than [`DROP_GAP`] from its target.
    far: f32,
}

/// An object lying still that those in motion run into: its world matrix (game units,
/// uniform scale), its box's centre in its own frame (model units) and half sizes.
#[derive(Clone, Copy, Debug)]
pub struct Static {
    pub id: u32,
    pub pose: Mat4,
    pub centre: Vec3,
    pub half: Vec3,
}

/// The loose objects in motion.
pub struct LooseWorld {
    /// The most objects in motion at once.
    max: usize,
    w: PhysicsWorld,
    moving: HashMap<u32, Moving>,
    /// The boxes of objects lying near those in motion, by object.
    statics: HashMap<u32, (ColliderHandle, Mat4)>,
    /// The ground's collider and the points it was gathered around.
    ground: Option<(ColliderHandle, Vec<Vec3>)>,
    grip: Option<Grip>,
    acc: f32,
}

impl Default for LooseWorld {
    fn default() -> Self {
        Self::new()
    }
}

fn v(p: Vec3) -> Vector {
    Vector::new(p.x * K, p.y * K, p.z * K)
}

fn back(p: Vector) -> Vec3 {
    Vec3::new(p.x / K, p.y / K, p.z / K)
}

impl LooseWorld {
    pub fn new() -> LooseWorld {
        let mut w = PhysicsWorld::new();
        w.integration_parameters.dt = STEP;
        w.gravity = Vector::new(0.0, 0.0, -9.81);
        LooseWorld { max: MAX_MOVING, w, moving: HashMap::new(), statics: HashMap::new(), ground: None, grip: None, acc: 0.0 }
    }

    /// A world for more objects in motion at once (the gore of an exploded body).
    pub fn with_max(max: usize) -> LooseWorld {
        LooseWorld { max: max.max(1), ..LooseWorld::new() }
    }

    /// Sets object `id` turning at `w` radians a second about the world's axes.
    pub fn spin(&mut self, id: u32, w: Vec3) {
        let Some(m) = self.moving.get(&id) else { return };
        if let Some(b) = self.w.bodies.get_mut(m.body) {
            if w.is_finite() {
                b.set_angvel(Vector::new(w.x, w.y, w.z), true);
            }
        }
    }

    /// Whether object `id` is moving here.
    pub fn has(&self, id: u32) -> bool {
        self.moving.contains_key(&id)
    }

    /// The objects moving here.
    pub fn ids(&self) -> Vec<u32> {
        self.moving.keys().copied().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.moving.is_empty()
    }

    /// Puts object `id` in motion from its world matrix `pose` (game units, uniform scale),
    /// as a box of `half` sizes about `centre` (model units) of `mass` kg (at least 0.5).
    pub fn wake(&mut self, id: u32, pose: Mat4, centre: Vec3, half: Vec3, mass: f32) -> bool {
        if self.moving.contains_key(&id) {
            return true;
        }
        // Room: the oldest one not held comes to rest where it is.
        while self.moving.len() >= self.max {
            let Some(old) = self.moving.iter().filter(|(_, m)| !m.held).max_by(|a, b| a.1.age.total_cmp(&b.1.age)).map(|(k, _)| *k) else { break };
            self.remove(old);
        }
        let (s, q, t) = pose.to_scale_rotation_translation();
        let scale = s.x.abs().max(1e-3);
        if !(q.is_finite() && t.is_finite()) {
            return false;
        }
        let c = t + q * (centre * scale);
        let body = RigidBodyBuilder::dynamic().pose(Pose::from_parts(v(c), Rotation::from_xyzw(q.x, q.y, q.z, q.w))).linear_damping(0.05).angular_damping(0.3).ccd_enabled(true).build();
        let h = self.w.insert_body(body);
        let hh = (half * scale).max(Vec3::splat(0.5)) * K;
        // The model's mass, not the box's volume's.
        let mass = if mass.is_finite() { mass.max(0.5) } else { 1.0 };
        // Those in motion meet the ground and the boxes lying about (group 2) and one another
        // (group 1).
        let collider = ColliderBuilder::cuboid(hh.x, hh.y, hh.z).mass(mass).friction(0.7).restitution(0.1).collision_groups(InteractionGroups::new(Group::GROUP_1, Group::GROUP_1 | Group::GROUP_2, InteractionTestMode::And)).build();
        self.w.insert_collider(collider, Some(h));
        self.moving.insert(id, Moving { body: h, centre, scale, mass, age: 0.0, still: 0.0, held: false });
        true
    }

    /// The moving object not held that has moved longest: the one [`LooseWorld::wake`]
    /// takes out to make room ([`MAX_MOVING`]), for the caller to keep its pose first.
    pub fn oldest_free(&self) -> Option<u32> {
        self.moving.iter().filter(|(_, m)| !m.held).max_by(|a, b| a.1.age.total_cmp(&b.1.age)).map(|(k, _)| *k)
    }

    /// The player walking into moving object `id`: its speed along the push (game units
    /// a second) is brought up to `vel`'s, and it rises at least at `vel.z` (a kick).
    pub fn shove(&mut self, id: u32, vel: Vec3) {
        let Some(m) = self.moving.get_mut(&id) else { return };
        if m.held || !vel.is_finite() {
            return;
        }
        m.still = 0.0;
        m.age = 0.0;
        let Some(b) = self.w.bodies.get_mut(m.body) else { return };
        let mut now = back(b.linvel());
        let h = Vec3::new(vel.x, vel.y, 0.0);
        let dir = h.normalize_or_zero();
        let along = now.dot(dir);
        if along < h.length() {
            now += dir * (h.length() - along);
        }
        if vel.z > 0.0 {
            now.z = now.z.max(vel.z);
        }
        b.set_linvel(v(now), true);
    }

    /// The objects lying still that those in motion run into: these boxes, replacing the
    /// last (one that came back is moved, one no longer named is let go). An object that is
    /// in motion here is not one of them.
    pub fn set_statics(&mut self, boxes: &[Static]) {
        let keep: std::collections::HashSet<u32> = boxes.iter().filter(|b| !self.moving.contains_key(&b.id)).map(|b| b.id).collect();
        let gone: Vec<u32> = self.statics.keys().filter(|k| !keep.contains(k)).copied().collect();
        for k in gone {
            if let Some((h, _)) = self.statics.remove(&k) {
                self.w.remove_collider(h);
            }
        }
        for b in boxes.iter().filter(|b| keep.contains(&b.id)) {
            let (s, q, t) = b.pose.to_scale_rotation_translation();
            let scale = s.x.abs().max(1e-3);
            if !(q.is_finite() && t.is_finite()) {
                continue;
            }
            if let Some((h, was)) = self.statics.get_mut(&b.id) {
                // Moved since (a neighbour came to rest elsewhere): follow it.
                if was.abs_diff_eq(b.pose, 0.05) {
                    continue;
                }
                let c = t + q * (b.centre * scale);
                if let Some(col) = self.w.colliders.get_mut(*h) {
                    col.set_position(Pose::from_parts(v(c), Rotation::from_xyzw(q.x, q.y, q.z, q.w)));
                }
                *was = b.pose;
                continue;
            }
            let c = t + q * (b.centre * scale);
            let hh = (b.half * scale).max(Vec3::splat(0.5)) * K;
            let col = ColliderBuilder::cuboid(hh.x, hh.y, hh.z)
                .position(Pose::from_parts(v(c), Rotation::from_xyzw(q.x, q.y, q.z, q.w)))
                .friction(0.7)
                .restitution(0.1)
                .collision_groups(InteractionGroups::new(Group::GROUP_2, Group::GROUP_1, InteractionTestMode::And))
                .build();
            let h = self.w.insert_collider(col, None);
            self.statics.insert(b.id, (h, b.pose));
        }
    }

    /// The ground the moving objects fall on: triangles (game units) around `centre`,
    /// replacing the last.
    pub fn set_ground(&mut self, tris: &[[Vec3; 3]], centre: Vec3) {
        self.set_ground_around(tris, vec![centre]);
    }

    /// The ground the moving objects fall on: triangles (game units) gathered around each of
    /// `centres` (objects in motion far apart each need their own), replacing the last.
    pub fn set_ground_around(&mut self, tris: &[[Vec3; 3]], centres: Vec<Vec3>) {
        if let Some((g, _)) = self.ground.take() {
            self.w.remove_collider(g);
        }
        if tris.is_empty() {
            return;
        }
        let verts: Vec<Vector> = tris.iter().flat_map(|t| t.iter().map(|p| v(*p))).collect();
        let idx: Vec<[u32; 3]> = (0..tris.len() as u32).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect();
        if let Ok(mesh) = SharedShape::trimesh(verts, idx) {
            let g = self.w.insert_collider(ColliderBuilder::new(mesh).friction(0.8).collision_groups(InteractionGroups::new(Group::GROUP_2, Group::GROUP_1, InteractionTestMode::And)).build(), None);
            self.ground = Some((g, centres));
            for m in self.moving.values() {
                self.w.wake_up(m.body, true);
            }
        }
    }

    /// Where the ground was gathered around, if any.
    pub fn ground_centre(&self) -> Option<Vec3> {
        self.ground.as_ref().and_then(|g| g.1.first().copied())
    }

    /// Whether the ground was gathered within `reach` of `p`.
    pub fn ground_near(&self, p: Vec3, reach: f32) -> bool {
        self.ground.as_ref().is_some_and(|g| g.1.iter().any(|c| c.distance(p) <= reach))
    }

    /// Holds moving object `id` by the point `at` (game units). Returns its mass.
    pub fn grab(&mut self, id: u32, at: Vec3, params: HoldParams) -> Option<f32> {
        self.release(None);
        let m = self.moving.get_mut(&id)?;
        let body = self.w.bodies.get_mut(m.body)?;
        let mass = m.mass;
        let pose = *body.position();
        let local = pose.rotation.inverse() * (v(at) - pose.translation);
        body.wake_up(true);
        m.held = true;
        m.still = 0.0;
        self.grip = Some(Grip { id, local, mass, target: at, params, far: 0.0 });
        Some(mass)
    }

    /// Where the held object's grip point is wanted now (game units).
    pub fn set_target(&mut self, at: Vec3) {
        if let Some(g) = self.grip.as_mut() {
            if at.is_finite() {
                g.target = at;
            }
        }
    }

    /// The object held, if any.
    pub fn holding(&self) -> Option<u32> {
        self.grip.as_ref().map(|g| g.id)
    }

    /// The held object's grip point now (game units).
    pub fn grip_point(&self) -> Option<Vec3> {
        let g = self.grip.as_ref()?;
        let body = self.w.bodies.get(self.moving.get(&g.id)?.body)?;
        let p = body.position();
        Some(back(p.rotation * g.local + p.translation))
    }

    /// Lets go of the held object; with `throw` (a direction), it flies off along it
    /// ([`THROW_IMPULSE`] over its mass, at most [`THROW_MAX_SPEED`]), else it keeps the
    /// way it was moving. Returns the object let go.
    pub fn release(&mut self, throw: Option<Vec3>) -> Option<u32> {
        let g = self.grip.take()?;
        if let Some(m) = self.moving.get_mut(&g.id) {
            m.held = false;
            m.age = 0.0;
            m.still = 0.0;
            if let Some(body) = self.w.bodies.get_mut(m.body) {
                if let Some(d) = throw.map(|d| d.normalize_or_zero()).filter(|d| *d != Vec3::ZERO) {
                    let speed = (THROW_IMPULSE / g.mass.max(0.1)).min(THROW_MAX_SPEED);
                    body.set_linvel(v(d * speed), true);
                }
                body.wake_up(true);
            }
        }
        Some(g.id)
    }

    /// Object `id`'s world matrix now (game units, its scale), while it moves here.
    pub fn pose(&self, id: u32) -> Option<Mat4> {
        let m = self.moving.get(&id)?;
        let p = self.w.bodies.get(m.body)?.position();
        let q = Quat::from_xyzw(p.rotation.x, p.rotation.y, p.rotation.z, p.rotation.w).normalize();
        let c = back(p.translation);
        let t = c - q * (m.centre * m.scale);
        let out = Mat4::from_scale_rotation_translation(Vec3::splat(m.scale), q, t);
        out.is_finite().then_some(out)
    }

    /// Takes object `id` out of the world (its pose is the caller's to keep).
    pub fn remove(&mut self, id: u32) {
        if self.grip.as_ref().is_some_and(|g| g.id == id) {
            self.grip = None;
        }
        if let Some(m) = self.moving.remove(&id) {
            self.w.remove_body_with_colliders(m.body, true);
        }
    }

    /// Drives the held object, steps the world by `dt` (fixed steps, at most
    /// [`MAX_STEPS`]), lets go of a held object caught far from its target. Returns the
    /// objects that came to rest (still here: the caller keeps their pose, then removes
    /// them) and whether the held one was let go this way.
    pub fn step(&mut self, dt: f32) -> (Vec<u32>, Option<u32>) {
        if self.moving.is_empty() {
            self.acc = 0.0;
            return (Vec::new(), None);
        }
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        self.acc = (self.acc + dt).min(STEP * MAX_STEPS as f32);
        // The time simulated (a long frame counts as its steps only).
        let mut stepped = 0.0;
        while self.acc >= STEP {
            self.acc -= STEP;
            stepped += STEP;
            self.drive();
            self.w.step();
        }
        let dt = stepped;
        // Caught on something far from where it is wanted: dropped.
        let mut dropped = None;
        if let Some(at) = self.grip_point() {
            let g = self.grip.as_mut().expect("a grip point has a grip");
            g.far = if (at - g.target).length() > DROP_GAP { g.far + dt } else { 0.0 };
            if g.far >= DROP_AFTER {
                dropped = self.release(None);
            }
        }
        let mut rested = Vec::new();
        for (id, m) in self.moving.iter_mut() {
            m.age += dt;
            if m.held {
                continue;
            }
            let Some(b) = self.w.bodies.get(m.body) else {
                rested.push(*id);
                continue;
            };
            let speed = b.linvel().length() / K;
            let spin = b.angvel().length();
            m.still = if b.is_sleeping() || (speed < REST_SPEED && spin < REST_SPIN) { m.still + dt } else { 0.0 };
            if m.still >= REST_TIME || m.age >= MAX_SECONDS {
                rested.push(*id);
            }
        }
        (rested, dropped)
    }

    /// One step's drive of the held body (see the module notes).
    fn drive(&mut self) {
        let Some(g) = self.grip.as_ref() else { return };
        let Some(h) = self.moving.get(&g.id).map(|m| m.body) else {
            self.grip = None;
            return;
        };
        let up = -self.w.gravity * STEP;
        let (local, target, mass, p) = (g.local, g.target, g.mass, g.params);
        let Some(body) = self.w.bodies.get_mut(h) else {
            self.grip = None;
            return;
        };
        let pose = *body.position();
        let at = pose.rotation * local + pose.translation;
        let gap = v(target) - at;
        let want = (gap * p.stiffness).clamp_length_max(p.max_speed * K);
        let now = body.linvel();
        let max_dv = p.max_force / mass.max(1e-3) * STEP * K;
        let vel = now + (want - now).clamp_length_max(max_dv) + up;
        if vel.is_finite() {
            body.set_linvel(vel, true);
        }
        let spin = body.angvel() * p.spin_kept.clamp(0.0, 1.0).powf(STEP);
        body.set_angvel(spin, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_in_motion_stops_against_one_lying_in_its_way_and_pushes_one_in_motion() {
        let mut w = LooseWorld::new();
        w.set_ground(&floor(), Vec3::ZERO);
        // A wall of a box at x 60, and a box shoved at it.
        w.set_statics(&[Static { id: 9, pose: Mat4::from_translation(Vec3::new(60.0, 0.0, 20.0)), centre: Vec3::ZERO, half: Vec3::new(10.0, 40.0, 20.0) }]);
        assert!(w.wake(7, Mat4::from_translation(Vec3::new(0.0, 0.0, 10.0)), Vec3::ZERO, Vec3::splat(10.0), 5.0));
        for _ in 0..60 {
            w.shove(7, Vec3::new(300.0, 0.0, 0.0));
            w.step(1.0 / 30.0);
        }
        let x = w.pose(7).unwrap().w_axis.x;
        assert!(x < 52.0, "stopped by the box at 60 (its face is at 50): x {x}");
        // Two in motion meet: the shoved one does not go through the other.
        let mut w = LooseWorld::new();
        w.set_ground(&floor(), Vec3::ZERO);
        assert!(w.wake(1, Mat4::from_translation(Vec3::new(0.0, 0.0, 10.0)), Vec3::ZERO, Vec3::splat(10.0), 5.0));
        assert!(w.wake(2, Mat4::from_translation(Vec3::new(50.0, 0.0, 10.0)), Vec3::ZERO, Vec3::splat(10.0), 5.0));
        for _ in 0..40 {
            w.shove(1, Vec3::new(250.0, 0.0, 0.0));
            w.step(1.0 / 30.0);
        }
        let (a, b) = (w.pose(1).unwrap().w_axis.x, w.pose(2).unwrap().w_axis.x);
        assert!(a < b, "the first stays behind the second: {a} {b}");
        assert!(b > 60.0, "the second was pushed on: {b}");
    }

    #[test]
    fn a_shoved_box_slides_along_the_push() {
        let mut w = LooseWorld::new();
        w.set_ground(&floor(), Vec3::ZERO);
        let pose = Mat4::from_translation(Vec3::new(0.0, 0.0, 30.0));
        assert!(w.wake(7, pose, Vec3::ZERO, Vec3::new(20.0, 20.0, 30.0), 50.0));
        for _ in 0..30 {
            w.shove(7, Vec3::new(150.0, 0.0, 0.0));
            w.step(1.0 / 30.0);
        }
        let at = w.pose(7).unwrap().w_axis;
        assert!(at.x > 60.0 && at.y.abs() < 20.0, "{at:?}");
        assert_eq!(w.oldest_free(), Some(7));
    }

    fn floor() -> Vec<[Vec3; 3]> {
        let (a, b, c, d) = (Vec3::new(-500.0, -500.0, 0.0), Vec3::new(500.0, -500.0, 0.0), Vec3::new(500.0, 500.0, 0.0), Vec3::new(-500.0, 500.0, 0.0));
        vec![[a, b, c], [a, c, d]]
    }

    #[test]
    fn a_dropped_box_falls_to_the_floor_and_rests() {
        let mut w = LooseWorld::new();
        w.set_ground(&floor(), Vec3::ZERO);
        let pose = Mat4::from_translation(Vec3::new(0.0, 0.0, 100.0));
        assert!(w.wake(7, pose, Vec3::ZERO, Vec3::splat(5.0), 2.0));
        let mut rested = false;
        for _ in 0..300 {
            if w.step(1.0 / 30.0).0.contains(&7) {
                rested = true;
                break;
            }
        }
        assert!(rested, "came to rest");
        let z = w.pose(7).unwrap().w_axis.z;
        assert!((z - 5.0).abs() < 2.0, "on the floor: {z}");
    }

    #[test]
    fn two_boxes_far_apart_each_fall_on_ground_of_their_own() {
        let mut w = LooseWorld::new();
        let far = Vec3::new(3000.0, 0.0, 0.0);
        let mut tris = floor();
        tris.extend(floor().into_iter().map(|t| t.map(|p| p + far)));
        w.set_ground_around(&tris, vec![Vec3::ZERO, far]);
        assert!(w.ground_near(far + Vec3::X * 100.0, 250.0) && !w.ground_near(far * 0.5, 250.0));
        assert!(w.wake(1, Mat4::from_translation(Vec3::new(0.0, 0.0, 100.0)), Vec3::ZERO, Vec3::splat(5.0), 2.0));
        assert!(w.wake(2, Mat4::from_translation(far + Vec3::Z * 100.0), Vec3::ZERO, Vec3::splat(5.0), 2.0));
        for _ in 0..90 {
            w.step(1.0 / 30.0);
        }
        for id in [1, 2] {
            let z = w.pose(id).unwrap().w_axis.z;
            assert!((z - 5.0).abs() < 2.0, "box {id} on its floor: {z}");
        }
    }

    #[test]
    fn a_held_box_follows_its_target_and_a_long_frame_does_not_fling_it() {
        let mut w = LooseWorld::new();
        w.set_ground(&floor(), Vec3::ZERO);
        w.wake(1, Mat4::from_translation(Vec3::new(0.0, 0.0, 5.0)), Vec3::ZERO, Vec3::splat(5.0), 3.0);
        assert_eq!(w.grab(1, Vec3::new(0.0, 0.0, 5.0), HoldParams::default()), Some(3.0));
        w.set_target(Vec3::new(0.0, 60.0, 80.0));
        for _ in 0..60 {
            w.step(1.0 / 30.0);
        }
        let p = w.grip_point().unwrap();
        assert!((p - Vec3::new(0.0, 60.0, 80.0)).length() < 5.0, "held near the target: {p}");
        // A 1 s hitch is three steps.
        let before = w.grip_point().unwrap();
        w.set_target(Vec3::new(0.0, 60.0, 400.0));
        w.step(1.0);
        let moved = (w.grip_point().unwrap() - before).length();
        assert!(moved < 700.0 * 3.0 / 60.0 + 1.0, "moved {moved}");
        // Thrown: it flies off along the view.
        assert_eq!(w.release(Some(Vec3::Y)), Some(1));
        w.step(1.0 / 60.0);
        assert!(w.holding().is_none());
    }
}
