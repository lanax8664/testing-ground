//! The interface layer: the game's own fonts (`cooked/ui/fonts`, read with NVForever's
//! `fnv-font`), its interface strings (`cooked/ui/strings.txt`) and a batch of coloured,
//! textured quads drawn over the frame in 960 × 544 screen units (top left origin).

use crate::Renderer;
use glow::HasContext;
use std::collections::HashMap;
use std::path::Path;

const VS: &str = r#"
uniform highp vec3 u_half;
attribute highp vec3 a_pos;
attribute mediump vec2 a_uv;
attribute lowp vec4 a_col;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    gl_Position = vec4(a_pos.x / u_half.x - 1.0, (1.0 - a_pos.y / u_half.y) * u_half.z, 0.0, 1.0);
    v_uv = a_uv;
    v_col = a_col;
}
"#;

const FS: &str = r#"
uniform sampler2D u_tex;
varying mediump vec2 v_uv;
varying lowp vec4 v_col;
void main() {
    gl_FragColor = texture2D(u_tex, v_uv) * v_col;
}
"#;

/// The HUD's amber [observed: the default interface colour of the game's HUD].
pub const AMBER: [f32; 4] = [1.0, 0.71, 0.26, 1.0];

/// The HUD colour chosen in the settings, packed as RGBA8 (alpha unused). What is drawn in
/// [`AMBER`] (any alpha) is drawn in it instead: one place for the ~300 uses of the amber.
static HUD_RGB: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Sets the HUD's colour (the settings' HUD Color).
pub fn set_hud_color(rgb: [f32; 3]) {
    let b = [rgb[0], rgb[1], rgb[2], 1.0].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
    HUD_RGB.store(u32::from_le_bytes(b), std::sync::atomic::Ordering::Relaxed);
}

/// The HUD's colour now (amber until set).
pub fn hud_color() -> [f32; 4] {
    match HUD_RGB.load(std::sync::atomic::Ordering::Relaxed) {
        0 => AMBER,
        v => {
            let b = v.to_le_bytes();
            [b[0] as f32 / 255.0, b[1] as f32 / 255.0, b[2] as f32 / 255.0, 1.0]
        }
    }
}

/// A colour packed for the vertices, the amber turned to the HUD's colour.
fn pack(color: [f32; 4], tint: Option<[f32; 3]>, opacity: f32) -> f32 {
    let mut c = color;
    if (c[0] - AMBER[0]).abs() < 0.002 && (c[1] - AMBER[1]).abs() < 0.002 && (c[2] - AMBER[2]).abs() < 0.002 {
        let h = tint.unwrap_or_else(|| { let h = hud_color(); [h[0], h[1], h[2]] });
        c = [h[0], h[1], h[2], c[3]];
    }
    c[3] *= opacity;
    f32::from_bits(u32::from_le_bytes(c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)))
}

/// Horizontal alignment of a text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

struct Batch {
    texture: Option<usize>,
    /// Drawn adding its light (fire, a flash) rather than over what is there.
    additive: bool,
    /// Its own blend factors (GL source, destination) instead: a scope's multiply filter.
    blend: Option<(u32, u32)>,
    /// x, y, z(0), u, v, rgba bytes as one u32: 6 words a vertex.
    verts: Vec<f32>,
}

