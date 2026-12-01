//! Fixed-capacity UI overlay for vita-house: procedural 8x16 glyph atlas generated in code,
//! single textured-quad batch (<= 4 draw calls total), no per-frame heap allocation.

use std::ffi::CString;
use std::os::raw::{c_char, c_float, c_int, c_uint, c_void};
use std::ptr;

pub const ATLAS_W: usize = 128; // 16 cols * 8 px
pub const ATLAS_H: usize = 128; // 8 rows * 16 px (ASCII 32..127; c-077: was 64 → out-of-bounds panic on device)
pub const GLYPH_W: f32 = 8.0;
pub const GLYPH_H: f32 = 16.0;
pub const MAX_UI_QUADS: usize = 512;

const GL_TEXTURE_2D: c_uint = 0x0DE1;
const GL_TEXTURE_WRAP_S: c_uint = 0x2802;
const GL_TEXTURE_WRAP_T: c_uint = 0x2803;
const GL_RGBA: c_uint = 0x1908;
const GL_UNSIGNED_BYTE: c_uint = 0x1401;
const GL_UNSIGNED_SHORT: c_uint = 0x1403;
const GL_FLOAT: c_uint = 0x1406;
const GL_ARRAY_BUFFER: c_uint = 0x8892;
const GL_ELEMENT_ARRAY_BUFFER: c_uint = 0x8893;
const GL_DYNAMIC_DRAW: c_uint = 0x88E8;
const GL_TRIANGLES: c_uint = 0x0004;
const GL_BLEND: c_uint = 0x0BE2;
const GL_DEPTH_TEST: c_uint = 0x0B71;
const GL_CULL_FACE: c_uint = 0x0B44;
const GL_SRC_ALPHA: c_uint = 0x0302;
const GL_ONE_MINUS_SRC_ALPHA: c_uint = 0x0303;
const GL_FRAGMENT_SHADER: c_uint = 0x8B30;
const GL_VERTEX_SHADER: c_uint = 0x8B31;
const GL_COMPILE_STATUS: c_uint = 0x8B81;
const GL_LINK_STATUS: c_uint = 0x8B82;
const GL_TEXTURE_MIN_FILTER: c_uint = 0x2801;
const GL_TEXTURE_MAG_FILTER: c_uint = 0x2800;
const GL_NEAREST: c_int = 0x2600;
const GL_CLAMP_TO_EDGE: c_int = 0x812F;

extern "C" {
    fn glEnable(cap: c_uint);
    fn glDisable(cap: c_uint);
    fn glBlendFunc(sfactor: c_uint, dfactor: c_uint);
    fn glDepthMask(flag: u8);
    fn glGenTextures(n: c_int, textures: *mut c_uint);
    fn glBindTexture(target: c_uint, texture: c_uint);
    fn glTexParameteri(target: c_uint, pname: c_uint, param: c_int);
    fn glTexImage2D(
        target: c_uint,
        level: c_int,
        internalformat: c_int,
        width: c_int,
        height: c_int,
        border: c_int,
        format: c_uint,
        type_: c_uint,
        data: *const c_void,
    );
    fn glGenBuffers(n: c_int, buffers: *mut c_uint);
    fn glBindBuffer(target: c_uint, buffer: c_uint);
    fn glBufferData(target: c_uint, size: isize, data: *const c_void, usage: c_uint);
    fn glCreateShader(type_: c_uint) -> c_uint;
    fn glShaderSource(shader: c_uint, count: c_int, string: *const *const c_char, length: *const c_int);
    fn glCompileShader(shader: c_uint);
    fn glGetShaderiv(shader: c_uint, pname: c_uint, params: *mut c_int);
    fn glCreateProgram() -> c_uint;
    fn glAttachShader(program: c_uint, shader: c_uint);
    fn glLinkProgram(program: c_uint);
    fn glGetProgramiv(program: c_uint, pname: c_uint, params: *mut c_int);
    fn glUseProgram(program: c_uint);
    fn glGetUniformLocation(program: c_uint, name: *const c_char) -> c_int;
    fn glUniform2f(location: c_int, v0: c_float, v1: c_float);
    fn glUniform1i(location: c_int, v0: c_int);
    fn glGetAttribLocation(program: c_uint, name: *const c_char) -> c_int;
    fn glEnableVertexAttribArray(index: c_uint);
    fn glVertexAttribPointer(
        index: c_uint,
        size: c_int,
        type_: c_uint,
        normalized: u8,
        stride: c_int,
        pointer: *const c_void,
    );
    fn glDrawElements(mode: c_uint, count: c_int, type_: c_uint, indices: *const c_void);
}

