//! Runtime loading and simulation of the baker's compact FDYN sidecar.
use cells::{Cell, Gl, GpuChunk};
use physics::{BodyId, Shape, StaticMesh, Transform, World};
use std::fs;
use std::path::Path;
use std::time::Instant;

const FIXED_DT: f32 = 1.0 / 60.0;
const MAX_CATCHUP_STEPS: usize = 2;

#[derive(Clone, Debug)]
enum DynShape {
    Sphere(f32),
    Box([f32; 3]),
    Hull(Vec<[f32; 3]>),
}

struct DynMesh {
    material: u32,
    vertices: Vec<u8>,
    indices: Vec<u8>,
    aabb_min: [f32; 3],
    aabb_max: [f32; 3],
}

struct DynBody {
    reference_id: u32,
    base_form_id: u32,
    transform: Transform,
    mass: f32,
    shape: DynShape,
    meshes: Vec<DynMesh>,
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(count).ok_or_else(|| "FDYN size overflow".to_string())?;
        let out = self.bytes.get(self.at..end).ok_or_else(|| "truncated FDYN".to_string())?;
        self.at = end;
        Ok(out)
    }
    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().map_err(|_| "bad FDYN u32")?))
    }
    fn f32(&mut self) -> Result<f32, String> {
        let value = f32::from_bits(self.u32()?);
        if !value.is_finite() { return Err("non-finite FDYN float".into()); }
        Ok(value)
    }
    fn vec3(&mut self) -> Result<[f32; 3], String> { Ok([self.f32()?, self.f32()?, self.f32()?]) }
}

fn parse_dyn(bytes: &[u8]) -> Result<Vec<DynBody>, String> {
    let mut c = Cursor { bytes, at: 0 };
    if c.take(4)? != b"FDYN" { return Err("bad FDYN magic".into()); }
    let version = c.u32()?;
    if version != 2 { return Err(format!("unsupported FDYN version {version}")); }
    let body_count = c.u32()? as usize;
    if body_count > 100_000 { return Err("FDYN body count exceeds limit".into()); }
    let mut bodies = Vec::with_capacity(body_count);
    for _ in 0..body_count {
        let reference_id = c.u32()?;
        let base_form_id = c.u32()?;
        let position = c.vec3()?;
        let rotation = [c.f32()?, c.f32()?, c.f32()?, c.f32()?];
        let mass = c.f32()?;
        let shape_tag = c.u32()?;
        let shape = match shape_tag {
            0 => DynShape::Sphere(c.f32()?),
            1 => DynShape::Box(c.vec3()?),
            2 => {
                let count = c.u32()? as usize;
                if !(4..=64).contains(&count) { return Err("FDYN hull vertex count outside 4..=64".into()); }
                let mut vertices = Vec::with_capacity(count);
                for _ in 0..count { vertices.push(c.vec3()?); }
                DynShape::Hull(vertices)
            }
            tag => return Err(format!("unknown FDYN shape tag {tag}")),
        };
        let mesh_count = c.u32()? as usize;
        if mesh_count > 4096 { return Err("FDYN mesh count exceeds limit".into()); }
        let mut meshes = Vec::with_capacity(mesh_count);
        for _ in 0..mesh_count {
            let material = c.u32()?;
            let vertex_count = c.u32()? as usize;
            let index_count = c.u32()? as usize;
            let aabb_min = c.vec3()?;
            let aabb_max = c.vec3()?;
            if vertex_count > 1_000_000 || index_count > 3_000_000 || index_count % 3 != 0 {
                return Err("FDYN mesh dimensions exceed limits".into());
            }
            let vertices = c.take(vertex_count.checked_mul(24).ok_or_else(|| "FDYN vertex size overflow".to_string())?)?.to_vec();
            let indices = c.take(index_count.checked_mul(2).ok_or_else(|| "FDYN index size overflow".to_string())?)?.to_vec();
            for pair in indices.chunks_exact(2) {
                let index = u16::from_le_bytes([pair[0], pair[1]]) as usize;
                if index >= vertex_count { return Err("FDYN index outside vertex array".into()); }
            }
            meshes.push(DynMesh { material, vertices, indices, aabb_min, aabb_max });
        }
        bodies.push(DynBody { reference_id, base_form_id, transform: Transform::new(position, rotation), mass, shape, meshes });
    }
    if c.at != bytes.len() { return Err("trailing bytes in FDYN".into()); }
    Ok(bodies)
}

