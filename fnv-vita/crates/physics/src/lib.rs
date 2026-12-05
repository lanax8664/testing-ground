//! Small deterministic rigid-body solver for the fnv-vita runtime.
//!
//! Coordinates use +Y as up. Quaternions are [x, y, z, w]. Convex-hull
//! vertices are local-space points; `ConvexHull::new` recentres them around
//! their arithmetic mean and precomputes supporting planes and edges.
//!
//! `step` reuses its contact storage and fixed-size BVH traversal stacks. The
//! solver deliberately has no parallel work or hash-based iteration.
//!
//! Mass properties are analytic for spheres and boxes; hull inertia uses the
//! hull's local AABB as a box approximation. Hull-vs-polyhedron and hull-vs-
//! static-triangle contacts use SAT; sphere-vs-hull body contacts use a
//! conservative hull bounding sphere. Contact storage is capped at 8,192
//! contacts per substep; excess contacts are deterministically omitted.
//! Default friction/restitution are 0.4/0.4, matching the common values
//! documented for FNV NIF rigid bodies. Exact per-NIF material values can be
//! supplied with `World::set_material`; New Vegas' restitution quirks are not
//! emulated by this simplified solver.
//!
//! Run the regular tests with `cargo test -p physics`. Run the manual timing
//! test with `cargo test -p physics benchmark_hulls_8_32_64_on_20k_triangles
//! -- --ignored --nocapture`.

const FIXED_DT: f32 = 1.0 / 60.0;
const MAX_HULL_VERTICES: usize = 64;
const MAX_HULL_FACES: usize = 128;
const MAX_HULL_EDGES: usize = 384;
const BVH_LEAF_TRIANGLES: usize = 8;
const BVH_STACK_CAPACITY: usize = 128;
const CONTACT_CAPACITY: usize = 8192;
const SOLVER_ITERATIONS: usize = 8;
const BODY_BVH_LEAF_SIZE: usize = 4;
// c-202: game units (≈1.4 cm) — clutter should settle fast and sleep (owner: heavy, short movement)
// c-202: defaults (metre-scale, used by the tests); the Vita sets game-unit values via World::set_tuning
const SLEEP_LINEAR_THRESHOLD: f32 = 0.045;
const SLEEP_ANGULAR_THRESHOLD: f32 = 0.055;
const SLEEP_STEPS: u16 = 60;
const LINEAR_DAMPING: f32 = 0.015;
const ANGULAR_DAMPING: f32 = 0.025;

/// c-202: per-world sleep/damping tuning (units depend on the world scale).
#[derive(Debug, Clone, Copy)]
pub struct Tuning { pub sleep_linear: f32, pub sleep_angular: f32, pub sleep_steps: u16, pub linear_damping: f32, pub angular_damping: f32 }
impl Default for Tuning { fn default() -> Self { Self { sleep_linear: SLEEP_LINEAR_THRESHOLD, sleep_angular: SLEEP_ANGULAR_THRESHOLD, sleep_steps: SLEEP_STEPS, linear_damping: LINEAR_DAMPING, angular_damping: ANGULAR_DAMPING } } }
const BAUMGARTE: f32 = 0.18;
const PENETRATION_SLOP: f32 = 0.006;
const POSITION_CORRECTION: f32 = 0.22;
const DEFAULT_RESTITUTION: f32 = 0.4;
const DEFAULT_FRICTION: f32 = 0.4;
const EPS: f32 = 1.0e-6;
pub type Vec3 = [f32; 3];
pub type Quat = [f32; 4];

/// A borrowed source of static triangles. Implementations must visit each
/// overlapping triangle once, in deterministic order, and reuse `scratch`.
/// The callback returns false to stop the query (for example at contact cap).
pub trait StaticCollider {
    fn for_each_triangle_aabb(
        &self,
        min: Vec3,
        max: Vec3,
        scratch: &mut [u32],
        visit: &mut dyn FnMut([Vec3; 3]) -> bool,
    );
}