#[repr(C)]
#[derive(Clone, Copy)]
struct UiVert {
    x: f32,
    y: f32,
    u: f32,
    v: f32,
    rgba: [u8; 4],
}

/// c-077: our own 5×7 glyphs (rows top→bottom, bits 4..0 = left→right) for ASCII 32..=96 and 123..=126;
/// lowercase draws as uppercase. Drawn 1× wide, 2× tall into the 8×16 cell (x 1..6, y 1..15).
const GLYPHS_32_96: [[u8; 7]; 65] = [
    [0x00,0x00,0x00,0x00,0x00,0x00,0x00], [0x04,0x04,0x04,0x04,0x04,0x00,0x04], [0x0A,0x0A,0x00,0x00,0x00,0x00,0x00], [0x0A,0x1F,0x0A,0x0A,0x1F,0x0A,0x00],
    [0x04,0x0F,0x14,0x0E,0x05,0x1E,0x04], [0x18,0x19,0x02,0x04,0x08,0x13,0x03], [0x08,0x14,0x14,0x08,0x15,0x12,0x0D], [0x04,0x04,0x00,0x00,0x00,0x00,0x00],
    [0x02,0x04,0x08,0x08,0x08,0x04,0x02], [0x08,0x04,0x02,0x02,0x02,0x04,0x08], [0x00,0x04,0x15,0x0E,0x15,0x04,0x00], [0x00,0x04,0x04,0x1F,0x04,0x04,0x00],
    [0x00,0x00,0x00,0x00,0x04,0x04,0x08], [0x00,0x00,0x00,0x1F,0x00,0x00,0x00], [0x00,0x00,0x00,0x00,0x00,0x00,0x04], [0x01,0x01,0x02,0x04,0x08,0x10,0x10],
    [0x0E,0x11,0x13,0x15,0x19,0x11,0x0E], [0x04,0x0C,0x04,0x04,0x04,0x04,0x0E], [0x0E,0x11,0x01,0x02,0x04,0x08,0x1F], [0x1F,0x02,0x04,0x02,0x01,0x11,0x0E],
    [0x02,0x06,0x0A,0x12,0x1F,0x02,0x02], [0x1F,0x10,0x1E,0x01,0x01,0x11,0x0E], [0x06,0x08,0x10,0x1E,0x11,0x11,0x0E], [0x1F,0x01,0x02,0x04,0x08,0x08,0x08],
    [0x0E,0x11,0x11,0x0E,0x11,0x11,0x0E], [0x0E,0x11,0x11,0x0F,0x01,0x02,0x0C], [0x00,0x04,0x00,0x00,0x00,0x04,0x00], [0x00,0x04,0x00,0x00,0x04,0x04,0x08],
    [0x02,0x04,0x08,0x10,0x08,0x04,0x02], [0x00,0x00,0x1F,0x00,0x1F,0x00,0x00], [0x08,0x04,0x02,0x01,0x02,0x04,0x08], [0x0E,0x11,0x01,0x02,0x04,0x00,0x04],
    [0x0E,0x11,0x17,0x15,0x17,0x10,0x0E], [0x0E,0x11,0x11,0x1F,0x11,0x11,0x11], [0x1E,0x11,0x11,0x1E,0x11,0x11,0x1E], [0x0E,0x11,0x10,0x10,0x10,0x11,0x0E],
    [0x1E,0x11,0x11,0x11,0x11,0x11,0x1E], [0x1F,0x10,0x10,0x1E,0x10,0x10,0x1F], [0x1F,0x10,0x10,0x1E,0x10,0x10,0x10], [0x0E,0x11,0x10,0x17,0x11,0x11,0x0F],
    [0x11,0x11,0x11,0x1F,0x11,0x11,0x11], [0x0E,0x04,0x04,0x04,0x04,0x04,0x0E], [0x07,0x02,0x02,0x02,0x02,0x12,0x0C], [0x11,0x12,0x14,0x18,0x14,0x12,0x11],
    [0x10,0x10,0x10,0x10,0x10,0x10,0x1F], [0x11,0x1B,0x15,0x15,0x11,0x11,0x11], [0x11,0x19,0x15,0x13,0x11,0x11,0x11], [0x0E,0x11,0x11,0x11,0x11,0x11,0x0E],
    [0x1E,0x11,0x11,0x1E,0x10,0x10,0x10], [0x0E,0x11,0x11,0x11,0x15,0x12,0x0D], [0x1E,0x11,0x11,0x1E,0x14,0x12,0x11], [0x0F,0x10,0x10,0x0E,0x01,0x01,0x1E],
    [0x1F,0x04,0x04,0x04,0x04,0x04,0x04], [0x11,0x11,0x11,0x11,0x11,0x11,0x0E], [0x11,0x11,0x11,0x11,0x11,0x0A,0x04], [0x11,0x11,0x11,0x15,0x15,0x15,0x0A],
    [0x11,0x11,0x0A,0x04,0x0A,0x11,0x11], [0x11,0x11,0x0A,0x04,0x04,0x04,0x04], [0x1F,0x01,0x02,0x04,0x08,0x10,0x1F], [0x0E,0x08,0x08,0x08,0x08,0x08,0x0E],
    [0x10,0x10,0x08,0x04,0x02,0x01,0x01], [0x0E,0x02,0x02,0x02,0x02,0x02,0x0E], [0x04,0x0A,0x11,0x00,0x00,0x00,0x00], [0x00,0x00,0x00,0x00,0x00,0x00,0x1F],
    [0x08,0x04,0x00,0x00,0x00,0x00,0x00],
];
const GLYPHS_123_126: [[u8; 7]; 4] = [
    [0x02,0x04,0x04,0x08,0x04,0x04,0x02], [0x04,0x04,0x04,0x04,0x04,0x04,0x04], [0x08,0x04,0x04,0x02,0x04,0x04,0x08], [0x00,0x00,0x08,0x15,0x02,0x00,0x00],
];

