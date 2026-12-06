//! The player on foot: collision meshes of the cooked cells and interiors
//! (`nvv_cooked::collision`), streamed around the player, and a character made of three
//! spheres stacked into a capsule that walks, falls, jumps and slides along what it touches.
//! The landscape comes in as a height function (the cooked cells' heights). Pure Rust: runs
//! the same on the Vita and on the PC.

use glam::{Vec2, Vec3};
use nvv_cooked::collision::CollisionFile;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

/// Side of the buckets triangles are sorted into.
const BUCKET: f32 = 256.0;

pub struct Mesh {
    tris: Vec<[Vec3; 3]>,
    /// Triangles from this index on are see-through (`CollisionFile::see_through`).
    solid: u32,
    buckets: HashMap<(i32, i32), Vec<u32>>,
}

impl Mesh {
    pub fn from_file(f: &CollisionFile) -> Mesh {
        let o = Vec3::from(f.origin);
        let tris: Vec<[Vec3; 3]> = f.triangles.iter().map(|t| t.map(|p| Vec3::from(p) + o)).collect();
        let mut buckets: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (i, t) in tris.iter().enumerate() {
            let lo = t[0].min(t[1]).min(t[2]);
            let hi = t[0].max(t[1]).max(t[2]);
            let (x0, y0) = ((lo.x / BUCKET).floor() as i32, (lo.y / BUCKET).floor() as i32);
            let (x1, y1) = ((hi.x / BUCKET).floor() as i32, (hi.y / BUCKET).floor() as i32);
            if (x1 - x0) * (y1 - y0) > 4096 {
                continue; // a degenerate giant
            }
            for x in x0..=x1 {
                for y in y0..=y1 {
                    buckets.entry((x, y)).or_default().push(i as u32);
                }
            }
        }
        let solid = tris.len().saturating_sub(f.see_through as usize) as u32;
        Mesh { tris, solid, buckets }
    }

    pub fn triangle_count(&self) -> usize {
        self.tris.len()
    }

    /// Triangles whose buckets overlap the box (each at most once); for `sight`, not the
    /// see-through ones.
    fn near(&self, lo: Vec3, hi: Vec3, sight: bool, out: &mut Vec<[Vec3; 3]>, seen: &mut HashSet<u32>) {
        seen.clear();
        for x in (lo.x / BUCKET).floor() as i32..=(hi.x / BUCKET).floor() as i32 {
            for y in (lo.y / BUCKET).floor() as i32..=(hi.y / BUCKET).floor() as i32 {
                let Some(b) = self.buckets.get(&(x, y)) else { continue };
                for &i in b {
                    if !(sight && i >= self.solid) && seen.insert(i) {
                        let t = self.tris[i as usize];
                        let tlo = t[0].min(t[1]).min(t[2]);
                        let thi = t[0].max(t[1]).max(t[2]);
                        if tlo.cmple(hi).all() && thi.cmpge(lo).all() {
                            out.push(t);
                        }
                    }
                }
            }
        }
    }
}

/// Where the player is: outside (collision streamed per cell) or in one interior.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Exterior(u32),
    Interior(u32),
}

type Load = ((i32, i32), Option<Mesh>);

/// Collision meshes around the player.
pub struct CollisionWorld {
    dir: PathBuf,
    space: Space,
    cells: HashMap<(i32, i32), Option<Arc<Mesh>>>,
    pending: HashSet<(i32, i32)>,
    tx: Sender<(u64, Load)>,
    rx: Receiver<(u64, Load)>,
    /// Bumped on every space change: loads for an old space are dropped.
    epoch: u64,
    scratch: Vec<[Vec3; 3]>,
    seen: HashSet<u32>,
}

impl CollisionWorld {
    pub fn new(dir: &Path, space: Space) -> CollisionWorld {
        let (tx, rx) = channel();
        CollisionWorld { dir: dir.to_path_buf(), space, cells: HashMap::new(), pending: HashSet::new(), tx, rx, epoch: 0, scratch: Vec::new(), seen: HashSet::new() }
    }

    pub fn space(&self) -> Space {
        self.space
    }

    /// Switches to another space (a door); its collision streams in from `update`.
    pub fn set_space(&mut self, space: Space) {
        if space != self.space {
            self.space = space;
            self.cells.clear();
            self.pending.clear();
            self.epoch += 1;
        }
    }

    fn key(&self, p: Vec3) -> (i32, i32) {
        match self.space {
            Space::Exterior(_) => ((p.x / 4096.0).floor() as i32, (p.y / 4096.0).floor() as i32),
            Space::Interior(_) => (0, 0),
        }
    }

    /// Whether the collision where `p` stands is in (or known to be empty).
    pub fn ready(&self, p: Vec3) -> bool {
        self.cells.contains_key(&self.key(p))
    }

    /// Asks for the cells around `p` (3 × 3 outside, the interior inside) and takes in the
    /// ones read since; frees the far ones. `spawn` runs a job on a worker.
    pub fn update(&mut self, p: Vec3, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        while let Ok((epoch, (g, mesh))) = self.rx.try_recv() {
            if epoch == self.epoch {
                self.pending.remove(&g);
                self.cells.insert(g, mesh.map(Arc::new));
            }
        }
        let c = self.key(p);
        let reach = if matches!(self.space, Space::Exterior(_)) { 1 } else { 0 };
        self.cells.retain(|g, _| (g.0 - c.0).abs() <= reach + 1 && (g.1 - c.1).abs() <= reach + 1);
        for dy in -reach..=reach {
            for dx in -reach..=reach {
                let g = (c.0 + dx, c.1 + dy);
                if self.cells.contains_key(&g) || self.pending.contains(&g) {
                    continue;
                }
                self.pending.insert(g);
                let path = match self.space {
                    Space::Exterior(w) => nvv_cooked::collision::cell_path(&self.dir, w, g),
                    Space::Interior(cell) => nvv_cooked::collision::interior_path(&self.dir, cell),
                };
                let (tx, epoch) = (self.tx.clone(), self.epoch);
                spawn(Box::new(move || {
                    let mesh = std::fs::read(&path).ok().and_then(|b| CollisionFile::from_bytes(&b).ok()).map(|f| Mesh::from_file(&f));
                    let _ = tx.send((epoch, (g, mesh)));
                }));
            }
        }
    }

