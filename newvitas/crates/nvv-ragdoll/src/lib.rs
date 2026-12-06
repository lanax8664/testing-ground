//! Ragdolls of the dead: the Havok bodies and constraints of a skeleton (cooked by
//! `nvv-actors` from NVForever's `fnv_collide::ragdoll`, `actors/ragdolls/*.txt`), turned
//! into rapier bodies and joints the way NVForever's `fnv_phys::ragdoll` does
//! (docs/spec-notes/ragdoll.md there): a ball joint with the twist limited and the cone and
//! the plane cones each a joint of their own, hinges with their range, damping motors on
//! the free turns. Simulated in metres (70 game units a metre, as fnv-phys) at 60 steps a
//! second against the ground near the body (the caller's triangles).
//!
//! Made for a handheld: at most [`MAX_ACTIVE`] ragdolls move at once (the oldest is
//! frozen where it lies), and a ragdoll at rest (or after [`MAX_SECONDS`]) is frozen: its
//! bodies leave the world and its last pose is kept.
//!
//! How a corpse falls and stops [as NVForever's engine/nvforever/src/ragdoll.rs, design
//! there]: the shot's shove goes to the body nearest the part it struck, the rest of the
//! body only a share of it, so the corpse crumples about the hit instead of sliding off
//! whole; it is at rest when its bones' net motion over [`CALM_WINDOW`] stays under
//! [`CALM_SPEED`] and [`CALM_SPIN`] for [`CALM_TIME`] (velocities flip while a limb
//! presses on a joint limit and goes nowhere), and before it is frozen its motion is
//! damped out over [`SETTLE`] seconds, so that a rolling head does not stop dead.

pub mod loose;

use glam::{Mat3, Mat4, Quat, Vec3};
use rapier3d::math::{Matrix, Pose, Rotation, Vector};
use rapier3d::prelude::*;
use std::collections::HashMap;

/// Metres per game unit.
pub const K: f32 = 1.0 / 70.0;
/// Ragdolls moving at once.
pub const MAX_ACTIVE: usize = 3;
/// A ragdoll is frozen this long after it fell at the latest.
pub const MAX_SECONDS: f32 = 7.0;
/// Rest: the bones' net motion over a window, game units and radians a second, held for
/// this long (NVForever's CALM_SPEED, CALM_SPIN, CALM_TIME, CALM_WINDOW).
pub const CALM_SPEED: f32 = 12.0;
pub const CALM_SPIN: f32 = 0.6;
pub const CALM_TIME: f32 = 1.5;
pub const CALM_WINDOW: f32 = 0.25;
/// The motion damped out over this long before a ragdoll is frozen, seconds [design].
pub const SETTLE: f32 = 0.8;
/// The share of the shot's shove the bodies it did not strike get [design].
pub const SHOVE_REST: f32 = 0.25;
const STEP: f32 = 1.0 / 60.0;
/// The most physics steps one frame takes (a long frame does not make a long catch-up).
const MAX_STEPS: usize = 3;
/// fnv-phys's `JOINT_DAMPING` and `MAX_FRICTION`, and its limit clamp.
const JOINT_DAMPING: f32 = 6.0;
const MAX_FRICTION: f32 = 1.0;
const MAX_LIMIT: f32 = 3.0;

/// A rigid pose as the cooked files hold it: game units, a row-major 3 × 3 rotation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Iso {
    pub t: [f32; 3],
    pub r: [f32; 9],
}