fn glyph(ch: u8) -> [u8; 7] {
    match ch {
        32..=96 => GLYPHS_32_96[(ch - 32) as usize],
        97..=122 => GLYPHS_32_96[(ch - 64) as usize], // lowercase → uppercase
        123..=126 => GLYPHS_123_126[(ch - 123) as usize],
        _ => GLYPHS_32_96[31], // '?'
    }
}

/// 16 × 8 slots of 8×16 px (ASCII 32..=127); slot 95 (ASCII 127) is a solid white block for UI rectangles.
pub fn build_font_atlas_rgba() -> Vec<u8> {
    let mut px = vec![0u8; ATLAS_W * ATLAS_H * 4];
    let mut set = |x: usize, y: usize| { let i = (y * ATLAS_W + x) * 4; px[i..i + 4].copy_from_slice(&[255, 255, 255, 255]); };
    for y in 0..16 { for x in 0..8 { set(15 * 8 + x, 5 * 16 + y); } }
    for ch in 32u8..=126u8 {
        let slot = (ch - 32) as usize;
        let (gx0, gy0) = ((slot % 16) * 8, (slot / 16) * 16);
        let g = glyph(ch);
        for (row, bits) in g.iter().enumerate() {
            for col in 0..5 {
                if bits & (0x10 >> col) != 0 {
                    set(gx0 + 1 + col, gy0 + 1 + row * 2);
                    set(gx0 + 1 + col, gy0 + 2 + row * 2);
                }
            }
        }
    }
    px
}

pub struct UiBatch {
    prog: c_uint,
    u_screen: c_int,
    u_tex: c_int,
    a_pos: c_int,
    a_uv: c_int,
    a_col: c_int,
    tex: c_uint,
    vbo: c_uint,
    ibo: c_uint,
    verts: Vec<UiVert>,
    quad_count: usize,
}