impl StaticCollider for collide::World {
    fn for_each_triangle_aabb(
        &self, min: Vec3, max: Vec3, scratch: &mut [u32],
        visit: &mut dyn FnMut([Vec3; 3]) -> bool,
    ) {
        collide::World::for_each_triangle_aabb(self, min, max, scratch, visit);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transform {
    pub position: Vec3,
    /// Quaternion in x, y, z, w order.
    pub rotation: Quat,
}

impl Transform {
    pub const IDENTITY: Self = Self {
        position: [0.0, 0.0, 0.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
    };

    pub const fn new(position: Vec3, rotation: Quat) -> Self {
        Self { position, rotation }
    }

    pub const fn from_translation(position: Vec3) -> Self {
        Self { position, rotation: [0.0, 0.0, 0.0, 1.0] }
    }
}

impl Default for Transform {
    fn default() -> Self { Self::IDENTITY }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BodyId(pub usize);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapeError {
    TooFewVertices,
    TooManyVertices,
    NonFiniteVertex,
    DegenerateHull,
}

/// A convex hull with a fixed maximum of 64 input vertices.
///
/// The vertex list is recentred around its arithmetic mean. Its collision
/// planes and boundary edges are precomputed so the step loop allocates none.
#[derive(Clone, Debug)]
pub struct ConvexHull {
    vertices: [[f32; 3]; MAX_HULL_VERTICES],
    vertex_count: usize,
    face_normals: [[f32; 3]; MAX_HULL_FACES],
    face_offsets: [f32; MAX_HULL_FACES],
    face_count: usize,
    edges: [[u8; 2]; MAX_HULL_EDGES],
    edge_count: usize,
    bounds_radius: f32,
    half_extents: Vec3,
}

impl ConvexHull {
    pub fn new(vertices: &[Vec3]) -> Result<Self, ShapeError> {
        if vertices.len() < 4 { return Err(ShapeError::TooFewVertices); }
        if vertices.len() > MAX_HULL_VERTICES { return Err(ShapeError::TooManyVertices); }
        for v in vertices {
            if !v[0].is_finite() || !v[1].is_finite() || !v[2].is_finite() {
                return Err(ShapeError::NonFiniteVertex);
            }
        }

        let mut centre = [0.0; 3];
        for v in vertices { centre = add(centre, *v); }
        centre = mul(centre, 1.0 / vertices.len() as f32);

        let mut out = Self {
            vertices: [[0.0; 3]; MAX_HULL_VERTICES],
            vertex_count: vertices.len(),
            face_normals: [[0.0; 3]; MAX_HULL_FACES],
            face_offsets: [0.0; MAX_HULL_FACES],
            face_count: 0,
            edges: [[0; 2]; MAX_HULL_EDGES],
            edge_count: 0,
            bounds_radius: 0.0,
            half_extents: [0.0; 3],
        };
        let mut mn = [f32::INFINITY; 3];
        let mut mx = [f32::NEG_INFINITY; 3];
        for (i, v) in vertices.iter().enumerate() {
            let p = sub(*v, centre);
            out.vertices[i] = p;
            out.bounds_radius = out.bounds_radius.max(len(p));
            for k in 0..3 { mn[k] = mn[k].min(p[k]); mx[k] = mx[k].max(p[k]); }
        }
        out.half_extents = mul(sub(mx, mn), 0.5);

        // Enumerate supporting planes. Coplanar triplets collapse to one face.
        for i in 0..out.vertex_count {
            for j in (i + 1)..out.vertex_count {
                for k in (j + 1)..out.vertex_count {
                    let raw_normal = cross(
                        sub(out.vertices[j], out.vertices[i]),
                        sub(out.vertices[k], out.vertices[i]),
                    );
                    if len2(raw_normal) < 1.0e-10 { continue; }
                    let mut n = normalize(raw_normal);
                    let mut min_side = f32::INFINITY;
                    let mut max_side = f32::NEG_INFINITY;
                    for p in 0..out.vertex_count {
                        let d = dot(n, sub(out.vertices[p], out.vertices[i]));
                        min_side = min_side.min(d);
                        max_side = max_side.max(d);
                    }
                    if min_side < -1.0e-4 && max_side > 1.0e-4 { continue; }
                    // The hull centroid is at the origin; normals point outward.
                    if dot(n, mul(out.vertices[i], -1.0)) > 0.0 { n = mul(n, -1.0); }
                    let offset = dot(n, out.vertices[i]);
                    let mut duplicate = false;
                    for f in 0..out.face_count {
                        if dot(n, out.face_normals[f]) > 0.9995
                            && (offset - out.face_offsets[f]).abs() < 1.0e-3 {
                            duplicate = true;
                            break;
                        }
                    }
                    if !duplicate && out.face_count < MAX_HULL_FACES {
                        out.face_normals[out.face_count] = n;
                        out.face_offsets[out.face_count] = offset;
                        out.face_count += 1;
                    }
                }
            }
        }
        if out.face_count < 4 { return Err(ShapeError::DegenerateHull); }

        // A vertex pair is a polyhedron edge when it lies on two distinct
        // supporting planes. This avoids treating coplanar face diagonals as edges.
        for i in 0..out.vertex_count {
            for j in (i + 1)..out.vertex_count {
                let mut planes = 0usize;
                for f in 0..out.face_count {
                    let di = (dot(out.face_normals[f], out.vertices[i]) - out.face_offsets[f]).abs();
                    let dj = (dot(out.face_normals[f], out.vertices[j]) - out.face_offsets[f]).abs();
                    if di < 1.0e-3 && dj < 1.0e-3 { planes += 1; }
                }
                if planes >= 2 && out.edge_count < MAX_HULL_EDGES {
                    out.edges[out.edge_count] = [i as u8, j as u8];
                    out.edge_count += 1;
                }
            }
        }
        if out.edge_count < 6 { return Err(ShapeError::DegenerateHull); }
        Ok(out)
    }

    pub fn vertex_count(&self) -> usize { self.vertex_count }
}

#[derive(Clone, Debug)]
pub enum Shape {
    Sphere { radius: f32 },
    Box { half_extents: Vec3 },
    ConvexHull(ConvexHull),
}

impl Shape {
    pub fn sphere(radius: f32) -> Self { Self::Sphere { radius: radius.max(0.01) } }
    pub fn cuboid(half_extents: Vec3) -> Self {
        Self::Box { half_extents: [half_extents[0].abs().max(0.01), half_extents[1].abs().max(0.01), half_extents[2].abs().max(0.01)] }
    }
    pub fn convex_hull(vertices: &[Vec3]) -> Result<Self, ShapeError> {
        ConvexHull::new(vertices).map(Self::ConvexHull)
    }

    fn bounding_radius(&self) -> f32 {
        match self {
            Self::Sphere { radius } => *radius,
            Self::Box { half_extents } => len(*half_extents),
            Self::ConvexHull(h) => h.bounds_radius,
        }
    }

    fn inertia_diagonal(&self, mass: f32) -> Vec3 {
        match self {
            Self::Sphere { radius } => {
                let v = 0.4 * mass * *radius * *radius;
                [v, v, v]
            }
            Self::Box { half_extents: h } => [
                mass * (h[1] * h[1] + h[2] * h[2]) / 3.0,
                mass * (h[0] * h[0] + h[2] * h[2]) / 3.0,
                mass * (h[0] * h[0] + h[1] * h[1]) / 3.0,
            ],
            Self::ConvexHull(h) => [
                mass * (h.half_extents[1].powi(2) + h.half_extents[2].powi(2)) / 3.0,
                mass * (h.half_extents[0].powi(2) + h.half_extents[2].powi(2)) / 3.0,
                mass * (h.half_extents[0].powi(2) + h.half_extents[1].powi(2)) / 3.0,
            ],
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Tri {
    v: [Vec3; 3],
    min: Vec3,
    max: Vec3,
    centre: Vec3,
}

#[derive(Clone, Copy, Debug, Default)]
struct BvhNode {
    min: Vec3,
    max: Vec3,
    left: usize,
    right: usize,
    start: usize,
    count: usize,
}

/// Owned static triangle mesh and its median-split BVH. Invalid or degenerate
/// triangles are ignored during construction.
pub struct StaticMesh {
    triangles: Vec<Tri>,
    order: Vec<usize>,
    nodes: Vec<BvhNode>,
}

impl StaticMesh {
    pub fn new(vertices: &[Vec3], triangles: &[[u32; 3]]) -> Self {
        let mut mesh = Self { triangles: Vec::with_capacity(triangles.len()), order: Vec::with_capacity(triangles.len()), nodes: Vec::with_capacity(triangles.len().saturating_mul(2).max(1)) };
        for ids in triangles {
            let a = ids[0] as usize;
            let b = ids[1] as usize;
            let c = ids[2] as usize;
            if a >= vertices.len() || b >= vertices.len() || c >= vertices.len() { continue; }
            let v = [vertices[a], vertices[b], vertices[c]];
            if !finite3(v[0]) || !finite3(v[1]) || !finite3(v[2]) { continue; }
            if len2(cross(sub(v[1], v[0]), sub(v[2], v[0]))) <= 1.0e-10 { continue; }
            let mut min = v[0];
            let mut max = v[0];
            for p in v.iter().skip(1) { min = min3(min, *p); max = max3(max, *p); }
            mesh.triangles.push(Tri { v, min, max, centre: mul(add(add(v[0], v[1]), v[2]), 1.0 / 3.0) });
        }
        mesh.order.extend(0..mesh.triangles.len());
        if !mesh.triangles.is_empty() { mesh.build_node(0, mesh.triangles.len()); }
        mesh
    }
    /// An allocation-free empty mesh for worlds whose static collider is
    /// supplied by reference on each step.
    pub fn empty() -> Self { Self { triangles: Vec::new(), order: Vec::new(), nodes: Vec::new() } }
    pub fn triangle_count(&self) -> usize { self.triangles.len() }
    fn build_node(&mut self, start: usize, end: usize) -> usize {
        let index = self.nodes.len();
        self.nodes.push(BvhNode::default());
        let mut mn = [f32::INFINITY; 3];
        let mut mx = [f32::NEG_INFINITY; 3];
        for i in start..end {
            let t = self.triangles[self.order[i]];
            mn = min3(mn, t.min);
            mx = max3(mx, t.max);
        }
        if end - start <= BVH_LEAF_TRIANGLES {
            self.nodes[index] = BvhNode { min: mn, max: mx, left: 0, right: 0, start, count: end - start };
            return index;
        }
        let extent = sub(mx, mn);
        let axis = if extent[0] >= extent[1] && extent[0] >= extent[2] { 0 }
            else if extent[1] >= extent[2] { 1 } else { 2 };
        let tris = &self.triangles;
        self.order[start..end].sort_by(|a, b| {
            let av = tris[*a].centre[axis];
            let bv = tris[*b].centre[axis];
            av.total_cmp(&bv).then_with(|| a.cmp(b))
        });
        let mid = start + (end - start) / 2;
        let left = self.build_node(start, mid);
        let right = self.build_node(mid, end);
        self.nodes[index] = BvhNode { min: mn, max: mx, left, right, start: 0, count: 0 };
        index
    }
}

#[derive(Clone, Debug)]
struct Body {
    shape: Shape,
    transform: Transform,
    velocity: Vec3,
    angular_velocity: Vec3,
    inv_mass: f32,
    inv_inertia: Vec3,
    restitution: f32,
    friction: f32,
    awake: bool,
    quiet_steps: u16,
    enabled: bool,
}
impl Body {
    fn kinetic_score(&self) -> f32 {
        len2(self.velocity) + len2(self.angular_velocity) * 0.25
    }
    fn wake(&mut self) {
        if self.inv_mass > 0.0 {
            self.awake = true;
            self.quiet_steps = 0;
        }
    }
    fn sleep(&mut self) {
        self.awake = false;
        self.velocity = [0.0; 3];
        self.angular_velocity = [0.0; 3];
    }
}

#[derive(Clone, Copy, Debug)]
struct Contact {
    a: usize,
    b: Option<usize>,
    point: Vec3,
    normal: Vec3,
    penetration: f32,
    normal_impulse: f32,
    tangent_impulse: f32,
}
#[derive(Clone, Copy, Debug)]
struct BodyBvhNode {
    min: Vec3,
    max: Vec3,
    left: usize,
    right: usize,
    start: usize,
    count: usize,
}
/// Deterministic fixed-step rigid-body world. Body storage grows only in
/// `add_body`; contact storage is preallocated in `new` and reused by `step`.
pub struct World {
    static_mesh: StaticMesh,
    bodies: Vec<Body>,
    contacts: Vec<Contact>,
    gravity: Vec3,
    substeps: usize,
    max_awake: usize,
    tuning: Tuning,
    static_candidate_scratch: Vec<u32>,
    // Sorted by BodyId so solver/contact order stays deterministic. Only
    // dynamic bodies that can move are present in this list.
    awake_bodies: Vec<usize>,
    // Reused snapshots/scratch: capacities are grown by add_body, never step.
    awake_work: Vec<usize>,
    pair_candidates: Vec<usize>,
    // Enabled, non-awake bodies (including zero-mass static shapes) are kept
    // in a deterministic BVH. Rebuild only after add/remove/sleep/wake events.
    inactive_order: Vec<usize>,
    inactive_nodes: Vec<BodyBvhNode>,
    inactive_index_dirty: bool,
}
impl World {
    pub fn new(static_mesh: StaticMesh) -> Self {
        Self {
            static_mesh,
            bodies: Vec::with_capacity(256),
            contacts: Vec::with_capacity(CONTACT_CAPACITY),
            gravity: [0.0, -9.81, 0.0],
            substeps: 1,
            max_awake: 32,
            tuning: Tuning::default(),
            static_candidate_scratch: vec![0; 32_768],
            awake_bodies: Vec::with_capacity(256),
            awake_work: Vec::with_capacity(256),
            pair_candidates: Vec::with_capacity(256),
            inactive_order: Vec::with_capacity(256),
            inactive_nodes: Vec::with_capacity(512),
            inactive_index_dirty: true,
        }
    }
    fn reserve_body_scratch(&mut self, body_count: usize) {
        if self.awake_bodies.capacity() < body_count {
            self.awake_bodies.reserve(body_count.saturating_sub(self.awake_bodies.len()));
        }
        if self.awake_work.capacity() < body_count {
            self.awake_work.reserve(body_count.saturating_sub(self.awake_work.len()));
        }
        if self.pair_candidates.capacity() < body_count {
            self.pair_candidates.reserve(body_count.saturating_sub(self.pair_candidates.len()));
        }
        if self.inactive_order.capacity() < body_count {
            self.inactive_order.reserve(body_count.saturating_sub(self.inactive_order.len()));
        }
        let node_capacity = body_count.saturating_mul(2);
        if self.inactive_nodes.capacity() < node_capacity {
            self.inactive_nodes.reserve(node_capacity.saturating_sub(self.inactive_nodes.len()));
        }
    }
    fn insert_awake_body(&mut self, id: usize) {
        if let Err(position) = self.awake_bodies.binary_search(&id) {
            self.awake_bodies.insert(position, id);
        }
    }
    fn remove_awake_body(&mut self, id: usize) {
        if let Ok(position) = self.awake_bodies.binary_search(&id) {
            self.awake_bodies.remove(position);
        }
    }
    fn wake_body(&mut self, id: usize) -> bool {
        let newly_awake = {
            let Some(body) = self.bodies.get_mut(id) else { return false; };
            if !body.enabled || body.inv_mass <= 0.0 { return false; }
            let newly_awake = !body.awake;
            body.wake();
            newly_awake
        };
        if newly_awake {
            self.insert_awake_body(id);
            self.inactive_index_dirty = true;
        }
        newly_awake
    }
    pub fn add_body(&mut self, shape: Shape, mut transform: Transform, mass: f32) -> BodyId {
        let shape = match shape {
            Shape::Sphere { radius } => Shape::sphere(if radius.is_finite() { radius } else { 0.01 }),
            Shape::Box { half_extents } => Shape::cuboid([
                if half_extents[0].is_finite() { half_extents[0] } else { 0.01 },
                if half_extents[1].is_finite() { half_extents[1] } else { 0.01 },
                if half_extents[2].is_finite() { half_extents[2] } else { 0.01 },
            ]),
            hull => hull,
        };
        transform.rotation = quat_normalize(transform.rotation);
        if !finite3(transform.position) { transform.position = [0.0; 3]; }
        let dynamic_mass = if mass.is_finite() && mass > 0.0 { mass } else { 0.0 };
        let inv_mass = if dynamic_mass > 0.0 { 1.0 / dynamic_mass } else { 0.0 };
        let inertia = shape.inertia_diagonal(dynamic_mass);
        let inv_inertia = [
            if inertia[0] > EPS { 1.0 / inertia[0] } else { 0.0 },
            if inertia[1] > EPS { 1.0 / inertia[1] } else { 0.0 },
            if inertia[2] > EPS { 1.0 / inertia[2] } else { 0.0 },
        ];
        let id = BodyId(self.bodies.len());
        self.bodies.push(Body {
            shape,
            transform,
            velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            inv_mass,
            inv_inertia,
            restitution: DEFAULT_RESTITUTION,
            friction: DEFAULT_FRICTION,
            awake: inv_mass > 0.0,
            quiet_steps: 0,
            enabled: true,
        });
        self.reserve_body_scratch(self.bodies.len());
        if inv_mass > 0.0 { self.awake_bodies.push(id.0); }
        self.inactive_index_dirty = true;
        self.enforce_awake_cap();
        id
    }
    /// Tombstone a body without removing its slot: BodyId values remain stable and no storage grows.
    pub fn remove_body(&mut self, id: BodyId) -> bool {
        {
            let Some(body) = self.bodies.get_mut(id.0) else { return false; };
            if !body.enabled { return false; }
            body.enabled = false;
            body.sleep();
            body.inv_mass = 0.0;
            body.inv_inertia = [0.0; 3];
        }
        self.remove_awake_body(id.0);
        self.inactive_index_dirty = true;
        self.contacts.retain(|contact| contact.a != id.0 && contact.b != Some(id.0));
        true
    }
    pub fn apply_impulse(&mut self, id: BodyId, point: Vec3, impulse: Vec3) {
        {
            let Some(body) = self.bodies.get(id.0) else { return; };
            if !body.enabled || body.inv_mass <= 0.0 { return; }
        }
        self.wake_body(id.0);
        let body = &mut self.bodies[id.0];
        body.velocity = add(body.velocity, mul(impulse, body.inv_mass));
        let r = sub(point, body.transform.position);
        let torque = cross(r, impulse);
        body.angular_velocity = add(body.angular_velocity, apply_inv_inertia(body, torque));
        self.enforce_awake_cap();
    }
    pub fn step(&mut self) {
        if self.awake_bodies.is_empty() { return; }
        let count = self.substeps.clamp(1, 8);
        let dt = FIXED_DT / count as f32;
        for _ in 0..count {
            self.integrate_forces(dt);
            self.detect_contacts();
            self.solve_contacts(dt);
            self.integrate_transforms(dt);
        }
        self.update_sleeping();
        self.enforce_awake_cap();
    }
    /// Step against a borrowed cell collider instead of the owned `StaticMesh`.
    /// This keeps the solver deterministic while avoiding a second triangle
    /// array and BVH for the same cell. The candidate buffer is fixed-size
    /// and owned by this world, so the query path never allocates.
    pub fn step_with_static_collider(&mut self, collider: &dyn StaticCollider) {
        if self.awake_bodies.is_empty() { return; }
        let count = self.substeps.clamp(1, 8);
        let dt = FIXED_DT / count as f32;
        for _ in 0..count {
            self.integrate_forces(dt);
            self.detect_contacts_with_static_collider(collider);
            self.solve_contacts(dt);
            self.integrate_transforms(dt);
        }
        self.update_sleeping();
        self.enforce_awake_cap();
    }
    pub fn transform(&self, id: BodyId) -> Option<Transform> {
        self.bodies.get(id.0).filter(|body| body.enabled).map(|body| body.transform)
    }
    /// Explicitly control the sleep state for newly loaded save/cell bodies.
    pub fn set_body_awake(&mut self, id: BodyId, awake: bool) {
        if awake {
            self.wake_body(id.0);
            self.enforce_awake_cap();
        } else {
            let did_sleep = {
                let Some(body) = self.bodies.get_mut(id.0) else { return; };
                if body.enabled && body.awake { body.sleep(); true } else { false }
            };
            if did_sleep {
                self.remove_awake_body(id.0);
                self.inactive_index_dirty = true;
            }
        }
    }
    pub fn awake_count(&self) -> usize { self.awake_bodies.len() }
    /// c-298: whether an enabled body is awake (render batching of sleeping bodies).
    pub fn is_awake(&self, id: BodyId) -> bool { self.bodies.get(id.0).map_or(false, |body| body.enabled && body.awake) }
    pub fn set_substeps(&mut self, substeps: usize) { self.substeps = substeps.clamp(1, 8); }
    pub fn set_tuning(&mut self, tuning: Tuning) { self.tuning = tuning; }
    pub fn set_max_awake(&mut self, max_awake: usize) {
        self.max_awake = max_awake;
        self.enforce_awake_cap();
    }
    pub fn set_gravity(&mut self, gravity: Vec3) {
        if finite3(gravity) { self.gravity = gravity; }
    }
    pub fn set_material(&mut self, id: BodyId, friction: f32, restitution: f32) {
        if let Some(body) = self.bodies.get_mut(id.0) {
            if friction.is_finite() { body.friction = friction.max(0.0); }
            if restitution.is_finite() { body.restitution = restitution.max(0.0); }
        }
    }

    fn integrate_forces(&mut self, dt: f32) {
        let awake = &self.awake_bodies;
        let bodies = &mut self.bodies;
        for &id in awake {
            let body = &mut bodies[id];
            if body.inv_mass <= 0.0 { continue; }
            body.velocity = add(body.velocity, mul(self.gravity, dt));
            body.velocity = mul(body.velocity, 1.0 / (1.0 + self.tuning.linear_damping * dt));
            body.angular_velocity = mul(body.angular_velocity, 1.0 / (1.0 + self.tuning.angular_damping * dt));
        }
    }
    fn detect_contacts(&mut self) {
        self.contacts.clear();
        for position in 0..self.awake_bodies.len() {
            let i = self.awake_bodies[position];
            query_body_contacts(&self.static_mesh, &self.bodies[i], i, &mut self.contacts);
            if self.contacts.len() >= CONTACT_CAPACITY { break; }
        }
        self.detect_body_contacts();
    }
    fn detect_contacts_with_static_collider(&mut self, collider: &dyn StaticCollider) {
        self.contacts.clear();
        {
            let awake = &self.awake_bodies;
            let bodies = &self.bodies;
            let contacts = &mut self.contacts;
            let scratch = &mut self.static_candidate_scratch;
            for &i in awake {
                let body = &bodies[i];
                query_body_contacts_with_static_collider(collider, body, i, contacts, scratch);
                if contacts.len() >= CONTACT_CAPACITY { break; }
            }
        }
        self.detect_body_contacts();
    }
    fn detect_body_contacts(&mut self) {
        if self.inactive_index_dirty { self.rebuild_inactive_index(); }
        self.awake_work.clear();
        self.awake_work.extend_from_slice(&self.awake_bodies);
        let pair_contact_start = self.contacts.len();
        let mut active_position = 0usize;
        while active_position < self.awake_work.len() {
            if self.contacts.len() >= CONTACT_CAPACITY { break; }
            let i = self.awake_work[active_position];
            let (query_min, query_max) = body_aabb(&self.bodies[i]);
            self.pair_candidates.clear();
            query_body_bvh(
                &self.bodies,
                &self.inactive_order,
                &self.inactive_nodes,
                query_min,
                query_max,
                &mut self.pair_candidates,
            );
            self.pair_candidates.sort_unstable();
            // The inactive BVH is intentionally a snapshot for this pass;
            // bodies woken earlier may also occur in the active suffix.
            for &active_id in &self.awake_work[active_position + 1..] {
                if self.pair_candidates.binary_search(&active_id).is_err() {
                    self.pair_candidates.push(active_id);
                }
            }
            self.pair_candidates.sort_unstable();
            for candidate_position in 0..self.pair_candidates.len() {
                if self.contacts.len() >= CONTACT_CAPACITY { break; }
                let j = self.pair_candidates[candidate_position];
                let is_in_active_queue = self.awake_work.binary_search(&j).is_ok();
                if is_in_active_queue && j <= i { continue; }
                // A lower-ID body woken after its outer-loop position has
                // passed is integrated now but does not reopen earlier pairs.
                if self.bodies[j].awake && !is_in_active_queue && j < i { continue; }
                if !self.bodies[i].enabled || !self.bodies[j].enabled
                    || (self.bodies[i].inv_mass <= 0.0 && self.bodies[j].inv_mass <= 0.0) { continue; }
                let delta = sub(self.bodies[i].transform.position, self.bodies[j].transform.position);
                let reach = self.bodies[i].shape.bounding_radius() + self.bodies[j].shape.bounding_radius();
                if len2(delta) > reach * reach { continue; }
                let (a_id, b_id) = if i < j { (i, j) } else { (j, i) };
                let collision = collide_pair(&self.bodies[a_id], &self.bodies[b_id]);
                if let Some((normal, point, penetration)) = collision {
                    // A dynamic sleeper remains a valid contact candidate. Wake
                    // it now; the canonical active list includes it for solver
                    // impulses/transforms and later active-body broadphase work.
                    if !self.bodies[j].awake && self.bodies[j].inv_mass > 0.0 {
                        self.wake_body(j);
                        // Match the old nested i/j scan: a newly woken higher
                        // ID becomes an outer-loop body later in this step.
                        if j > i {
                            if let Err(position) = self.awake_work.binary_search(&j) {
                                self.awake_work.insert(position, j);
                            }
                        }
                    }
                    self.contacts.push(Contact { a: a_id, b: Some(b_id), point, normal, penetration, normal_impulse: 0.0, tangent_impulse: 0.0 });
                }
            }
            active_position += 1;
        }
        // The former nested body loop emitted pairs in (a, b) order. Preserve
        // that solver order despite querying inactive bodies from each awake one.
        self.contacts[pair_contact_start..].sort_unstable_by_key(|contact| {
            (contact.a, contact.b.unwrap_or(usize::MAX))
        });
    }
    fn rebuild_inactive_index(&mut self) {
        self.inactive_order.clear();
        for (id, body) in self.bodies.iter().enumerate() {
            if body.enabled && !body.awake { self.inactive_order.push(id); }
        }
        self.inactive_nodes.clear();
        if !self.inactive_order.is_empty() {
            let count = self.inactive_order.len();
            self.build_inactive_node(0, count);
        }
        self.inactive_index_dirty = false;
    }
    fn build_inactive_node(&mut self, start: usize, end: usize) -> usize {
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for position in start..end {
            let id = self.inactive_order[position];
            let (body_min, body_max) = body_aabb(&self.bodies[id]);
            min = min3(min, body_min);
            max = max3(max, body_max);
        }
        let node_index = self.inactive_nodes.len();
        self.inactive_nodes.push(BodyBvhNode {
            min, max, left: 0, right: 0, start: 0, count: 0,
        });
        if end - start <= BODY_BVH_LEAF_SIZE {
            self.inactive_nodes[node_index].start = start;
            self.inactive_nodes[node_index].count = end - start;
            return node_index;
        }
        let extent = sub(max, min);
        let axis = if extent[0] >= extent[1] && extent[0] >= extent[2] {
            0
        } else if extent[1] >= extent[2] {
            1
        } else {
            2
        };
        {
            let bodies = &self.bodies;
            self.inactive_order[start..end].sort_unstable_by(|a, b| {
                bodies[*a].transform.position[axis]
                    .total_cmp(&bodies[*b].transform.position[axis])
                    .then_with(|| a.cmp(b))
            });
        }
        let middle = start + (end - start) / 2;
        let left = self.build_inactive_node(start, middle);
        let right = self.build_inactive_node(middle, end);
        self.inactive_nodes[node_index].left = left;
        self.inactive_nodes[node_index].right = right;
        node_index
    }
    fn solve_contacts(&mut self, dt: f32) {
        if self.contacts.is_empty() { return; }
        for _ in 0..SOLVER_ITERATIONS {
            for ci in 0..self.contacts.len() {
                let c = self.contacts[ci];
                let (a, mut b) = two_mut(&mut self.bodies, c.a, c.b);
                let ra = sub(c.point, a.transform.position);
                let va = add(a.velocity, cross(a.angular_velocity, ra));
                let (vb, inv_mass_b) = if let Some(bb) = b.as_deref() {
                    let rb = sub(c.point, bb.transform.position);
                    (add(bb.velocity, cross(bb.angular_velocity, rb)), bb.inv_mass)
                } else { ([0.0; 3], 0.0) };
                let rv = sub(va, vb);
                let vn = dot(rv, c.normal);
                let ra_cn = cross(ra, c.normal);
                let angular_a = dot(c.normal, cross(apply_inv_inertia(a, ra_cn), ra));
                let mut denominator = a.inv_mass + inv_mass_b + angular_a;
                if let Some(bb) = b.as_deref() {
                    let rb = sub(c.point, bb.transform.position);
                    let rb_cn = cross(rb, c.normal);
                    denominator += dot(c.normal, cross(apply_inv_inertia(bb, rb_cn), rb));
                }
                if denominator <= EPS { continue; }
                let other_restitution = b.as_deref().map_or(DEFAULT_RESTITUTION, |bb| bb.restitution);
                let restitution = if vn < -1.0 { (a.restitution * other_restitution).sqrt() } else { 0.0 };
                let bias = (BAUMGARTE / dt) * (c.penetration - PENETRATION_SLOP).max(0.0);
                let lambda = (-(1.0 + restitution) * vn + bias) / denominator;
                let old = self.contacts[ci].normal_impulse;
                let new = (old + lambda).max(0.0);
                let delta_lambda = new - old;
                self.contacts[ci].normal_impulse = new;
                let impulse = mul(c.normal, delta_lambda);
                apply_pair_impulse(a, b.as_deref_mut(), c.point, impulse);

                // One-dimensional Coulomb friction impulse along the current tangent.
                let ra = sub(c.point, a.transform.position);
                let va = add(a.velocity, cross(a.angular_velocity, ra));
                let vb = if let Some(bb) = b.as_deref() {
                    let rb = sub(c.point, bb.transform.position);
                    add(bb.velocity, cross(bb.angular_velocity, rb))
                } else { [0.0; 3] };
                let tangent_velocity = sub(sub(va, vb), mul(c.normal, dot(sub(va, vb), c.normal)));
                let tangent_speed = len(tangent_velocity);
                if tangent_speed > EPS {
                    let tangent = mul(tangent_velocity, 1.0 / tangent_speed);
                    let ra_ct = cross(ra, tangent);
                    let mut td = a.inv_mass + inv_mass_b
                        + dot(tangent, cross(apply_inv_inertia(a, ra_ct), ra));
                    if let Some(bb) = b.as_deref() {
                        let rb = sub(c.point, bb.transform.position);
                        let rb_ct = cross(rb, tangent);
                        td += dot(tangent, cross(apply_inv_inertia(bb, rb_ct), rb));
                    }
                    if td > EPS {
                        let friction = (a.friction * b.as_deref().map_or(a.friction, |bb| bb.friction)).sqrt();
                        let old_t = self.contacts[ci].tangent_impulse;
                        let max_t = friction * self.contacts[ci].normal_impulse;
                        let new_t = (old_t - tangent_speed / td).clamp(-max_t, max_t);
                        self.contacts[ci].tangent_impulse = new_t;
                        apply_pair_impulse(a, b.as_deref_mut(), c.point, mul(tangent, new_t - old_t));
                    }
                }
            }
        }

        // Small split-impulse-style positional correction keeps penetration from
        // accumulating without feeding correction velocity into the solver.
        for ci in 0..self.contacts.len() {
            let c = self.contacts[ci];
            let (a, mut b) = two_mut(&mut self.bodies, c.a, c.b);
            let inv_b = b.as_deref().map_or(0.0, |bb| bb.inv_mass);
            let total = a.inv_mass + inv_b;
            if total <= EPS { continue; }
            let correction = POSITION_CORRECTION * (c.penetration - PENETRATION_SLOP).max(0.0) / total;
            let move_a = mul(c.normal, correction * a.inv_mass);
            a.transform.position = add(a.transform.position, move_a);
            if let Some(bb) = b.as_deref_mut() {
                bb.transform.position = sub(bb.transform.position, mul(c.normal, correction * bb.inv_mass));
            }
        }
    }
    fn integrate_transforms(&mut self, dt: f32) {
        let awake = &self.awake_bodies;
        let bodies = &mut self.bodies;
        for &id in awake {
            let body = &mut bodies[id];
            if body.inv_mass <= 0.0 { continue; }
            body.transform.position = add(body.transform.position, mul(body.velocity, dt));
            body.transform.rotation = quat_integrate(body.transform.rotation, body.angular_velocity, dt);
        }
    }
    fn update_sleeping(&mut self) {
        let mut position = 0;
        while position < self.awake_bodies.len() {
            let id = self.awake_bodies[position];
            let did_sleep = {
                let body = &mut self.bodies[id];
                if body.inv_mass <= 0.0 { false }
                else if len2(body.velocity) < self.tuning.sleep_linear * self.tuning.sleep_linear
                    && len2(body.angular_velocity) < self.tuning.sleep_angular * self.tuning.sleep_angular {
                    body.quiet_steps = body.quiet_steps.saturating_add(1);
                    if body.quiet_steps >= self.tuning.sleep_steps { body.sleep(); true } else { false }
                } else {
                    body.quiet_steps = 0;
                    false
                }
            };
            if did_sleep {
                self.awake_bodies.remove(position);
                self.inactive_index_dirty = true;
            } else {
                position += 1;
            }
        }
    }
    fn enforce_awake_cap(&mut self) {
        loop {
            if self.awake_bodies.len() <= self.max_awake { break; }
            let mut candidate_position = 0;
            for position in 1..self.awake_bodies.len() {
                let id = self.awake_bodies[position];
                let old_id = self.awake_bodies[candidate_position];
                let body = &self.bodies[id];
                let prev = &self.bodies[old_id];
                if body.quiet_steps > prev.quiet_steps
                    || (body.quiet_steps == prev.quiet_steps && body.kinetic_score() < prev.kinetic_score())
                    || (body.quiet_steps == prev.quiet_steps && body.kinetic_score() == prev.kinetic_score() && id < old_id) {
                    candidate_position = position;
                }
            }
            let id = self.awake_bodies.remove(candidate_position);
            self.bodies[id].sleep();
            self.inactive_index_dirty = true;
        }
    }
}
fn body_aabb(body: &Body) -> (Vec3, Vec3) {
    let radius = [body.shape.bounding_radius(); 3];
    (sub(body.transform.position, radius), add(body.transform.position, radius))
}
fn query_body_bvh(
    bodies: &[Body],
    order: &[usize],
    nodes: &[BodyBvhNode],
    query_min: Vec3,
    query_max: Vec3,
    output: &mut Vec<usize>,
) {
    if nodes.is_empty() { return; }
    let mut stack = [0usize; BVH_STACK_CAPACITY];
    let mut stack_len = 1usize;
    stack[0] = 0;
    while stack_len > 0 {
        stack_len -= 1;
        let node = nodes[stack[stack_len]];
        if !aabb_overlap(query_min, query_max, node.min, node.max) { continue; }
        if node.count > 0 {
            for position in node.start..(node.start + node.count) {
                let id = order[position];
                let (body_min, body_max) = body_aabb(&bodies[id]);
                if aabb_overlap(query_min, query_max, body_min, body_max) {
                    output.push(id);
                }
            }
        } else if stack_len + 2 <= BVH_STACK_CAPACITY {
            stack[stack_len] = node.right;
            stack[stack_len + 1] = node.left;
            stack_len += 2;
        }
    }
}
fn query_body_contacts(mesh: &StaticMesh, body: &Body, body_id: usize, contacts: &mut Vec<Contact>) {
    if mesh.nodes.is_empty() || contacts.len() >= CONTACT_CAPACITY { return; }
    let r = body.shape.bounding_radius();
    let p = body.transform.position;
    let radius = [r; 3];
    let query_min = sub(p, radius);
    let query_max = add(p, radius);
    let mut stack = [0usize; BVH_STACK_CAPACITY];
    let mut stack_len = 1usize;
    stack[0] = 0;
    while stack_len > 0 && contacts.len() < CONTACT_CAPACITY {
        stack_len -= 1;
        let ni = stack[stack_len];
        let node = mesh.nodes[ni];
        if !aabb_overlap(query_min, query_max, node.min, node.max) { continue; }
        if node.count > 0 {
            for oi in node.start..(node.start + node.count) {
                if contacts.len() >= CONTACT_CAPACITY { return; }
                let tri = mesh.triangles[mesh.order[oi]];
                if !aabb_overlap(query_min, query_max, tri.min, tri.max) { continue; }
                if let Some((normal, point, penetration)) = collide_triangle(body, tri) {
                    contacts.push(Contact { a: body_id, b: None, point, normal, penetration, normal_impulse: 0.0, tangent_impulse: 0.0 });
                }
            }
        } else {
            if stack_len + 2 <= BVH_STACK_CAPACITY {
                // Push right first so the lower/left child is visited first.
                stack[stack_len] = node.right;
                stack[stack_len + 1] = node.left;
                stack_len += 2;
            }
        }
    }
}
fn query_body_contacts_with_static_collider(
    collider: &dyn StaticCollider,
    body: &Body,
    body_id: usize,
    contacts: &mut Vec<Contact>,
    scratch: &mut [u32],
) {
    if contacts.len() >= CONTACT_CAPACITY { return; }
    let radius = body.shape.bounding_radius();
    let position = body.transform.position;
    let query_min = sub(position, [radius; 3]);
    let query_max = add(position, [radius; 3]);
    collider.for_each_triangle_aabb(query_min, query_max, scratch, &mut |vertices| {
        if contacts.len() >= CONTACT_CAPACITY { return false; }
        let Some(triangle) = tri_from_vertices(vertices) else { return true; };
        if let Some((normal, point, penetration)) = collide_triangle(body, triangle) {
            contacts.push(Contact {
                a: body_id,
                b: None,
                point,
                normal,
                penetration,
                normal_impulse: 0.0,
                tangent_impulse: 0.0,
            });
        }
        true
    });
}

fn tri_from_vertices(v: [Vec3; 3]) -> Option<Tri> {
    if !finite3(v[0]) || !finite3(v[1]) || !finite3(v[2]) { return None; }
    if len2(cross(sub(v[1], v[0]), sub(v[2], v[0]))) <= 1.0e-10 { return None; }
    let min = min3(min3(v[0], v[1]), v[2]);
    let max = max3(max3(v[0], v[1]), v[2]);
    let centre = mul(add(add(v[0], v[1]), v[2]), 1.0 / 3.0);
    Some(Tri { v, min, max, centre })
}

fn collide_triangle(body: &Body, tri: Tri) -> Option<(Vec3, Vec3, f32)> {
    match &body.shape {
        Shape::Sphere { radius } => {
            let closest = closest_point_triangle(body.transform.position, tri.v[0], tri.v[1], tri.v[2]);
            let delta = sub(body.transform.position, closest);
            let d2 = len2(delta);
            if d2 >= *radius * *radius { return None; }
            let distance = d2.sqrt();
            let normal = if distance > EPS { mul(delta, 1.0 / distance) }
                else { orient_normal(normalize(cross(sub(tri.v[1], tri.v[0]), sub(tri.v[2], tri.v[0]))), sub(body.transform.position, tri.centre)) };
            Some((normal, closest, *radius - distance))
        }
        _ => poly_triangle_sat(&body.shape, body.transform, tri),
    }
}

fn poly_triangle_sat(shape: &Shape, transform: Transform, tri: Tri) -> Option<(Vec3, Vec3, f32)> {
    let mut best_overlap = f32::INFINITY;
    let mut best_axis = [0.0, 1.0, 0.0];
    let tri_normal = normalize(cross(sub(tri.v[1], tri.v[0]), sub(tri.v[2], tri.v[0])));
    if !test_poly_tri_axis(shape, transform, tri, tri_normal, &mut best_overlap, &mut best_axis) { return None; }
    for i in 0..3 {
        let axis = poly_face_axis(shape, transform, i);
        if let Some(axis) = axis {
            if !test_poly_tri_axis(shape, transform, tri, axis, &mut best_overlap, &mut best_axis) { return None; }
        }
    }
    if let Shape::ConvexHull(h) = shape {
        for i in 3..h.face_count {
            if !test_poly_tri_axis(shape, transform, tri, quat_rotate(transform.rotation, h.face_normals[i]), &mut best_overlap, &mut best_axis) { return None; }
        }
    }
    for e in 0..poly_edge_count(shape) {
        let edge = poly_edge_axis(shape, transform, e);
        for t in 0..3 {
            let tri_edge = sub(tri.v[(t + 1) % 3], tri.v[t]);
            if !test_poly_tri_axis(shape, transform, tri, cross(edge, tri_edge), &mut best_overlap, &mut best_axis) { return None; }
        }
    }
    let normal = orient_normal(best_axis, sub(transform.position, tri.centre));
    let support = shape_support_face_centre(shape, transform, mul(normal, -1.0));
    let point = closest_point_triangle(support, tri.v[0], tri.v[1], tri.v[2]);
    Some((normal, point, best_overlap.max(0.0)))
}

fn test_poly_tri_axis(shape: &Shape, transform: Transform, tri: Tri, axis: Vec3, best: &mut f32, best_axis: &mut Vec3) -> bool {
    let l2 = len2(axis);
    if l2 < 1.0e-10 { return true; }
    let n = mul(axis, 1.0 / l2.sqrt());
    let (a_min, a_max) = project_shape(shape, transform, n);
    let mut b_min = dot(n, tri.v[0]);
    let mut b_max = b_min;
    for p in 1..3 { let d = dot(n, tri.v[p]); b_min = b_min.min(d); b_max = b_max.max(d); }
    let overlap = (a_max - b_min).min(b_max - a_min);
    if overlap < -1.0e-5 { return false; }
    if overlap < *best { *best = overlap.max(0.0); *best_axis = n; }
    true
}

fn collide_pair(a: &Body, b: &Body) -> Option<(Vec3, Vec3, f32)> {
    match (&a.shape, &b.shape) {
        (Shape::Sphere { radius: ra }, Shape::Sphere { radius: rb }) => {
            let delta = sub(a.transform.position, b.transform.position);
            let d2 = len2(delta);
            let sum = *ra + *rb;
            if d2 >= sum * sum { return None; }
            let d = d2.sqrt();
            let n = if d > EPS { mul(delta, 1.0 / d) } else { [0.0, 1.0, 0.0] };
            let pa = add(a.transform.position, mul(n, -*ra));
            let pb = add(b.transform.position, mul(n, *rb));
            Some((n, mul(add(pa, pb), 0.5), sum - d))
        }
        (Shape::Sphere { radius }, Shape::Box { .. }) => sphere_box(a.transform.position, *radius, &b.shape, b.transform).map(|(n, p, d)| (n, p, d)),
        (Shape::Box { .. }, Shape::Sphere { radius }) => sphere_box(b.transform.position, *radius, &a.shape, a.transform).map(|(n, p, d)| (mul(n, -1.0), p, d)),
        (Shape::Sphere { radius: ra }, Shape::ConvexHull(hb)) => {
            let rb = hb.bounds_radius;
            sphere_sphere_approx(a.transform.position, *ra, b.transform.position, rb)
        }
        (Shape::ConvexHull(ha), Shape::Sphere { radius: rb }) => {
            sphere_sphere_approx(b.transform.position, *rb, a.transform.position, ha.bounds_radius).map(|(n, p, d)| (mul(n, -1.0), p, d))
        }
        _ => poly_pair_sat(&a.shape, a.transform, &b.shape, b.transform),
    }
}

fn sphere_sphere_approx(a: Vec3, ra: f32, b: Vec3, rb: f32) -> Option<(Vec3, Vec3, f32)> {
    let delta = sub(a, b);
    let d2 = len2(delta);
    let sum = ra + rb;
    if d2 >= sum * sum { return None; }
    let d = d2.sqrt();
    let n = if d > EPS { mul(delta, 1.0 / d) } else { [0.0, 1.0, 0.0] };
    let pa = add(a, mul(n, -ra));
    let pb = add(b, mul(n, rb));
    Some((n, mul(add(pa, pb), 0.5), sum - d))
}

fn sphere_box(sphere_centre: Vec3, radius: f32, box_shape: &Shape, box_transform: Transform) -> Option<(Vec3, Vec3, f32)> {
    let local = quat_inv_rotate(box_transform.rotation, sub(sphere_centre, box_transform.position));
    let half = match box_shape { Shape::Box { half_extents } => *half_extents, Shape::ConvexHull(h) => h.half_extents, _ => return None };
    let closest_local = [local[0].clamp(-half[0], half[0]), local[1].clamp(-half[1], half[1]), local[2].clamp(-half[2], half[2])];
    let closest = add(box_transform.position, quat_rotate(box_transform.rotation, closest_local));
    let delta = sub(sphere_centre, closest);
    let d2 = len2(delta);
    if d2 >= radius * radius { return None; }
    let d = d2.sqrt();
    let n = if d > EPS { mul(delta, 1.0 / d) } else {
        let local_n = if (half[0] - local[0].abs()) <= (half[1] - local[1].abs()) && (half[0] - local[0].abs()) <= (half[2] - local[2].abs()) { [if local[0] >= 0.0 { 1.0 } else { -1.0 }, 0.0, 0.0] }
            else if (half[1] - local[1].abs()) <= (half[2] - local[2].abs()) { [0.0, if local[1] >= 0.0 { 1.0 } else { -1.0 }, 0.0] }
            else { [0.0, 0.0, if local[2] >= 0.0 { 1.0 } else { -1.0 }] };
        let face_distance = if local_n[0] != 0.0 { half[0] - local[0].abs() }
            else if local_n[1] != 0.0 { half[1] - local[1].abs() }
            else { half[2] - local[2].abs() };
        let face_local = add(local, mul(local_n, face_distance));
        let face_world = add(box_transform.position, quat_rotate(box_transform.rotation, face_local));
        return Some((quat_rotate(box_transform.rotation, local_n), face_world, radius + face_distance));
    };
    Some((n, closest, radius - d))
}

fn poly_pair_sat(a: &Shape, ta: Transform, b: &Shape, tb: Transform) -> Option<(Vec3, Vec3, f32)> {
    let mut best = f32::INFINITY;
    let mut best_axis = [0.0, 1.0, 0.0];
    for i in 0..poly_face_count(a) {
        if !test_pair_axis(a, ta, b, tb, poly_face_axis(a, ta, i).unwrap(), &mut best, &mut best_axis) { return None; }
    }
    for i in 0..poly_face_count(b) {
        if !test_pair_axis(a, ta, b, tb, poly_face_axis(b, tb, i).unwrap(), &mut best, &mut best_axis) { return None; }
    }
    for i in 0..poly_edge_count(a) {
        let ea = poly_edge_axis(a, ta, i);
        for j in 0..poly_edge_count(b) {
            let eb = poly_edge_axis(b, tb, j);
            if !test_pair_axis(a, ta, b, tb, cross(ea, eb), &mut best, &mut best_axis) { return None; }
        }
    }
    let normal = orient_normal(best_axis, sub(ta.position, tb.position));
    let pa = shape_support_face_centre(a, ta, mul(normal, -1.0));
    let pb = shape_support_face_centre(b, tb, normal);
    Some((normal, mul(add(pa, pb), 0.5), best.max(0.0)))
}

fn test_pair_axis(a: &Shape, ta: Transform, b: &Shape, tb: Transform, axis: Vec3, best: &mut f32, best_axis: &mut Vec3) -> bool {
    let l2 = len2(axis);
    if l2 < 1.0e-10 { return true; }
    let n = mul(axis, 1.0 / l2.sqrt());
    let (amin, amax) = project_shape(a, ta, n);
    let (bmin, bmax) = project_shape(b, tb, n);
    let overlap = (amax - bmin).min(bmax - amin);
    if overlap < -1.0e-5 { return false; }
    if overlap < *best { *best = overlap.max(0.0); *best_axis = n; }
    true
}

fn poly_face_count(shape: &Shape) -> usize {
    match shape { Shape::Box { .. } => 3, Shape::ConvexHull(h) => h.face_count, Shape::Sphere { .. } => 0 }
}
fn poly_face_axis(shape: &Shape, transform: Transform, index: usize) -> Option<Vec3> {
    match shape {
        Shape::Box { .. } => Some(quat_rotate(transform.rotation, match index { 0 => [1.0,0.0,0.0], 1 => [0.0,1.0,0.0], _ => [0.0,0.0,1.0] })),
        Shape::ConvexHull(h) => if index < h.face_count { Some(quat_rotate(transform.rotation, h.face_normals[index])) } else { None },
        Shape::Sphere { .. } => None,
    }
}
fn poly_edge_count(shape: &Shape) -> usize {
    match shape { Shape::Box { .. } => 3, Shape::ConvexHull(h) => h.edge_count, Shape::Sphere { .. } => 0 }
}
fn poly_edge_axis(shape: &Shape, transform: Transform, index: usize) -> Vec3 {
    match shape {
        Shape::Box { .. } => quat_rotate(transform.rotation, match index { 0 => [1.0,0.0,0.0], 1 => [0.0,1.0,0.0], _ => [0.0,0.0,1.0] }),
        Shape::ConvexHull(h) => {
            let e = h.edges[index];
            quat_rotate(transform.rotation, sub(h.vertices[e[1] as usize], h.vertices[e[0] as usize]))
        }
        Shape::Sphere { .. } => [0.0; 3],
    }
}

/// Centre of the support feature rather than an arbitrary extreme vertex.
/// This makes face contacts stable for boxes resting on a broad plane and for
/// aligned box stacks, while the actual support function remains exact.
fn shape_support_face_centre(shape: &Shape, transform: Transform, direction: Vec3) -> Vec3 {
    let local_dir = quat_inv_rotate(transform.rotation, direction);
    let local = match shape {
        Shape::Sphere { radius } => mul(normalize(local_dir), *radius),
        Shape::Box { half_extents: h } => [
            if local_dir[0].abs() > 1.0e-5 { h[0] * local_dir[0].signum() } else { 0.0 },
            if local_dir[1].abs() > 1.0e-5 { h[1] * local_dir[1].signum() } else { 0.0 },
            if local_dir[2].abs() > 1.0e-5 { h[2] * local_dir[2].signum() } else { 0.0 },
        ],
        Shape::ConvexHull(h) => {
            let mut max_dot = f32::NEG_INFINITY;
            for i in 0..h.vertex_count { max_dot = max_dot.max(dot(h.vertices[i], local_dir)); }
            let tolerance = 1.0e-4 * (1.0 + max_dot.abs());
            let mut centre = [0.0; 3];
            let mut count = 0usize;
            for i in 0..h.vertex_count {
                if max_dot - dot(h.vertices[i], local_dir) <= tolerance {
                    centre = add(centre, h.vertices[i]);
                    count += 1;
                }
            }
            if count > 0 { mul(centre, 1.0 / count as f32) } else { h.vertices[0] }
        }
    };
    add(transform.position, quat_rotate(transform.rotation, local))
}

fn project_shape(shape: &Shape, transform: Transform, axis: Vec3) -> (f32, f32) {
    // SAT axes are normalized before reaching this function. Projecting in
    // local space avoids rotating every hull vertex twice for every axis.
    let local_axis = quat_inv_rotate(transform.rotation, axis);
    let centre = dot(transform.position, axis);
    match shape {
        Shape::Sphere { radius } => (centre - *radius, centre + *radius),
        Shape::Box { half_extents: h } => {
            let extent = h[0] * local_axis[0].abs()
                + h[1] * local_axis[1].abs()
                + h[2] * local_axis[2].abs();
            (centre - extent, centre + extent)
        }
        Shape::ConvexHull(h) => {
            let mut lo = f32::INFINITY;
            let mut hi = f32::NEG_INFINITY;
            for i in 0..h.vertex_count {
                let d = dot(h.vertices[i], local_axis);
                lo = lo.min(d);
                hi = hi.max(d);
            }
            (centre + lo, centre + hi)
        }
    }
}

fn orient_normal(axis: Vec3, centre_delta: Vec3) -> Vec3 {
    let n = normalize(axis);
    if dot(n, centre_delta) < 0.0 { mul(n, -1.0) } else { n }
}

fn closest_point_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ap = sub(p, a);
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 { return a; }
    let bp = sub(p, b);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 { return b; }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 { return add(a, mul(ab, d1 / (d1 - d3))); }
    let cp = sub(p, c);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 { return c; }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 { return add(a, mul(ac, d2 / (d2 - d6))); }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return add(b, mul(sub(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6))));
    }
    let denom = 1.0 / (va + vb + vc);
    add(add(a, mul(ab, vb * denom)), mul(ac, vc * denom))
}

fn apply_pair_impulse(a: &mut Body, b: Option<&mut Body>, point: Vec3, impulse: Vec3) {
    if a.inv_mass > 0.0 {
        a.velocity = add(a.velocity, mul(impulse, a.inv_mass));
        let ra = sub(point, a.transform.position);
        a.angular_velocity = add(a.angular_velocity, apply_inv_inertia(a, cross(ra, impulse)));
    }
    if let Some(bb) = b {
        if bb.inv_mass > 0.0 {
            bb.velocity = sub(bb.velocity, mul(impulse, bb.inv_mass));
            let rb = sub(point, bb.transform.position);
            bb.angular_velocity = sub(bb.angular_velocity, apply_inv_inertia(bb, cross(rb, impulse)));
        }
    }
}

fn two_mut<T>(items: &mut [T], a: usize, b: Option<usize>) -> (&mut T, Option<&mut T>) {
    if let Some(bi) = b {
        debug_assert_ne!(a, bi);
        if a < bi {
            let (left, right) = items.split_at_mut(bi);
            (&mut left[a], Some(&mut right[0]))
        } else {
            let (left, right) = items.split_at_mut(a);
            (&mut right[0], Some(&mut left[bi]))
        }
    } else { (&mut items[a], None) }
}

fn apply_inv_inertia(body: &Body, torque: Vec3) -> Vec3 {
    let local = quat_inv_rotate(body.transform.rotation, torque);
    quat_rotate(body.transform.rotation, [local[0] * body.inv_inertia[0], local[1] * body.inv_inertia[1], local[2] * body.inv_inertia[2]])
}

fn quat_integrate(q: Quat, omega: Vec3, dt: f32) -> Quat {
    let [x, y, z, w] = q;
    let [wx, wy, wz] = omega;
    quat_normalize([
        x + 0.5 * dt * (wx * w + wy * z - wz * y),
        y + 0.5 * dt * (-wx * z + wy * w + wz * x),
        z + 0.5 * dt * (wx * y - wy * x + wz * w),
        w + 0.5 * dt * (-wx * x - wy * y - wz * z),
    ])
}

fn quat_normalize(q: Quat) -> Quat {
    let l2 = q[0]*q[0] + q[1]*q[1] + q[2]*q[2] + q[3]*q[3];
    if !l2.is_finite() || l2 < EPS { [0.0, 0.0, 0.0, 1.0] }
    else { let s = 1.0 / l2.sqrt(); [q[0]*s, q[1]*s, q[2]*s, q[3]*s] }
}

fn quat_rotate(q: Quat, v: Vec3) -> Vec3 {
    let qv = [q[0], q[1], q[2]];
    let t = mul(cross(qv, v), 2.0);
    add(v, add(mul(t, q[3]), cross(qv, t)))
}
fn quat_inv_rotate(q: Quat, v: Vec3) -> Vec3 { quat_rotate([-q[0], -q[1], -q[2], q[3]], v) }

fn aabb_overlap(amin: Vec3, amax: Vec3, bmin: Vec3, bmax: Vec3) -> bool {
    amin[0] <= bmax[0] && amax[0] >= bmin[0]
        && amin[1] <= bmax[1] && amax[1] >= bmin[1]
        && amin[2] <= bmax[2] && amax[2] >= bmin[2]
}
fn finite3(v: Vec3) -> bool { v[0].is_finite() && v[1].is_finite() && v[2].is_finite() }
fn add(a: Vec3, b: Vec3) -> Vec3 { [a[0]+b[0], a[1]+b[1], a[2]+b[2]] }
fn sub(a: Vec3, b: Vec3) -> Vec3 { [a[0]-b[0], a[1]-b[1], a[2]-b[2]] }
fn mul(a: Vec3, s: f32) -> Vec3 { [a[0]*s, a[1]*s, a[2]*s] }
fn dot(a: Vec3, b: Vec3) -> f32 { a[0]*b[0] + a[1]*b[1] + a[2]*b[2] }
fn cross(a: Vec3, b: Vec3) -> Vec3 { [a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0]] }
fn len2(a: Vec3) -> f32 { dot(a, a) }
fn len(a: Vec3) -> f32 { len2(a).sqrt() }
fn normalize(a: Vec3) -> Vec3 { let l = len(a); if l > EPS && l.is_finite() { mul(a, 1.0/l) } else { [0.0, 1.0, 0.0] } }
fn min3(a: Vec3, b: Vec3) -> Vec3 { [a[0].min(b[0]), a[1].min(b[1]), a[2].min(b[2])] }
fn max3(a: Vec3, b: Vec3) -> Vec3 { [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])] }

#[cfg(test)]
mod tests {
    use super::*;