    /// Triangles loaded, for the log.
    pub fn triangle_count(&self) -> usize {
        self.cells.values().flatten().map(|m| m.triangle_count()).sum()
    }

    /// Whether the segment from `a` to `b` crosses no loaded collision triangle (a line of
    /// sight; the landscape is not in the collision and is left to the caller).
    ///
    /// Walked in pieces of a bucket's length, each against the triangles of its own box,
    /// until one is blocked: the box of a whole long diagonal took in most of a town
    /// (Goodsprings: 6 ms a ray at 500 MHz, device log 2026-12-02).
    pub fn segment_clear(&mut self, a: Vec3, b: Vec3) -> bool {
        self.clear_of(a, b, false)
    }

    /// [`Self::segment_clear`] for a shot or a look: through the see-through triangles
    /// (chain-link fences, grating), as Havok's TRANSPARENT_SMALL layer lets them by.
    pub fn sight_clear(&mut self, a: Vec3, b: Vec3) -> bool {
        self.clear_of(a, b, true)
    }

    /// [`Self::segment_first`] for a shot: through the see-through triangles.
    pub fn sight_first(&mut self, a: Vec3, b: Vec3) -> Option<(f32, Vec3)> {
        self.first_of(a, b, true)
    }

    /// [`Self::clearance_fraction`] of a sight ray (radius zero): through the see-through
    /// triangles.
    pub fn sight_fraction(&mut self, a: Vec3, b: Vec3, extra: &[[Vec3; 3]]) -> f32 {
        self.fraction_of(a, b, 0.0, extra, true)
    }

    fn clear_of(&mut self, a: Vec3, b: Vec3, sight: bool) -> bool {
        let d = b - a;
        let steps = (d.length() / BUCKET).ceil().max(1.0) as usize;
        let mut blocked = false;
        for k in 0..steps {
            let (p, q) = (a + d * (k as f32 / steps as f32), a + d * ((k + 1) as f32 / steps as f32));
            let tris = self.gather_for(p.min(q) - Vec3::splat(1.0), p.max(q) + Vec3::splat(1.0), sight);
            blocked = tris.iter().any(|t| segment_hits(a, d, t));
            self.scratch = tris;
            if blocked {
                break;
            }
        }
        !blocked
    }

    /// Where the segment from `a` to `b` first crosses a loaded collision triangle: the
    /// fraction of the way (0 to 1) and the triangle's unit normal turned against the
    /// segment (a projectile's bounce, a blast's surface). The landscape is the caller's.
    pub fn segment_first(&mut self, a: Vec3, b: Vec3) -> Option<(f32, Vec3)> {
        self.first_of(a, b, false)
    }

    fn first_of(&mut self, a: Vec3, b: Vec3, sight: bool) -> Option<(f32, Vec3)> {
        let tris = self.gather_for(a.min(b) - Vec3::splat(1.0), a.max(b) + Vec3::splat(1.0), sight);
        let d = b - a;
        let mut best: Option<(f32, Vec3)> = None;
        for t in &tris {
            if let Some(k) = segment_at(a, d, t) {
                if best.is_none_or(|x| k < x.0) {
                    let n = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or(Vec3::Z);
                    best = Some((k, if n.dot(d) > 0.0 { -n } else { n }));
                }
            }
        }
        self.scratch = tris;
        best
    }

    /// First obstruction along the centre line or the edges of the camera's clearance.
    /// A radius of zero is a sight ray. Extra solids are the moving objects near the player.
    pub fn clearance_fraction(&mut self, a: Vec3, b: Vec3, radius: f32, extra: &[[Vec3; 3]]) -> f32 {
        self.fraction_of(a, b, radius, extra, false)
    }

    fn fraction_of(&mut self, a: Vec3, b: Vec3, radius: f32, extra: &[[Vec3; 3]], sight: bool) -> f32 {
        let pad = Vec3::splat(radius.max(1.0));
        let tris = self.gather_for(a.min(b) - pad, a.max(b) + pad, sight);
        let d = b - a;
        let side = d.cross(Vec3::Z).normalize_or(Vec3::X);
        let up = side.cross(d).normalize_or(Vec3::Z);
        let offsets = [Vec3::ZERO, side * radius, -side * radius, up * radius, -up * radius];
        let rays = if radius > 0.0 { &offsets[..] } else { &offsets[..1] };
        let mut first = 1.0f32;
        for t in tris.iter().chain(extra) {
            for &offset in rays {
                if let Some(at) = segment_at(a, d + offset, t) {
                    first = first.min(at);
                }
            }
        }
        self.scratch = tris;
        first
    }

    /// The loaded collision triangles touching the box `lo`..`hi` (the ground a ragdoll
    /// falls on; the landscape is not among them).
    pub fn triangles_in(&mut self, lo: Vec3, hi: Vec3) -> Vec<[Vec3; 3]> {
        let t = self.gather(lo, hi);
        let out = t.clone();
        self.scratch = t;
        out
    }