impl UiBatch {
    pub fn new() -> Self {
        let vs = CString::new(
            r#"
            attribute vec2 a_pos;
            attribute vec2 a_uv;
            attribute vec4 a_col;
            uniform vec2 u_screen;
            varying vec2 v_uv;
            varying vec4 v_col;
            void main() {
                float nx = (a_pos.x / u_screen.x) * 2.0 - 1.0;
                float ny = 1.0 - (a_pos.y / u_screen.y) * 2.0;
                gl_Position = vec4(nx, ny, 0.0, 1.0);
                v_uv = a_uv;
                v_col = a_col;
            }
            "#,
        )
        .unwrap();
        let fs = CString::new(
            r#"
            precision mediump float;
            varying vec2 v_uv;
            varying vec4 v_col;
            uniform sampler2D u_tex;
            void main() {
                gl_FragColor = texture2D(u_tex, v_uv) * v_col;
            }
            "#,
        )
        .unwrap();

        let (prog, u_screen, u_tex, a_pos, a_uv, a_col) = unsafe {
            let p = glCreateProgram();
            let v = glCreateShader(GL_VERTEX_SHADER);
            let f = glCreateShader(GL_FRAGMENT_SHADER);
            let vp = vs.as_ptr();
            let fp = fs.as_ptr();
            glShaderSource(v, 1, &vp, ptr::null());
            glCompileShader(v);
            let mut st = 0;
            glGetShaderiv(v, GL_COMPILE_STATUS, &mut st);
            glShaderSource(f, 1, &fp, ptr::null());
            glCompileShader(f);
            glGetShaderiv(f, GL_COMPILE_STATUS, &mut st);
            glAttachShader(p, v);
            glAttachShader(p, f);
            glLinkProgram(p);
            glGetProgramiv(p, GL_LINK_STATUS, &mut st);
            let us = glGetUniformLocation(p, CString::new("u_screen").unwrap().as_ptr());
            let ut = glGetUniformLocation(p, CString::new("u_tex").unwrap().as_ptr());
            let ap = glGetAttribLocation(p, CString::new("a_pos").unwrap().as_ptr());
            let au = glGetAttribLocation(p, CString::new("a_uv").unwrap().as_ptr());
            let ac = glGetAttribLocation(p, CString::new("a_col").unwrap().as_ptr());
            (p, us, ut, ap, au, ac)
        };

        let atlas = build_font_atlas_rgba();
        let (tex, vbo, ibo) = unsafe {
            let mut t = 0u32;
            glGenTextures(1, &mut t);
            crate::count_gl_bind_texture();
            glBindTexture(GL_TEXTURE_2D, t);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
            glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            glTexImage2D(
                GL_TEXTURE_2D,
                0,
                GL_RGBA as c_int,
                ATLAS_W as c_int,
                ATLAS_H as c_int,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                atlas.as_ptr() as *const c_void,
            );

            let mut vb = 0u32;
            let mut ib = 0u32;
            glGenBuffers(1, &mut vb);
            glGenBuffers(1, &mut ib);

            let mut idx_data = Vec::with_capacity(MAX_UI_QUADS * 6);
            for q in 0..MAX_UI_QUADS as u16 {
                let base = q * 4;
                idx_data.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
            glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, ib);
            glBufferData(
                GL_ELEMENT_ARRAY_BUFFER,
                (idx_data.len() * 2) as isize,
                idx_data.as_ptr() as *const c_void,
                GL_DYNAMIC_DRAW,
            );
            glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, 0);
            (t, vb, ib)
        };

        let mut verts = Vec::new();
        verts.reserve_exact(MAX_UI_QUADS * 4);

