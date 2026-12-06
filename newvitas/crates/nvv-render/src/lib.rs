//! Renderer on an OpenGL ES 2-style subset through `glow`: vitaGL on the Vita (functions from
//! `vglGetProcAddress`), desktop GL 3.3 compatibility for the PC preview. One shader, written in
//! GLSL 1.x with explicit precisions (highp for world positions, mediump for lighting, lowp for
//! colours), which vitaGL's GLSL translator accepts. It is built twice: without `discard` for
//! opaque and blended parts, with it for alpha-tested ones. On the Vita's PowerVR GPU a shader
//! that can discard turns off hidden-surface removal for its draws, so opaque terrain and
//! buildings must not go through it.

pub mod cooked;
pub mod gxm_tex;
pub mod scene;
pub mod sky;
pub mod water;
pub mod actors;
pub mod pipboy;
pub mod firstperson;
pub mod thirdperson;
pub mod ui;
pub mod blastfx;
pub mod texture;

use glam::{Mat4, Vec3};
use glow::HasContext;
use nvv_mesh::{Alpha, Part};

pub use glow;

pub(crate) const PRELUDE_DESKTOP: &str = "#version 120\n#define highp\n#define mediump\n#define lowp\n";
pub(crate) const PRELUDE_VITA: &str = "";

const VS: &str = r#"
uniform highp mat4 u_viewproj;
uniform highp mat4 u_model;
uniform highp vec3 u_camera;
uniform mediump vec3 u_sun_dir;
uniform highp float u_fog_near;
uniform highp float u_fog_far;
uniform highp vec4 u_sink_rect;
uniform highp float u_sink;
uniform highp vec4 u_point;
attribute highp vec3 a_pos;
attribute mediump vec3 a_nrm;
attribute highp vec2 a_uv;
attribute lowp vec4 a_col;
varying highp vec2 v_uv;
varying lowp vec4 v_col;
varying mediump float v_light;
varying mediump float v_point;
varying mediump float v_fog;
void main() {
    highp vec4 wp = u_model * vec4(a_pos, 1.0);
    // Distant terrain under the loaded cells sinks out of sight (u_sink is 0 for the rest).
    highp float inside = step(u_sink_rect.x, wp.x) * step(wp.x, u_sink_rect.z) * step(u_sink_rect.y, wp.y) * step(wp.y, u_sink_rect.w);
    wp.z -= u_sink * inside;
    gl_Position = u_viewproj * wp;
    mediump vec3 n = normalize((u_model * vec4(a_nrm, 0.0)).xyz);
    v_light = max(dot(n, u_sun_dir), 0.0);
    // The point light: half-Lambert (so a face turned a little away still catches it) by
    // a fall-off to its radius; none at radius 0.
    highp vec3 pd = u_point.xyz - wp.xyz;
    highp float pl = length(pd);
    v_point = (0.5 + 0.5 * dot(n, pd / max(pl, 1.0))) * clamp(1.0 - pl / max(u_point.w, 1.0), 0.0, 1.0) * step(1.0, u_point.w);
    v_uv = a_uv;
    v_col = a_col;
    v_fog = clamp((length(wp.xyz - u_camera) - u_fog_near) / (u_fog_far - u_fog_near), 0.0, 1.0);
}
"#;

pub(crate) const FS: &str = r#"
uniform sampler2D u_tex;
uniform mediump float u_alpha_ref;
uniform mediump float u_tex_alpha;
uniform mediump vec3 u_ambient;
uniform mediump vec3 u_sun_col;
uniform mediump vec3 u_point_col;
uniform lowp vec3 u_fog_col;
uniform mediump vec3 u_grade_r;
uniform mediump vec3 u_grade_g;
uniform mediump vec3 u_grade_b;
uniform mediump vec3 u_grade_off;
varying highp vec2 v_uv;
varying lowp vec4 v_col;
varying mediump float v_light;
varying mediump float v_point;
varying mediump float v_fog;
void main() {
    lowp vec4 t = texture2D(u_tex, v_uv);
    mediump float a = mix(v_col.a, t.a * v_col.a, u_tex_alpha);
#ifdef CUTOUT
    if (a < u_alpha_ref) discard;
#endif
    // The point light is added after the vertex colour (baked interiors keep their light
    // there, dark where the Pip-Boy's is wanted).
    mediump vec3 c = t.rgb * (v_col.rgb * (u_ambient + u_sun_col * v_light) + u_point_col * v_point);
    mediump vec3 f = mix(c, u_fog_col, v_fog);
    mediump vec3 graded = vec3(dot(u_grade_r, f), dot(u_grade_g, f), dot(u_grade_b, f)) + u_grade_off;
    gl_FragColor = vec4(graded, a);
}
"#;