struct DrawMesh {
    body: BodyId,
    chunk: GpuChunk,
    /// c-298: local-space render vertices (24-byte layout) + u16 indices, kept for batching.
    vertices: Vec<u8>,
    indices: Vec<u8>,
    /// Drawn inside a sleeping-clutter batch this frame (not individually).
    batched: bool,
}

/// c-298: one merged VBO/IBO of sleeping bodies sharing an opaque material (world space).
struct ClutterBatch {
    material: u32,
    chunk: GpuChunk,
}

struct BodyContact {
    id: BodyId,
    reference_id: u32,
    base_form_id: u32,
    mass: f32,
    radius: f32,
}

pub struct PhysicsScene {
    world: World,
    draws: Vec<DrawMesh>,
    batches: Vec<ClutterBatch>,
    /// Rebuild every batch at the next update (load, removal).
    batches_dirty: bool,
    contacts: Vec<BodyContact>,
    accumulator: f32,
    log_elapsed: f32,
    step_ms: f32,
    max_steps: usize,
}

pub fn load(
    gl: &mut dyn Gl,
    data_dir: &str,
    cell: &Cell,
    log: &mut dyn FnMut(&str),
) -> Result<Option<PhysicsScene>, String> {
    let root = Path::new(data_dir);
    // c-222 (owner): ux0:data/fnvhouse/physics.txt = 0 off, 1 on (default), 2 low budget (1 awake body, 1 step per frame)
    let mode = fs::read_to_string(root.join("physics.txt")).ok().and_then(|s| s.trim().parse::<u8>().ok()).unwrap_or(1);
    if mode == 0 || root.join("physics_off").exists() {
        log("physics: OFF (physics.txt = 0 or physics_off)");
        return Ok(None);
    }
    let low_budget = mode == 2;
    if low_budget { log("physics: LOW budget (physics.txt = 2)"); }
    let path = cells::cell_dir(&root.to_string_lossy(), &cell.name).join(format!("{}.dyn", cell.name));
    if !cells::file_exists(&path) { return Ok(None); }
    let bytes = cells::read_file(&path).map_err(|e| format!("reading {}: {e}", path.display()))?;
    let bodies = parse_dyn(&bytes)?;
    log(&format!("physics: {} bodies parsed from {} bytes", bodies.len(), bytes.len())); super::log_heap("physics: after parse"); // c-216 probe
    let static_triangle_count = cell.world.as_ref().map_or(0, |world| world.tri_count());
    log(&format!("physics: borrowed static collider {} tris", static_triangle_count)); super::log_heap("physics: before World::new"); // c-216 probe
    let mut world = World::new(StaticMesh::empty());
    super::log_heap("physics: after World::new"); // c-216 probe
    // FNV's runtime coordinates are Z-up; override physics::World's Y-up default.
    world.set_gravity([0.0, 0.0, -9.81]);
    world.set_max_awake(6); // c-202: Vita budget (12 cost ~940 ms/s when nothing slept)
    if low_budget { world.set_max_awake(1); }
    // c-202: game units (≈1.4 cm, gravity ≈ 687 u/s²): heavy feel, settles within ~0.3 s, sleeps quickly
    world.set_tuning(physics::Tuning { sleep_linear: 4.0, sleep_angular: 0.6, sleep_steps: 20, linear_damping: 2.5, angular_damping: 5.0 });
    let mut draws = Vec::new();
    let mut contacts = Vec::new();
    for (body_index, body) in bodies.into_iter().enumerate() {
        if body_index % 32 == 0 { log(&format!("physics: body {body_index}")); super::log_heap("physics: bodies"); } // c-216 probe
        let mut transform = body.transform;
        let (shape, radius, recenter) = match &body.shape {
            DynShape::Sphere(radius) => (Shape::sphere(*radius), *radius, [0.0; 3]),
            DynShape::Box(half_extents) => (
                Shape::cuboid(*half_extents),
                (half_extents[0]*half_extents[0] + half_extents[1]*half_extents[1] + half_extents[2]*half_extents[2]).sqrt(),
                [0.0; 3],
            ),
            DynShape::Hull(vertices) => {
                // ConvexHull::new recentres its points around their mean. Move the
                // body origin to that same centre and recenter render vertices too.
                let mut centre = [0.0f32; 3];
                for point in vertices { for axis in 0..3 { centre[axis] += point[axis]; } }
                for axis in 0..3 { centre[axis] /= vertices.len() as f32; }
                let [x, y, z, w] = transform.rotation;
                let rotated = [
                    (1.0 - 2.0*(y*y + z*z))*centre[0] + 2.0*(x*y - z*w)*centre[1] + 2.0*(x*z + y*w)*centre[2],
                    2.0*(x*y + z*w)*centre[0] + (1.0 - 2.0*(x*x + z*z))*centre[1] + 2.0*(y*z - x*w)*centre[2],
                    2.0*(x*z - y*w)*centre[0] + 2.0*(y*z + x*w)*centre[1] + (1.0 - 2.0*(x*x + y*y))*centre[2],
                ];
                for axis in 0..3 { transform.position[axis] += rotated[axis]; }
                let radius = vertices.iter().map(|p| {
                    let dx = p[0] - centre[0]; let dy = p[1] - centre[1]; let dz = p[2] - centre[2];
                    (dx*dx + dy*dy + dz*dz).sqrt()
                }).fold(0.0f32, f32::max);
                (Shape::convex_hull(vertices).map_err(|e| format!("FDYN convex hull: {e:?}"))?, radius, centre)
            }
        };
        let id = world.add_body(shape, transform, body.mass);
        world.set_body_awake(id, false);
        contacts.push(BodyContact {
            id,
            reference_id: body.reference_id,
            base_form_id: body.base_form_id,
            mass: body.mass,
            radius: radius.max(0.1),
        });
        for mesh in body.meshes {
            if mesh.indices.is_empty() { continue; }
            let vbo = gl.gen_buffer();
            let ibo = gl.gen_buffer();
            let mut render_vertices = mesh.vertices;
            if recenter != [0.0; 3] {
                for vertex in render_vertices.chunks_exact_mut(24) {
                    for axis in 0..3 {
                        let at = axis * 4;
                        let value = f32::from_le_bytes([vertex[at], vertex[at + 1], vertex[at + 2], vertex[at + 3]]);
                        vertex[at..at + 4].copy_from_slice(&(value - recenter[axis]).to_le_bytes());
                    }
                }
            }
            gl.buffer_data(false, vbo, &render_vertices);
            gl.buffer_data(true, ibo, &mesh.indices);
            let index_count = (mesh.indices.len() / 2) as i32;
            draws.push(DrawMesh {
                body: id,
                vertices: render_vertices,
                indices: mesh.indices,
                batched: false,
                chunk: GpuChunk {
                    vbo,
                    ibo,
                    index_count,
                    material: mesh.material,
                    aabb_min: mesh.aabb_min,
                    aabb_max: mesh.aabb_max,
                    lod1_offset: 0,
                    lod1_count: 0,
                    size_class: 0,
                    flags: 0,
                    far_group: 0,
                    group_center: [0.0; 3],
                    lod_state: std::cell::Cell::new(0),
                },
            });
        }
    }
    log(&format!("physics: loaded {} bodies / {} meshes (awake cap 6)", contacts.len(), draws.len()));
    Ok(Some(PhysicsScene {
        world,
        draws,
        batches: Vec::new(),
        batches_dirty: true,
        contacts,
        accumulator: 0.0,
        max_steps: if low_budget { 1 } else { MAX_CATCHUP_STEPS },
        log_elapsed: 0.0,
        step_ms: 0.0,
    }))
}
impl PhysicsScene {
    pub fn step(&mut self, dt: f32, static_collider: Option<&dyn physics::StaticCollider>, log: &mut dyn FnMut(&str)) {
        self.accumulator = (self.accumulator + dt.clamp(0.0, 0.1)).min(0.25);
        let started = Instant::now();
        let mut steps = 0usize;
        while self.accumulator >= FIXED_DT && steps < self.max_steps {
            // Still consume fixed time while every body sleeps. The world
            // itself has an O(1) idle return and performs no collider query.
            if self.world.awake_count() != 0 {
                if let Some(collider) = static_collider {
                    self.world.step_with_static_collider(collider);
                } else {
                    self.world.step();
                }
            }
            self.accumulator -= FIXED_DT;
            steps += 1;
        }
        self.accumulator = drop_catchup_backlog(self.accumulator, steps);
        self.step_ms += started.elapsed().as_secs_f32() * 1000.0;
        self.log_elapsed += dt.max(0.0);
        if self.log_elapsed >= 1.0 {
            log(&format!("physics: awake={} bodies={} step_ms/s={:.3}", self.world.awake_count(), self.contacts.len(), self.step_ms));
            self.log_elapsed -= 1.0;
            self.step_ms = 0.0;
        }
    }