    fn gather(&mut self, lo: Vec3, hi: Vec3) -> Vec<[Vec3; 3]> {
        self.gather_for(lo, hi, false)
    }

    fn gather_for(&mut self, lo: Vec3, hi: Vec3, sight: bool) -> Vec<[Vec3; 3]> {
        let mut out = std::mem::take(&mut self.scratch);
        out.clear();
        for m in self.cells.values().flatten() {
            m.near(lo, hi, sight, &mut out, &mut self.seen);
        }
        out
    }
}

/// Where along the segment `a`..`a + d` (0 to 1) it crosses triangle `t`, if it does
/// (Möller–Trumbore, both faces).
fn segment_at(a: Vec3, d: Vec3, t: &[Vec3; 3]) -> Option<f32> {
    let (e1, e2) = (t[1] - t[0], t[2] - t[0]);
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-8 {
        return None;
    }
    let inv = 1.0 / det;
    let s = a - t[0];
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let k = e2.dot(q) * inv;
    (0.0..=1.0).contains(&k).then_some(k)
}

/// Whether the segment `a`..`a + d` crosses triangle `t` (Möller–Trumbore, both faces).
fn segment_hits(a: Vec3, d: Vec3, t: &[Vec3; 3]) -> bool {
    let (e1, e2) = (t[1] - t[0], t[2] - t[0]);
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-8 {
        return false;
    }
    let inv = 1.0 / det;
    let s = a - t[0];
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return false;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return false;
    }
    let k = e2.dot(q) * inv;
    (0.0..=1.0).contains(&k)
}

/// The closest point of a triangle to `p` [documented: Ericson, Real-Time Collision
/// Detection, 5.1.5].
fn closest_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let denom = 1.0 / (va + vb + vc);
    a + ab * (vb * denom) + ac * (vc * denom)
}

/// The player's body.
#[derive(Clone, Copy, Debug)]
pub struct Character {
    /// Feet.
    pub pos: Vec3,
    pub vel: Vec3,
    pub on_ground: bool,
    pub swimming: bool,
    step_lift: StepLift,
    /// The player's size against the default capsule and eye (race height × reference
    /// scale: 0.4 the FO3 baby, 0.8 a child race); radius, spheres and eye follow it.
    pub scale: f32,
}

/// Water depths from NVForever's character controller. The separate wading threshold
/// lets a swimmer put their feet down on a bank without immediately starting to swim again.
const SWIM_DEPTH: f32 = 100.0;
const WADE_DEPTH: f32 = 115.0;
const FLOAT_DEPTH: f32 = 102.5;
const SINK_SPEED: f32 = 12.1;
pub const SWIM_SPEED: f32 = 339.0;

#[derive(Clone, Copy, Debug, Default)]
pub struct SwimInput {
    /// Requested velocity with the view's pitch applied, in world units per second.
    pub velocity: Vec3,
    /// Held jump brings the swimmer to the surface.
    pub ascend: bool,
}

/// The rendered height over a step. Adapted from NVForever's three-stage StepLift.
/// Collision, interaction rays and footstep distances still use the physical position.
#[derive(Clone, Copy, Debug, Default)]
struct StepLift {
    stages: [f32; 3],
    slope_speed: f32,
}

impl StepLift {
    fn update(&mut self, delta: Vec3, grounded: bool, dt: f32) {
        if delta.z.abs() > 48.0 || !grounded {
            *self = Self::default();
            return;
        }
        let horizontal = delta.truncate().length();
        let expected = self.slope_speed * dt;
        for stage in &mut self.stages {
            *stage = (*stage - (delta.z - expected)).clamp(-48.0, 48.0);
        }
        let u = (22.0 * horizontal / dt / 250.0).clamp(10.0, 22.0) * dt;
        let decay = (-u).exp();
        let [a, b, c] = self.stages;
        self.stages = [a * decay, (b + u * a) * decay, (c + u * b + u * u * 0.5 * a) * decay];
        let limit = horizontal * 0.4;
        let sample = delta.z.clamp(expected - limit, expected + limit) / dt;
        let bound = 2.0 * horizontal / dt;
        self.slope_speed = (self.slope_speed + (sample - self.slope_speed) * (dt / 0.2).min(1.0)).clamp(-bound, bound);
    }
}

/// Sizes and speeds (game units, seconds).
pub const RADIUS: f32 = 20.0;
pub const HEIGHT: f32 = 128.0;
pub const EYE: f32 = 118.0;
/// Running forward, game units a second: 344 measured in the game (a level-1 character,
/// Speed Mult 100) [observed by NVForever, engine/nvf-play/src/player.rs `MoveSpeeds`].
pub const RUN_SPEED: f32 = 344.0;
/// Backwards and crouched, shares of the speed: 272.8 and 197.7 against 344 measured in the
/// game [observed by NVForever, player.rs `BACK_SPEED_FRACTION`, `SNEAK_SPEED_FRACTION`].
pub const BACK_FRACTION: f32 = 272.8 / 344.0;
pub const SNEAK_FRACTION: f32 = 197.7 / 344.0;
/// 9.8 m/s² at ~70 game units a metre.
pub const GRAVITY: f32 = 686.0;
/// Take-off speed for a ~64-unit jump.
pub const JUMP_SPEED: f32 = 296.0;
/// Down slopes and steps up to this are followed without leaving the ground.
pub const SNAP: f32 = 24.0;
/// Obstacles up to this high are stepped onto (stairs, porches, kerbs).
pub const STEP_UP: f32 = 30.0;
/// Faces whose normal rises more than this (z) are ground; steeper ones are walls.
const GROUND_NZ: f32 = 0.65;

