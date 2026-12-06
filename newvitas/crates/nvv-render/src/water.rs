//! Water surfaces of the cooked worldspace (`cooked/water/water.txt`): one flat quad per cell
//! at its water height, merged per 8 × 8 cells and water type, drawn blended after the opaque
//! and alpha-tested world. The look follows the water type (WATR): the deep and shallow
//! colours, the sky's horizon colour (reflective types) or the reflection colour by a Fresnel
//! term, two layers of the noise texture scrolling with the wind for ripples, a sun highlight,
//! the scene's fog and colour grade. A simplification of NVForever's model (world.md §6 "How
//! the engine draws water"): no depth behind the surface is known here, so the body colour
//! does not follow the depth and there are no mirrored reflections.

use crate::{GpuPart, Lighting, Renderer};
use glam::{Mat4, Vec3};
use nvv_cooked::water::{WaterCell, WaterData, WaterLook};
use nvv_mesh::Part;
use std::collections::BTreeMap;
use std::path::Path;

const VS: &str = r#"
uniform highp mat4 u_viewproj;
uniform highp vec3 u_origin;
uniform highp vec3 u_camera;
uniform highp float u_fog_near;
uniform highp float u_fog_far;
uniform highp float u_uv_scale;
uniform highp vec4 u_scroll;
uniform highp vec2 u_uv_origin;
attribute highp vec3 a_pos;
varying highp vec3 v_view;
varying highp vec2 v_uv1;
varying highp vec2 v_uv2;
varying mediump float v_fog;
void main() {
    highp vec3 wp = a_pos + u_origin;
    gl_Position = u_viewproj * vec4(wp, 1.0);
    v_view = u_camera - wp;
    // Texture coordinates continue across blocks: the block origin enters as its fraction
    // of a repeat (u_uv_origin), so they stay small for mediump-friendly sampling.
    v_uv1 = a_pos.xy * u_uv_scale + u_uv_origin + u_scroll.xy;
    v_uv2 = (a_pos.xy * u_uv_scale + u_uv_origin) * 1.73 + u_scroll.zw;
    v_fog = clamp((length(v_view) - u_fog_near) / (u_fog_far - u_fog_near), 0.0, 1.0);
}
"#;

const FS: &str = r#"
uniform sampler2D u_noise;
uniform lowp vec3 u_deep;
uniform lowp vec3 u_shallow;
uniform lowp vec3 u_reflect;
uniform mediump vec3 u_sun_dir;
uniform lowp vec3 u_sun_col;
uniform lowp vec3 u_fog_col;
uniform mediump vec4 u_params;
uniform mediump vec3 u_grade_r;
uniform mediump vec3 u_grade_g;
uniform mediump vec3 u_grade_b;
uniform mediump vec3 u_grade_off;
varying highp vec3 v_view;
varying highp vec2 v_uv1;
varying highp vec2 v_uv2;
varying mediump float v_fog;
void main() {
    // Ripples fade out with distance, where the repeating noise would show as a grid.
    highp float dist = length(v_view);
    mediump float fade = clamp(1.0 - dist * (1.0 / 9000.0), 0.0, 1.0);
    mediump vec2 ripple = texture2D(u_noise, v_uv1).rg + texture2D(u_noise, v_uv2).gb - 1.0;
    mediump vec3 n = normalize(vec3(ripple * (0.3 * fade), 1.0));
    mediump vec3 v = normalize(v_view);
    mediump float c = max(dot(n, v), 0.0);
    mediump float k = 1.0 - c;
    mediump float fresnel = 0.02 + 0.98 * k * k * k * k * k;
    mediump float r = clamp(fresnel * u_params.y + u_params.x * 0.25, 0.0, 1.0);
    mediump vec3 body = mix(u_deep, u_shallow, 0.35 * c);
    mediump vec3 col = mix(body, u_reflect, r);
    mediump float s = max(dot(reflect(-u_sun_dir, n), v), 0.0);
    col += u_sun_col * pow(s, u_params.w) * 0.8;
    // The view ray crosses more water the farther the surface is: opaque within ~1,500
    // units (the game's lake goes opaque over its fog's near-to-far ramp, world.md §6).
    mediump float a = max(mix(u_params.z, 1.0, fresnel), clamp(u_params.z + dist * (1.0 / 1500.0), 0.0, 1.0));
    mediump vec3 f = mix(col, u_fog_col, v_fog);
    gl_FragColor = vec4(dot(u_grade_r, f) + u_grade_off.r, dot(u_grade_g, f) + u_grade_off.g, dot(u_grade_b, f) + u_grade_off.b, max(a, v_fog));
}
"#;