    /// Approximate the player's swept vertical capsule against dynamic bounds;
    /// the static collide crate remains the authoritative world-movement solver.
    pub fn bump_player(&mut self, old: [f32; 3], new: [f32; 3], dt: f32, radius: f32, height: f32) {
        let dx = new[0] - old[0];
        let dy = new[1] - old[1];
        let len_sq = dx*dx + dy*dy;
        if len_sq < 1.0e-8 || dt <= 0.0 { return; }
        let speed = (len_sq.sqrt() / dt).min(10.0);
        for body in &self.contacts {
            let Some(transform) = self.world.transform(body.id) else { continue };
            let t = (((transform.position[0] - old[0]) * dx + (transform.position[1] - old[1]) * dy) / len_sq).clamp(0.0, 1.0);
            let closest = [old[0] + dx * t, old[1] + dy * t];
            let ox = transform.position[0] - closest[0];
            let oy = transform.position[1] - closest[1];
            let reach = radius + body.radius;
            let z_min = old[2].min(new[2]) - body.radius;
            let z_max = old[2].max(new[2]) + height + body.radius;
            if ox*ox + oy*oy <= reach*reach && transform.position[2] >= z_min && transform.position[2] <= z_max {
                let inv_len = len_sq.sqrt().recip();
                let max_impulse = (body.mass * 2.0).max(0.1);
                let impulse_mag = (body.mass * speed * 0.04).clamp(0.05, max_impulse * 0.3); // c-202: heavier feel
                let impulse = [dx * inv_len * impulse_mag, dy * inv_len * impulse_mag, 0.0]; // c-202: no upward kick
                let dist = (ox*ox + oy*oy).sqrt().max(0.001);
                let contact = [
                    transform.position[0] - ox / dist * body.radius,
                    transform.position[1] - oy / dist * body.radius,
                    transform.position[2],
                ];
                self.world.apply_impulse(body.id, contact, impulse);
            }
        }
    }
    /// Return the current physics position for the placed REFR, if it owns a body.
    pub fn reference_position(&self, reference_id: u32) -> Option<[f32; 3]> {
        let body = self.contacts.iter().find(|body| body.reference_id == reference_id)?;
        self.world.transform(body.id).map(|transform| transform.position)
    }
    /// Base form recorded beside the REFR in FDYN, for identity checks and pickup logs.
    pub fn reference_base_form(&self, reference_id: u32) -> Option<u32> {
        self.contacts.iter().find(|body| body.reference_id == reference_id)
            .map(|body| body.base_form_id)
    }
    /// Remove every render buffer and physics body associated with this placed reference.
    /// `swap_remove` and the physics tombstone preserve BodyId indices without allocating.
    pub fn remove_reference(&mut self, gl: &mut dyn Gl, reference_id: u32) -> bool {
        let Some(contact_index) = self.contacts.iter().position(|body| body.reference_id == reference_id) else {
            return false;
        };
        let body_id = self.contacts[contact_index].id;
        let removed = self.world.remove_body(body_id);
        let mut draw_index = 0;
        while draw_index < self.draws.len() {
            if self.draws[draw_index].body == body_id {
                let draw = self.draws.swap_remove(draw_index);
                gl.delete_buffer(draw.chunk.vbo);
                gl.delete_buffer(draw.chunk.ibo);
            } else {
                draw_index += 1;
            }
        }
        self.contacts.swap_remove(contact_index);
        self.batches_dirty = true; // c-298: indices moved; rebuild clutter batches
        removed
    }
    /// Apply the already-restored world ledger to a newly loaded cell without growing storage.
    pub fn remove_disabled_refs(
        &mut self,
        gl: &mut dyn Gl,
        mut is_disabled: impl FnMut(u32) -> bool,
    ) -> usize {
        let mut index = 0;
        let mut removed = 0;
        while index < self.contacts.len() {
            let reference_id = self.contacts[index].reference_id;
            if is_disabled(reference_id) {
                if self.remove_reference(gl, reference_id) { removed += 1; }
                else { index += 1; }
            } else {
                index += 1;
            }
        }
        removed
    }
    /// c-298: merge sleeping bodies into per-material world-space batches (Doc house: ~164
    /// clutter draws → a few). Only opaque, non-blended materials (`batchable`) are merged, so
    /// draw order among blended or translucent meshes is unchanged. A material's batches are
    /// rebuilt only when one of its meshes changes sleep state (wake on bump, sleep after
    /// settling); positions of sleeping bodies do not change, so the pixels are the same.
    pub fn update_batches(&mut self, gl: &mut dyn Gl, batchable: impl Fn(u32) -> bool) {
        let mut changed: Vec<u32> = Vec::new();
        for draw in &self.draws {
            let want = batchable(draw.chunk.material) && self.world.transform(draw.body).is_some() && !self.world.is_awake(draw.body);
            if (want != draw.batched || self.batches_dirty) && !changed.contains(&draw.chunk.material) {
                changed.push(draw.chunk.material);
            }
        }
        if changed.is_empty() && !self.batches_dirty { return; }
        if self.batches_dirty {
            for batch in self.batches.drain(..) { gl.delete_buffer(batch.chunk.vbo); gl.delete_buffer(batch.chunk.ibo); }
            self.batches_dirty = false;
        } else {
            let mut index = 0;
            while index < self.batches.len() {
                if changed.contains(&self.batches[index].material) {
                    let batch = self.batches.swap_remove(index);
                    gl.delete_buffer(batch.chunk.vbo);
                    gl.delete_buffer(batch.chunk.ibo);
                } else { index += 1; }
            }
        }
        const STRIDE: usize = 24;
        const MAX_VERTICES: usize = 65_535;
        for &material in &changed {
            let mut vertices: Vec<u8> = Vec::new();
            let mut indices: Vec<u8> = Vec::new();
            let mut aabb_min = [f32::MAX; 3];
            let mut aabb_max = [f32::MIN; 3];
            let mut flush = |vertices: &mut Vec<u8>, indices: &mut Vec<u8>, aabb_min: &mut [f32; 3], aabb_max: &mut [f32; 3], batches: &mut Vec<ClutterBatch>| {
                if indices.is_empty() { return; }
                let (vbo, ibo) = (gl.gen_buffer(), gl.gen_buffer());
                gl.buffer_data(false, vbo, vertices);
                gl.buffer_data(true, ibo, indices);
                batches.push(ClutterBatch { material, chunk: GpuChunk {
                    vbo, ibo, index_count: (indices.len() / 2) as i32, material,
                    aabb_min: *aabb_min, aabb_max: *aabb_max, lod1_offset: 0, lod1_count: 0, size_class: 0, flags: 0,
                    far_group: 0, group_center: [0.0; 3], lod_state: std::cell::Cell::new(0),
                } });
                vertices.clear(); indices.clear();
                *aabb_min = [f32::MAX; 3]; *aabb_max = [f32::MIN; 3];
            };
            for draw in self.draws.iter_mut().filter(|draw| draw.chunk.material == material) {
                draw.batched = batchable(material) && !self.world.is_awake(draw.body);
                let Some(transform) = self.world.transform(draw.body).filter(|_| draw.batched) else { draw.batched = false; continue };
                let count = draw.vertices.len() / STRIDE;
                if count > MAX_VERTICES { draw.batched = false; continue; }
                if vertices.len() / STRIDE + count > MAX_VERTICES {
                    flush(&mut vertices, &mut indices, &mut aabb_min, &mut aabb_max, &mut self.batches);
                }
                let base = (vertices.len() / STRIDE) as u16;
                let m = model_matrix(transform);
                for vertex in draw.vertices.chunks_exact(STRIDE) {
                    let p = |at: usize| f32::from_le_bytes([vertex[at], vertex[at + 1], vertex[at + 2], vertex[at + 3]]);
                    let (x, y, z) = (p(0), p(4), p(8));
                    let world = [
                        m[0] * x + m[4] * y + m[8] * z + m[12],
                        m[1] * x + m[5] * y + m[9] * z + m[13],
                        m[2] * x + m[6] * y + m[10] * z + m[14],
                    ];
                    for axis in 0..3 {
                        vertices.extend_from_slice(&world[axis].to_le_bytes());
                        aabb_min[axis] = aabb_min[axis].min(world[axis]);
                        aabb_max[axis] = aabb_max[axis].max(world[axis]);
                    }
                    vertices.extend_from_slice(&vertex[12..STRIDE]);
                }
                for pair in draw.indices.chunks_exact(2) {
                    let index = u16::from_le_bytes([pair[0], pair[1]]) + base;
                    indices.extend_from_slice(&index.to_le_bytes());
                }
            }
            flush(&mut vertices, &mut indices, &mut aabb_min, &mut aabb_max, &mut self.batches);
        }
    }
    /// c-298: the merged sleeping-clutter batches (world space: draw with the view-projection only).
    pub fn batch_drawables(&self) -> impl Iterator<Item = &GpuChunk> {
        self.batches.iter().map(|batch| &batch.chunk)
    }
    pub fn drawables(&self) -> impl Iterator<Item = (Transform, &GpuChunk)> {
        self.draws.iter().filter_map(move |draw| {
            if draw.batched { return None; }
            self.world.transform(draw.body).map(|transform| (transform, &draw.chunk))
        })
    }