const SKY_VS: &str = r#"
uniform highp mat4 u_viewproj;
uniform highp mat4 u_model;
attribute highp vec3 a_pos;
attribute mediump vec2 a_uv;
attribute lowp vec4 a_col;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    gl_Position = u_viewproj * (u_model * vec4(a_pos, 1.0));
    // On the far plane: drawn after the opaque world, it shows only where nothing is.
    gl_Position.z = gl_Position.w * 0.99999;
    v_uv = a_uv;
    v_col = a_col;
}
"#;

/// Sky parts: the dome mixes the horizon, lower and upper sky colours by its vertex colour's
/// red, green and blue (u_textured 0); clouds and the sun are their texture times a colour
/// (u_textured 1). Graded like the world.
const SKY_FS: &str = r#"
uniform sampler2D u_tex;
uniform mediump float u_textured;
uniform lowp vec3 u_horizon;
uniform lowp vec3 u_lower;
uniform lowp vec3 u_upper;
uniform mediump vec4 u_color;
uniform mediump vec3 u_grade_r;
uniform mediump vec3 u_grade_g;
uniform mediump vec3 u_grade_b;
uniform mediump vec3 u_grade_off;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    lowp vec4 t = texture2D(u_tex, v_uv);
    mediump vec3 dome = v_col.r * u_horizon + v_col.g * u_lower + v_col.b * u_upper;
    mediump vec3 c = mix(dome, t.rgb, u_textured) * u_color.rgb;
    mediump float a = mix(1.0, t.a, u_textured) * v_col.a * u_color.a;
    gl_FragColor = vec4(dot(u_grade_r, c) + u_grade_off.r, dot(u_grade_g, c) + u_grade_off.g, dot(u_grade_b, c) + u_grade_off.b, a);
}
"#;

/// Bytes per interleaved vertex: position 3f, normal 3f, uv 2f, colour 4ub.
pub const VERTEX_BYTES: i32 = 36;

/// Vertex layout of a GPU part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// 36 B: position 3f, normal 3f, uv 2f, colour 4ub (parts built at run time).
    Full,
    /// 24 B cooked: position 3 × i16 (× `nvv_cooked::POS_SCALE`, in the model matrix),
    /// normal 3 × i8 normalized, uv 2f, colour 4ub.
    Cooked,
    /// 36 B actor vertex (`nvv_cooked::actors`): position 3f, normal 3 × i8, uv 2f, colour 4ub,
    /// palette slots 4ub, weights 4ub normalized.
    Actor,
}

pub struct GpuPart {
    pub layout: Layout,
    vbo: glow::Buffer,
    ibo: glow::Buffer,
    index_count: i32,
    index_type: u32,
    pub texture: Option<usize>,
    pub alpha: Alpha,
}

impl GpuPart {
    pub fn triangles(&self) -> usize {
        (self.index_count / 3) as usize
    }
}