/// The capsule's spheres, as heights of their centres above the feet.
pub const SPHERES: [f32; 3] = [RADIUS, HEIGHT * 0.5, HEIGHT - RADIUS];

/// The 12 triangles of a box about `centre` whose half sizes lie along `axes` (each axis
/// scaled by its half size): a loose object the player walks against.
pub fn box_triangles(centre: Vec3, axes: [Vec3; 3], out: &mut Vec<[Vec3; 3]>) {
    let corner = |sx: f32, sy: f32, sz: f32| centre + axes[0] * sx + axes[1] * sy + axes[2] * sz;
    // Each face as its four corners, in order round it.
    for k in 0..3 {
        let (a, b) = ((k + 1) % 3, (k + 2) % 3);
        for side in [-1.0f32, 1.0] {
            let mut q = [Vec3::ZERO; 4];
            for (n, (u, w)) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].into_iter().enumerate() {
                let mut c = [0.0f32; 3];
                c[k] = side;
                c[a] = u;
                c[b] = w;
                q[n] = corner(c[0], c[1], c[2]);
            }
            out.push([q[0], q[1], q[2]]);
            out.push([q[0], q[2], q[3]]);
        }
    }
}

/// The point of a box (as [`box_triangles`] takes it) nearest `p`.
pub fn box_closest(p: Vec3, centre: Vec3, axes: [Vec3; 3]) -> Vec3 {
    let d = p - centre;
    let mut q = centre;
    for a in axes {
        let len2 = a.length_squared();
        if len2 < 1e-8 {
            continue;
        }
        // Along this axis, in units of its half size, held within the box.
        let t = (d.dot(a) / len2).clamp(-1.0, 1.0);
        q += a * t;
    }
    q
}

/// Pushes the capsule out of the triangles: ground faces lift it (and stop its fall), walls
/// and steep faces push it only sideways or down, taking the velocity into them away.
/// Returns the contacts.
fn resolve(pos: &mut Vec3, tris: &[[Vec3; 3]], vel: &mut Vec3, on_ground: &mut bool, s: f32) -> u32 {
    let mut contacts = 0;
    for _ in 0..3 {
        let mut pushed = false;
        for z in SPHERES.map(|z| z * s) {
            for t in tris {
                let c = *pos + Vec3::new(0.0, 0.0, z);
                let q = closest_on_triangle(c, t[0], t[1], t[2]);
                let d = c - q;
                let dist = d.length();
                if dist >= RADIUS * s || dist < 1e-4 {
                    continue;
                }
                let n = d / dist;
                contacts += 1;
                pushed = true;
                if n.z > GROUND_NZ {
                    *pos += n * (RADIUS * s - dist);
                    *on_ground = true;
                    vel.z = vel.z.max(0.0);
                } else {
                    let mut corr = n * (RADIUS * s - dist);
                    corr.z = corr.z.min(0.0);
                    *pos += corr;
                    let into = vel.dot(n);
                    if into < 0.0 {
                        *vel -= n * into;
                    }
                }
            }
        }
        if !pushed {
            break;
        }
    }
    contacts
}

/// Whether the capsule at `pos` overlaps any triangle.
fn penetrates(pos: Vec3, tris: &[[Vec3; 3]], s: f32) -> bool {
    SPHERES.map(|z| z * s).iter().any(|&z| {
        let c = pos + Vec3::new(0.0, 0.0, z);
        tris.iter().any(|t| (c - closest_on_triangle(c, t[0], t[1], t[2])).length_squared() < (RADIUS * s - 0.5).powi(2))
    })
}

/// Probe a short drop, stopping at the first support the capsule can stand on.
fn support_below(from: Vec3, drop: f32, tris: &[[Vec3; 3]], terrain: &dyn Fn(f32, f32) -> Option<f32>, s: f32) -> Option<Vec3> {
    let probes = (drop / 6.0).ceil() as u32;
    for k in 1..=probes {
        let mut feet = from - Vec3::Z * (drop * k as f32 / probes as f32);
        let mut grounded = false;
        let mut velocity = Vec3::ZERO;
        resolve(&mut feet, tris, &mut velocity, &mut grounded, s);
        if let Some(z) = terrain(feet.x, feet.y).filter(|&z| z <= from.z && feet.z <= z) {
            feet.z = z;
            grounded = true;
        }
        if grounded && feet.z <= from.z + 0.5 && !penetrates(feet, tris, s) {
            return Some(feet);
        }
    }
    None
}

/// What one step did (for the log).
#[derive(Clone, Copy, Debug, Default)]
pub struct StepInfo {
    pub contacts: u32,
    pub triangles: u32,
    /// The step had pushed the capsule into a wall (walls closer than its radius on both
    /// sides, where it was not before) and was undone: from here, to there.
    pub walled: Option<(Vec3, Vec3)>,
}

/// Whether the capsule at `feet` stands inside a wall: `tris` closer than its radius on
/// both sides along x or along y, at its middle. The cooked walls are hollow slabs with no
/// floor inside; a capsule pushed into one falls through (Doc Mitchell's house, 2026-12-02).
fn walled_in(feet: Vec3, tris: &[[Vec3; 3]], s: f32) -> bool {
    let c = feet + Vec3::Z * (HEIGHT * 0.5 * s);
    let r = RADIUS * s + 1.0;
    let shut = |d: Vec3| tris.iter().any(|t| segment_hits(c, d * r, t));
    (shut(Vec3::X) && shut(-Vec3::X)) || (shut(Vec3::Y) && shut(-Vec3::Y))
}