struct Uniforms {
    viewproj: Option<glow::UniformLocation>,
    origin: Option<glow::UniformLocation>,
    camera: Option<glow::UniformLocation>,
    fog_near: Option<glow::UniformLocation>,
    fog_far: Option<glow::UniformLocation>,
    uv_scale: Option<glow::UniformLocation>,
    uv_origin: Option<glow::UniformLocation>,
    scroll: Option<glow::UniformLocation>,
    noise: Option<glow::UniformLocation>,
    deep: Option<glow::UniformLocation>,
    shallow: Option<glow::UniformLocation>,
    reflect: Option<glow::UniformLocation>,
    sun_dir: Option<glow::UniformLocation>,
    sun_col: Option<glow::UniformLocation>,
    fog_col: Option<glow::UniformLocation>,
    params: Option<glow::UniformLocation>,
    grade: [Option<glow::UniformLocation>; 4],
}

/// Cells per side of a merged water block.
const BLOCK: i32 = 8;

struct Block {
    look: usize,
    origin: Vec3,
    center: Vec3,
    radius: f32,
    part: GpuPart,
}

pub struct Water {
    pub data: WaterData,
    by_cell: BTreeMap<(i32, i32), WaterCell>,
    blocks: Vec<Block>,
    noise: Vec<Option<usize>>,
    program: glow::Program,
    u: Uniforms,
}

/// Per-frame inputs from the sky.
#[derive(Clone, Copy, Debug)]
pub struct WaterLight {
    /// The sky colour reflective water mirrors (the horizon's).
    pub sky: [f32; 3],
    /// Real seconds, for the ripples.
    pub seconds: f32,
}

impl Water {
    /// Loads `dir/water/water.txt`, builds and uploads the blocks; None when there is none.
    pub fn load(r: &mut Renderer, dir: &Path) -> Option<Result<Water, String>> {
        let text = std::fs::read_to_string(dir.join("water").join("water.txt")).ok()?;
        Some(Self::load_from(r, dir, &text))
    }

    fn load_from(r: &mut Renderer, dir: &Path, text: &str) -> Result<Water, String> {
        let data = WaterData::read(text).map_err(|e| e.to_string())?;
        let mut groups: BTreeMap<(i32, i32, u16), Vec<(i32, i32, f32)>> = BTreeMap::new();
        for c in &data.cells {
            let key = (c.grid.0.div_euclid(BLOCK), c.grid.1.div_euclid(BLOCK), c.look);
            groups.entry(key).or_default().push((c.grid.0, c.grid.1, c.height));
        }
        let mut blocks = Vec::new();
        for ((bx, by, look), cells) in groups {
            let origin = Vec3::new((bx * BLOCK) as f32 * 4096.0, (by * BLOCK) as f32 * 4096.0, 0.0);
            let mut part = Part::default();
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            for (x, y, h) in cells {
                let x0 = x as f32 * 4096.0 - origin.x;
                let y0 = y as f32 * 4096.0 - origin.y;
                let base = part.positions.len() as u32;
                for (dx, dy) in [(0.0, 0.0), (4096.0, 0.0), (4096.0, 4096.0), (0.0, 4096.0)] {
                    let p = [x0 + dx, y0 + dy, h];
                    lo = lo.min(Vec3::from(p));
                    hi = hi.max(Vec3::from(p));
                    part.positions.push(p);
                    part.normals.push([0.0, 0.0, 1.0]);
                    part.uvs.push([0.0, 0.0]);
                    part.colors.push([255; 4]);
                }
                part.indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
            let gpu = r.upload_part(&part, None)?;
            blocks.push(Block { look: look as usize, origin, center: origin + (lo + hi) * 0.5, radius: (hi - lo).length() * 0.5, part: gpu });
        }
        let mut noise = Vec::new();
        for t in &data.types {
            noise.push(t.noise_texture.as_ref().and_then(|name| {
                if let Some(known) = r.textures.lookup(name) {
                    return known;
                }
                let bytes = nvv_cooked::read_texture(dir, name)?;
                let gl = &r.gl;
                r.textures.load_dds(gl, name, &bytes, 0)
            }));
        }
        let (program, u) = unsafe { build(r)? };
        let by_cell = data.cells.iter().map(|c| (c.grid, *c)).collect();
        Ok(Water { data, by_cell, blocks, noise, program, u })
    }

    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }

    pub fn surface_at(&self, x: f32, y: f32) -> Option<f32> {
        self.cell_at(x, y).map(|c| c.height)
    }

    /// The editor ID of the water type at `x, y` (its WATR record), for its rads.
    pub fn type_name_at(&self, x: f32, y: f32) -> Option<&str> {
        let cell = self.cell_at(x, y)?;
        self.data.types.get(cell.look as usize).map(|t| t.name.as_str())
    }

    pub fn look_under(&self, p: Vec3) -> Option<&WaterLook> {
        let cell = self.cell_at(p.x, p.y)?;
        (p.z < cell.height).then(|| self.data.types.get(cell.look as usize)).flatten()
    }

    fn cell_at(&self, x: f32, y: f32) -> Option<&WaterCell> {
        let cell = ((x / 4096.0).floor() as i32, (y / 4096.0).floor() as i32);
        self.by_cell.get(&cell)
    }

    /// Draws the blocks within `light.fog_far` and the frustum `planes`. Blended, depth
    /// tested, no depth writes.
    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, planes: &[glam::Vec4; 6], camera: Vec3, light: &Lighting, wl: &WaterLight) {
        let visible = |b: &Block| {
            b.center.distance(camera) - b.radius < light.fog_far && planes.iter().all(|p| p.truncate().dot(b.center) + p.w >= -b.radius * p.truncate().length())
        };
        if !self.blocks.iter().any(visible) {
            return;
        }
        let gl = &r.gl;
        let u = &self.u;
        unsafe {
            use glow::HasContext;
            gl.use_program(Some(self.program));
            gl.uniform_matrix_4_f32_slice(u.viewproj.as_ref(), false, &viewproj.to_cols_array());
            gl.uniform_3_f32(u.camera.as_ref(), camera.x, camera.y, camera.z);
            gl.uniform_1_f32(u.fog_near.as_ref(), light.fog_near);
            gl.uniform_1_f32(u.fog_far.as_ref(), light.fog_far);
            gl.uniform_3_f32(u.sun_dir.as_ref(), light.sun_dir.x, light.sun_dir.y, light.sun_dir.z);
            gl.uniform_3_f32(u.sun_col.as_ref(), light.sun_col.x, light.sun_col.y, light.sun_col.z);
            gl.uniform_3_f32(u.fog_col.as_ref(), light.fog_col.x, light.fog_col.y, light.fog_col.z);
            gl.uniform_1_i32(u.noise.as_ref(), 0);
            crate::set_grade(gl, &u.grade, &light.grade);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.depth_mask(false);
            let mut current_look = usize::MAX;
            for b in self.blocks.iter().filter(|b| visible(b)) {
                if b.look != current_look {
                    current_look = b.look;
                    set_look(gl, u, &self.data.types[b.look], wl);
                    let tex = self.noise[b.look].map_or(r.textures.white(), |i| r.textures.get(i));
                    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                }
                gl.uniform_3_f32(u.origin.as_ref(), b.origin.x, b.origin.y, b.origin.z);
                let scale = uv_scale(&self.data.types[b.look]);
                let frac = |v: f32| ((v as f64 * scale as f64).rem_euclid(1.0)) as f32;
                gl.uniform_2_f32(u.uv_origin.as_ref(), frac(b.origin.x), frac(b.origin.y));
                crate::bind_part(gl, &b.part);
                gl.draw_elements(glow::TRIANGLES, b.part.index_count, b.part.index_type, 0);
                r.stats.draws += 1;
                r.stats.triangles += b.part.triangles() as u64;
            }
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
        }
        r.release_program();
    }
}