#[derive(Default)]
pub struct GpuModel {
    pub parts: Vec<GpuPart>,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
pub struct Lighting {
    pub sun_dir: Vec3,
    pub sun_col: Vec3,
    pub ambient: Vec3,
    pub fog_col: Vec3,
    pub fog_near: f32,
    pub fog_far: f32,
    /// Colour grade as an affine map, row-major 3×3 then the offset
    /// (`nvv_cooked::sky::Grade::affine`); identity by default.
    pub grade: [f32; 12],
    /// A point light: position and radius (radius 0: none), its colour (the Pip-Boy's).
    pub point: [f32; 4],
    pub point_col: Vec3,
}

/// Sets a program's point light from `light`.
pub(crate) unsafe fn set_point(gl: &glow::Context, point: &Option<glow::UniformLocation>, col: &Option<glow::UniformLocation>, light: &Lighting) {
    let p = light.point;
    gl.uniform_4_f32(point.as_ref(), p[0], p[1], p[2], p[3]);
    gl.uniform_3_f32(col.as_ref(), light.point_col.x, light.point_col.y, light.point_col.z);
}

/// The identity grade.
pub const NO_GRADE: [f32; 12] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

impl Default for Lighting {
    fn default() -> Self {
        Lighting {
            sun_dir: Vec3::new(-0.4, -0.5, 0.75).normalize(),
            sun_col: Vec3::new(0.85, 0.78, 0.66),
            ambient: Vec3::new(0.42, 0.42, 0.46),
            fog_col: Vec3::new(0.78, 0.71, 0.60),
            fog_near: 6000.0,
            fog_far: 30000.0,
            grade: NO_GRADE,
            point: [0.0; 4],
            point_col: Vec3::ZERO,
        }
    }
}

struct Uniforms {
    viewproj: Option<glow::UniformLocation>,
    model: Option<glow::UniformLocation>,
    camera: Option<glow::UniformLocation>,
    sun_dir: Option<glow::UniformLocation>,
    fog_near: Option<glow::UniformLocation>,
    fog_far: Option<glow::UniformLocation>,
    sink_rect: Option<glow::UniformLocation>,
    sink: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    alpha_ref: Option<glow::UniformLocation>,
    tex_alpha: Option<glow::UniformLocation>,
    ambient: Option<glow::UniformLocation>,
    sun_col: Option<glow::UniformLocation>,
    fog_col: Option<glow::UniformLocation>,
    grade: [Option<glow::UniformLocation>; 4],
    point: Option<glow::UniformLocation>,
    point_col: Option<glow::UniformLocation>,
}

struct SkyUniforms {
    viewproj: Option<glow::UniformLocation>,
    model: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    textured: Option<glow::UniformLocation>,
    horizon: Option<glow::UniformLocation>,
    lower: Option<glow::UniformLocation>,
    upper: Option<glow::UniformLocation>,
    color: Option<glow::UniformLocation>,
    grade: [Option<glow::UniformLocation>; 4],
}

/// How a sky part is coloured ([`Renderer::draw_sky`]).
#[derive(Clone, Copy, Debug)]
pub enum SkyPaint {
    /// The dome: horizon, lower and upper colours weighted by the vertex colour, times `color`.
    Dome { horizon: [f32; 3], lower: [f32; 3], upper: [f32; 3], color: [f32; 4] },
    /// A texture times a colour (alpha included).
    Textured { texture: usize, color: [f32; 4] },
}

#[derive(Default, Clone, Copy, Debug)]
pub struct FrameStats {
    pub draws: u32,
    pub triangles: u64,
}

pub struct Renderer {
    pub gl: glow::Context,
    /// [plain, cutout]: without and with `discard`.
    programs: [(glow::Program, Uniforms); 2],
    /// Index into `programs` of the program in use this frame.
    current: usize,
    /// false sends every part through the cutout program (the old single shader), to compare.
    pub split_alpha: bool,
    sky: (glow::Program, SkyUniforms),
    /// Shared compiled skinning shader programs (plain, cutout) reused by actor rigs/models.
    pub(crate) actor_programs: Option<[(glow::Program, actors::Uniforms); 2]>,
    /// Built for vitaGL (shader prelude, texture path).
    pub(crate) vita: bool,
    pub textures: texture::TextureCache,
    pub stats: FrameStats,
}

const ATTR_POS: u32 = 0;
const ATTR_NRM: u32 = 1;
const ATTR_UV: u32 = 2;
const ATTR_COL: u32 = 3;
pub(crate) const ATTR_BONES: u32 = 4;
pub(crate) const ATTR_WEIGHTS: u32 = 5;

impl Renderer {
    /// `gl` must be current. `vita` picks the shader prelude.
    pub fn new(gl: glow::Context, vita: bool) -> Result<Renderer, String> {
        unsafe {
            let prelude = if vita { PRELUDE_VITA } else { PRELUDE_DESKTOP };
            let plain = build_program(&gl, prelude, vita, "")?;
            let cutout = build_program(&gl, prelude, vita, "#define CUTOUT\n")?;
            let sky = build_sky_program(&gl, prelude, vita)?;
            let mut textures = texture::TextureCache::new(&gl);
            if vita {
                textures.max_levels = 1; // see TextureCache::max_levels
                textures.gxm_direct = true; // full DXT mip chains through gxm_tex
                textures.budget_bytes = 38 * 1024 * 1024;
            }
            Ok(Renderer { gl, programs: [plain, cutout], current: 0, split_alpha: true, sky, actor_programs: None, vita, textures, stats: FrameStats::default() })
        }
    }