pub struct Ui {
    fonts: HashMap<u32, (fnv_font::Font, Option<usize>)>,
    pub strings: HashMap<String, String>,
    program: glow::Program,
    tex_loc: Option<glow::UniformLocation>,
    half_loc: Option<glow::UniformLocation>,
    vbo: glow::Buffer,
    batches: Vec<Batch>,
    tint: Option<[f32; 3]>,
    opacity: f32,
    /// This frame's blur and double vision of the world's picture ([`Ui::screen_effect`]).
    screen_fx: Option<ScreenFx>,
    /// The world's picture copied for them (960 × 544), made at the first use.
    screen_copy: Option<glow::Texture>,
    /// The pad's buttons drawn for their hints in a line of text ([`BUTTON_HINTS`]): by the
    /// hint, its texture (`ui/buttons/<name>.rgba`, nvv-loading). Empty: the hints are words.
    buttons: Vec<(&'static str, usize)>,
    /// Each button picture's width against its height, by its texture.
    button_wide: HashMap<usize, f32>,
    /// The buttons' size against the line's ([`Ui::set_button_size`]; 1 normally).
    button_size: f32,
    /// The Chinese characters of a translated cook (`ui/fonts/cjk.bin`, nvv-cjkfont): the
    /// interface fonts have none.
    cjk: Option<Cjk>,
}

/// The cooked CJK glyphs (their picture uploaded, its alpha dropped).
struct Cjk {
    atlas: nvv_cooked::cjk::Atlas,
    tex: Option<usize>,
}

/// The key hints written in the interface's lines and the pad button each one is: the
/// longest first, as they are matched. A hint stands alone (at the line's start or after a
/// space, a slash or a comma; before its end, a space, a comma, a stop or a colon), or
/// in brackets: `(X)` is `X)`. TOUCH) is the Vita's rear touch pad; the d-pad's, the
/// stick's, SELECT's, the rear pad's and L/R's pictures are New Vitas's own (nvv-loading).
pub const BUTTON_HINTS: [(&str, &str); 16] = [
    ("LEFT/RIGHT)", "dpad_lr"),
    ("TRIANGLE)", "triangle"),
    ("UP/DOWN)", "dpad_ud"),
    ("RSTICK)", "stick"),
    ("SELECT)", "select"),
    ("D-PAD)", "dpad"),
    ("START)", "start"),
    ("TOUCH)", "reartouch"),
    ("PAD)", "stick"),
    ("L/R)", "lr"),
    ("[])", "square"),
    ("/\\)", "triangle"),
    ("X)", "cross"),
    ("O)", "circle"),
    ("L)", "l"),
    ("R)", "r"),
];

/// A run of a line of text: words, or a pad button's picture.
#[derive(Debug, PartialEq)]
enum Run<'a> {
    Words(&'a str),
    Button(usize),
}

/// An image space modifier's blur and double vision this frame [NVForever
/// image-modifiers.md §5: blur radius 0-7, a radius of 1 reaching 1/270 of the screen's
/// height to each side; double vision 0-1 of the screen's width, the copies swinging
/// between 0.2 and 1 of it over about 4 s].
#[derive(Clone, Copy, Debug)]
pub struct ScreenFx {
    pub blur: f32,
    pub double: f32,
    /// Seconds, for the double vision's swing.
    pub time: f32,
}

impl Ui {
    /// Blurs and doubles the world's picture as `fx` says, under this frame's queue (the
    /// HUD and menus stay sharp); nothing when both are 0. A copy of the picture and up to
    /// five full-screen quads: only while a modifier asks for it.
    pub fn screen_effect(&mut self, fx: ScreenFx) {
        // Not on the Vita: the copy of the picture (glCopyTexSubImage2D) and its full-screen
        // quads took 40-90 ms a frame there for as long as a modifier asked (a frag
        // grenade's blur dropped the game to 11 FPS for seconds; device log 2026-12-02).
        // The modifier's tint and brightness still apply.
        if cfg!(target_os = "vita") {
            self.screen_fx = None;
            return;
        }
        self.screen_fx = (fx.blur > 0.05 || fx.double > 0.002).then_some(fx);
    }