impl Iso {
    pub fn mat4(&self) -> Mat4 {
        let m = Mat3::from_cols_array(&self.r).transpose();
        Mat4::from_cols(m.x_axis.extend(0.0), m.y_axis.extend(0.0), m.z_axis.extend(0.0), Vec3::from(self.t).extend(1.0))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ShapeDef {
    Box([f32; 3]),
    Sphere(f32),
    Capsule([f32; 3], [f32; 3], f32),
    Hull(Vec<[f32; 3]>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct BodyDef {
    pub bone: usize,
    pub mass: f32,
    pub friction: f32,
    pub restitution: f32,
    pub linear_damping: f32,
    pub angular_damping: f32,
    /// The body's frame relative to its bone.
    pub frame: Iso,
    /// The shapes in the body's frame.
    pub shapes: Vec<(Iso, ShapeDef)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum JointKind {
    Ragdoll { twist_a: [f32; 3], plane_a: [f32; 3], twist_b: [f32; 3], plane_b: [f32; 3], cone_max: f32, plane_min: f32, plane_max: f32, twist_min: f32, twist_max: f32 },
    Hinge { axis_a: [f32; 3], perp_a: [f32; 3], axis_b: [f32; 3], perp_b: [f32; 3], limits: Option<[f32; 2]> },
    Spring(f32),
    Ball,
}

#[derive(Clone, Debug, PartialEq)]
pub struct JointDef {
    /// The attached body and the one it hangs from (indices into the bodies).
    pub a: usize,
    pub b: usize,
    pub pivot_a: [f32; 3],
    pub pivot_b: [f32; 3],
    pub kind: JointKind,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RagdollDef {
    pub bodies: Vec<BodyDef>,
    pub joints: Vec<JointDef>,
}

impl RagdollDef {
    /// Reads a cooked ragdoll file (`nvv-actors`' `ragdoll.rs` writes it).
    pub fn parse(text: &str) -> RagdollDef {
        let mut d = RagdollDef::default();
        for l in text.lines() {
            let w: Vec<&str> = l.split_whitespace().collect();
            let f = |i: usize| w.get(i).and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0);
            let v3 = |i: usize| [f(i), f(i + 1), f(i + 2)];
            let iso = |i: usize| Iso { t: v3(i), r: [f(i + 3), f(i + 4), f(i + 5), f(i + 6), f(i + 7), f(i + 8), f(i + 9), f(i + 10), f(i + 11)] };
            match w.first().copied() {
                Some("body") if w.len() >= 19 => d.bodies.push(BodyDef {
                    bone: w[1].parse().unwrap_or(0),
                    mass: f(2),
                    friction: f(3),
                    restitution: f(4),
                    linear_damping: f(5),
                    angular_damping: f(6),
                    frame: iso(7),
                    shapes: Vec::new(),
                }),
                Some("shape") if w.len() >= 14 => {
                    let at = iso(2);
                    let s = match w[1] {
                        "box" => ShapeDef::Box(v3(14)),
                        "sphere" => ShapeDef::Sphere(f(14)),
                        "capsule" => ShapeDef::Capsule(v3(14), v3(17), f(20)),
                        "hull" => {
                            let n: usize = w.get(14).and_then(|s| s.parse().ok()).unwrap_or(0);
                            ShapeDef::Hull((0..n).map(|k| v3(15 + 3 * k)).collect())
                        }
                        _ => continue,
                    };
                    if let Some(b) = d.bodies.last_mut() {
                        b.shapes.push((at, s));
                    }
                }
                Some("joint") if w.len() >= 10 => {
                    let kind = match w[9] {
                        "ragdoll" => JointKind::Ragdoll {
                            twist_a: v3(10),
                            plane_a: v3(13),
                            twist_b: v3(16),
                            plane_b: v3(19),
                            cone_max: f(22),
                            plane_min: f(23),
                            plane_max: f(24),
                            twist_min: f(25),
                            twist_max: f(26),
                        },
                        "hinge" => JointKind::Hinge {
                            axis_a: v3(10),
                            perp_a: v3(13),
                            axis_b: v3(16),
                            perp_b: v3(19),
                            limits: (w.get(22) != Some(&"-")).then(|| [f(22), f(23)]),
                        },
                        "spring" => JointKind::Spring(f(10)),
                        _ => JointKind::Ball,
                    };
                    d.joints.push(JointDef { a: w[1].parse().unwrap_or(0), b: w[2].parse().unwrap_or(0), pivot_a: v3(3), pivot_b: v3(6), kind });
                }
                _ => {}
            }
        }
        d.joints.retain(|j| j.a < d.bodies.len() && j.b < d.bodies.len() && j.a != j.b);
        d
    }
}

fn vec(v: [f32; 3]) -> Vector {
    Vector::new(v[0], v[1], v[2])
}

fn unit(v: [f32; 3]) -> Option<[f32; 3]> {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (l > 1e-6 && l.is_finite()).then(|| [v[0] / l, v[1] / l, v[2] / l])
}

/// The rotation whose x axis is `x` and whose y axis is `y` made square to it (fnv-phys).
fn frame(x: [f32; 3], y: [f32; 3]) -> Option<Rotation> {
    let x = unit(x)?;
    let d = x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
    let y = unit([y[0] - d * x[0], y[1] - d * x[1], y[2] - d * x[2]])?;
    let z = [x[1] * y[2] - x[2] * y[1], x[2] * y[0] - x[0] * y[2], x[0] * y[1] - x[1] * y[0]];
    Some(Rotation::from_mat3(&Matrix::from_cols(vec(x), vec(y), vec(z))).normalize())
}

fn limit(j: &mut GenericJoint, axis: JointAxis, mask: JointAxesMask, lo: f32, hi: f32) {
    let (lo, hi) = (lo.clamp(-MAX_LIMIT, MAX_LIMIT), hi.clamp(-MAX_LIMIT, MAX_LIMIT));
    if !(lo.is_finite() && hi.is_finite()) {
        return;
    }
    if hi - lo < 1e-3 {
        j.lock_axes(mask);
    } else {
        j.set_limits(axis, [lo, hi]);
    }
}

/// fnv-phys's `joint`: body 1 is the joint's `b`, body 2 its `a`; pivots in metres.
fn joint(j: &JointDef, scales: [f32; 2]) -> GenericJoint {
    let [a, b] = scales;
    let (pa, pb) = (vec(j.pivot_a) * a, vec(j.pivot_b) * b);
    let ball = || GenericJointBuilder::new(JointAxesMask::LOCKED_SPHERICAL_AXES).local_anchor1(pb).local_anchor2(pa).build();
    let mut out = match j.kind {
        JointKind::Ragdoll { twist_a, plane_a, twist_b, plane_b, twist_min, twist_max, .. } => match (frame(twist_a, plane_a), frame(twist_b, plane_b)) {
            (Some(fa), Some(fb)) => {
                let mut g = GenericJointBuilder::new(JointAxesMask::LOCKED_SPHERICAL_AXES).local_frame1(Pose::from_parts(pb, fb)).local_frame2(Pose::from_parts(pa, fa)).build();
                limit(&mut g, JointAxis::AngX, JointAxesMask::ANG_X, twist_min, twist_max);
                g
            }
            _ => ball(),
        },
        JointKind::Hinge { axis_a, perp_a, axis_b, perp_b, limits } => match (frame(axis_a, perp_a), frame(axis_b, perp_b)) {
            (Some(fa), Some(fb)) => {
                let mut g = GenericJointBuilder::new(JointAxesMask::LOCKED_REVOLUTE_AXES).local_frame1(Pose::from_parts(pb, fb)).local_frame2(Pose::from_parts(pa, fa)).build();
                if let Some([lo, hi]) = limits {
                    limit(&mut g, JointAxis::AngX, JointAxesMask::ANG_X, lo, hi);
                }
                g
            }
            _ => ball(),
        },
        JointKind::Spring(length) => RopeJointBuilder::new((length * (a + b) * 0.5).max(1e-4)).local_anchor1(pb).local_anchor2(pa).build().into(),
        JointKind::Ball => ball(),
    };
    out.set_contacts_enabled(false);
    for (axis, mask) in [(JointAxis::AngX, JointAxesMask::ANG_X), (JointAxis::AngY, JointAxesMask::ANG_Y), (JointAxis::AngZ, JointAxesMask::ANG_Z)] {
        if !out.locked_axes.contains(mask) && !matches!(j.kind, JointKind::Spring(_)) {
            out.set_motor_velocity(axis, 0.0, JOINT_DAMPING);
        }
    }
    out
}

/// fnv-phys's `cone_joints`: the cone and the plane cones of a ragdoll joint.
fn cone_joints(j: &JointDef, scales: [f32; 2]) -> Vec<GenericJoint> {
    let JointKind::Ragdoll { twist_a, plane_a, twist_b, plane_b, cone_max, plane_min, plane_max, .. } = j.kind else { return Vec::new() };
    let (pa, pb) = (vec(j.pivot_a) * scales[0], vec(j.pivot_b) * scales[1]);
    let coupled = JointAxesMask::ANG_Y | JointAxesMask::ANG_Z;
    let cone_joint = |fa: Rotation, fb: Rotation, lo: f32, hi: f32| {
        let mut g = GenericJointBuilder::new(JointAxesMask::empty()).local_frame1(Pose::from_parts(pb, fb)).local_frame2(Pose::from_parts(pa, fa)).coupled_axes(coupled).build();
        g.set_limits(JointAxis::AngY, [lo, hi]);
        g.set_contacts_enabled(false);
        g
    };
    let mut out = Vec::new();
    let (pi, half_pi) = (std::f32::consts::PI, std::f32::consts::FRAC_PI_2);
    if let (Some(fa), Some(fb)) = (frame(twist_a, plane_a), frame(twist_b, plane_b)) {
        let cone = cone_max.abs();
        if cone.is_finite() && cone < pi {
            out.push(cone_joint(fa, fb, -1.0, cone));
        }
    }
    if let (Some(fa), Some(fb)) = (frame(twist_a, plane_a), frame(plane_b, twist_b)) {
        let lo = if plane_max.is_finite() && plane_max < half_pi { half_pi - plane_max } else { -1.0 };
        let hi = if plane_min.is_finite() && plane_min > -half_pi { half_pi - plane_min } else { 4.0 };
        if lo > 0.0 || hi < pi {
            out.push(cone_joint(fa, fb, lo, hi));
        }
    }
    out
}

/// A glam matrix (game units) as a rapier pose in metres (scale dropped).
fn pose_of(m: &Mat4) -> Option<Pose> {
    let (_, q, t) = m.to_scale_rotation_translation();
    let q = q.normalize();
    (q.is_finite() && t.is_finite()).then(|| Pose::from_parts(Vector::new(t.x * K, t.y * K, t.z * K), Rotation::from_xyzw(q.x, q.y, q.z, q.w)))
}

fn mat_of(p: &Pose) -> Mat4 {
    let q = p.rotation;
    let t = p.translation;
    Mat4::from_rotation_translation(Quat::from_xyzw(q.x, q.y, q.z, q.w), Vec3::new(t.x / K, t.y / K, t.z / K))
}

struct Active {
    /// (bone, body, the original scaled bone in the rigid body's local frame).
    bodies: Vec<(usize, RigidBodyHandle, Mat4)>,
    age: f32,
    /// The bodies' poses at the last window's start, the window's time, how long the
    /// motion has been calm, and when the settling began (its age then).
    marks: Vec<(Vec3, Quat)>,
    window: f32,
    calm: f32,
    settling: Option<f32>,
    /// The bodies' own damping, to settle from.
    damping: Vec<(f32, f32)>,
}

/// A ragdoll's bones in the world: (bone, matrix in game units).
pub type BonePoses = Vec<(usize, Mat4)>;

/// A ragdoll to start, made on the main thread and handed to the thread that steps the
/// world ([`RagdollWorld::spawn`]'s arguments).
pub struct SpawnRequest {
    pub id: u32,
    pub def: std::sync::Arc<RagdollDef>,
    pub bones: Vec<Mat4>,
    pub velocity: Vec3,
    pub ground: Vec<[Vec3; 3]>,
    /// The bone the killing hit struck (its part's), and the shove there (game units a
    /// second); the other bodies get [`SHOVE_REST`] of it.
    pub hit_bone: Option<usize>,
    pub shove: Vec3,
}

/// The player walking into a corpse, or dragging it: what to do to ragdoll `id`. Where it
/// lies frozen (or was never a ragdoll: a body placed dead) it is started again from
/// `bones` (the bones' world matrices as it lies) against `ground`.
pub struct PushRequest {
    pub id: u32,
    pub def: std::sync::Arc<RagdollDef>,
    pub bones: Vec<Mat4>,
    pub ground: Vec<[Vec3; 3]>,
    /// The point touched (game units) and the speed it is brought up to along `vel`, for the
    /// bodies within `radius` of it.
    pub at: Vec3,
    pub vel: Vec3,
    pub radius: f32,
}

/// A hold on the body of ragdoll `id` nearest `at` (game units).
pub struct GrabRequest {
    pub id: u32,
    pub def: std::sync::Arc<RagdollDef>,
    pub bones: Vec<Mat4>,
    pub ground: Vec<[Vec3; 3]>,
    pub at: Vec3,
}

/// One thing asked of the ragdolls' worker, in the order asked.
pub enum Request {
    Spawn(SpawnRequest),
    Push(PushRequest),
    Grab(GrabRequest),
    /// Where the held body's grip point is wanted now.
    Target(Vec3),
    /// Let go of the held body; with a direction it is thrown along it.
    Release(Option<Vec3>),
}

impl RagdollWorld {
    /// Starts the ragdolls asked for, then steps by `dt` (one call a frame on a worker).
    pub fn run(&mut self, requests: Vec<SpawnRequest>, dt: f32) {
        self.run_all(requests.into_iter().map(Request::Spawn).collect(), dt);
    }

    /// [`RagdollWorld::run`] for every kind of request.
    pub fn run_all(&mut self, requests: Vec<Request>, dt: f32) {
        for r in requests {
            match r {
                Request::Spawn(r) => {
                    self.spawn_hit(r.id, &r.def, &r.bones, r.velocity, &r.ground, r.hit_bone, r.shove);
                }
                Request::Push(p) => {
                    self.push(&p);
                }
                Request::Grab(g) => {
                    self.grab(&g, loose::HoldParams::default());
                }
                Request::Target(t) => self.set_grip_target(t),
                Request::Release(d) => self.release(d),
            }
        }
        self.update(dt);
    }
}

/// A hold on one body of a ragdoll.
struct Grip {
    id: u32,
    body: RigidBodyHandle,
    /// The grip point in the body's frame, metres.
    local: Vector,
    mass: f32,
    target: Vec3,
    params: loose::HoldParams,
}

pub struct RagdollWorld {
    w: PhysicsWorld,
    grip: Option<Grip>,
    active: HashMap<u32, Active>,
    /// Frozen ragdolls' last poses.
    frozen: HashMap<u32, BonePoses>,
    ground: HashMap<u32, ColliderHandle>,
    acc: f32,
    /// The longest step of the last [`RagdollWorld::update`], ms (for the log).
    pub step_ms: f32,
}

impl Default for RagdollWorld {
    fn default() -> Self {
        Self::new()
    }
}

impl RagdollWorld {
    pub fn new() -> RagdollWorld {
        let mut w = PhysicsWorld::new();
        w.integration_parameters.dt = STEP;
        w.gravity = Vector::new(0.0, 0.0, -9.81);
        RagdollWorld {
            w,
            grip: None,
            active: HashMap::new(),
            frozen: HashMap::new(),
            ground: HashMap::new(),
            acc: 0.0,
            step_ms: 0.0,
        }
    }

    /// Ragdolls moving now.
    pub fn moving(&self) -> usize {
        self.active.len()
    }

    /// Whether actor `id` lies as a ragdoll (moving or frozen).
    pub fn has(&self, id: u32) -> bool {
        self.active.contains_key(&id) || self.frozen.contains_key(&id)
    }

    /// Starts actor `id`'s ragdoll from its bones' world matrices `bones` (game units, by
    /// bone index), every body moving at `velocity` (game units a second), against the
    /// ground triangles `ground` (game units) around it. Returns the bodies made.
    pub fn spawn(&mut self, id: u32, def: &RagdollDef, bones: &[Mat4], velocity: Vec3, ground: &[[Vec3; 3]]) -> usize {
        self.spawn_hit(id, def, bones, velocity, ground, None, Vec3::ZERO)
    }

    /// [`RagdollWorld::spawn`] with the killing hit's shove `shove` on the body nearest
    /// bone `hit_bone` (the others get [`SHOVE_REST`] of it).
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_hit(&mut self, id: u32, def: &RagdollDef, bones: &[Mat4], velocity: Vec3, ground: &[[Vec3; 3]], hit_bone: Option<usize>, shove: Vec3) -> usize {
        self.remove(id);
        // The body the hit struck: the one nearest the struck bone.
        let struck = hit_bone.and_then(|hb| bones.get(hb)).map(|m| m.w_axis.truncate()).and_then(|at| {
            def.bodies
                .iter()
                .enumerate()
                .filter_map(|(k, b)| Some((k, (bones.get(b.bone)?.w_axis.truncate() - at).length())))
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|x| x.0)
        });
        // The oldest moving one is frozen to make room.
        while self.active.len() >= MAX_ACTIVE {
            let Some(&old) = self.active.iter().max_by(|a, b| a.1.age.total_cmp(&b.1.age)).map(|(k, _)| k) else { break };
            self.freeze(old);
        }
        let mut handles = Vec::new();
        let mut by_def = vec![None; def.bodies.len()];
        let mut damping = Vec::new();
        for (k, b) in def.bodies.iter().enumerate() {
            let vk = velocity + if Some(k) == struck { shove } else { shove * SHOVE_REST };
            let v = Vector::new(vk.x * K, vk.y * K, vk.z * K);
            let Some(bone_m) = bones.get(b.bone) else { continue };
            let body_m = *bone_m * b.frame.mat4();
            let scale = body_m.x_axis.truncate().length();
            if !scale.is_finite() || scale <= 1e-6 { continue; }
            let Some(pose) = pose_of(&body_m) else { continue };
            // Rapier keeps only the rigid pose. Keep the discarded scale in the skinning
            // transform and apply it to the physics shapes and anchors in metres.
            let bone_from_body = mat_of(&pose).inverse() * *bone_m;
            let metres = scale * K;
            let rb = RigidBodyBuilder::dynamic()
                .pose(pose)
                .linvel(v)
                .linear_damping(b.linear_damping.clamp(0.0, 10.0))
                .angular_damping(b.angular_damping.clamp(0.0, 10.0).max(0.5))
                .build();
            let h = self.w.insert_body(rb);
            let n = b.shapes.len().max(1) as f32;
            for (at, s) in &b.shapes {
                let shape = match s {
                    ShapeDef::Box(h) => SharedShape::cuboid((h[0] * metres).max(1e-3), (h[1] * metres).max(1e-3), (h[2] * metres).max(1e-3)),
                    ShapeDef::Sphere(r) => SharedShape::ball((r * metres).max(1e-3)),
                    ShapeDef::Capsule(a, c, r) => SharedShape::capsule(vec(*a) * metres, vec(*c) * metres, (r * metres).max(1e-3)),
                    ShapeDef::Hull(p) => match SharedShape::convex_hull(&p.iter().map(|q| vec(*q) * metres).collect::<Vec<_>>()) {
                        Some(s) => s,
                        None => continue,
                    },
                };
                let Some(mut local) = pose_of(&at.mat4()) else { continue };
                local.translation *= scale;
                let c = ColliderBuilder::new(shape)
                    .position(local)
                    .mass(b.mass.max(0.1) / n)
                    .friction(b.friction.clamp(0.0, MAX_FRICTION))
                    .restitution(b.restitution.clamp(0.0, 0.5))
                    // The bodies of a ragdoll meet the ground only, not one another: shapes
                    // that start overlapping (an arm in the torso in the pose it died in)
                    // pushed limbs off at speed, as if cut off (seen 2026-11-28).
                    .collision_groups(InteractionGroups::new(Group::GROUP_1, Group::GROUP_2, InteractionTestMode::And))
                    .build();
                self.w.insert_collider(c, Some(h));
            }
            by_def[k] = Some((h, metres));
            handles.push((b.bone, h, bone_from_body));
            damping.push((b.linear_damping.clamp(0.0, 10.0), b.angular_damping.clamp(0.0, 10.0).max(0.5)));
        }
        for j in &def.joints {
            let (Some((ha, a)), Some((hb, b))) = (by_def[j.a], by_def[j.b]) else { continue };
            self.w.insert_impulse_joint(hb, ha, joint(j, [a, b]));
            for c in cone_joints(j, [a, b]) {
                self.w.insert_impulse_joint(hb, ha, c);
            }
        }
        // The ground near it: one triangle mesh.
        if ground.len() >= 1 {
            let verts: Vec<Vector> = ground.iter().flat_map(|t| t.iter().map(|p| Vector::new(p.x * K, p.y * K, p.z * K))).collect();
            let idx: Vec<[u32; 3]> = (0..ground.len() as u32).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect();
            if let Ok(mesh) = SharedShape::trimesh(verts, idx) {
                let g = self.w.insert_collider(ColliderBuilder::new(mesh).friction(0.8).collision_groups(InteractionGroups::new(Group::GROUP_2, Group::GROUP_1, InteractionTestMode::And)).build(), None);
                self.ground.insert(id, g);
            }
        }
        let n = handles.len();
        let marks = handles.iter().map(|(_, h, _)| self.body_at(*h)).collect();
        self.active.insert(id, Active { bodies: handles, age: 0.0, marks, window: 0.0, calm: 0.0, settling: None, damping });
        n
    }

    /// A body's place and turn (game units).
    fn body_at(&self, h: RigidBodyHandle) -> (Vec3, Quat) {
        match self.w.bodies.get(h) {
            Some(b) => {
                let p = b.position();
                (Vec3::new(p.translation.x / K, p.translation.y / K, p.translation.z / K), Quat::from_xyzw(p.rotation.x, p.rotation.y, p.rotation.z, p.rotation.w))
            }
            None => (Vec3::ZERO, Quat::IDENTITY),
        }
    }

    /// Moves the moving ragdolls on by `dt` seconds (fixed steps) and freezes those at rest.
    pub fn update(&mut self, dt: f32) {
        self.step_ms = 0.0;
        if self.active.is_empty() {
            self.acc = 0.0;
            return;
        }
        self.acc = (self.acc + dt).min(STEP * MAX_STEPS as f32);
        while self.acc >= STEP {
            self.acc -= STEP;
            let t = std::time::Instant::now();
            self.drive();
            self.w.step();
            self.step_ms = self.step_ms.max(t.elapsed().as_secs_f32() * 1000.0);
        }
        let mut done = Vec::new();
        let ids: Vec<u32> = self.active.keys().copied().collect();
        for id in ids {
            let Some(a) = self.active.get(&id) else { continue };
            let (age, window) = (a.age + dt, a.window + dt);
            // The bones' net motion over the window just ended.
            let mut calm_now = None;
            let mut quiet = false;
            if window >= CALM_WINDOW {
                let now: Vec<(Vec3, Quat)> = a.bodies.iter().map(|(_, h, _)| self.body_at(*h)).collect();
                let (mut fast, mut spin) = (0.0f32, 0.0f32);
                for (p, q) in now.iter().zip(&a.marks) {
                    fast = fast.max((p.0 - q.0).length() / window);
                    spin = spin.max(p.1.angle_between(q.1) / window);
                }
                calm_now = Some((fast < CALM_SPEED && spin < CALM_SPIN, now));
                quiet = fast < CALM_SPEED * 0.25 && spin < CALM_SPIN * 0.25;
            }
            let held = self.grip.as_ref().is_some_and(|g| g.id == id);
            let a = self.active.get_mut(&id).unwrap();
            a.age = if held { age.min(1.0) } else { age };
            a.window = window;
            if let Some((calm, now)) = calm_now {
                a.calm = if calm && !held { a.calm + window } else { 0.0 };
                a.marks = now;
                a.window = 0.0;
            }
            // Calm long enough (or nearly still), or old: the motion dies out, then it is
            // frozen.
            if a.settling.is_none() && ((a.calm >= CALM_TIME && a.age > 1.0) || a.age > MAX_SECONDS - SETTLE) {
                if quiet && a.calm >= CALM_TIME {
                    done.push(id);
                    continue;
                }
                a.settling = Some(a.age);
            }
            if let Some(t0) = a.settling {
                let k = ((a.age - t0) / SETTLE).clamp(0.0, 1.0);
                if k >= 1.0 {
                    done.push(id);
                    continue;
                }
                let bodies: Vec<(RigidBodyHandle, (f32, f32))> = a.bodies.iter().zip(&a.damping).map(|((_, h, _), d)| (*h, *d)).collect();
                for (h, (lin, ang)) in bodies {
                    if let Some(b) = self.w.bodies.get_mut(h) {
                        b.set_linear_damping(lin + 12.0 * k);
                        b.set_angular_damping(ang + 12.0 * k);
                    }
                }
            }
        }
        for id in done {
            self.freeze(id);
        }
    }

    /// Whether ragdoll `id` is moving now (its bodies are in the world).
    pub fn is_active(&self, id: u32) -> bool {
        self.active.contains_key(&id)
    }

    /// Whether ragdoll `id` lies frozen.
    pub fn is_frozen(&self, id: u32) -> bool {
        self.frozen.contains_key(&id)
    }

    /// Ragdoll `id` moving, started again from `bones` if it lay still; true when it moves.
    fn thaw(&mut self, id: u32, def: &RagdollDef, bones: &[Mat4], ground: &[[Vec3; 3]]) -> bool {
        if self.active.contains_key(&id) {
            self.stir(id);
            return true;
        }
        // Without ground it would fall through the world: asked again with it.
        if bones.is_empty() || ground.is_empty() {
            return false;
        }
        self.spawn_hit(id, def, bones, Vec3::ZERO, ground, None, Vec3::ZERO) > 0
    }

    /// A moving ragdoll disturbed: its motion is not damped out as if at rest.
    fn stir(&mut self, id: u32) {
        let Some(a) = self.active.get_mut(&id) else { return };
        a.age = a.age.min(1.0);
        a.calm = 0.0;
        a.settling = None;
        let bodies: Vec<(RigidBodyHandle, (f32, f32))> = a.bodies.iter().zip(&a.damping).map(|((_, h, _), d)| (*h, *d)).collect();
        for (h, (lin, ang)) in bodies {
            if let Some(b) = self.w.bodies.get_mut(h) {
                b.set_linear_damping(lin);
                b.set_angular_damping(ang);
                b.wake_up(true);
            }
        }
    }

    /// The player walking into a corpse: the bodies near the point touched are brought up
    /// to the push's speed along it (a corpse is dragged, not thrown).
    pub fn push(&mut self, p: &PushRequest) -> bool {
        if !self.thaw(p.id, &p.def, &p.bones, &p.ground) {
            return false;
        }
        let Some(a) = self.active.get(&p.id) else { return false };
        let hs: Vec<RigidBodyHandle> = a.bodies.iter().map(|(_, h, _)| *h).collect();
        let dir = Vec3::new(p.vel.x, p.vel.y, 0.0).normalize_or_zero();
        let want = Vec3::new(p.vel.x, p.vel.y, 0.0).length();
        for h in hs {
            let at = self.body_at(h).0;
            if (at - p.at).length() > p.radius {
                continue;
            }
            let Some(b) = self.w.bodies.get_mut(h) else { continue };
            let lin = b.linvel();
            let mut now = Vec3::new(lin.x / K, lin.y / K, lin.z / K);
            let along = now.dot(dir);
            if along < want {
                now += dir * (want - along);
            }
            if p.vel.z > 0.0 {
                now.z = now.z.max(p.vel.z);
            }
            b.set_linvel(Vector::new(now.x * K, now.y * K, now.z * K), true);
        }
        true
    }

    /// Takes hold of the body nearest the point asked; its mass.
    pub fn grab(&mut self, g: &GrabRequest, params: loose::HoldParams) -> Option<f32> {
        self.release(None);
        if !self.thaw(g.id, &g.def, &g.bones, &g.ground) {
            return None;
        }
        let a = self.active.get(&g.id)?;
        let body = a.bodies.iter().map(|(_, h, _)| *h).min_by(|x, y| (self.body_at(*x).0 - g.at).length().total_cmp(&(self.body_at(*y).0 - g.at).length()))?;
        let b = self.w.bodies.get(body)?;
        let pose = *b.position();
        let local = pose.rotation.inverse() * (Vector::new(g.at.x * K, g.at.y * K, g.at.z * K) - pose.translation);
        // The whole corpse is dragged by the body: its mass is the ragdoll's.
        let mass: f32 = a.bodies.iter().filter_map(|(_, h, _)| self.w.bodies.get(*h)).map(|b| b.mass()).sum::<f32>().max(1.0);
        self.grip = Some(Grip { id: g.id, body, local, mass, target: g.at, params });
        Some(mass)
    }

    /// Where the held body's grip point is wanted.
    pub fn set_grip_target(&mut self, at: Vec3) {
        if let Some(g) = self.grip.as_mut() {
            if at.is_finite() {
                g.target = at;
            }
        }
    }

    /// The ragdoll held, if any.
    pub fn gripping(&self) -> Option<u32> {
        self.grip.as_ref().map(|g| g.id)
    }

    /// The held body's grip point now (game units).
    pub fn grip_point(&self) -> Option<Vec3> {
        let g = self.grip.as_ref()?;
        let p = self.w.bodies.get(g.body)?.position();
        let q = p.rotation * g.local + p.translation;
        Some(Vec3::new(q.x / K, q.y / K, q.z / K))
    }

    /// Lets go; with a direction the whole corpse flies off along it, slower the heavier.
    pub fn release(&mut self, throw: Option<Vec3>) {
        let Some(g) = self.grip.take() else { return };
        let Some(d) = throw.map(|d| d.normalize_or_zero()).filter(|d| *d != Vec3::ZERO) else { return };
        let speed = (loose::THROW_IMPULSE / g.mass.max(1.0)).min(loose::THROW_MAX_SPEED * 0.5);
        let Some(a) = self.active.get(&g.id) else { return };
        let hs: Vec<RigidBodyHandle> = a.bodies.iter().map(|(_, h, _)| *h).collect();
        for h in hs {
            if let Some(b) = self.w.bodies.get_mut(h) {
                let v = d * speed;
                b.set_linvel(Vector::new(v.x * K, v.y * K, v.z * K), true);
            }
        }
    }

    /// One step's drive of the held body: its grip point closes on the target (the hold of
    /// `loose`), the corpse following by its joints.
    fn drive(&mut self) {
        let Some(g) = self.grip.as_ref() else { return };
        if !self.active.contains_key(&g.id) {
            self.grip = None;
            return;
        }
        let up = -self.w.gravity * STEP;
        let (local, target, mass, p, h) = (g.local, g.target, g.mass, g.params, g.body);
        let Some(body) = self.w.bodies.get_mut(h) else {
            self.grip = None;
            return;
        };
        let pose = *body.position();
        let at = pose.rotation * local + pose.translation;
        let gap = Vector::new(target.x * K, target.y * K, target.z * K) - at;
        let want = (gap * p.stiffness).clamp_length_max(p.max_speed * 0.5 * K);
        let now = body.linvel();
        let max_dv = p.max_force / mass.max(1e-3) * STEP * K;
        let vel = now + (want - now).clamp_length_max(max_dv) + up;
        if vel.is_finite() {
            body.set_linvel(vel, true);
        }
        let spin = body.angvel() * p.spin_kept.clamp(0.0, 1.0).powf(STEP);
        body.set_angvel(spin, true);
    }

    /// Actor `id`'s bones that have bodies, in the world (moving or frozen).
    pub fn poses(&self, id: u32) -> Option<BonePoses> {
        if let Some(p) = self.frozen.get(&id) {
            return Some(p.clone());
        }
        let a = self.active.get(&id)?;
        Some(a.bodies.iter().filter_map(|(bone, h, bone_from_body)| Some((*bone, mat_of(self.w.bodies.get(*h)?.position()) * *bone_from_body))).collect())
    }

    /// Keeps actor `id`'s pose and takes its bodies out of the world.
    pub fn freeze(&mut self, id: u32) {
        if let Some(p) = self.poses(id) {
            if self.active.contains_key(&id) {
                self.frozen.insert(id, p);
            }
        }
        self.drop_bodies(id);
    }

    fn drop_bodies(&mut self, id: u32) {
        if let Some(a) = self.active.remove(&id) {
            for (_, h, _) in a.bodies {
                self.w.remove_body(h);
            }
        }
        if let Some(g) = self.ground.remove(&id) {
            self.w.remove_collider(g);
        }
    }

    /// Forgets actor `id`'s ragdoll (moving or frozen).
    pub fn remove(&mut self, id: u32) {
        self.drop_bodies(id);
        self.frozen.remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO: &str = "body 0 10 0.5 0.1 0 0.1 0 0 0 1 0 0 0 1 0 0 0 1\n\
shape capsule 0 0 0 1 0 0 0 1 0 0 0 1 0 0 0 30 0 0 6\n\
body 1 10 0.5 0.1 0 0.1 0 0 0 1 0 0 0 1 0 0 0 1\n\
shape box 0 0 0 1 0 0 0 1 0 0 0 1 15 6 6\n\
joint 1 0 0 0 0 30 0 0 ball\n";

    #[test]
    fn parses_bodies_shapes_and_joints() {
        let d = RagdollDef::parse(TWO);
        assert_eq!(d.bodies.len(), 2);
        assert_eq!(d.bodies[0].shapes.len(), 1);
        assert!(matches!(d.bodies[1].shapes[0].1, ShapeDef::Box(h) if h == [15.0, 6.0, 6.0]));
        assert_eq!((d.joints[0].a, d.joints[0].b, d.joints[0].pivot_b), (1, 0, [30.0, 0.0, 0.0]));
    }

    #[test]
    fn scaled_bones_keep_their_size_and_joint_lengths_when_falling_or_waking() {
        let mut def = RagdollDef::parse(TWO);
        def.bodies[0].frame.t = [4.0, 0.0, 0.0];
        def.joints[0].pivot_b = [26.0, 0.0, 0.0];
        let def = std::sync::Arc::new(def);
        for scale in [0.45, 1.0, 1.7] {
            let mut w = RagdollWorld::new();
            w.w.gravity = Vector::ZERO;
            let actor = Mat4::from_scale_rotation_translation(Vec3::splat(scale), Quat::from_rotation_z(0.8), Vec3::new(1030.0, -500.0, 100.0));
            let bones = [actor, actor * Mat4::from_translation(Vec3::X * 30.0)];
            assert_eq!(w.spawn(7, &def, &bones, Vec3::ZERO, &[]), 2);
            let initial = w.poses(7).unwrap();
            for (bone, pose) in &initial {
                assert!(pose.abs_diff_eq(bones[*bone], 0.001), "standing pose at scale {scale}");
            }
            let h = w.active[&7].bodies[0].1;
            let body = w.w.bodies.get(h).unwrap();
            let collider = w.w.colliders.get(body.colliders()[0]).unwrap();
            let radius = collider.shape().as_capsule().unwrap().radius;
            assert!((radius - 6.0 * scale * K).abs() < 0.0001);
            w.update(0.5);
            w.freeze(7);
            let lying: Vec<Mat4> = w.poses(7).unwrap().into_iter().map(|(_, m)| m).collect();
            assert!(((lying[0].w_axis - lying[1].w_axis).truncate().length() - 30.0 * scale).abs() < 0.1);
            let at = lying[0].w_axis.truncate();
            let ground = vec![[Vec3::new(-2000.0, -2000.0, 0.0), Vec3::new(2000.0, -2000.0, 0.0), Vec3::new(2000.0, 2000.0, 0.0)]];
            w.run_all(vec![Request::Grab(GrabRequest { id: 7, def: def.clone(), bones: lying, ground, at })], 0.0);
            assert_eq!(w.gripping(), Some(7));
            for (_, pose) in w.poses(7).unwrap() {
                assert!((pose.x_axis.truncate().length() - scale).abs() < 0.0001);
            }
        }
    }

    #[test]
    fn a_frozen_corpse_is_woken_by_a_push_and_dragged_by_a_hold() {
        let d = std::sync::Arc::new(RagdollDef::parse(TWO));
        let mut w = RagdollWorld::new();
        let bones = vec![Mat4::from_translation(Vec3::new(0.0, 0.0, 100.0)), Mat4::from_translation(Vec3::new(30.0, 0.0, 100.0))];
        let g = 500.0;
        let ground: Vec<[Vec3; 3]> = vec![[Vec3::new(-g, -g, 0.0), Vec3::new(g, -g, 0.0), Vec3::new(g, g, 0.0)], [Vec3::new(-g, -g, 0.0), Vec3::new(g, g, 0.0), Vec3::new(-g, g, 0.0)]];
        w.spawn(7, &d, &bones, Vec3::ZERO, &ground);
        for _ in 0..(MAX_SECONDS * 30.0) as usize + 10 {
            w.update(1.0 / 30.0);
        }
        assert!(w.is_frozen(7) && !w.is_active(7));
        let lying: Vec<Mat4> = {
            let p = w.poses(7).unwrap();
            let mut v = vec![Mat4::IDENTITY; 2];
            for (b, m) in p {
                v[b] = m;
            }
            v
        };
        let x0 = lying[0].w_axis.x;
        let at = lying[0].w_axis.truncate();
        // A push wakes it and moves it along the push.
        let req = PushRequest { id: 7, def: d.clone(), bones: lying.clone(), ground: ground.clone(), at, vel: Vec3::new(120.0, 0.0, 0.0), radius: 80.0 };
        for _ in 0..40 {
            w.run_all(vec![Request::Push(PushRequest { id: 7, def: d.clone(), bones: lying.clone(), ground: ground.clone(), at, vel: req.vel, radius: 80.0 })], 1.0 / 30.0);
        }
        let x1 = w.poses(7).unwrap().iter().find(|(b, _)| *b == 0).unwrap().1.w_axis.x;
        assert!(x1 > x0 + 20.0, "pushed along: {x0} -> {x1}");
        // A hold lifts it toward a target.
        let now: Vec<Mat4> = {
            let p = w.poses(7).unwrap();
            let mut v = vec![Mat4::IDENTITY; 2];
            for (b, m) in p {
                v[b] = m;
            }
            v
        };
        let p0 = now[0].w_axis.truncate();
        w.run_all(vec![Request::Grab(GrabRequest { id: 7, def: d.clone(), bones: now, ground, at: p0 })], 1.0 / 30.0);
        assert_eq!(w.gripping(), Some(7));
        for _ in 0..60 {
            w.run_all(vec![Request::Target(p0 + Vec3::new(0.0, 0.0, 70.0))], 1.0 / 30.0);
        }
        let gp = w.grip_point().unwrap();
        assert!(gp.z > p0.z + 30.0, "held up: {gp}");
        w.run_all(vec![Request::Release(None)], 1.0 / 30.0);
        assert!(w.gripping().is_none());
    }

    #[test]
    fn a_ragdoll_falls_onto_the_ground_and_freezes() {
        let d = RagdollDef::parse(TWO);
        let mut w = RagdollWorld::new();
        let bones = [Mat4::from_translation(Vec3::new(0.0, 0.0, 100.0)), Mat4::from_translation(Vec3::new(30.0, 0.0, 100.0))];
        let g = 500.0;
        let ground = [[Vec3::new(-g, -g, 0.0), Vec3::new(g, -g, 0.0), Vec3::new(g, g, 0.0)], [Vec3::new(-g, -g, 0.0), Vec3::new(g, g, 0.0), Vec3::new(-g, g, 0.0)]];
        assert_eq!(w.spawn(7, &d, &bones, Vec3::ZERO, &ground), 2);
        for _ in 0..(MAX_SECONDS * 30.0) as usize + 10 {
            w.update(1.0 / 30.0);
        }
        assert_eq!(w.moving(), 0, "frozen at the latest after MAX_SECONDS");
        let p = w.poses(7).expect("kept");
        for (_, m) in &p {
            let z = m.w_axis.z;
            assert!(z > 0.0 && z < 20.0, "lies on the ground, z {z}");
        }
        // The joint held: the second body's origin stays about 30 units from the first's.
        let d01 = (p[0].1.w_axis - p[1].1.w_axis).truncate().length();
        assert!((d01 - 30.0).abs() < 3.0, "joint length {d01}");
    }
}