impl Character {
    pub fn new(feet: Vec3) -> Character {
        Character { pos: feet, vel: Vec3::ZERO, on_ground: false, swimming: false, step_lift: StepLift::default(), scale: 1.0 }
    }

    pub fn eye(&self) -> Vec3 {
        self.pos + Vec3::new(0.0, 0.0, EYE * self.scale)
    }

    pub fn draw_offset(&self) -> Vec3 {
        Vec3::Z * self.step_lift.stages[2]
    }

    /// Moves for `dt` seconds wanting horizontal velocity `want` (game units a second) and a
    /// jump. `ground(x, y)` gives the landscape's height where it is known. Without the
    /// collision or the ground where it stands loaded, it does not fall.
    pub fn step(&mut self, world: &mut CollisionWorld, ground: &dyn Fn(f32, f32) -> Option<f32>, want: Vec2, jump: bool, dt: f32) -> StepInfo {
        self.step_among(world, &[], ground, want, jump, dt)
    }

    /// [`Character::step`] with `extra` triangles that stand in the way as well (the boxes
    /// of the loose objects near the player: barrels, crates).
    pub fn step_among(&mut self, world: &mut CollisionWorld, extra: &[[Vec3; 3]], ground: &dyn Fn(f32, f32) -> Option<f32>, want: Vec2, jump: bool, dt: f32) -> StepInfo {
        self.step_with_water(world, extra, ground, &|_, _| None, want, jump, SwimInput::default(), dt)
    }