    fn floor_mesh() -> StaticMesh {
        let vertices = [
            [-20.0, 0.0, -20.0], [20.0, 0.0, -20.0],
            [20.0, 0.0, 20.0], [-20.0, 0.0, 20.0],
        ];
        StaticMesh::new(&vertices, &[[0, 2, 1], [0, 3, 2]])
    }

    fn box_shape() -> Shape { Shape::cuboid([0.5, 0.5, 0.5]) }
    fn hundred_boxes_world(asleep: bool) -> World {
        let mut world = World::new(floor_mesh());
        world.set_max_awake(128);
        world.set_gravity([0.0; 3]);
        let mut tuning = Tuning::default();
        tuning.sleep_steps = u16::MAX;
        world.set_tuning(tuning);
        for index in 0..100 {
            let x = (index % 10) as f32 * 2.0 - 9.0;
            let z = (index / 10) as f32 * 2.0 - 9.0;
            let id = world.add_body(box_shape(), Transform::from_translation([x, 0.5, z]), 1.0);
            if asleep { world.set_body_awake(id, false); }
        }
        world
    }
    #[test]
    fn box_falls_to_plane_and_sleeps() {
        let mut world = World::new(floor_mesh());
        let id = world.add_body(box_shape(), Transform::from_translation([0.0, 3.0, 0.0]), 2.0);
        for _ in 0..600 { world.step(); }
        let t = world.transform(id).unwrap();
        assert!((t.position[1] - 0.5).abs() < 0.08, "rest y={}", t.position[1]);
        assert_eq!(world.awake_count(), 0, "body did not sleep");
    }
    #[test]
    fn remove_body_hides_it_without_shifting_later_ids() {
        let mut world = World::new(floor_mesh());
        let removed = world.add_body(box_shape(), Transform::from_translation([0.0, 2.0, 0.0]), 1.0);
        let remaining = world.add_body(box_shape(), Transform::from_translation([2.0, 2.0, 0.0]), 1.0);
        assert!(world.remove_body(removed));
        assert_eq!(world.transform(removed), None);
        assert_eq!(world.transform(remaining).unwrap().position, [2.0, 2.0, 0.0]);
        assert_eq!(world.awake_count(), 1);
        assert!(!world.remove_body(removed));
        world.step();
        assert_eq!(world.transform(removed), None);
    }
    #[test]
    fn three_box_stack_stays_stable_for_ten_seconds() {
        let mut world = World::new(floor_mesh());
        let mut ids = [BodyId(0); 3];
        for (i, id) in ids.iter_mut().enumerate() {
            *id = world.add_body(box_shape(), Transform::from_translation([0.0, 0.5 + i as f32 * 1.01, 0.0]), 2.0);
        }
        for _ in 0..600 { world.step(); }
        let y0 = world.transform(ids[0]).unwrap().position[1];
        let y1 = world.transform(ids[1]).unwrap().position[1];
        let y2 = world.transform(ids[2]).unwrap().position[1];
        assert!((y0 - 0.5).abs() < 0.12, "bottom y={y0}");
        assert!((y1 - 1.5).abs() < 0.18, "middle y={y1}");
        assert!((y2 - 2.5).abs() < 0.22, "top y={y2}");
    }

