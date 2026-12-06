//! c-S9: two nearest visible actor ground-blob shadows.
//! All per-frame selection and collision-ground sampling uses fixed stack storage.

use crate::vita_ffi::*;
use crate::npc_runtime::{self, ActorState};
use cells::{stream::ExteriorStreamer, Cell};
use std::ffi::CString;
use std::os::raw::{c_int, c_uint, c_void};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

const MAX_SHADOW_DISTANCE: f32 = 1500.0;
const MAX_SHADOW_DISTANCE_SQ: f32 = MAX_SHADOW_DISTANCE * MAX_SHADOW_DISTANCE;
const HEIGHT_FADE_END: f32 = 128.0;
const BASE_ALPHA: f32 = 0.34;
const GROUND_QUERY_DEPTH: f32 = 1500.0;
const GROUND_QUERY_ABOVE: f32 = 2.0;
const GROUND_QUERY_HALF_XY: f32 = 0.25;
const GROUND_TRI_SCRATCH: usize = 128;
const RADIAL_TEXTURE_SIDE: usize = 32;

static FRAME_BLOB_DRAWS: AtomicU32 = AtomicU32::new(0);

pub fn reset_frame_draws() {
    FRAME_BLOB_DRAWS.store(0, Ordering::Relaxed);
}

pub fn frame_draws() -> u32 {
    FRAME_BLOB_DRAWS.load(Ordering::Relaxed)
}

/// The config file contains exactly `0`, `1`, or `2`; absent/invalid means 2.
pub fn load_cap(path: &Path) -> u8 {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_cap(&text),
        Err(_) => 2,
    }
}