    unsafe fn draw_screen_fx(&mut self, r: &mut Renderer, fx: ScreenFx) {
        let gl = &r.gl;
        let tex = match self.screen_copy {
            Some(t) => t,
            None => {
                let Ok(t) = gl.create_texture() else { return };
                gl.bind_texture(glow::TEXTURE_2D, Some(t));
                gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA as i32, 960, 544, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
                gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
                self.screen_copy = Some(t);
                t
            }
        };
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        gl.copy_tex_sub_image_2d(glow::TEXTURE_2D, 0, 0, 0, 0, 0, 960, 544);
        // (dx, dy, alpha): each copy laid over what is there by its share, so the blur's
        // five are an even average and the double's one a half-and-half ghost.
        let mut layers: Vec<(f32, f32, f32)> = Vec::new();
        if fx.blur > 0.05 {
            let d = fx.blur.min(7.0) * 544.0 / 270.0;
            for (k, (x, y)) in [(d, 0.0), (-d, 0.0), (0.0, d), (0.0, -d)].into_iter().enumerate() {
                layers.push((x, y, 1.0 / (k as f32 + 2.0)));
            }
        }
        if fx.double > 0.002 {
            let swing = 0.6 + 0.4 * (fx.time * std::f32::consts::TAU / 4.0).sin();
            layers.push((fx.double.min(1.0) * 960.0 * swing * 0.5, 0.0, 0.5));
        }
        let mut verts: Vec<f32> = Vec::with_capacity(layers.len() * 36);
        for (dx, dy, a) in layers {
            let c = f32::from_bits(u32::from_le_bytes([255, 255, 255, (a * 255.0).round() as u8]));
            let (x0, y0, x1, y1) = (dx, dy, 960.0 + dx, 544.0 + dy);
            // The copy is bottom-up: the screen's top row is v 1.
            for (x, y, u, v) in [(x0, y0, 0.0, 1.0), (x1, y0, 1.0, 1.0), (x1, y1, 1.0, 0.0), (x0, y0, 0.0, 1.0), (x1, y1, 1.0, 0.0), (x0, y1, 0.0, 0.0)] {
                verts.extend_from_slice(&[x, y, 0.0, u, v, c]);
            }
        }
        let bytes: &[u8] = std::slice::from_raw_parts(verts.as_ptr() as *const u8, verts.len() * 4);
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STREAM_DRAW);
        gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 24, 0);
        gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 24, 12);
        gl.vertex_attrib_pointer_f32(3, 4, glow::UNSIGNED_BYTE, true, 24, 20);
        gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
        // One quad at a time: each blends over the last.
        for k in 0..(verts.len() / 36) {
            gl.draw_arrays(glow::TRIANGLES, (k * 6) as i32, 6);
            r.stats.draws += 1;
        }
    }

    /// Loads fonts 1-3, 6 and 7 and the strings from `dir/ui`; None when there is no `ui` folder.
    pub fn load(r: &mut Renderer, dir: &Path) -> Option<Result<Ui, String>> {
        let ui_dir = dir.join("ui");
        if !ui_dir.is_dir() {
            return None;
        }
        let mut fonts = HashMap::new();
        for n in [1u32, 2, 3, 6, 7] {
            let Ok(fnt) = std::fs::read(ui_dir.join("fonts").join(format!("font{n}.fnt"))) else { continue };
            let Ok(font) = fnv_font::Font::parse(&fnt) else { continue };
            let tex = std::fs::read(ui_dir.join("fonts").join(format!("font{n}.tex")))
                .ok()
                .and_then(|b| fnv_font::Tex::parse(&b).ok())
                .and_then(|t| {
                    let gl = &r.gl;
                    r.textures.load_rgba(gl, &format!("ui font {n}"), t.width, t.height, &t.rgba)
                });
            fonts.insert(n, (font, tex));
        }
        let strings = std::fs::read_to_string(ui_dir.join("strings.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
            .collect();
        let built = unsafe {
            let gl = &r.gl;
            let prelude = if r.vita { crate::PRELUDE_VITA } else { crate::PRELUDE_DESKTOP };
            let program = match gl.create_program() {
                Ok(p) => p,
                Err(e) => return Some(Err(e)),
            };
            if let Err(e) = crate::compile(gl, program, prelude, r.vita, "", VS, FS) {
                gl.delete_program(program);
                return Some(Err(format!("ui {e}")));
            }
            let tex_loc = gl.get_uniform_location(program, "u_tex");
            let half_loc = gl.get_uniform_location(program, "u_half");
            match gl.create_buffer() {
                Ok(vbo) => (program, tex_loc, vbo, half_loc),
                Err(e) => {
                    gl.delete_program(program);
                    return Some(Err(e));
                }
            }
        };
        let (buttons, button_wide) = load_buttons(r, &ui_dir.join("buttons"));
        let cjk = std::fs::File::open(dir.join(nvv_cooked::cjk::FILE)).ok().and_then(|f| nvv_cooked::cjk::Atlas::read(&mut std::io::BufReader::new(f)).ok()).map(|mut atlas| {
            let alpha = std::mem::take(&mut atlas.alpha);
            let tex = r.textures.load_mask(&r.gl, "ui cjk glyphs", atlas.width, atlas.height, &alpha);
            Cjk { atlas, tex }
        });
        Some(Ok(Ui { fonts, strings, program: built.0, tex_loc: built.1, half_loc: built.3, vbo: built.2, batches: Vec::new(), tint: None, opacity: 1.0, screen_fx: None, screen_copy: None, buttons, button_wide, button_size: 1.0, cjk }))
    }

    pub fn font_count(&self) -> usize {
        self.fonts.len()
    }

    /// How many Chinese characters the cook drew (0: none, an untranslated cook).
    pub fn cjk_count(&self) -> usize {
        self.cjk.as_ref().map_or(0, |c| c.atlas.glyphs.len())
    }

    /// A character's picture in a font, and its texture: the font's glyph at the character's
    /// code in the cook's code page, else its cooked CJK glyph (sized to the font's line),
    /// else the font's `?`.
    fn shape(cjk: Option<&Cjk>, f: &fnv_font::Font, tex: Option<usize>, c: char) -> (fnv_font::Glyph, Option<usize>) {
        if let Some(code) = nvv_cooked::text::single_byte(c) {
            return (*f.glyph(code), tex);
        }
        let Some((cj, g)) = cjk.and_then(|cj| Some((cj, cj.atlas.glyph(c)?))) else { return (*f.glyph(b'?'), tex) };
        let k = f.size / cj.atlas.line.max(1.0);
        let (w, h) = (cj.atlas.width as f32, cj.atlas.height as f32);
        let (width, before) = (g.w as f32 * k, g.left as f32 * k);
        let glyph = fnv_font::Glyph {
            uv: [g.x as f32 / w, g.y as f32 / h, (g.x + g.w) as f32 / w, (g.y + g.h) as f32 / h],
            width,
            height: g.h as f32 * k,
            before,
            after: g.advance * k - before - width,
            ascent: g.top as f32 * k,
        };
        (glyph, cj.tex)
    }

    pub fn with_tint(&mut self, rgb: [f32; 3], draw: impl FnOnce(&mut Self)) {
        let previous = self.tint.replace(rgb);
        draw(self);
        self.tint = previous;
    }

    pub fn set_opacity(&mut self, opacity: f32) {
        self.opacity = opacity.clamp(0.0, 1.0);
    }

    /// An interface string by its GMST name (or `world`), or the key itself.
    pub fn string<'a>(&'a self, key: &'a str) -> &'a str {
        self.strings.get(key).map_or(key, |s| s.as_str())
    }

    #[allow(clippy::too_many_arguments)]
    fn quad_as(&mut self, texture: Option<usize>, additive: bool, x0: f32, y0: f32, x1: f32, y1: f32, uv: [f32; 4], color: [f32; 4]) {
        let b = match self.batches.last_mut() {
            Some(b) if b.texture == texture && b.additive == additive && b.blend.is_none() => b,
            _ => {
                self.batches.push(Batch { texture, additive, blend: None, verts: Vec::new() });
                self.batches.last_mut().unwrap()
            }
        };
        let c = pack(color, self.tint, self.opacity);
        for (x, y, u, v) in [(x0, y0, uv[0], uv[1]), (x1, y0, uv[2], uv[1]), (x1, y1, uv[2], uv[3]), (x0, y0, uv[0], uv[1]), (x1, y1, uv[2], uv[3]), (x0, y1, uv[0], uv[3])] {
            b.verts.extend_from_slice(&[x, y, 0.0, u, v, c]);
        }
    }

    fn quad(&mut self, texture: Option<usize>, x0: f32, y0: f32, x1: f32, y1: f32, uv: [f32; 4], color: [f32; 4]) {
        self.quad_as(texture, false, x0, y0, x1, y1, uv, color);
    }

    /// [`Ui::image`] adding its light to what is there (an explosion's fire).
    #[allow(clippy::too_many_arguments)]
    pub fn glow(&mut self, texture: usize, x: f32, y: f32, w: f32, h: f32, uv: [f32; 4], color: [f32; 4]) {
        self.quad_as(Some(texture), true, x, y, x + w, y + h, uv, color);
    }

    /// A picture (a texture of the renderer's cache) over `x, y, w, h`, its `uv` corners
    /// (u0, v0, u1, v1), tinted by `color`.
    #[allow(clippy::too_many_arguments)]
    pub fn image(&mut self, texture: usize, x: f32, y: f32, w: f32, h: f32, uv: [f32; 4], color: [f32; 4]) {
        self.quad(Some(texture), x, y, x + w, y + h, uv, color);
    }

    /// A picture `w` x `h` centred on `cx, cy`, turned by `angle` radians (clockwise on
    /// screen), tinted by `color`: the loading screen's turning symbol.
    #[allow(clippy::too_many_arguments)]
    pub fn image_rotated(&mut self, texture: usize, cx: f32, cy: f32, w: f32, h: f32, angle: f32, color: [f32; 4]) {
        self.quad_rotated(Some(texture), cx, cy, w, h, angle, [0.0, 0.0, 1.0, 1.0], color);
    }

    /// A rotated region from a texture atlas.
    pub fn image_region_rotated(&mut self, texture: usize, centre: [f32; 2], size: [f32; 2], angle: f32, uv: [f32; 4]) {
        self.quad_rotated(Some(texture), centre[0], centre[1], size[0], size[1], angle, uv, [1.0; 4]);
    }

    /// [`Ui::image_region_rotated`] in a colour (a glow picture tinted, the HUD's).
    pub fn image_region_rotated_tinted(&mut self, texture: usize, centre: [f32; 2], size: [f32; 2], angle: f32, uv: [f32; 4], color: [f32; 4]) {
        self.quad_rotated(Some(texture), centre[0], centre[1], size[0], size[1], angle, uv, color);
    }

    /// A solid rectangle rotated about its centre.
    pub fn rect_rotated(&mut self, cx: f32, cy: f32, w: f32, h: f32, angle: f32, color: [f32; 4]) {
        self.quad_rotated(None, cx, cy, w, h, angle, [0.0, 0.0, 1.0, 1.0], color);
    }

    fn quad_rotated(&mut self, texture: Option<usize>, cx: f32, cy: f32, w: f32, h: f32, angle: f32, [u0, v0, u1, v1]: [f32; 4], color: [f32; 4]) {
        let b = match self.batches.last_mut() {
            Some(b) if b.texture == texture && !b.additive && b.blend.is_none() => b,
            _ => {
                self.batches.push(Batch { texture, additive: false, blend: None, verts: Vec::new() });
                self.batches.last_mut().unwrap()
            }
        };
        let c = pack(color, self.tint, self.opacity);
        let (s, co) = angle.sin_cos();
        let at = |dx: f32, dy: f32| (cx + dx * co - dy * s, cy + dx * s + dy * co);
        let (hw, hh) = (w * 0.5, h * 0.5);
        let corners = [(at(-hw, -hh), u0, v0), (at(hw, -hh), u1, v0), (at(hw, hh), u1, v1), (at(-hw, hh), u0, v1)];
        for k in [0, 1, 2, 0, 2, 3] {
            let ((x, y), u, v) = corners[k];
            b.verts.extend_from_slice(&[x, y, 0.0, u, v, c]);
        }
    }

    /// A solid or textured disk. The texture turns with the disk instead of revealing square corners.
    pub fn disk(&mut self, centre: [f32; 2], radius: f32, angle: f32, material: Option<(usize, [f32; 4])>, color: [f32; 4]) {
        const SEGMENTS: usize = 40;
        let texture = material.map(|m| m.0);
        let [u0, v0, u1, v1] = material.map_or([0.0; 4], |m| m.1);
        let b = match self.batches.last_mut() {
            Some(b) if b.texture == texture && !b.additive && b.blend.is_none() => b,
            _ => {
                self.batches.push(Batch { texture, additive: false, blend: None, verts: Vec::new() });
                self.batches.last_mut().unwrap()
            }
        };
        let color = pack(color, self.tint, self.opacity);
        let [x, y] = centre;
        let middle = [x, y, 0.0, (u0 + u1) * 0.5, (v0 + v1) * 0.5, color];
        let edge = |i: usize| {
            let a = i as f32 * std::f32::consts::TAU / SEGMENTS as f32;
            let (v, u) = a.sin_cos();
            let (dy, dx) = (a + angle).sin_cos();
            [x + radius * dx, y + radius * dy, 0.0, u0 + (u1 - u0) * (1.0 + u) * 0.5, v0 + (v1 - v0) * (1.0 + v) * 0.5, color]
        };
        let mut previous = edge(0);
        for i in 1..=SEGMENTS {
            let next = edge(i % SEGMENTS);
            for vertex in [middle, previous, next] {
                b.verts.extend_from_slice(&vertex);
            }
            previous = next;
        }
    }

    /// Triangles (`x, y, u, v, rgba` a vertex, three a triangle) with a texture or none, blended
    /// with the NiAlphaProperty factors `src`, `dst` (0 ONE, 1 ZERO, 2 SRC_COLOR, 3
    /// INV_SRC_COLOR, 4 DEST_COLOR, 5 INV_DEST_COLOR, 6 SRC_ALPHA, 7 INV_SRC_ALPHA, 8
    /// DEST_ALPHA, 9 INV_DEST_ALPHA, 10 SRC_ALPHA_SATURATE [documented: nif.xml
    /// AlphaFunction]): a scope's picture, its masks, multiply filters and glare.
    pub fn triangles(&mut self, texture: Option<usize>, src: u8, dst: u8, verts: &[([f32; 4], [f32; 4])]) {
        let gl_factor = |f: u8| match f {
            0 => glow::ONE,
            1 => glow::ZERO,
            2 => glow::SRC_COLOR,
            3 => glow::ONE_MINUS_SRC_COLOR,
            4 => glow::DST_COLOR,
            5 => glow::ONE_MINUS_DST_COLOR,
            6 => glow::SRC_ALPHA,
            7 => glow::ONE_MINUS_SRC_ALPHA,
            8 => glow::DST_ALPHA,
            9 => glow::ONE_MINUS_DST_ALPHA,
            _ => glow::SRC_ALPHA_SATURATE,
        };
        let blend = Some((gl_factor(src), gl_factor(dst)));
        let b = match self.batches.last_mut() {
            Some(b) if b.texture == texture && b.blend == blend => b,
            _ => {
                self.batches.push(Batch { texture, additive: false, blend, verts: Vec::new() });
                self.batches.last_mut().unwrap()
            }
        };
        let opacity = self.opacity;
        for ([x, y, u, v], c) in verts {
            let c = f32::from_bits(u32::from_le_bytes([c[0], c[1], c[2], c[3] * opacity].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)));
            b.verts.extend_from_slice(&[*x, *y, 0.0, *u, *v, c]);
        }
    }

    /// A filled rectangle.
    pub fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) {
        self.quad(None, x, y, x + w, y + h, [0.0, 0.0, 1.0, 1.0], color);
    }

    /// The width of a text in font `font` at `scale`.
    pub fn measure(&self, font: u32, scale: f32, text: &str) -> f32 {
        let Some((f, tex)) = self.fonts.get(&font) else { return 0.0 };
        let words = |t: &str| t.chars().map(|c| Self::shape(self.cjk.as_ref(), f, *tex, c).0.advance()).sum::<f32>() * scale;
        if self.buttons.is_empty() {
            return words(text);
        }
        let side = button_side(f.size, scale) * self.button_size;
        self.runs(text).iter().map(|r| match r {
            Run::Words(t) => words(t),
            Run::Button(b) => side * self.wide(*b) + BUTTON_GAP * scale,
        }).sum()
    }

    /// Whether the pad's buttons are drawn as pictures in the lines' hints.
    /// The pad's buttons drawn `k` times their size in the lines from here on (1: as tall as
    /// a little more than the line); a screen that wants them bigger sets it and puts it back.
    pub fn set_button_size(&mut self, k: f32) {
        self.button_size = k;
    }

    pub fn has_buttons(&self) -> bool {
        !self.buttons.is_empty()
    }

    fn runs<'a>(&self, text: &'a str) -> Vec<Run<'a>> {
        runs(&self.buttons, text)
    }

    /// A button picture's width against its height.
    fn wide(&self, tex: usize) -> f32 {
        self.button_wide.get(&tex).copied().unwrap_or(1.0)
    }
}