    /// Uses the same collision geometry on land and in water. The water query is independent
    /// of the floor: a flooded cell can contain both deep pools and dry ground.
    #[allow(clippy::too_many_arguments)]
    pub fn step_with_water(
        &mut self, world: &mut CollisionWorld, extra: &[[Vec3; 3]],
        ground: &dyn Fn(f32, f32) -> Option<f32>, water: &dyn Fn(f32, f32) -> Option<f32>,
        want: Vec2, jump: bool, swim: SwimInput, dt: f32,
    ) -> StepInfo {
        let mut info = StepInfo::default();
        if dt <= 0.0 {
            return info;
        }
        let dt = dt.min(0.1);
        let before = self.pos;
        let interior = matches!(world.space, Space::Interior(_));
        let terrain = |x: f32, y: f32| if interior { None } else { ground(x, y) };
        let loaded = world.ready(self.pos) && (interior || terrain(self.pos.x, self.pos.y).is_some());
        if !loaded {
            self.step_lift = StepLift::default();
            self.vel = if self.swimming { Vec3::ZERO } else { want.extend(0.0) };
            self.pos += self.vel * dt;
            return info;
        }
        let surface = water(self.pos.x, self.pos.y);
        let depth = surface.map_or(f32::NEG_INFINITY, |z| z - self.pos.z);
        let swim_here = if self.on_ground { depth >= WADE_DEPTH } else { self.swimming || depth >= SWIM_DEPTH };
        self.swimming = surface.is_some() && swim_here;
        if let Some(surface) = surface.filter(|_| self.swimming) {
            let to_float = surface - FLOAT_DEPTH - self.pos.z;
            self.vel = swim.velocity;
            if swim.ascend {
                self.vel.z = self.vel.z.max(120.0);
            }
            if self.vel.z > 0.0 {
                self.vel.z = self.vel.z.min(to_float.max(0.0) / dt);
            }
            if self.vel.z >= 0.0 && to_float < 0.0 {
                self.vel.z = (to_float / dt).max(-SINK_SPEED);
            }
        } else {
            self.vel.x = want.x;
            self.vel.y = want.y;
            if self.on_ground && jump {
                self.vel.z = JUMP_SPEED;
                self.on_ground = false;
            }
            self.vel.z -= GRAVITY * dt;
        }
        let was_on_ground = self.on_ground && !self.swimming;
        let travel = self.vel * dt;
        let steps = ((travel.length() / (RADIUS * 0.5)).ceil() as usize).clamp(1, 16);
        // Triangles around the whole move.
        let lo = self.pos.min(self.pos + travel) - Vec3::new(RADIUS + 8.0, RADIUS + 8.0, SNAP + 8.0);
        let hi = self.pos.max(self.pos + travel) + Vec3::new(RADIUS + 8.0, RADIUS + 8.0, HEIGHT + STEP_UP + 8.0);
        let mut tris = world.gather(lo, hi);
        tris.extend(extra.iter().filter(|t| {
            let (a, b) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
            a.cmple(hi).all() && b.cmpge(lo).all()
        }));
        info.triangles = tris.len() as u32;
        self.on_ground = false;
        let hstep = Vec3::new(travel.x, travel.y, 0.0) / steps as f32;
        let vstep = travel.z / steps as f32;
        for _ in 0..steps {
            // Across: walls and steep faces stop it; a low obstacle is stepped onto.
            let start = self.pos;
            let mut p = start + hstep;
            if self.swimming && terrain(p.x, p.y).is_some_and(|z| z - start.z > STEP_UP) {
                p = start;
            }
            let mut v = self.vel;
            info.contacts += resolve(&mut p, &tris, &mut v, &mut self.on_ground, self.scale);
            let along = (p - start).dot(hstep);
            if was_on_ground && hstep.length_squared() > 0.01 && along < 0.5 * hstep.length_squared() {
                let raised = start + Vec3::Z * STEP_UP;
                let across = raised + hstep;
                let clear = (1..=3).all(|i| !penetrates(start.lerp(raised, i as f32 / 3.0), &tris, self.scale))
                    && !penetrates(across, &tris, self.scale);
                if clear {
                    if let Some(top) = support_below(across, STEP_UP, &tris, &terrain, self.scale) {
                        if top.z > start.z + 0.5 && (top - start).dot(hstep) > along {
                            p = top;
                            v = self.vel;
                            self.on_ground = true;
                        }
                    }
                }
            }
            self.pos = p;
            self.vel = v;
            // Down (or up): ground holds it, steep faces let it slide.
            self.pos.z += vstep;
            info.contacts += resolve(&mut self.pos, &tris, &mut self.vel, &mut self.on_ground, self.scale);
            if let Some(h) = terrain(self.pos.x, self.pos.y) {
                if self.pos.z <= h {
                    self.pos.z = h;
                    self.on_ground = true;
                    self.vel.z = self.vel.z.max(0.0);
                }
            }
        }
        // Stay on the ground going down slopes and small steps.
        if was_on_ground && !self.on_ground && self.vel.z <= 0.0 {
            if let Some(feet) = support_below(self.pos, SNAP, &tris, &terrain, self.scale) {
                self.pos = feet;
                self.on_ground = true;
                self.vel.z = 0.0;
            }
        }
        let depth = water(self.pos.x, self.pos.y).map(|z| z - self.pos.z);
        self.swimming = depth.is_some_and(|depth| {
            if self.on_ground { depth >= WADE_DEPTH } else { self.swimming || depth >= SWIM_DEPTH }
        });
        // Pushed into a wall (by something moving into it: the walls cannot be walked into)?
        // Back where it was, before it falls through the hollow inside.
        if self.pos != before && walled_in(self.pos, &tris, self.scale) && !walled_in(before, &tris, self.scale) {
            info.walled = Some((before, self.pos));
            self.pos = before;
            self.vel = Vec3::new(0.0, 0.0, self.vel.z.max(0.0));
            self.on_ground = was_on_ground;
        }
        self.step_lift.update(self.pos - before, !self.swimming && was_on_ground && self.on_ground, dt);
        world.scratch = tris;
        info
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_segment_through_a_wall_is_blocked() {
        // A wall in the plane y = 0, from x -100 to 100, z 0 to 200.
        let wall = [[Vec3::new(-100.0, 0.0, 0.0), Vec3::new(100.0, 0.0, 0.0), Vec3::new(100.0, 0.0, 200.0)], [Vec3::new(-100.0, 0.0, 0.0), Vec3::new(100.0, 0.0, 200.0), Vec3::new(-100.0, 0.0, 200.0)]];
        let through = |a: Vec3, b: Vec3| wall.iter().any(|t| segment_hits(a, b - a, t));
        assert!(through(Vec3::new(0.0, -50.0, 100.0), Vec3::new(0.0, 50.0, 100.0)));
        assert!(!through(Vec3::new(0.0, -50.0, 300.0), Vec3::new(0.0, 50.0, 300.0)), "over it");
        assert!(!through(Vec3::new(0.0, -50.0, 100.0), Vec3::new(0.0, -10.0, 100.0)), "short of it");
        assert!(!through(Vec3::new(200.0, -50.0, 100.0), Vec3::new(200.0, 50.0, 100.0)), "beside it");
    }

    #[test]
    fn a_long_sight_line_is_walked_in_pieces() {
        let mut w = floor_world();
        // 900 units across the wall at x = 100: four pieces, the wall in the third.
        assert!(!w.segment_clear(Vec3::new(-450.0, -200.0, 100.0), Vec3::new(450.0, 200.0, 120.0)));
        assert!(!w.segment_clear(Vec3::new(450.0, 200.0, 120.0), Vec3::new(-450.0, -200.0, 100.0)), "either way");
        assert!(w.segment_clear(Vec3::new(-450.0, -200.0, 350.0), Vec3::new(450.0, 200.0, 360.0)), "over it");
        assert!(w.segment_clear(Vec3::new(-450.0, -200.0, 100.0), Vec3::new(90.0, 200.0, 120.0)), "short of it");
    }

    #[test]
    fn camera_edge_detects_an_offset_moving_obstacle() {
        let mut w = floor_world();
        let mut door = Vec::new();
        box_triangles(Vec3::new(55.0, 5.0, 100.0), [Vec3::X, Vec3::Y, Vec3::Z * 45.0], &mut door);
        let a = Vec3::new(0.0, 0.0, 100.0);
        let b = Vec3::new(90.0, 0.0, 100.0);
        assert_eq!(w.clearance_fraction(a, b, 0.0, &door), 1.0);
        assert!(w.clearance_fraction(a, b, 10.0, &door) < 0.65);
    }

    #[test]
    fn closest_point_inside_and_at_corner() {
        let (a, b, c) = (Vec3::ZERO, Vec3::X * 10.0, Vec3::Y * 10.0);
        assert!((closest_on_triangle(Vec3::new(2.0, 2.0, 5.0), a, b, c) - Vec3::new(2.0, 2.0, 0.0)).length() < 1e-5);
        assert!((closest_on_triangle(Vec3::new(-5.0, -5.0, 1.0), a, b, c) - a).length() < 1e-5);
    }

    fn floor_world() -> CollisionWorld {
        let f = CollisionFile {
            origin: [0.0; 3],
            triangles: vec![
                [[-500.0, -500.0, 0.0], [500.0, -500.0, 0.0], [500.0, 500.0, 0.0]],
                [[-500.0, -500.0, 0.0], [500.0, 500.0, 0.0], [-500.0, 500.0, 0.0]],
                // A wall across x = 100.
                [[100.0, -500.0, 0.0], [100.0, 500.0, 0.0], [100.0, 500.0, 300.0]],
                [[100.0, -500.0, 0.0], [100.0, 500.0, 300.0], [100.0, -500.0, 300.0]],
            ],
            see_through: 0,
        };
        let mut w = CollisionWorld::new(Path::new("."), Space::Interior(1));
        w.cells.insert((0, 0), Some(Arc::new(Mesh::from_file(&f))));
        w
    }

    #[test]
    fn inside_a_hollow_wall_is_told_from_beside_it() {
        // A wall 34 thick across y = 0..34 (its two faces), 300 high.
        let mut tris = Vec::new();
        for y in [0.0, 34.0] {
            tris.push([Vec3::new(-500.0, y, 0.0), Vec3::new(500.0, y, 0.0), Vec3::new(500.0, y, 300.0)]);
            tris.push([Vec3::new(-500.0, y, 0.0), Vec3::new(500.0, y, 300.0), Vec3::new(-500.0, y, 300.0)]);
        }
        assert!(walled_in(Vec3::new(0.0, 17.0, 0.0), &tris, 1.0));
        assert!(!walled_in(Vec3::new(0.0, -20.0, 0.0), &tris, 1.0));
        assert!(!walled_in(Vec3::new(0.0, 54.0, 0.0), &tris, 1.0));
    }

    #[test]
    fn a_chain_link_fence_stops_the_player_but_not_a_shot() {
        let f = CollisionFile {
            origin: [0.0; 3],
            triangles: vec![
                [[-500.0, -500.0, 0.0], [500.0, -500.0, 0.0], [500.0, 500.0, 0.0]],
                [[-500.0, -500.0, 0.0], [500.0, 500.0, 0.0], [-500.0, 500.0, 0.0]],
                // A see-through fence across x = 100.
                [[100.0, -500.0, 0.0], [100.0, 500.0, 0.0], [100.0, 500.0, 300.0]],
                [[100.0, -500.0, 0.0], [100.0, 500.0, 300.0], [100.0, -500.0, 300.0]],
            ],
            see_through: 2,
        };
        let mut w = CollisionWorld::new(Path::new("."), Space::Interior(1));
        w.cells.insert((0, 0), Some(Arc::new(Mesh::from_file(&f))));
        let (a, b) = (Vec3::new(0.0, 0.0, 100.0), Vec3::new(300.0, 0.0, 100.0));
        assert!(!w.segment_clear(a, b));
        assert!(w.sight_clear(a, b));
        assert!(w.segment_first(a, b).is_some());
        assert!(w.sight_first(a, b).is_none());
        assert!(w.sight_fraction(a, b, &[]) >= 1.0);
        // The floor still stops a shot.
        assert!(w.sight_first(a, Vec3::new(0.0, 0.0, -50.0)).is_some());
        let mut c = Character::new(Vec3::new(0.0, 0.0, 1.0));
        let none = |_: f32, _: f32| None;
        for _ in 0..90 {
            c.step(&mut w, &none, Vec2::new(200.0, 0.0), false, 1.0 / 30.0);
        }
        assert!(c.pos.x < 100.0 - RADIUS + 1.0, "walked through the fence: {:?}", c.pos);
    }

    #[test]
    fn a_box_stops_the_player_and_holds_it_up() {
        let mut w = floor_world();
        let none = |_: f32, _: f32| None;
        // A barrel-sized box (half 30, 30, 45) standing on the floor at x = 0, y = 60.
        let mut boxes = Vec::new();
        box_triangles(Vec3::new(0.0, 60.0, 45.0), [Vec3::X * 30.0, Vec3::Y * 30.0, Vec3::Z * 45.0], &mut boxes);
        assert_eq!(boxes.len(), 12);
        let mut c = Character::new(Vec3::new(0.0, -100.0, 1.0));
        for _ in 0..90 {
            c.step_among(&mut w, &boxes, &none, Vec2::new(0.0, 200.0), false, 1.0 / 30.0);
        }
        // Stopped at its near face (y = 30) less the radius, not walked through.
        assert!(c.pos.y < 30.0 - RADIUS + 1.0 && c.pos.y > -30.0, "{:?}", c.pos);
        // Dropped onto its top, it stands there.
        let mut c = Character::new(Vec3::new(0.0, 60.0, 120.0));
        for _ in 0..60 {
            c.step_among(&mut w, &boxes, &none, Vec2::ZERO, false, 1.0 / 30.0);
        }
        assert!((c.pos.z - 90.0).abs() < 2.0 && c.on_ground, "{:?}", c.pos);
    }

    #[test]
    fn closest_point_of_a_turned_box() {
        let r = glam::Quat::from_rotation_z(std::f32::consts::FRAC_PI_4);
        let axes = [r * Vec3::X * 10.0, r * Vec3::Y * 10.0, Vec3::Z * 5.0];
        let q = box_closest(Vec3::new(100.0, 0.0, 0.0), Vec3::ZERO, axes);
        // The corner along +x of a square turned 45 degrees is 10 * sqrt 2 out.
        assert!((q.x - 10.0 * 2f32.sqrt()).abs() < 1e-3 && q.y.abs() < 1e-3, "{q:?}");
        assert_eq!(box_closest(Vec3::new(1.0, 1.0, 1.0), Vec3::ZERO, axes), Vec3::new(1.0, 1.0, 1.0));
    }

    #[test]
    fn climbs_stairs_of_15_units() {
        let mut tris = vec![
            [[-500.0, -500.0, 0.0], [500.0, -500.0, 0.0], [500.0, 500.0, 0.0]],
            [[-500.0, -500.0, 0.0], [500.0, 500.0, 0.0], [-500.0, 500.0, 0.0]],
        ];
        // Five steps, 15 high and 30 deep, from x = 50.
        for k in 0..5 {
            let (x0, x1, z) = (50.0 + 30.0 * k as f32, 500.0, 15.0 * (k + 1) as f32);
            tris.push([[x0, -200.0, z], [x1, -200.0, z], [x1, 200.0, z]]);
            tris.push([[x0, -200.0, z], [x1, 200.0, z], [x0, 200.0, z]]);
            tris.push([[x0, -200.0, z - 15.0], [x0, 200.0, z - 15.0], [x0, 200.0, z]]);
            tris.push([[x0, -200.0, z - 15.0], [x0, 200.0, z], [x0, -200.0, z]]);
        }
        let mut w = CollisionWorld::new(Path::new("."), Space::Interior(1));
        w.cells.insert((0, 0), Some(Arc::new(Mesh::from_file(&CollisionFile { origin: [0.0; 3], triangles: tris, see_through: 0 }))));
        let mut c = Character::new(Vec3::new(0.0, 0.0, 1.0));
        let none = |_: f32, _: f32| None;
        for _ in 0..90 {
            c.step(&mut w, &none, Vec2::new(150.0, 0.0), false, 1.0 / 30.0);
        }
        assert!(c.pos.x > 250.0 && (c.pos.z - 75.0).abs() < 2.0, "{:?}", c.pos);
    }

    #[test]
    fn small_drop_onto_an_interior_floor_stays_grounded() {
        let mut w = floor_world();
        let mut platform = Vec::new();
        box_triangles(Vec3::new(-200.0, 0.0, 9.0), [Vec3::X * 35.0, Vec3::Y * 80.0, Vec3::Z * 9.0], &mut platform);
        let mut c = Character::new(Vec3::new(-200.0, 0.0, 18.0));
        let none = |_: f32, _: f32| None;
        c.step_among(&mut w, &platform, &none, Vec2::ZERO, false, 1.0 / 30.0);
        assert!(c.on_ground);
        for _ in 0..12 {
            c.step_among(&mut w, &platform, &none, Vec2::new(240.0, 0.0), false, 1.0 / 30.0);
            assert!(c.on_ground, "lost footing at {:?}", c.pos);
        }
        assert!((c.pos.z).abs() < 0.5);
        assert!(c.draw_offset().z > 0.0, "the lowered feet and the camera should be at different heights");
    }

    #[test]
    fn diving_and_ascending_use_the_same_water_surface() {
        let mut w = CollisionWorld::new(Path::new("."), Space::Exterior(1));
        w.cells.insert((0, 0), None);
        let terrain = |_, _| Some(-300.0);
        let water = |_, _| Some(120.0);
        let mut c = Character::new(Vec3::new(100.0, 100.0, 70.0));
        for _ in 0..30 {
            c.step_with_water(&mut w, &[], &terrain, &water, Vec2::ZERO, false, SwimInput::default(), 1.0 / 30.0);
        }
        assert!(c.swimming);
        let start = c.pos.z;
        for _ in 0..30 {
            let dive = SwimInput { velocity: -Vec3::Z * 100.0, ascend: false };
            c.step_with_water(&mut w, &[], &terrain, &water, Vec2::ZERO, false, dive, 1.0 / 30.0);
        }
        assert!(c.pos.z < start - 90.0 && c.eye().z < 120.0);
        for _ in 0..60 {
            let ascend = SwimInput { velocity: Vec3::ZERO, ascend: true };
            c.step_with_water(&mut w, &[], &terrain, &water, Vec2::ZERO, false, ascend, 1.0 / 30.0);
        }
        assert!(c.swimming && c.eye().z > 120.0);
        assert!((c.pos.z - (120.0 - FLOAT_DEPTH)).abs() < 0.1);
    }

    #[test]
    fn a_swimmer_can_walk_out_via_a_shallow_bank() {
        let mut w = CollisionWorld::new(Path::new("."), Space::Exterior(1));
        w.cells.insert((0, 0), None);
        let terrain = |x: f32, _| Some((x - 215.0) * 0.4);
        let water = |x: f32, _| (x < 275.0).then_some(120.0);
        let mut c = Character::new(Vec3::new(100.0, 100.0, 120.0 - FLOAT_DEPTH));
        for _ in 0..51 {
            let forward = SwimInput { velocity: Vec3::X * 140.0, ascend: false };
            c.step_with_water(&mut w, &[], &terrain, &water, Vec2::X * 140.0, false, forward, 1.0 / 30.0);
        }
        assert!(c.pos.x > 300.0 && c.on_ground && !c.swimming, "{:?}", c.pos);
    }

    #[test]
    fn falls_onto_floor_and_stops_at_wall() {
        let mut w = floor_world();
        let mut c = Character::new(Vec3::new(0.0, 0.0, 50.0));
        let none = |_: f32, _: f32| None;
        for _ in 0..60 {
            c.step(&mut w, &none, Vec2::ZERO, false, 1.0 / 30.0);
        }
        assert!(c.on_ground && c.pos.z.abs() < 1.0, "{:?}", c.pos);
        for _ in 0..60 {
            c.step(&mut w, &none, Vec2::new(RUN_SPEED, 0.0), false, 1.0 / 30.0);
        }
        assert!(c.pos.x <= 100.0 - RADIUS + 0.5 && c.pos.x > 70.0, "{:?}", c.pos);
        // Jumps and lands.
        c.step(&mut w, &none, Vec2::ZERO, true, 1.0 / 30.0);
        assert!(c.pos.z > 5.0 && !c.on_ground);
        for _ in 0..60 {
            c.step(&mut w, &none, Vec2::ZERO, false, 1.0 / 30.0);
        }
        assert!(c.on_ground && c.pos.z.abs() < 1.0);
    }
}