pub fn parse_cap(text: &str) -> u8 {
    match text.trim() {
        "0" => 0,
        "1" => 1,
        "2" => 2,
        _ => 2,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ActorShadowCandidate {
    pub actor_index: usize,
    pub position: [f32; 3],
    pub radius: f32,
    pub visible: bool,
}

#[derive(Clone, Copy)]
struct RankedCandidate {
    candidate: Option<ActorShadowCandidate>,
    distance_sq: f32,
}

/// Fixed two-slot insertion selector. It never allocates and preserves input
/// order for equal distances.
pub struct NearestTwo {
    cap: usize,
    slots: [RankedCandidate; 2],
}

impl NearestTwo {
    pub fn new(cap: u8) -> Self {
        Self {
            cap: (cap as usize).min(2),
            slots: [
                RankedCandidate { candidate: None, distance_sq: f32::INFINITY },
                RankedCandidate { candidate: None, distance_sq: f32::INFINITY },
            ],
        }
    }

    pub fn consider(&mut self, candidate: ActorShadowCandidate, camera: [f32; 3]) {
        if self.cap == 0 || !candidate.visible || !candidate.radius.is_finite() || candidate.radius <= 0.0 {
            return;
        }
        if candidate.position.iter().chain(camera.iter()).any(|v| !v.is_finite()) {
            return;
        }
        let dx = candidate.position[0] - camera[0];
        let dy = candidate.position[1] - camera[1];
        let dz = candidate.position[2] - camera[2];
        let distance_sq = dx * dx + dy * dy + dz * dz;
        if !distance_sq.is_finite() || distance_sq > MAX_SHADOW_DISTANCE_SQ {
            return;
        }
        let ranked = RankedCandidate { candidate: Some(candidate), distance_sq };
        if distance_sq < self.slots[0].distance_sq {
            if self.cap > 1 {
                self.slots[1] = self.slots[0];
            }
            self.slots[0] = ranked;
        } else if self.cap > 1 && distance_sq < self.slots[1].distance_sq {
            self.slots[1] = ranked;
        }
    }

    pub fn selected(&self) -> [Option<ActorShadowCandidate>; 2] {
        [self.slots[0].candidate, self.slots[1].candidate]
    }
}

/// 0..=BASE_ALPHA, with smooth fade to zero at 1500 units or 128 units above
/// the collision floor. Height below the collision floor is treated as zero.
pub fn shadow_alpha(distance: f32, height_above_ground: f32) -> f32 {
    if !distance.is_finite() || !height_above_ground.is_finite() {
        return 0.0;
    }
    let distance_t = (distance / MAX_SHADOW_DISTANCE).clamp(0.0, 1.0);
    let height_t = (height_above_ground.max(0.0) / HEIGHT_FADE_END).clamp(0.0, 1.0);
    let distance_fade = 1.0 - smoothstep01(distance_t);
    let height_fade = 1.0 - smoothstep01(height_t);
    (BASE_ALPHA * distance_fade * height_fade).clamp(0.0, BASE_ALPHA)
}

fn smoothstep01(value: f32) -> f32 {
    value * value * (3.0 - 2.0 * value)
}

/// Use the same transformed mesh AABBs and conservative camera-frustum test
/// as ACT1 skinning. The radius is derived from the actor's union XY bounds.
pub fn candidate_for_actor(
    actor_index: usize,
    actor: &ActorState,
    camera_position: [f32; 3],
    camera_forward: [f32; 3],
    camera_right: [f32; 3],
    fov_degrees: f32,
    aspect: f32,
) -> Option<ActorShadowCandidate> {
    if actor.meshes.is_empty() || actor.position.iter().any(|v| !v.is_finite()) {
        return None;
    }
    let model = actor.model_matrix();
    let mut visible = false;
    let mut bounds_min = [f32::INFINITY; 3];
    let mut bounds_max = [f32::NEG_INFINITY; 3];
    for mesh in &actor.meshes {
        let min = mesh.gpu.aabb_min;
        let max = mesh.gpu.aabb_max;
        if min.iter().chain(max.iter()).any(|v| !v.is_finite()) {
            continue;
        }
        for axis in 0..3 {
            bounds_min[axis] = bounds_min[axis].min(min[axis]);
            bounds_max[axis] = bounds_max[axis].max(max[axis]);
        }
        if npc_runtime::skin_bounds_in_view(
            &model,
            min,
            max,
            camera_position,
            camera_forward,
            camera_right,
            fov_degrees,
            aspect,
        ) {
            visible = true;
        }
    }
    if !visible || !bounds_min[0].is_finite() || !bounds_max[0].is_finite() {
        return None;
    }
    let width = (bounds_max[0] - bounds_min[0]).abs();
    let depth = (bounds_max[1] - bounds_min[1]).abs();
    let radius = (0.32 * (width * width + depth * depth).sqrt()).clamp(18.0, 88.0);
    Some(ActorShadowCandidate {
        actor_index,
        position: actor.position,
        radius,
        visible: true,
    })
}

#[derive(Clone, Copy, Debug)]
struct GroundHit {
    height: f32,
    normal: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
struct ShadowBlob {
    center: [f32; 3],
    normal: [f32; 3],
    radius: f32,
    alpha: f32,
}

fn ground_below_world(world: &collide::World, position: [f32; 3]) -> Option<GroundHit> {
    let min = [
        position[0] - GROUND_QUERY_HALF_XY,
        position[1] - GROUND_QUERY_HALF_XY,
        position[2] - GROUND_QUERY_DEPTH,
    ];
    let max = [
        position[0] + GROUND_QUERY_HALF_XY,
        position[1] + GROUND_QUERY_HALF_XY,
        position[2] + GROUND_QUERY_ABOVE,
    ];
    let mut scratch = [0u32; GROUND_TRI_SCRATCH];
    let mut best: Option<GroundHit> = None;
    world.for_each_triangle_aabb(min, max, &mut scratch, &mut |triangle| {
        if let Some(hit) = vertical_triangle_hit(triangle, position[0], position[1]) {
            if hit.height <= position[2] + GROUND_QUERY_ABOVE
                && best.map_or(true, |current| hit.height > current.height)
            {
                best = Some(hit);
            }
        }
        true
    });
    best
}

fn vertical_triangle_hit(
    triangle: [[f32; 3]; 3],
    x: f32,
    y: f32,
) -> Option<GroundHit> {
    let [a, b, c] = triangle;
    let denominator = (b[1] - c[1]) * (a[0] - c[0])
        + (c[0] - b[0]) * (a[1] - c[1]);
    if !denominator.is_finite() || denominator.abs() < 1.0e-7 {
        return None;
    }
    let wa = ((b[1] - c[1]) * (x - c[0]) + (c[0] - b[0]) * (y - c[1])) / denominator;
    let wb = ((c[1] - a[1]) * (x - c[0]) + (a[0] - c[0]) * (y - c[1])) / denominator;
    let wc = 1.0 - wa - wb;
    const EDGE_EPSILON: f32 = 0.015;
    if wa < -EDGE_EPSILON || wb < -EDGE_EPSILON || wc < -EDGE_EPSILON {
        return None;
    }
    let height = wa * a[2] + wb * b[2] + wc * c[2];
    if !height.is_finite() {
        return None;
    }
    let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let ac = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let mut normal = [
        ab[1] * ac[2] - ab[2] * ac[1],
        ab[2] * ac[0] - ab[0] * ac[2],
        ab[0] * ac[1] - ab[1] * ac[0],
    ];
    let length_sq = normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2];
    if !length_sq.is_finite() || length_sq < 1.0e-12 {
        return None;
    }
    let inverse_length = 1.0 / length_sq.sqrt();
    for component in &mut normal {
        *component *= inverse_length;
    }
    if normal[2] < 0.0 {
        for component in &mut normal {
            *component = -*component;
        }
    }
    Some(GroundHit { height, normal })
}

fn choose_higher_ground(best: &mut Option<GroundHit>, candidate: Option<GroundHit>) {
    if let Some(candidate) = candidate {
        if best.map_or(true, |current| candidate.height > current.height) {
            *best = Some(candidate);
        }
    }
}

/// Draw only the selected nearest visible actors. Collision worlds are read
/// directly with fixed scratch; missing collision ground falls back to the
/// ACT1 root (which is the runtime's current foot/root position).
pub fn draw_actor_blobs(
    renderer: &BlobRenderer,
    actors: &[ActorState],
    cell: &Cell,
    stream: Option<&ExteriorStreamer>,
    camera_position: [f32; 3],
    camera_forward: [f32; 3],
    camera_right: [f32; 3],
    fov_degrees: f32,
    aspect: f32,
    mvp: &[f32; 16],
    cap: u8,
    previous_texture: Option<u32>,
    previous_cull: Option<bool>,
) -> u32 {
    if cap == 0 || actors.is_empty() {
        return 0;
    }
    let mut nearest = NearestTwo::new(cap);
    for (actor_index, actor) in actors.iter().enumerate() {
        if let Some(candidate) = candidate_for_actor(
            actor_index,
            actor,
            camera_position,
            camera_forward,
            camera_right,
            fov_degrees,
            aspect,
        ) {
            nearest.consider(candidate, camera_position);
        }
    }
    let selected = nearest.selected();
    let mut blobs = [None, None];
    for (slot, candidate) in selected.into_iter().enumerate() {
        let Some(candidate) = candidate else { continue };
        let dx = candidate.position[0] - camera_position[0];
        let dy = candidate.position[1] - camera_position[1];
        let dz = candidate.position[2] - camera_position[2];
        let distance = (dx * dx + dy * dy + dz * dz).sqrt();
        let mut ground = None;
        if let Some(world) = cell.world.as_ref() {
            choose_higher_ground(&mut ground, ground_below_world(world, candidate.position));
        }
        if let Some(stream) = stream {
            for streamed_cell in stream.cells() {
                if let Some(world) = streamed_cell.world.as_ref() {
                    choose_higher_ground(&mut ground, ground_below_world(world, candidate.position));
                }
            }
        }
        let floor = ground.unwrap_or(GroundHit {
            height: candidate.position[2],
            normal: [0.0, 0.0, 1.0],
        });
        let height_above_ground = (candidate.position[2] - floor.height).max(0.0);
        let alpha = shadow_alpha(distance, height_above_ground);
        if alpha <= 0.001 {
            continue;
        }
        blobs[slot] = Some(ShadowBlob {
            center: [candidate.position[0], candidate.position[1], floor.height],
            normal: floor.normal,
            radius: candidate.radius,
            alpha,
        });
    }
    renderer.draw_batch(mvp, &blobs, previous_texture, previous_cull)
}

pub struct BlobRenderer {
    program: c_uint,
    texture: c_uint,
    vertex_buffer: c_uint,
    index_buffer: c_uint,
    u_mvp: c_int,
    u_texture: c_int,
    u_alpha: c_int,
    a_position: c_int,
    a_uv: c_int,
}

impl BlobRenderer {
    /// Call once after vitaGL initialisation. The alpha texture is generated once.
    pub fn new() -> Result<Self, String> {
        let vertex_source = CString::new(
            r#"
            attribute vec3 a_pos;
            attribute vec2 a_uv;
            uniform mat4 u_mvp;
            varying vec2 v_uv;
            void main() {
                gl_Position = u_mvp * vec4(a_pos, 1.0);
                v_uv = a_uv;
            }
            "#,
        ).map_err(|error| format!("actor shadow vertex shader source: {error}"))?;
        let fragment_source = CString::new(
            r#"
            precision mediump float;
            varying vec2 v_uv;
            uniform sampler2D u_shadow;
            uniform float u_alpha;
            void main() {
                float alpha = texture2D(u_shadow, v_uv).a * u_alpha;
                gl_FragColor = vec4(0.015, 0.012, 0.010, alpha);
            }
            "#,
        ).map_err(|error| format!("actor shadow fragment shader source: {error}"))?;
        let (program, status) = unsafe { super::build_program(&vertex_source, &fragment_source) };
        if status != 1 || program == 0 {
            return Err(format!("actor shadow shader link status={status}"));
        }
        let location = |name: &str| unsafe {
            glGetUniformLocation(program, CString::new(name).unwrap().as_ptr())
        };
        let attribute = |name: &str| unsafe {
            glGetAttribLocation(program, CString::new(name).unwrap().as_ptr())
        };
        let u_mvp = location("u_mvp");
        let u_texture = location("u_shadow");
        let u_alpha = location("u_alpha");
        let a_position = attribute("a_pos");
        let a_uv = attribute("a_uv");
        if [u_mvp, u_texture, u_alpha, a_position, a_uv].iter().any(|&value| value < 0) {
            return Err("actor shadow shader has an inactive required attribute/uniform".into());
        }

        let pixels = radial_texture_rgba();
        let indices: [u16; 6] = [0, 1, 2, 0, 2, 3];
        let mut texture = 0u32;
        let mut vertex_buffer = 0u32;
        let mut index_buffer = 0u32;
        unsafe {
            glGenTextures(1, &mut texture);
            glBindTexture(GL_TEXTURE_2D, texture);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_REPEAT);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_REPEAT);
            glTexImage2D(
                GL_TEXTURE_2D,
                0,
                GL_RGBA as c_int,
                RADIAL_TEXTURE_SIDE as c_int,
                RADIAL_TEXTURE_SIDE as c_int,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                pixels.as_ptr() as *const c_void,
            );
            glGenBuffers(1, &mut vertex_buffer);
            glBindBuffer(GL_ARRAY_BUFFER, vertex_buffer);
            glBufferData(
                GL_ARRAY_BUFFER,
                (20 * std::mem::size_of::<f32>()) as isize,
                std::ptr::null(),
                GL_STATIC_DRAW,
            );
            glGenBuffers(1, &mut index_buffer);
            glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, index_buffer);
            glBufferData(
                GL_ELEMENT_ARRAY_BUFFER,
                (indices.len() * std::mem::size_of::<u16>()) as isize,
                indices.as_ptr() as *const c_void,
                GL_STATIC_DRAW,
            );
        }
        if texture == 0 || vertex_buffer == 0 || index_buffer == 0 {
            return Err("actor shadow GL texture/buffer allocation returned zero".into());
        }
        Ok(Self {
            program,
            texture,
            vertex_buffer,
            index_buffer,
            u_mvp,
            u_texture,
            u_alpha,
            a_position,
            a_uv,
        })
    }

    fn draw_batch(
        &self,
        mvp: &[f32; 16],
        blobs: &[Option<ShadowBlob>; 2],
        previous_texture: Option<u32>,
        previous_cull: Option<bool>,
    ) -> u32 {
        let draw_count = blobs.iter().filter(|blob| blob.is_some()).count() as u32;
        if draw_count == 0 {
            return 0;
        }
        unsafe {
            glUseProgram(self.program);
            glUniformMatrix4fv(self.u_mvp, 1, 0, mvp.as_ptr());
            glUniform1i(self.u_texture, 0);
            glBindTexture(GL_TEXTURE_2D, self.texture);
            super::count_gl_bind_texture();
            glEnable(GL_DEPTH_TEST);
            glDepthFunc(GL_LESS);
            glDepthMask(0);
            glEnable(GL_BLEND);
            glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);
            glDisable(GL_CULL_FACE);

            glBindBuffer(GL_ARRAY_BUFFER, self.vertex_buffer);
            glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, self.index_buffer);
            glEnableVertexAttribArray(self.a_position as c_uint);
            glVertexAttribPointer(self.a_position as c_uint, 3, GL_FLOAT, 0, 20, 0 as *const c_void);
            glEnableVertexAttribArray(self.a_uv as c_uint);
            glVertexAttribPointer(self.a_uv as c_uint, 2, GL_FLOAT, 0, 20, 12 as *const c_void);

            for blob in blobs.iter().flatten() {
                let vertices = quad_vertices(blob.center, blob.normal, blob.radius);
                glBufferSubData(
                    GL_ARRAY_BUFFER,
                    0,
                    (vertices.len() * std::mem::size_of::<f32>()) as isize,
                    vertices.as_ptr() as *const c_void,
                );
                glUniform1f(self.u_alpha, blob.alpha);
                super::count_gl_draw_elements();
                glDrawElements(GL_TRIANGLES, 6, GL_UNSIGNED_SHORT, 0 as *const c_void);
                FRAME_BLOB_DRAWS.fetch_add(1, Ordering::Relaxed);
            }

            // Restore state tracked by the enclosing world-draw closure. Buffer,
            // blend and depth-mask caches are invalidated by the caller.
            glDepthMask(1);
            glDisable(GL_BLEND);
            match previous_cull {
                Some(true) => glEnable(GL_CULL_FACE),
                Some(false) | None => glDisable(GL_CULL_FACE),
            }
            glBindTexture(GL_TEXTURE_2D, previous_texture.unwrap_or(0));
            super::count_gl_bind_texture();
        }
        draw_count
    }
}