    /// Uploads one part. Indices go as u16 when the part allows it.
    pub fn upload_part(&mut self, part: &Part, texture: Option<usize>) -> Result<GpuPart, String> {
        let n = part.positions.len();
        let mut bytes = Vec::with_capacity(n * VERTEX_BYTES as usize);
        for i in 0..n {
            for f in part.positions[i] {
                bytes.extend_from_slice(&f.to_le_bytes());
            }
            for f in part.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]) {
                bytes.extend_from_slice(&f.to_le_bytes());
            }
            for f in part.uvs.get(i).copied().unwrap_or([0.0, 0.0]) {
                bytes.extend_from_slice(&f.to_le_bytes());
            }
            bytes.extend_from_slice(&part.colors.get(i).copied().unwrap_or([255; 4]));
        }
        let gl = &self.gl;
        unsafe {
            let vbo = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &bytes, glow::STATIC_DRAW);
            let ibo = gl.create_buffer()?;
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
            let index_type = if n <= u16::MAX as usize {
                let idx: Vec<u8> = part.indices.iter().flat_map(|&i| (i as u16).to_le_bytes()).collect();
                gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, &idx, glow::STATIC_DRAW);
                glow::UNSIGNED_SHORT
            } else {
                let idx: Vec<u8> = part.indices.iter().flat_map(|&i| i.to_le_bytes()).collect();
                gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, &idx, glow::STATIC_DRAW);
                glow::UNSIGNED_INT
            };
            Ok(GpuPart {
                layout: Layout::Full,
                vbo,
                ibo,
                index_count: part.indices.len() as i32,
                index_type,
                texture,
                alpha: part.alpha.unwrap_or(Alpha::Opaque),
            })
        }
    }

    /// Uploads a cooked batch as it is stored (24-byte vertices, u16 indices).
    pub fn upload_cooked(&mut self, vertices: &[u8], indices: &[u16], texture: Option<usize>, alpha: Alpha) -> Result<GpuPart, String> {
        let gl = &self.gl;
        unsafe {
            let vbo = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, vertices, glow::STATIC_DRAW);
            let ibo = gl.create_buffer()?;
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(ibo));
            let idx: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
            gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, &idx, glow::STATIC_DRAW);
            Ok(GpuPart { layout: Layout::Cooked, vbo, ibo, index_count: indices.len() as i32, index_type: glow::UNSIGNED_SHORT, texture, alpha })
        }
    }

    /// Uploads an actor batch (36-byte actor vertices, u16 indices).
    pub fn upload_actor(&mut self, vertices: &[u8], indices: &[u16], texture: Option<usize>, alpha: Alpha) -> Result<GpuPart, String> {
        let mut p = self.upload_cooked(vertices, indices, texture, alpha)?;
        p.layout = Layout::Actor;
        Ok(p)
    }

    pub fn begin(&mut self, viewproj: &Mat4, camera: Vec3, light: &Lighting, clear: [f32; 4]) {
        self.stats = FrameStats::default();
        let gl = &self.gl;
        unsafe {
            gl.clear_color(clear[0], clear[1], clear[2], clear[3]);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            for (program, u) in &self.programs {
                gl.use_program(Some(*program));
                gl.uniform_matrix_4_f32_slice(u.viewproj.as_ref(), false, &viewproj.to_cols_array());
                gl.uniform_3_f32(u.camera.as_ref(), camera.x, camera.y, camera.z);
                gl.uniform_3_f32(u.sun_dir.as_ref(), light.sun_dir.x, light.sun_dir.y, light.sun_dir.z);
                gl.uniform_3_f32(u.sun_col.as_ref(), light.sun_col.x, light.sun_col.y, light.sun_col.z);
                gl.uniform_3_f32(u.ambient.as_ref(), light.ambient.x, light.ambient.y, light.ambient.z);
                gl.uniform_3_f32(u.fog_col.as_ref(), light.fog_col.x, light.fog_col.y, light.fog_col.z);
                gl.uniform_1_f32(u.fog_near.as_ref(), light.fog_near);
                gl.uniform_1_f32(u.fog_far.as_ref(), light.fog_far);
                gl.uniform_4_f32(u.sink_rect.as_ref(), 0.0, 0.0, 0.0, 0.0);
                gl.uniform_1_f32(u.sink.as_ref(), 0.0);
                gl.uniform_1_i32(u.tex.as_ref(), 0);
                set_grade(gl, &u.grade, &light.grade);
                set_point(gl, &u.point, &u.point_col, light);
            }
            {
                let (program, u) = &self.sky;
                gl.use_program(Some(*program));
                gl.uniform_matrix_4_f32_slice(u.viewproj.as_ref(), false, &viewproj.to_cols_array());
                gl.uniform_1_i32(u.tex.as_ref(), 0);
                set_grade(gl, &u.grade, &light.grade);
            }
            gl.use_program(Some(self.programs[0].0));
            self.current = 0;
            gl.active_texture(glow::TEXTURE0);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.disable(glow::CULL_FACE); // foliage and many kit pieces are double-sided
            gl.enable_vertex_attrib_array(ATTR_POS);
            gl.enable_vertex_attrib_array(ATTR_NRM);
            gl.enable_vertex_attrib_array(ATTR_UV);
            gl.enable_vertex_attrib_array(ATTR_COL);
        }
    }

    /// Draws one part with a model matrix. `terrain_layer` uses only the vertex alpha.
    pub fn draw(&mut self, part: &GpuPart, model: &Mat4, terrain_layer: bool) {
        let (alpha_ref, blend) = match part.alpha {
            Alpha::Opaque => (-1.0, false),
            Alpha::Test(t) => (t as f32 / 255.0, false),
            Alpha::Blend | Alpha::Add => (0.004, true),
        };
        let additive = part.alpha == Alpha::Add;
        let wanted = if !self.split_alpha || matches!(part.alpha, Alpha::Test(_)) { 1 } else { 0 };
        let gl = &self.gl;
        unsafe {
            if wanted != self.current {
                gl.use_program(Some(self.programs[wanted].0));
                self.current = wanted;
            }
            let u = &self.programs[wanted].1;
            gl.uniform_matrix_4_f32_slice(u.model.as_ref(), false, &model.to_cols_array());
            gl.uniform_1_f32(u.alpha_ref.as_ref(), alpha_ref);
            gl.uniform_1_f32(u.tex_alpha.as_ref(), if terrain_layer { 0.0 } else { 1.0 });
            if blend {
                gl.enable(glow::BLEND);
                gl.blend_func(glow::SRC_ALPHA, if additive { glow::ONE } else { glow::ONE_MINUS_SRC_ALPHA });
                gl.depth_mask(false);
            } else {
                gl.disable(glow::BLEND);
                gl.depth_mask(true);
            }
            let tex = part.texture.map_or(self.textures.white(), |i| self.textures.get(i));
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            bind_part(gl, part);
            gl.draw_elements(glow::TRIANGLES, part.index_count, part.index_type, 0);
        }
        self.stats.draws += 1;
        self.stats.triangles += (part.index_count / 3) as u64;
    }

    /// Draws one sky part on the far plane (depth tested, no depth writes, blended) with its
    /// model matrix, usually the camera's position and a scale. Call after the opaque world,
    /// so the GPU shades only the sky that shows.
    /// Makes the next `draw` switch back to the world programs (after a module used its own).
    pub(crate) fn release_program(&mut self) {
        self.current = usize::MAX;
    }

    pub fn draw_sky(&mut self, part: &GpuPart, model: &Mat4, paint: SkyPaint) {
        let gl = &self.gl;
        let (program, u) = &self.sky;
        unsafe {
            gl.use_program(Some(*program));
            self.current = usize::MAX;
            gl.depth_mask(false);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.uniform_matrix_4_f32_slice(u.model.as_ref(), false, &model.to_cols_array());
            let tex = match paint {
                SkyPaint::Dome { horizon, lower, upper, color } => {
                    gl.uniform_1_f32(u.textured.as_ref(), 0.0);
                    gl.uniform_3_f32(u.horizon.as_ref(), horizon[0], horizon[1], horizon[2]);
                    gl.uniform_3_f32(u.lower.as_ref(), lower[0], lower[1], lower[2]);
                    gl.uniform_3_f32(u.upper.as_ref(), upper[0], upper[1], upper[2]);
                    gl.uniform_4_f32(u.color.as_ref(), color[0], color[1], color[2], color[3]);
                    self.textures.white()
                }
                SkyPaint::Textured { texture, color } => {
                    gl.uniform_1_f32(u.textured.as_ref(), 1.0);
                    gl.uniform_4_f32(u.color.as_ref(), color[0], color[1], color[2], color[3]);
                    self.textures.get(texture)
                }
            };
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            bind_part(gl, part);
            gl.draw_elements(glow::TRIANGLES, part.index_count, part.index_type, 0);
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
        }
        self.stats.draws += 1;
        self.stats.triangles += (part.index_count / 3) as u64;
    }

    /// Lowers every vertex inside `rect` (min x, min y, max x, max y, world units) by `amount`
    /// for the draws that follow; amount 0 turns it off.
    pub fn set_sink(&mut self, rect: [f32; 4], amount: f32) {
        let gl = &self.gl;
        unsafe {
            for (program, u) in &self.programs {
                gl.use_program(Some(*program));
                gl.uniform_4_f32(u.sink_rect.as_ref(), rect[0], rect[1], rect[2], rect[3]);
                gl.uniform_1_f32(u.sink.as_ref(), amount);
            }
            if let Some((program, _)) = self.programs.get(self.current) {
                gl.use_program(Some(*program));
            }
        }
    }

    /// Frees a part's buffers (vitaGL releases them once the GPU is done with them).
    /// Rewrites a part's vertices from the start (the same layout and count or fewer):
    /// a speaking face's moved vertices.
    pub fn update_vertices(&mut self, part: &GpuPart, bytes: &[u8]) {
        unsafe {
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(part.vbo));
            self.gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
        }
    }

    pub fn delete_part(&mut self, part: GpuPart) {
        unsafe {
            self.gl.delete_buffer(part.vbo);
            self.gl.delete_buffer(part.ibo);
        }
    }

    /// Draws over the frame with its own depth (the Pip-Boy): the depth cleared, the 3D
    /// state set as [`Renderer::begin`] sets it, the colour kept.
    pub fn begin_overlay(&mut self) {
        let gl = &self.gl;
        unsafe {
            gl.depth_mask(true);
            gl.clear(glow::DEPTH_BUFFER_BIT);
            gl.active_texture(glow::TEXTURE0);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::BLEND);
            gl.enable_vertex_attrib_array(ATTR_POS);
            gl.enable_vertex_attrib_array(ATTR_NRM);
            gl.enable_vertex_attrib_array(ATTR_UV);
            gl.enable_vertex_attrib_array(ATTR_COL);
        }
    }

    pub fn end(&mut self) {
        unsafe {
            self.gl.depth_mask(true);
            self.gl.disable(glow::BLEND);
        }
    }
}