    fn determinism_run() -> Vec<Transform> {
        let mut world = World::new(floor_mesh());
        for i in 0..8 {
            let x = (i % 4) as f32 * 1.2 - 1.8;
            let z = (i / 4) as f32 * 1.2 - 0.6;
            world.add_body(box_shape(), Transform::from_translation([x, 2.0 + (i % 3) as f32, z]), 1.0 + i as f32);
        }
        for _ in 0..240 { world.step(); }
        (0..8).map(|i| world.transform(BodyId(i)).unwrap()).collect()
    }

    #[test]
    fn identical_runs_are_bit_deterministic() {
        let a = determinism_run();
        let b = determinism_run();
        for (x, y) in a.iter().zip(b.iter()) {
            for k in 0..3 { assert_eq!(x.position[k].to_bits(), y.position[k].to_bits()); }
            for k in 0..4 { assert_eq!(x.rotation[k].to_bits(), y.rotation[k].to_bits()); }
        }
    }
    #[test]
    fn borrowed_collide_world_supports_a_falling_body_without_mesh_copy() {
        let floor = collide::World::build(&[
            collide::CollTri { v: [[-20.0, 0.0, -20.0], [20.0, 0.0, 20.0], [20.0, 0.0, -20.0]] },
            collide::CollTri { v: [[-20.0, 0.0, -20.0], [20.0, 0.0, 20.0], [-20.0, 0.0, 20.0]] },
        ], 64.0);
        assert_eq!(floor.tri_count(), 2);
        let mut world = World::new(StaticMesh::empty());
        assert_eq!(world.static_mesh.triangle_count(), 0);
        let id = world.add_body(Shape::sphere(0.5), Transform::from_translation([0.0, 2.0, 0.0]), 1.0);
        for _ in 0..600 { world.step_with_static_collider(&floor); }
        let y = world.transform(id).unwrap().position[1];
        assert!((y - 0.5).abs() < 0.08, "borrowed floor rest y={y}");
        assert_eq!(world.awake_count(), 0, "borrowed-collider body did not sleep");
    }