fn radial_texture_rgba() -> Vec<u8> {
    let mut pixels = vec![0u8; RADIAL_TEXTURE_SIDE * RADIAL_TEXTURE_SIDE * 4];
    for y in 0..RADIAL_TEXTURE_SIDE {
        for x in 0..RADIAL_TEXTURE_SIDE {
            let px = ((x as f32 + 0.5) / RADIAL_TEXTURE_SIDE as f32) * 2.0 - 1.0;
            let py = ((y as f32 + 0.5) / RADIAL_TEXTURE_SIDE as f32) * 2.0 - 1.0;
            let radius_sq = px * px + py * py;
            let alpha = if radius_sq >= 1.0 {
                0
            } else {
                ((1.0 - radius_sq).powi(2) * 180.0).round() as u8
            };
            let at = (y * RADIAL_TEXTURE_SIDE + x) * 4;
            pixels[at] = 255;
            pixels[at + 1] = 255;
            pixels[at + 2] = 255;
            pixels[at + 3] = alpha;
        }
    }
    pixels
}

fn quad_vertices(center: [f32; 3], normal: [f32; 3], radius: f32) -> [f32; 20] {
    let mut n = normal;
    let length_sq = n[0] * n[0] + n[1] * n[1] + n[2] * n[2];
    if !length_sq.is_finite() || length_sq < 1.0e-12 {
        n = [0.0, 0.0, 1.0];
    } else {
        let inverse = 1.0 / length_sq.sqrt();
        for component in &mut n {
            *component *= inverse;
        }
    }
    let reference = if n[2].abs() < 0.9 { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
    let mut tangent = [
        reference[1] * n[2] - reference[2] * n[1],
        reference[2] * n[0] - reference[0] * n[2],
        reference[0] * n[1] - reference[1] * n[0],
    ];
    let tangent_len = (tangent[0] * tangent[0] + tangent[1] * tangent[1] + tangent[2] * tangent[2]).sqrt().max(1.0e-6);
    for component in &mut tangent {
        *component /= tangent_len;
    }
    let bitangent = [
        n[1] * tangent[2] - n[2] * tangent[1],
        n[2] * tangent[0] - n[0] * tangent[2],
        n[0] * tangent[1] - n[1] * tangent[0],
    ];
    let center = [center[0] + n[0] * 0.65, center[1] + n[1] * 0.65, center[2] + n[2] * 0.65];
    let r = radius.max(1.0);
    let corners = [
        (-1.0f32, -1.0f32, 0.0f32, 0.0f32),
        ( 1.0f32, -1.0f32, 1.0f32, 0.0f32),
        ( 1.0f32,  1.0f32, 1.0f32, 1.0f32),
        (-1.0f32,  1.0f32, 0.0f32, 1.0f32),
    ];
    let mut out = [0.0f32; 20];
    for (index, (sx, sy, u, v)) in corners.into_iter().enumerate() {
        let at = index * 5;
        out[at] = center[0] + tangent[0] * sx * r + bitangent[0] * sy * r;
        out[at + 1] = center[1] + tangent[1] * sx * r + bitangent[1] * sy * r;
        out[at + 2] = center[2] + tangent[2] * sx * r + bitangent[2] * sy * r;
        out[at + 3] = u;
        out[at + 4] = v;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(index: usize, x: f32, visible: bool) -> ActorShadowCandidate {
        ActorShadowCandidate {
            actor_index: index,
            position: [x, 0.0, 0.0],
            radius: 32.0,
            visible,
        }
    }

    #[test]
    fn selects_only_the_nearest_two_visible_candidates_within_1500() {
        let camera = [0.0, 0.0, 0.0];
        let mut nearest = NearestTwo::new(2);
        nearest.consider(candidate(0, 700.0, true), camera);
        nearest.consider(candidate(1, 90.0, true), camera);
        nearest.consider(candidate(2, 30.0, false), camera);
        nearest.consider(candidate(3, 400.0, true), camera);
        nearest.consider(candidate(4, 1501.0, true), camera);
        let selected = nearest.selected();
        assert_eq!(selected[0].map(|value| value.actor_index), Some(1));
        assert_eq!(selected[1].map(|value| value.actor_index), Some(3));
    }

    #[test]
    fn cap_zero_and_one_are_honoured() {
        let camera = [0.0, 0.0, 0.0];
        let mut disabled = NearestTwo::new(0);
        disabled.consider(candidate(0, 1.0, true), camera);
        assert_eq!(disabled.selected(), [None, None]);

        let mut one = NearestTwo::new(1);
        one.consider(candidate(0, 100.0, true), camera);
        one.consider(candidate(1, 20.0, true), camera);
        assert_eq!(one.selected()[0].map(|value| value.actor_index), Some(1));
        assert_eq!(one.selected()[1], None);
    }

    #[test]
    fn shadow_alpha_fades_with_distance_and_height() {
        assert!((shadow_alpha(0.0, 0.0) - BASE_ALPHA).abs() < 1.0e-6);
        assert!(shadow_alpha(750.0, 0.0) > shadow_alpha(1200.0, 0.0));
        assert_eq!(shadow_alpha(1500.0, 0.0), 0.0);
        assert_eq!(shadow_alpha(0.0, HEIGHT_FADE_END), 0.0);
        assert!(shadow_alpha(0.0, 64.0) < shadow_alpha(0.0, 0.0));
        assert_eq!(shadow_alpha(f32::NAN, 0.0), 0.0);
    }

    #[test]
    fn config_cap_accepts_only_zero_one_or_two() {
        assert_eq!(parse_cap("0\n"), 0);
        assert_eq!(parse_cap("1"), 1);
        assert_eq!(parse_cap("2\r\n"), 2);
        assert_eq!(parse_cap("3"), 2);
        assert_eq!(parse_cap("off"), 2);
    }
}