/// `text` cut into words and the pad's buttons its hints name (`buttons`: by hint, the
/// texture).
fn runs<'a>(buttons: &[(&'static str, usize)], text: &'a str) -> Vec<Run<'a>> {
    {
        let mut out = Vec::new();
        let (mut from, mut i) = (0, 0);
        let bytes = text.as_bytes();
        while i < bytes.len() {
            let alone_before = i == 0 || matches!(bytes[i - 1], b' ' | b'/' | b',');
            // `(X)` is `X)` in brackets.
            let at = if bytes[i] == b'(' { i + 1 } else { i };
            let hit = alone_before
                .then(|| {
                    buttons.iter().find(|(hint, _)| {
                        text[at..].starts_with(hint) && matches!(bytes.get(at + hint.len()), None | Some(b' ' | b',' | b'.' | b':'))
                    })
                })
                .flatten();
            if let Some((hint, tex)) = hit {
                if from < i {
                    out.push(Run::Words(&text[from..i]));
                }
                out.push(Run::Button(*tex));
                i = at + hint.len();
                from = i;
            } else {
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
        }
        if from < text.len() {
            out.push(Run::Words(&text[from..]));
        }
        out
    }
}

impl Ui {

    /// How far under the top [`Ui::text`] is given a line of `font` at `scale` stands its
    /// base (the line the letters sit on).
    pub fn baseline(&self, font: u32, scale: f32) -> f32 {
        self.fonts.get(&font).map_or(0.0, |(f, _)| f.size * 0.8 * scale)
    }

    /// A line of text with its top at `y`.
    pub fn text(&mut self, font: u32, x: f32, y: f32, scale: f32, color: [f32; 4], align: Align, text: &str) {
        if !self.buttons.is_empty() && self.buttons.iter().any(|(h, _)| text.contains(h)) {
            return self.text_with_buttons(font, x, y, scale, color, align, text);
        }
        let Some((f, tex)) = self.fonts.get(&font) else { return };
        let base = f.size * 0.8 * scale;
        let glyphs: Vec<(fnv_font::Glyph, Option<usize>)> = text.chars().map(|c| Self::shape(self.cjk.as_ref(), f, *tex, c)).collect();
        let width: f32 = glyphs.iter().map(|g| g.0.advance()).sum::<f32>() * scale;
        let mut pen = match align {
            Align::Left => x,
            Align::Center => x - width * 0.5,
            Align::Right => x - width,
        };
        for (g, tex) in glyphs {
            if g.drawn() {
                let gx = pen + g.before * scale;
                let gy = y + base - g.ascent * scale;
                self.quad(tex, gx, gy, gx + g.width * scale, gy + g.height * scale, g.uv, color);
            }
            pen += g.advance() * scale;
        }
    }

    /// A line whose key hints are drawn as the pad's buttons: each picture as tall as a
    /// little more than a capital (its own width for that height), centred on the capitals,
    /// in the text's colour.
    fn text_with_buttons(&mut self, font: u32, x: f32, y: f32, scale: f32, color: [f32; 4], align: Align, text: &str) {
        let Some((f, _)) = self.fonts.get(&font) else { return };
        let (size, base) = (f.size, f.size * 0.8 * scale);
        let side = button_side(size, scale) * self.button_size;
        let width = self.measure(font, scale, text);
        let mut pen = match align {
            Align::Left => x,
            Align::Center => x - width * 0.5,
            Align::Right => x - width,
        };
        let runs: Vec<(Option<String>, Option<usize>)> = self
            .runs(text)
            .into_iter()
            .map(|r| match r {
                Run::Words(t) => (Some(t.to_string()), None),
                Run::Button(b) => (None, Some(b)),
            })
            .collect();
        let middle = y + base - size * scale * 0.33;
        for (words, button) in runs {
            if let Some(t) = words {
                let w = self.measure(font, scale, &t);
                let saved = std::mem::take(&mut self.buttons);
                self.text(font, pen, y, scale, color, Align::Left, &t);
                self.buttons = saved;
                pen += w;
            } else if let Some(b) = button {
                let w = side * self.wide(b);
                self.quad(Some(b), pen, middle - side * 0.5, pen + w, middle + side * 0.5, [0.0, 0.0, 1.0, 1.0], color);
                pen += w + BUTTON_GAP * scale;
            }
        }
    }

    /// Draws what was queued this frame over everything, and clears the queue.
    pub fn draw(&mut self, r: &mut Renderer) {
        self.draw_to(r, 960.0, 544.0, false);
    }

    /// Draws the queue laid out for a `width` × `height` screen over the whole viewport;
    /// `flip`: top row first (a render target's texture read with top-down coordinates).
    pub fn draw_to(&mut self, r: &mut Renderer, width: f32, height: f32, flip: bool) {
        let fx = if flip { None } else { self.screen_fx.take() };
        if self.batches.is_empty() && fx.is_none() {
            return;
        }
        let gl = &r.gl;
        unsafe {
            gl.use_program(Some(self.program));
            gl.uniform_1_i32(self.tex_loc.as_ref(), 0);
            gl.uniform_3_f32(self.half_loc.as_ref(), width * 0.5, height * 0.5, if flip { -1.0 } else { 1.0 });
            gl.disable(glow::DEPTH_TEST);
            gl.depth_mask(false);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            // Its attributes on (the world's frame turns them on; a screen drawn before any,
            // the loading screen and the main menu, drew nothing: black, 2026-11-28).
            gl.enable_vertex_attrib_array(0);
            gl.disable_vertex_attrib_array(1);
            gl.enable_vertex_attrib_array(2);
            gl.enable_vertex_attrib_array(3);
            if let Some(fx) = fx {
                self.draw_screen_fx(r, fx);
            }
            let gl = &r.gl;
            for b in &self.batches {
                let bytes: &[u8] = std::slice::from_raw_parts(b.verts.as_ptr() as *const u8, b.verts.len() * 4);
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STREAM_DRAW);
                gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, 24, 0);
                gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, 24, 12);
                gl.vertex_attrib_pointer_f32(3, 4, glow::UNSIGNED_BYTE, true, 24, 20);
                if let Some((src, dst)) = b.blend {
                    gl.blend_func(src, dst);
                } else if b.additive {
                    gl.blend_func(glow::SRC_ALPHA, glow::ONE);
                } else {
                    gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
                }
                let tex = b.texture.map_or(r.textures.white(), |i| r.textures.get(i));
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                gl.draw_arrays(glow::TRIANGLES, 0, (b.verts.len() / 6) as i32);
                r.stats.draws += 1;
            }
            gl.enable(glow::DEPTH_TEST);
            gl.depth_mask(true);
            gl.disable(glow::BLEND);
        }
        self.batches.clear();
        r.release_program();
    }
}