    #[test]
    fn default_awake_body_cap_is_32() {
        let mut world = World::new(floor_mesh());
        for i in 0..40 {
            world.add_body(box_shape(), Transform::from_translation([i as f32 * 2.0, 10.0, 0.0]), 1.0);
        }
        assert_eq!(world.awake_count(), 32);
    }
    #[test]
    fn sleeping_bodies_are_removed_from_the_active_step_set() {
        use std::time::Instant;
        let mut sleeping = hundred_boxes_world(true);
        let mut awake = hundred_boxes_world(false);
        assert_eq!(sleeping.awake_count(), 0);
        assert_eq!(awake.awake_count(), 100);
        // Warm the awake body's inactive BVH so setup cost is not part of the
        // steady-state comparison. Both worlds then execute the same 600 ticks.
        awake.step();
        let started = Instant::now();
        for _ in 0..600 { sleeping.step(); }
        let sleeping_time = started.elapsed();
        let started = Instant::now();
        for _ in 0..600 { awake.step(); }
        let awake_time = started.elapsed();
        assert!(sleeping_time.as_secs_f64() < awake_time.as_secs_f64() * 0.01,
            "sleeping={sleeping_time:?}, awake={awake_time:?}");
    }
    #[test]
    fn impulse_wakes_a_sleeping_body_and_it_moves() {
        let mut world = World::new(floor_mesh());
        let id = world.add_body(box_shape(), Transform::from_translation([0.0, 3.0, 0.0]), 1.0);
        world.set_body_awake(id, false);
        assert_eq!(world.awake_count(), 0);
        world.apply_impulse(id, [0.0, 3.0, 0.0], [1.0, 0.0, 0.0]);
        assert_eq!(world.awake_count(), 1);
        for _ in 0..5 { world.step(); }
        let moved = world.transform(id).unwrap().position;
        assert!(moved[0] > 0.05, "impulse did not move body: {moved:?}");
        assert!(moved[1] < 3.0, "gravity did not resume after wake: {moved:?}");
    }
    #[test]
    fn awake_body_contact_wakes_a_sleeping_dynamic_neighbor() {
        let mut world = World::new(StaticMesh::empty());
        world.set_gravity([0.0; 3]);
        let sleeping = world.add_body(box_shape(), Transform::from_translation([0.5, 0.0, 0.0]), 1.0);
        world.set_body_awake(sleeping, false);
        let _awake = world.add_body(box_shape(), Transform::from_translation([0.0, 0.0, 0.0]), 1.0);
        assert_eq!(world.awake_count(), 1);
        world.step();
        assert_eq!(world.awake_count(), 2, "contact did not wake the inactive BVH candidate");
    }
    #[test]
    fn contact_wake_propagates_through_a_sleeping_chain() {
        let mut world = World::new(StaticMesh::empty());
        world.set_gravity([0.0; 3]);
        let first = world.add_body(box_shape(), Transform::from_translation([0.0, 0.0, 0.0]), 1.0);
        let second = world.add_body(box_shape(), Transform::from_translation([0.9, 0.0, 0.0]), 1.0);
        let third = world.add_body(box_shape(), Transform::from_translation([1.8, 0.0, 0.0]), 1.0);
        world.set_body_awake(second, false);
        world.set_body_awake(third, false);
        assert_eq!(world.awake_count(), 1);
        world.step();
        assert_eq!(world.awake_count(), 3, "wake did not propagate along touching bodies");
        assert!(world.transform(first).is_some());
    }
    #[test]
    fn convex_hull_builds_faces_and_edges() {
        let points = [
            [-0.5,-0.5,-0.5], [0.5,-0.5,-0.5], [0.5,0.5,-0.5], [-0.5,0.5,-0.5],
            [-0.5,-0.5,0.5], [0.5,-0.5,0.5], [0.5,0.5,0.5], [-0.5,0.5,0.5],
        ];
        let hull = ConvexHull::new(&points).unwrap();
        assert_eq!(hull.vertex_count(), 8);
        assert!(hull.face_count >= 6);
        assert!(hull.edge_count >= 12);
    }