unsafe fn set_look(gl: &glow::Context, u: &Uniforms, t: &WaterLook, wl: &WaterLight) {
    use glow::HasContext;
    let c = |v: [u8; 3]| [v[0] as f32 / 255.0, v[1] as f32 / 255.0, v[2] as f32 / 255.0];
    let (deep, shallow) = (c(t.deep), c(t.shallow));
    let refl = if t.reflective { wl.sky } else { c(t.reflection) };
    gl.uniform_3_f32(u.deep.as_ref(), deep[0], deep[1], deep[2]);
    gl.uniform_3_f32(u.shallow.as_ref(), shallow[0], shallow[1], shallow[2]);
    gl.uniform_3_f32(u.reflect.as_ref(), refl[0], refl[1], refl[2]);
    // x reflectivity, y Fresnel amount, z opacity of the body, w highlight exponent.
    let opacity = if t.fog_amount > 0.0 { t.fog_amount } else { 0.75 };
    gl.uniform_4_f32(u.params.as_ref(), t.reflectivity, t.fresnel.max(0.3), opacity.clamp(0.3, 1.0), t.shininess.clamp(8.0, 512.0));
    gl.uniform_1_f32(u.uv_scale.as_ref(), uv_scale(t));
    // Ripples drift with the first two noise layers' wind: speed read as texture repeats per
    // second × 0.5 [hypothesis: the unit is not documented].
    let drift = |i: usize| {
        let a = t.wind_direction[i].to_radians();
        let d = t.wind_speed[i] * 0.5 * wl.seconds;
        ((a.sin() * d).rem_euclid(1.0), (a.cos() * d).rem_euclid(1.0))
    };
    let (a, b) = (drift(0), drift(1));
    gl.uniform_4_f32(u.scroll.as_ref(), a.0, a.1, b.0, b.1);
}

/// Noise texture repeats per unit.
fn uv_scale(t: &WaterLook) -> f32 {
    if t.noise_uv_scale > 1.0 {
        1.0 / t.noise_uv_scale
    } else {
        1.0 / 1000.0
    }
}

unsafe fn build(r: &Renderer) -> Result<(glow::Program, Uniforms), String> {
    use glow::HasContext;
    let gl = &r.gl;
    let prelude = if r.vita { crate::PRELUDE_VITA } else { crate::PRELUDE_DESKTOP };
    let program = gl.create_program()?;
    if let Err(e) = crate::compile(gl, program, prelude, r.vita, "", VS, FS) {
        gl.delete_program(program);
        return Err(format!("water {e}"));
    }
    let loc = |n: &str| gl.get_uniform_location(program, n);
    Ok((
        program,
        Uniforms {
            viewproj: loc("u_viewproj"),
            origin: loc("u_origin"),
            camera: loc("u_camera"),
            fog_near: loc("u_fog_near"),
            fog_far: loc("u_fog_far"),
            uv_scale: loc("u_uv_scale"),
            uv_origin: loc("u_uv_origin"),
            scroll: loc("u_scroll"),
            noise: loc("u_noise"),
            deep: loc("u_deep"),
            shallow: loc("u_shallow"),
            reflect: loc("u_reflect"),
            sun_dir: loc("u_sun_dir"),
            sun_col: loc("u_sun_col"),
            fog_col: loc("u_fog_col"),
            params: loc("u_params"),
            grade: ["u_grade_r", "u_grade_g", "u_grade_b", "u_grade_off"].map(|n| gl.get_uniform_location(program, n)),
        },
    ))
}