        Self {
            prog,
            u_screen,
            u_tex,
            a_pos,
            a_uv,
            a_col,
            tex,
            vbo,
            ibo,
            verts,
            quad_count: 0,
        }
    }

    pub fn begin(&mut self) {
        self.verts.clear();
        self.quad_count = 0;
    }

    pub fn push_rect(&mut self, x: f32, y: f32, w: f32, h: f32, rgba: [u8; 4]) {
        if self.quad_count >= MAX_UI_QUADS {
            return;
        }
        let u0 = (15.0 * 8.0 + 2.0) / ATLAS_W as f32;
        let v0 = (5.0 * 16.0 + 2.0) / ATLAS_H as f32;
        let u1 = (15.0 * 8.0 + 6.0) / ATLAS_W as f32;
        let v1 = (5.0 * 16.0 + 6.0) / ATLAS_H as f32;
        self.push_quad_uv(x, y, w, h, u0, v0, u1, v1, rgba);
    }

    pub fn push_text(&mut self, x: f32, y: f32, scale: f32, text: &str, rgba: [u8; 4]) {
        let mut cx = x;
        let mut cy = y; // c-077: newline + wrap at 920 px (was: newline reset x only, no wrap)
        let gw = GLYPH_W * scale;
        let gh = GLYPH_H * scale;
        for b in text.bytes() {
            if self.quad_count >= MAX_UI_QUADS {
                break;
            }
            if b == b'\n' {
                cx = x; cy += gh + 2.0;
                continue;
            }
            if cx + gw > 920.0 { cx = x; cy += gh + 2.0; }
            let c = if (32..=126).contains(&b) { b } else { b'?' };
            let slot = (c - 32) as usize;
            let col = slot % 16;
            let row = slot / 16;
            let u0 = (col as f32 * 8.0) / ATLAS_W as f32;
            let v0 = (row as f32 * 16.0) / ATLAS_H as f32;
            let u1 = ((col + 1) as f32 * 8.0) / ATLAS_W as f32;
            let v1 = ((row + 1) as f32 * 16.0) / ATLAS_H as f32;
            self.push_quad_uv(cx, cy, gw, gh, u0, v0, u1, v1, rgba);
            cx += gw;
        }
    }

    fn push_quad_uv(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        u0: f32,
        v0: f32,
        u1: f32,
        v1: f32,
        rgba: [u8; 4],
    ) {
        self.verts.push(UiVert { x, y, u: u0, v: v0, rgba });
        self.verts.push(UiVert { x: x + w, y, u: u1, v: v0, rgba });
        self.verts.push(UiVert { x: x + w, y: y + h, u: u1, v: v1, rgba });
        self.verts.push(UiVert { x, y: y + h, u: u0, v: v1, rgba });
        self.quad_count += 1;
    }

    /// Flushes all queued UI quads in a single draw call (1 draw call per frame).
    pub fn flush(&mut self, screen_w: f32, screen_h: f32) {
        if self.quad_count == 0 {
            return;
        }
        let render = crate::render_size();
        for vertex in &mut self.verts {
            let position = render.map_hud_point(vertex.x, vertex.y, screen_w, screen_h);
            vertex.x = position[0];
            vertex.y = position[1];
        }
        let stride = std::mem::size_of::<UiVert>() as c_int;
        let byte_len = self.verts.len() * std::mem::size_of::<UiVert>();
        unsafe {
            glDisable(GL_DEPTH_TEST);
            glDisable(GL_CULL_FACE);
            glEnable(GL_BLEND);
            glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);
            glDepthMask(0);
            glUseProgram(self.prog);
            glUniform2f(self.u_screen, render.width as f32, render.height as f32);
            glUniform1i(self.u_tex, 0);

            crate::count_gl_bind_texture();
            glBindTexture(GL_TEXTURE_2D, self.tex);
            glBindBuffer(GL_ARRAY_BUFFER, self.vbo);
            glBufferData(
                GL_ARRAY_BUFFER,
                byte_len as isize,
                self.verts.as_ptr() as *const c_void,
                GL_DYNAMIC_DRAW,
            );
            glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, self.ibo);

            if self.a_pos >= 0 {
                glEnableVertexAttribArray(self.a_pos as c_uint);
                glVertexAttribPointer(self.a_pos as c_uint, 2, GL_FLOAT, 0, stride, 0 as *const c_void);
            }
            if self.a_uv >= 0 {
                glEnableVertexAttribArray(self.a_uv as c_uint);
                glVertexAttribPointer(self.a_uv as c_uint, 2, GL_FLOAT, 0, stride, 8 as *const c_void);
            }
            if self.a_col >= 0 {
                glEnableVertexAttribArray(self.a_col as c_uint);
                glVertexAttribPointer(self.a_col as c_uint, 4, GL_UNSIGNED_BYTE, 1, stride, 16 as *const c_void);
            }
            crate::count_gl_draw_elements();
            glDrawElements(
                GL_TRIANGLES,
                (self.quad_count * 6) as c_int,
                GL_UNSIGNED_SHORT,
                0 as *const c_void,
            );

            glDepthMask(1);
            glDisable(GL_BLEND);
            glEnable(GL_DEPTH_TEST);
        }
    }
}