    #[test]
    #[ignore = "manual CPU benchmark: 20k static triangles x 600 fixed steps"]
    fn benchmark_hulls_8_32_64_on_20k_triangles() {
        use std::time::Instant;
        let side = 100usize;
        let mut vertices = Vec::with_capacity((side + 1) * (side + 1));
        for z in 0..=side {
            for x in 0..=side { vertices.push([x as f32 - 50.0, 0.0, z as f32 - 50.0]); }
        }
        let mut indices = Vec::with_capacity(side * side * 2);
        for z in 0..side {
            for x in 0..side {
                let a = (z * (side + 1) + x) as u32;
                let b = a + 1;
                let c = a + (side + 1) as u32;
                let d = c + 1;
                indices.push([a, c, b]);
                indices.push([b, c, d]);
            }
        }
        let mesh = StaticMesh::new(&vertices, &indices);
        assert_eq!(mesh.triangle_count(), 20_000);
        let hull_vertices = [
            [-0.35,-0.35,-0.35], [0.35,-0.35,-0.35], [0.35,0.35,-0.35], [-0.35,0.35,-0.35],
            [-0.35,-0.35,0.35], [0.35,-0.35,0.35], [0.35,0.35,0.35], [-0.35,0.35,0.35],
        ];
        let hull = Shape::convex_hull(&hull_vertices).unwrap();
        for count in [8usize, 32, 64] {
            let mut world = World::new(StaticMesh::new(&vertices, &indices));
            world.set_max_awake(count);
            for i in 0..count {
                let x = (i % 8) as f32 * 1.25 - 4.5;
                let z = (i / 8) as f32 * 1.25 - 4.0;
                world.add_body(hull.clone(), Transform::from_translation([x, 2.0 + (i % 5) as f32 * 0.4, z]), 8.0);
            }
            let start = Instant::now();
            for _ in 0..600 { world.step(); }
            let elapsed = start.elapsed().as_secs_f64();
            println!("{count} awake hulls: {:.2} us/step", elapsed * 1.0e6 / 600.0);
        }
    }
}