/// A texture drawn into (the Pip-Boy's screen): a framebuffer with one colour texture.
pub struct RenderTarget {
    fbo: glow::Framebuffer,
    pub texture: glow::Texture,
    pub width: i32,
    pub height: i32,
    prev: (Option<glow::Framebuffer>, [i32; 4]),
}

impl RenderTarget {
    pub fn new(gl: &glow::Context, width: i32, height: i32) -> Result<RenderTarget, String> {
        unsafe {
            let texture = gl.create_texture()?;
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA as i32, width, height, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
            let prev = Self::current(gl);
            let fbo = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(texture), 0);
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            gl.bind_framebuffer(glow::FRAMEBUFFER, prev.0);
            if status != glow::FRAMEBUFFER_COMPLETE {
                return Err(format!("render target {width}x{height} incomplete ({status:#x})"));
            }
            Ok(RenderTarget { fbo, texture, width, height, prev })
        }
    }

    unsafe fn current(gl: &glow::Context) -> (Option<glow::Framebuffer>, [i32; 4]) {
        let id = gl.get_parameter_i32(glow::FRAMEBUFFER_BINDING) as u32;
        let mut vp = [0i32; 4];
        gl.get_parameter_i32_slice(glow::VIEWPORT, &mut vp);
        (std::num::NonZeroU32::new(id).map(glow::NativeFramebuffer), vp)
    }

    /// Draws go into the texture from here (cleared to `clear`), the viewport set to its
    /// `region` (x, y, width, height in texels).
    pub fn begin(&mut self, gl: &glow::Context, clear: [f32; 4], region: [i32; 4]) {
        unsafe {
            self.prev = Self::current(gl);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.viewport(0, 0, self.width, self.height);
            gl.clear_color(clear[0], clear[1], clear[2], clear[3]);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.viewport(region[0], region[1], region[2], region[3]);
        }
    }

    /// Back to the framebuffer and viewport drawn to before `begin`.
    pub fn end(&mut self, gl: &glow::Context) {
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, self.prev.0);
            let v = self.prev.1;
            gl.viewport(v[0], v[1], v[2], v[3]);
        }
    }
}