    pub fn unload(&mut self, gl: &mut dyn Gl) {
        for batch in self.batches.drain(..) {
            gl.delete_buffer(batch.chunk.vbo);
            gl.delete_buffer(batch.chunk.ibo);
        }
        for draw in self.draws.drain(..) {
            gl.delete_buffer(draw.chunk.vbo);
            gl.delete_buffer(draw.chunk.ibo);
        }
        self.contacts.clear();
    }
}
fn drop_catchup_backlog(accumulator: f32, steps: usize) -> f32 {
    if steps == MAX_CATCHUP_STEPS && accumulator >= FIXED_DT {
        accumulator % FIXED_DT
    } else {
        accumulator
    }
}

#[cfg(test)]
mod physics_timing_tests {
    use super::*;

    #[test]
    fn catchup_cap_drops_whole_backlog_but_keeps_fractional_phase() {
        let backlog = FIXED_DT * 10.5;
        let remainder = drop_catchup_backlog(backlog, MAX_CATCHUP_STEPS);
        assert!(remainder < FIXED_DT);
        assert!((remainder - FIXED_DT * 0.5).abs() < 1.0e-5);
        assert_eq!(drop_catchup_backlog(backlog, 1), backlog);
    }
}
/// Column-major model matrix matching main.rs::mat4_mul and vitaGL uniforms.
pub fn model_matrix(transform: Transform) -> [f32; 16] {
    let [x, y, z, w] = transform.rotation;
    let (xx, yy, zz) = (x*x, y*y, z*z);
    let (xy, xz, yz) = (x*y, x*z, y*z);
    let (wx, wy, wz) = (w*x, w*y, w*z);
    [
        1.0 - 2.0*(yy + zz), 2.0*(xy + wz), 2.0*(xz - wy), 0.0,
        2.0*(xy - wz), 1.0 - 2.0*(xx + zz), 2.0*(yz + wx), 0.0,
        2.0*(xz + wy), 2.0*(yz - wx), 1.0 - 2.0*(xx + yy), 0.0,
        transform.position[0], transform.position[1], transform.position[2], 1.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_u32(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_le_bytes()); }
    fn push_f32(out: &mut Vec<u8>, value: f32) { push_u32(out, value.to_bits()); }

    fn sphere_file() -> Vec<u8> {
        let mut out = b"FDYN".to_vec();
        push_u32(&mut out, 2);
        push_u32(&mut out, 1);
        push_u32(&mut out, 0x0100_1234);
        push_u32(&mut out, 0x0000_5678);
        for value in [1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 1.0, 4.0] { push_f32(&mut out, value); }
        push_u32(&mut out, 0);
        push_f32(&mut out, 0.75);
        push_u32(&mut out, 1);
        push_u32(&mut out, 2);
        push_u32(&mut out, 3);
        push_u32(&mut out, 3);
        for value in [0.0, 0.0, 0.0, 1.0, 1.0, 1.0] { push_f32(&mut out, value); }
        for _ in 0..3 {
            for value in [0.0, 0.0, 0.0, 0.0, 0.0] { push_f32(&mut out, value); }
            out.extend_from_slice(&[255, 255, 255, 255]);
        }
        for value in [0u16, 1, 2] { out.extend_from_slice(&value.to_le_bytes()); }
        out
    }

    #[test]
    fn parses_fdyn_header_and_sphere_body() {
        let bodies = parse_dyn(&sphere_file()).unwrap();
        assert_eq!(bodies.len(), 1);
        assert_eq!(bodies[0].reference_id, 0x0100_1234);
        assert_eq!(bodies[0].base_form_id, 0x0000_5678);
        assert_eq!(bodies[0].transform.position, [1.0, 2.0, 3.0]);
        assert_eq!(bodies[0].mass, 4.0);
        assert!(matches!(&bodies[0].shape, DynShape::Sphere(r) if (*r - 0.75).abs() < 1.0e-6));
        assert_eq!(bodies[0].meshes.len(), 1);
        assert_eq!(bodies[0].meshes[0].material, 2);
        assert_eq!(bodies[0].meshes[0].vertices.len(), 72);
        assert_eq!(bodies[0].meshes[0].indices.len(), 6);
    }

    #[test]
    fn rejects_bad_version_and_truncated_body() {
        let mut bad_version = sphere_file();
        bad_version[4..8].copy_from_slice(&2u32.to_le_bytes());
        assert!(parse_dyn(&bad_version).is_err());
        let mut truncated = sphere_file();
        truncated.pop();
        assert!(parse_dyn(&truncated).is_err());
    }
    #[test]
    fn bump_player_wakes_sleeping_body_and_motion_resumes() {
        let mut world = World::new(StaticMesh::empty());
        world.set_gravity([0.0, 0.0, -9.81]);
        let id = world.add_body(
            Shape::cuboid([0.25, 0.25, 0.25]),
            Transform::from_translation([0.0, 0.0, 1.0]),
            1.0,
        );
        world.set_body_awake(id, false);
        let mut scene = PhysicsScene {
            world,
            draws: Vec::new(),
            contacts: vec![BodyContact {
                id,
                reference_id: 1,
                base_form_id: 1,
                mass: 1.0,
                radius: 0.4,
            }],
            accumulator: 0.0,
            max_steps: MAX_CATCHUP_STEPS,
            log_elapsed: 0.0,
            step_ms: 0.0,
        };
        scene.bump_player([-1.0, 0.0, 0.0], [1.0, 0.0, 0.0], 1.0, 0.5, 2.0);
        assert_eq!(scene.world.awake_count(), 1);
        for _ in 0..5 { scene.world.step(); }
        let position = scene.world.transform(id).unwrap().position;
        assert!(position[0] > 0.0, "player bump did not move body: {position:?}");
        assert!(position[2] < 1.0, "gravity did not resume after wake: {position:?}");
    }
}