/// A pad button's height in a line of `size` at `scale` (the picture cut to the button and
/// its `)`, nvv-loading): a little taller than a capital.
fn button_side(size: f32, scale: f32) -> f32 {
    size * scale * BUTTON_HEIGHT
}

/// A button's height against the font's size, and the room after it (at scale 1).
const BUTTON_HEIGHT: f32 = 0.95;
const BUTTON_GAP: f32 = 2.0;

/// The pad's buttons for the hints, from `dir` (`<name>.rgba`: width and height as
/// little-endian u32s, then the RGBA texels), and each one's width against its height; none
/// when a picture is missing.
fn load_buttons(r: &mut Renderer, dir: &Path) -> (Vec<(&'static str, usize)>, HashMap<usize, f32>) {
    let none = || (Vec::new(), HashMap::new());
    let mut by_name: HashMap<&str, usize> = HashMap::new();
    let mut wide = HashMap::new();
    for (_, name) in BUTTON_HINTS {
        if by_name.contains_key(name) {
            continue;
        }
        let Ok(bytes) = std::fs::read(dir.join(format!("{name}.rgba"))) else { return none() };
        let size = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        let (Some(w), Some(h)) = (size(0), size(4)) else { return none() };
        let Some(texels) = bytes.get(8..8 + (w * h * 4) as usize) else { return none() };
        let gl = &r.gl;
        let Some(t) = r.textures.load_rgba(gl, &format!("button_{name}"), w, h, texels) else { return none() };
        by_name.insert(name, t);
        wide.insert(t, w as f32 / h.max(1) as f32);
    }
    (BUTTON_HINTS.iter().map(|(hint, name)| (*hint, by_name[name])).collect(), wide)
}

#[cfg(test)]
mod button_tests {
    use super::*;

    fn all() -> Vec<(&'static str, usize)> {
        BUTTON_HINTS.iter().enumerate().map(|(i, (h, _))| (*h, i)).collect()
    }

    #[test]
    fn hints_become_buttons() {
        let b = all();
        let at = |h: &str| BUTTON_HINTS.iter().position(|(x, _)| *x == h).unwrap();
        let r = runs(&b, "X) Save   O) Back");
        assert_eq!(r, vec![Run::Button(at("X)")), Run::Words(" Save   "), Run::Button(at("O)")), Run::Words(" Back")]);
        let r = runs(&b, "X) Choose / place  []) Discard card  TRIANGLE) Throw");
        assert!(matches!(r[0], Run::Button(n) if n == at("X)")));
        assert!(r.contains(&Run::Button(at("[])"))) && r.contains(&Run::Button(at("TRIANGLE)"))));
        assert_eq!(runs(&b, "(X) SELECT    (O) BACK"), vec![Run::Button(at("X)")), Run::Words(" SELECT    "), Run::Button(at("O)")), Run::Words(" BACK")]);
        assert_eq!(runs(&b, "Take All X)"), vec![Run::Words("Take All "), Run::Button(at("X)"))]);
        // The d-pad, both bumpers, the rear pad, a stick, SELECT, the Pip-Boy's /\).
        assert_eq!(runs(&b, "LEFT/RIGHT) Bet")[0], Run::Button(at("LEFT/RIGHT)")));
        assert_eq!(runs(&b, "UP/DOWN) Choose")[0], Run::Button(at("UP/DOWN)")));
        assert_eq!(runs(&b, "D-PAD) Move")[0], Run::Button(at("D-PAD)")));
        assert_eq!(runs(&b, "PAD) Point  L/R) Bet")[2], Run::Button(at("L/R)")));
        assert_eq!(runs(&b, "Touch TOUCH) on the back")[1], Run::Button(at("TOUCH)")));
        assert_eq!(runs(&b, "Mod SELECT)")[1], Run::Button(at("SELECT)")));
        assert_eq!(runs(&b, "Drop /\\)")[1], Run::Button(at("/\\)")));
        // In brackets: the casino's and the name sheet's.
        assert_eq!(
            runs(&b, "Take your chips off ([]) or spin (TRIANGLE) first"),
            vec![Run::Words("Take your chips off "), Run::Button(at("[])")), Run::Words(" or spin "), Run::Button(at("TRIANGLE)")), Run::Words(" first")]
        );
        assert_eq!(runs(&b, "(R) The Vita's keyboard")[0], Run::Button(at("R)")));
        assert_eq!(runs(&b, "(L/R) PAGE")[0], Run::Button(at("L/R)")));
    }

    #[test]
    fn words_that_only_look_like_hints_stay() {
        let b = all();
        for t in ["(raise the ante to play)", "MAX) points", "[X] Guns", "DEX)", "Fallout: New Vegas", "(pays 35 to 1)", "Weapon (10mm)", "GO)", "SPAD) x"] {
            assert!(runs(&b, t).iter().all(|r| matches!(r, Run::Words(_))), "{t}");
        }
    }
}