/// Binds a part's buffers and its vertex layout to the four attributes.
pub(crate) unsafe fn bind_part(gl: &glow::Context, part: &GpuPart) {
    gl.enable_vertex_attrib_array(ATTR_POS);
    gl.enable_vertex_attrib_array(ATTR_NRM);
    gl.enable_vertex_attrib_array(ATTR_UV);
    gl.enable_vertex_attrib_array(ATTR_COL);
    gl.bind_buffer(glow::ARRAY_BUFFER, Some(part.vbo));
    gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(part.ibo));
    match part.layout {
        Layout::Full => {
            gl.vertex_attrib_pointer_f32(ATTR_POS, 3, glow::FLOAT, false, VERTEX_BYTES, 0);
            gl.vertex_attrib_pointer_f32(ATTR_NRM, 3, glow::FLOAT, false, VERTEX_BYTES, 12);
            gl.vertex_attrib_pointer_f32(ATTR_UV, 2, glow::FLOAT, false, VERTEX_BYTES, 24);
            gl.vertex_attrib_pointer_f32(ATTR_COL, 4, glow::UNSIGNED_BYTE, true, VERTEX_BYTES, 32);
        }
        Layout::Cooked => {
            let stride = nvv_cooked::VERTEX_BYTES as i32;
            gl.vertex_attrib_pointer_f32(ATTR_POS, 3, glow::SHORT, false, stride, 0);
            gl.vertex_attrib_pointer_f32(ATTR_NRM, 3, glow::BYTE, true, stride, 8);
            gl.vertex_attrib_pointer_f32(ATTR_UV, 2, glow::FLOAT, false, stride, 12);
            gl.vertex_attrib_pointer_f32(ATTR_COL, 4, glow::UNSIGNED_BYTE, true, stride, 20);
        }
        Layout::Actor => {
            let stride = nvv_cooked::actors::VERTEX_BYTES as i32;
            gl.vertex_attrib_pointer_f32(ATTR_POS, 3, glow::FLOAT, false, stride, 0);
            gl.vertex_attrib_pointer_f32(ATTR_NRM, 3, glow::BYTE, true, stride, 12);
            gl.vertex_attrib_pointer_f32(ATTR_UV, 2, glow::FLOAT, false, stride, 16);
            gl.vertex_attrib_pointer_f32(ATTR_COL, 4, glow::UNSIGNED_BYTE, true, stride, 24);
            gl.vertex_attrib_pointer_f32(ATTR_BONES, 4, glow::UNSIGNED_BYTE, false, stride, 28);
            gl.vertex_attrib_pointer_f32(ATTR_WEIGHTS, 4, glow::UNSIGNED_BYTE, true, stride, 32);
        }
    }
}

/// Sets the four grade uniforms (rows of the 3×3, then the offset).
pub(crate) unsafe fn set_grade(gl: &glow::Context, u: &[Option<glow::UniformLocation>; 4], g: &[f32; 12]) {
    for (i, loc) in u.iter().enumerate() {
        gl.uniform_3_f32(loc.as_ref(), g[i * 3], g[i * 3 + 1], g[i * 3 + 2]);
    }
}

/// Compiles both stages with `defines` after the prelude and links them.
pub(crate) unsafe fn compile(gl: &glow::Context, program: glow::Program, prelude: &str, vita: bool, defines: &str, vs: &str, fs: &str) -> Result<(), String> {
    let compile_stage = |kind: u32, src: &str| -> Result<glow::Shader, String> {
        let s = gl.create_shader(kind)?;
        let fs_precision = if vita && kind == glow::FRAGMENT_SHADER { "precision mediump float;\n" } else { "" };
        gl.shader_source(s, &format!("{prelude}{defines}{fs_precision}{src}"));
        gl.compile_shader(s);
        if !gl.get_shader_compile_status(s) {
            let log = gl.get_shader_info_log(s);
            gl.delete_shader(s);
            return Err(format!("shader: {log}"));
        }
        Ok(s)
    };
    let vs_s = compile_stage(glow::VERTEX_SHADER, vs)?;
    let fs_s = match compile_stage(glow::FRAGMENT_SHADER, fs) {
        Ok(s) => s,
        Err(e) => {
            gl.delete_shader(vs_s);
            return Err(e);
        }
    };
    gl.attach_shader(program, vs_s);
    gl.attach_shader(program, fs_s);
    gl.bind_attrib_location(program, ATTR_POS, "a_pos");
    gl.bind_attrib_location(program, ATTR_NRM, "a_nrm");
    gl.bind_attrib_location(program, ATTR_UV, "a_uv");
    gl.bind_attrib_location(program, ATTR_COL, "a_col");
    gl.bind_attrib_location(program, ATTR_BONES, "a_bones");
    gl.bind_attrib_location(program, ATTR_WEIGHTS, "a_weights");
    gl.link_program(program);
    // Mark shaders for deletion WITHOUT calling `glDetachShader`: in vitaGL the compiled
    // `SceGxmProgram` lives inside the shader struct and is freed immediately if
    // `attached_prog_cnt` drops to 0. Leaving them attached keeps them alive for `program`
    // and frees both shaders automatically when `glDeleteProgram(program)` is called.
    gl.delete_shader(vs_s);
    gl.delete_shader(fs_s);
    if !gl.get_program_link_status(program) {
        return Err(format!("link: {}", gl.get_program_info_log(program)));
    }
    Ok(())
}

unsafe fn grade_locations(gl: &glow::Context, program: glow::Program) -> [Option<glow::UniformLocation>; 4] {
    ["u_grade_r", "u_grade_g", "u_grade_b", "u_grade_off"].map(|n| gl.get_uniform_location(program, n))
}

/// The world shader with `defines` after the prelude, and its uniforms.
unsafe fn build_program(gl: &glow::Context, prelude: &str, vita: bool, defines: &str) -> Result<(glow::Program, Uniforms), String> {
    let program = gl.create_program()?;
    if let Err(e) = compile(gl, program, prelude, vita, defines, VS, FS) {
        gl.delete_program(program);
        return Err(e);
    }
    let loc = |n: &str| gl.get_uniform_location(program, n);
    let u = Uniforms {
        viewproj: loc("u_viewproj"),
        model: loc("u_model"),
        camera: loc("u_camera"),
        sun_dir: loc("u_sun_dir"),
        fog_near: loc("u_fog_near"),
        fog_far: loc("u_fog_far"),
        sink_rect: loc("u_sink_rect"),
        sink: loc("u_sink"),
        tex: loc("u_tex"),
        alpha_ref: loc("u_alpha_ref"),
        tex_alpha: loc("u_tex_alpha"),
        ambient: loc("u_ambient"),
        sun_col: loc("u_sun_col"),
        fog_col: loc("u_fog_col"),
        grade: grade_locations(gl, program),
        point: loc("u_point"),
        point_col: loc("u_point_col"),
    };
    Ok((program, u))
}

/// The sky shader and its uniforms.
unsafe fn build_sky_program(gl: &glow::Context, prelude: &str, vita: bool) -> Result<(glow::Program, SkyUniforms), String> {
    let program = gl.create_program()?;
    if let Err(e) = compile(gl, program, prelude, vita, "", SKY_VS, SKY_FS) {
        gl.delete_program(program);
        return Err(e);
    }
    let loc = |n: &str| gl.get_uniform_location(program, n);
    let u = SkyUniforms {
        viewproj: loc("u_viewproj"),
        model: loc("u_model"),
        tex: loc("u_tex"),
        textured: loc("u_textured"),
        horizon: loc("u_horizon"),
        lower: loc("u_lower"),
        upper: loc("u_upper"),
        color: loc("u_color"),
        grade: grade_locations(gl, program),
    };
    Ok((program, u))
}

/// World matrix of a placed reference: translation, rotation `Rx(−x)·Ry(−y)·Rz(−z)`, uniform scale.
pub fn placement_matrix(p: &nvv_esm::typed::Placement) -> Mat4 {
    let r = p.rotation();
    let s = p.scale;
    Mat4::from_cols_array(&[
        r[0][0] * s, r[1][0] * s, r[2][0] * s, 0.0,
        r[0][1] * s, r[1][1] * s, r[2][1] * s, 0.0,
        r[0][2] * s, r[1][2] * s, r[2][2] * s, 0.0,
        p.pos[0], p.pos[1], p.pos[2], 1.0,
    ])
}
