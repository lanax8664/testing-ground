//! Vita HUD renderer for the baked VFN1 fonts and VUI1 texture table.
//!
//! The file owns its GLES2/vitaGL declarations so its parsers can be tested on
//! a PC without linking a graphics library. Asset parsing happens in `load`;
//! `begin`, `quad`, `text`, and `flush` reuse preallocated CPU/GPU buffers.
use std::ffi::CString;
use std::fmt::Write as FmtWrite;
use std::fs;
use std::os::raw::{c_char, c_float, c_int, c_uint, c_void};
use std::path::Path;
use std::ptr;

pub const MAX_HUD_QUADS: usize = 4096;
const VFN_HEADER_SIZE: usize = 28;
const VFN_GLYPH_SIZE: usize = 40;
const VFN_GLYPH_COUNT: usize = 256;
const VUI_HEADER_SIZE: usize = 44;
const VUI_TILE_SIZE: usize = 72;
const VUI_TEXTURE_SIZE: usize = 24;

const GL_TEXTURE_2D: c_uint = 0x0DE1;
const GL_TEXTURE0: c_uint = 0x84C0;
const GL_TEXTURE_WRAP_S: c_uint = 0x2802;
const GL_TEXTURE_WRAP_T: c_uint = 0x2803;
const GL_TEXTURE_MIN_FILTER: c_uint = 0x2801;
const GL_TEXTURE_MAG_FILTER: c_uint = 0x2800;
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
const GL_NEAREST: c_int = 0x2600;
const GL_LINEAR: c_int = 0x2601; // c-344: fonts/pictures are shrunk to 960x544 → bilinear keeps strokes (nearest dropped rows: "chewed up" text)
const GL_CLAMP_TO_EDGE: c_int = 0x812F;

extern "C" {
    fn glEnable(cap: c_uint);
    fn glDisable(cap: c_uint);
    fn glBlendFunc(sfactor: c_uint, dfactor: c_uint);
    fn glDepthMask(flag: u8);
    fn glActiveTexture(texture: c_uint);
    fn glGenTextures(n: c_int, textures: *mut c_uint);
    fn glDeleteTextures(n: c_int, textures: *const c_uint);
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
    fn glBufferSubData(target: c_uint, offset: isize, size: isize, data: *const c_void);
    fn glCreateShader(type_: c_uint) -> c_uint;
    fn glShaderSource(
        shader: c_uint,
        count: c_int,
        string: *const *const c_char,
        length: *const c_int,
    );
    fn glCompileShader(shader: c_uint);
    fn glGetShaderiv(shader: c_uint, pname: c_uint, params: *mut c_int);
    fn glDeleteShader(shader: c_uint);
    fn glCreateProgram() -> c_uint;
    fn glAttachShader(program: c_uint, shader: c_uint);
    fn glLinkProgram(program: c_uint);
    fn glGetProgramiv(program: c_uint, pname: c_uint, params: *mut c_int);
    fn glDeleteProgram(program: c_uint);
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

/// One HUD image quad. `texture` indexes the VUI1 texture table.
pub struct HudQuad {
    pub texture: u32,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub alpha: f32,
    pub rgb: [u8; 3],
}

/// A HUD string. `x` and `y` are the top-left origin of the font line box.
pub struct HudText<'a> {
    pub font: u8,
    pub x: f32,
    pub y: f32,
    pub text: &'a str,
    pub alpha: f32,
    pub rgb: [u8; 3],
    /// Menu-trait values: 1 = left, 2 = center, 4 = right.
    pub justify: u8,
    /// c-269: screen pixels per font unit. Menu text is laid out in the 960-high
    /// interface space, so menus pass VIRTUAL_TO_SCREEN (as their boxes); 1.0 = raw.
    pub scale: f32,
}

#[derive(Clone, Copy, Debug, Default)]
struct Glyph {
    atlas_index: i32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    width: f32,
    height: f32,
    leading_edge: f32,
    spacing: f32,
    top_edge: f32,
}

struct AtlasPixels {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

struct FontAsset {
    font_height: f32,
    line_spacing: f32,
    baseline: f32,
    max_drop: f32,
    atlases: Vec<AtlasPixels>,
    glyphs: [Glyph; VFN_GLYPH_COUNT],
}

#[derive(Clone, Copy)]
struct GpuAtlas {
    texture: c_uint,
    width: u32,
    height: u32,
}

struct Font {
    font_height: f32,
    line_spacing: f32,
    baseline: f32,
    max_drop: f32,
    atlases: Vec<GpuAtlas>,
    glyphs: [Glyph; VFN_GLYPH_COUNT],
}

struct UiTexturePixels {
    width: u32,
    height: u32,
    source_path: String,
    rgba: Vec<u8>,
}

#[derive(Clone, Copy)]
struct GpuTexture {
    texture: c_uint,
    width: u32,
    height: u32,
    dynamic: bool,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct HudVert {
    x: f32,
    y: f32,
    u: f32,
    v: f32,
    rgba: [u8; 4],
}

#[derive(Clone, Copy)]
struct DrawRun {
    texture: c_uint,
    first_quad: usize,
    quad_count: usize,
}
const MAX_HUD_DEBUG_ITEMS: usize = 512;
const HUD_DEBUG_TEXT_BYTES: usize = 96;
#[derive(Clone, Copy)]
struct HudDebugItem {
    kind: u8,
    texture: u32,
    font: u8,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    alpha: f32,
    text: [u8; HUD_DEBUG_TEXT_BYTES],
    text_len: u8,
}
impl HudDebugItem {
    const EMPTY: Self = Self {
        kind: 0, texture: 0, font: 0, x: 0.0, y: 0.0, w: 0.0, h: 0.0,
        alpha: 0.0, text: [0; HUD_DEBUG_TEXT_BYTES], text_len: 0,
    };
}

/// Parsed assets plus one GL program and fixed-capacity draw buffers.
pub struct Hud {
    program: c_uint,
    u_screen: c_int,
    u_tex: c_int,
    a_pos: c_int,
    a_uv: c_int,
    a_col: c_int,
    vbo: c_uint,
    ibo: c_uint,
    textures: Vec<GpuTexture>,
    texture_names: Vec<String>,
    fonts: [Option<Font>; 9],
    vertices: Vec<HudVert>,
    runs: Vec<DrawRun>,
    debug_draws: Vec<HudDebugItem>,
    debug_draws_omitted: usize,
}

struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn take(&mut self, len: usize, what: &str) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| format!("{what}: offset overflow"))?;
        if end > self.bytes.len() {
            return Err(format!("{what}: truncated at byte {}", self.pos));
        }
        let out = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(out)
    }

    fn u32(&mut self, what: &str) -> Result<u32, String> {
        let b = self.take(4, what)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i32(&mut self, what: &str) -> Result<i32, String> {
        let b = self.take(4, what)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn f32(&mut self, what: &str) -> Result<f32, String> {
        let b = self.take(4, what)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
}

fn checked_range(
    total: usize,
    offset: u32,
    len: u32,
    what: &str,
) -> Result<std::ops::Range<usize>, String> {
    let start = usize::try_from(offset).map_err(|_| format!("{what}: offset too large"))?;
    let size = usize::try_from(len).map_err(|_| format!("{what}: size too large"))?;
    let end = start
        .checked_add(size)
        .ok_or_else(|| format!("{what}: range overflow"))?;
    if end > total {
        return Err(format!("{what}: range {start}..{end} exceeds {total} bytes"));
    }
    Ok(start..end)
}

fn checked_rgba_len(width: u32, height: u32, what: &str) -> Result<usize, String> {
    if width == 0 || height == 0 {
        return Err(format!("{what}: zero-sized texture"));
    }
    let pixels = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)))
        .ok_or_else(|| format!("{what}: pixel count overflow"))?;
    pixels
        .checked_mul(4)
        .ok_or_else(|| format!("{what}: RGBA byte count overflow"))
}

fn valid_metric(value: f32, what: &str) -> Result<f32, String> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(format!("{what}: non-finite metric"))
    }
}

/// Parse a complete VFN1 file (28-byte header, atlases, and all 256 glyphs).
fn parse_vfn1(bytes: &[u8]) -> Result<FontAsset, String> {
    if bytes.len() < VFN_HEADER_SIZE {
        return Err("VFN1: header is truncated".to_string());
    }
    let mut r = Reader::new(bytes);
    if r.take(4, "VFN1 magic")? != b"VFN1" {
        return Err("VFN1: bad magic".to_string());
    }
    let version = r.u32("VFN1 version")?;
    if version != 1 {
        return Err(format!("VFN1: unsupported version {version}"));
    }
    let atlas_count = r.u32("VFN1 atlas count")? as usize;
    if atlas_count > 8 {
        return Err(format!("VFN1: atlas count {atlas_count} exceeds engine limit 8"));
    }
    let font_height = valid_metric(r.f32("VFN1 font height")?, "VFN1 font height")?;
    let line_spacing = valid_metric(r.f32("VFN1 line spacing")?, "VFN1 line spacing")?;
    let baseline = valid_metric(r.f32("VFN1 baseline")?, "VFN1 baseline")?;
    let max_drop = valid_metric(r.f32("VFN1 max drop")?, "VFN1 max drop")?;

    let mut atlases = Vec::with_capacity(atlas_count);
    for i in 0..atlas_count {
        let width = r.u32(&format!("VFN1 atlas {i} width"))?;
        let height = r.u32(&format!("VFN1 atlas {i} height"))?;
        let len = checked_rgba_len(width, height, &format!("VFN1 atlas {i}"))?;
        let rgba = r.take(len, &format!("VFN1 atlas {i} pixels"))?.to_vec();
        atlases.push(AtlasPixels { width, height, rgba });
    }

    let mut glyphs = [Glyph::default(); VFN_GLYPH_COUNT];
    for (index, glyph) in glyphs.iter_mut().enumerate() {
        let at = r.pos;
        let atlas_index = r.i32(&format!("VFN1 glyph {index} atlas index"))?;
        let x = r.u32(&format!("VFN1 glyph {index} x"))?;
        let y = r.u32(&format!("VFN1 glyph {index} y"))?;
        let w = r.u32(&format!("VFN1 glyph {index} width"))?;
        let h = r.u32(&format!("VFN1 glyph {index} height"))?;
        let width = valid_metric(r.f32(&format!("VFN1 glyph {index} metric width"))?, "VFN1 glyph width")?;
        let height = valid_metric(r.f32(&format!("VFN1 glyph {index} metric height"))?, "VFN1 glyph height")?;
        let leading_edge = valid_metric(
            r.f32(&format!("VFN1 glyph {index} leading edge"))?,
            "VFN1 glyph leading edge",
        )?;
        let spacing = valid_metric(r.f32(&format!("VFN1 glyph {index} spacing"))?, "VFN1 glyph spacing")?;
        let top_edge = valid_metric(r.f32(&format!("VFN1 glyph {index} top edge"))?, "VFN1 glyph top edge")?;
        if r.pos - at != VFN_GLYPH_SIZE {
            return Err(format!("VFN1 glyph {index}: internal record-size mismatch"));
        }

        if atlas_index < -1 {
            return Err(format!("VFN1 glyph {index}: invalid atlas index {atlas_index}"));
        }
        if atlas_index >= 0 {
            let atlas = atlases
                .get(atlas_index as usize)
                .ok_or_else(|| format!("VFN1 glyph {index}: atlas index {atlas_index} is out of range"))?;
            let right = x
                .checked_add(w)
                .ok_or_else(|| format!("VFN1 glyph {index}: pixel rect x overflow"))?;
            let bottom = y
                .checked_add(h)
                .ok_or_else(|| format!("VFN1 glyph {index}: pixel rect y overflow"))?;
            if right > atlas.width || bottom > atlas.height {
                return Err(format!("VFN1 glyph {index}: pixel rect exceeds atlas {atlas_index}"));
            }
        }
        *glyph = Glyph {
            atlas_index,
            x,
            y,
            w,
            h,
            width,
            height,
            leading_edge,
            spacing,
            top_edge,
        };
    }

    if r.pos != bytes.len() {
        return Err(format!("VFN1: {} trailing bytes after glyph table", bytes.len() - r.pos));
    }
    Ok(FontAsset {
        font_height,
        line_spacing,
        baseline,
        max_drop,
        atlases,
        glyphs,
    })
}

/// Parse the VUI1 texture table and copy its RGBA8 pixel payloads.
/// Tile records are not consumed, but their declared range is bounds-checked.
fn parse_vui1_textures(bytes: &[u8]) -> Result<Vec<UiTexturePixels>, String> {
    if bytes.len() < VUI_HEADER_SIZE {
        return Err("VUI1: header is truncated".to_string());
    }
    if &bytes[0..4] != b"VUI1" {
        return Err("VUI1: bad magic".to_string());
    }
    let u16_at = |offset: usize| -> u16 {
        u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
    };
    let u32_at = |offset: usize| -> u32 {
        u32::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ])
    };
    let version = u16_at(4);
    let header_size = u16_at(6);
    if version != 1 {
        return Err(format!("VUI1: unsupported version {version}"));
    }
    if header_size as usize != VUI_HEADER_SIZE {
        return Err(format!("VUI1: unexpected header size {header_size}"));
    }

    let _screen_w = u32_at(8);
    let _screen_h = u32_at(12);
    let tile_count = u32_at(16);
    let texture_count = u32_at(20);
    let tile_table_offset = u32_at(24);
    let texture_table_offset = u32_at(28);
    let strings_offset = u32_at(32);
    let pixel_data_offset = u32_at(36);
    let total_len = u32_at(40) as usize;
    if total_len != bytes.len() {
        return Err(format!("VUI1: total_len {total_len} does not match file length {}", bytes.len()));
    }
    if strings_offset as usize > total_len || pixel_data_offset as usize > total_len {
        return Err("VUI1: strings or pixel-data offset is outside the file".to_string());
    }

    if tile_count != 0 {
        let tile_bytes = tile_count
            .checked_mul(VUI_TILE_SIZE as u32)
            .ok_or_else(|| "VUI1: tile table size overflow".to_string())?;
        let range = checked_range(total_len, tile_table_offset, tile_bytes, "VUI1 tile table")?;
        if range.start < VUI_HEADER_SIZE {
            return Err("VUI1: tile table overlaps header".to_string());
        }
    }

    let texture_bytes = texture_count
        .checked_mul(VUI_TEXTURE_SIZE as u32)
        .ok_or_else(|| "VUI1: texture table size overflow".to_string())?;
    let texture_range = checked_range(
        total_len,
        texture_table_offset,
        texture_bytes,
        "VUI1 texture table",
    )?;
    if texture_count != 0 && texture_range.start < VUI_HEADER_SIZE {
        return Err("VUI1: texture table overlaps header".to_string());
    }

    let mut textures = Vec::with_capacity(texture_count as usize);
    for i in 0..texture_count as usize {
        let row = texture_range.start + i * VUI_TEXTURE_SIZE;
        let width = u32_at(row);
        let height = u32_at(row + 4);
        let pixel_offset = u32_at(row + 8);
        let pixel_len = u32_at(row + 12);
        let path_offset = u32_at(row + 16);
        let path_len = u32_at(row + 20);
        let expected_len = checked_rgba_len(width, height, &format!("VUI1 texture {i}"))?;
        if usize::try_from(pixel_len).ok() != Some(expected_len) {
            return Err(format!("VUI1 texture {i}: pixel_len {pixel_len} does not equal {expected_len}"));
        }
        if pixel_offset < pixel_data_offset {
            return Err(format!("VUI1 texture {i}: pixel payload precedes pixel_data_offset"));
        }
        let pixel_range = checked_range(total_len, pixel_offset, pixel_len, &format!("VUI1 texture {i} pixels"))?;
        let source_path = if path_len != 0 {
            if path_offset < strings_offset {
                return Err(format!("VUI1 texture {i}: path precedes strings_offset"));
            }
            let path_range = checked_range(total_len, path_offset, path_len, &format!("VUI1 texture {i} path"))?;
            std::str::from_utf8(&bytes[path_range])
                .map_err(|_| format!("VUI1 texture {i}: path is not UTF-8"))?
                .trim_end_matches('\0')
                .to_owned()
        } else {
            String::new()
        };
        textures.push(UiTexturePixels {
            width,
            height,
            source_path,
            rgba: bytes[pixel_range].to_vec(),
        });
    }
    Ok(textures)
}

fn alpha_byte(alpha: f32) -> u8 {
    if alpha.is_finite() {
        alpha.clamp(0.0, 255.0) as u8
    } else {
        0
    }
}
fn normalize_texture_path(path: &str) -> String {
    ::ui::texture_key(path).unwrap_or_default()
}

fn text_byte(ch: char) -> u8 {
    // The original renderer indexes its 256-entry FontLetter table by a byte.
    // UTF-8 characters outside the single-byte range are rendered as '?'.
    if (ch as u32) <= 0xff {
        ch as u8
    } else {
        b'?'
    }
}

/// c-269: engine text-tile sizes for menu evaluation (ui::text_layout).
impl ::ui::text_layout::TextMeasure for Hud {
    fn advance(&self, font: u8, code: u8) -> Option<f32> {
        let font = self.fonts.get(usize::from(font).checked_sub(1)?)?.as_ref()?;
        Some(letter_advance_for_measurement(font.glyphs[usize::from(code)]) * ::ui::text_layout::UI_TEXT_DPI)
    }
    fn tallest_glyph(&self, font: u8) -> Option<f32> {
        let font = self.fonts.get(usize::from(font).checked_sub(1)?)?.as_ref()?;
        Some(font.glyphs.iter().map(|glyph| glyph.height).fold(0.0f32, f32::max) * ::ui::text_layout::UI_TEXT_DPI)
    }
    fn base_line(&self, font: u8) -> Option<f32> {
        Some(self.fonts.get(usize::from(font).checked_sub(1)?)?.as_ref()?.baseline * ::ui::text_layout::UI_TEXT_DPI)
    }
}

fn letter_advance_for_measurement(glyph: Glyph) -> f32 {
    // Font::PrepText calls _ftol2(width + spacing) for each character.
    ((glyph.width as f64 + glyph.spacing as f64).trunc() as i32) as f32
}

fn line_width(font: &Font, line: &str) -> f32 {
    let mut width = 0.0f32;
    for ch in line.chars() {
        if ch == '\t' {
            // Font::MakeString advances tabs to the next 75-unit stop.
            let rem = width.rem_euclid(75.0);
            width += if rem == 0.0 { 75.0 } else { 75.0 - rem };
        } else {
            width += letter_advance_for_measurement(font.glyphs[text_byte(ch) as usize]);
        }
    }
    width
}

fn emit_quad(
    vertices: &mut Vec<HudVert>,
    runs: &mut Vec<DrawRun>,
    texture: c_uint,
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
    if vertices.len() / 4 >= MAX_HUD_QUADS {
        return;
    }
    let quad_index = vertices.len() / 4;
    let same_texture = runs
        .last()
        .map(|last| last.texture == texture)
        .unwrap_or(false);
    if same_texture {
        if let Some(last) = runs.last_mut() {
            last.quad_count += 1;
        }
    } else if runs.len() < MAX_HUD_QUADS {
        runs.push(DrawRun {
            texture,
            first_quad: quad_index,
            quad_count: 1,
        });
    }
    vertices.push(HudVert { x, y, u: u0, v: v0, rgba });
    vertices.push(HudVert { x: x + w, y, u: u1, v: v0, rgba });
    vertices.push(HudVert { x: x + w, y: y + h, u: u1, v: v1, rgba });
    vertices.push(HudVert { x, y: y + h, u: u0, v: v1, rgba });
}
fn rotate_quad_vertices(vertices: &mut [HudVert], center_x: f32, center_y: f32, angle: f32) {
    if !angle.is_finite() {
        return;
    }
    let (sin, cos) = angle.sin_cos();
    for vertex in vertices {
        let x = vertex.x - center_x;
        let y = vertex.y - center_y;
        vertex.x = center_x + x * cos - y * sin;
        vertex.y = center_y + x * sin + y * cos;
    }
}
unsafe fn compile_shader(kind: c_uint, source: &str, label: &str) -> Result<c_uint, String> {
    let source = CString::new(source).map_err(|e| format!("HUD {label} shader source: {e}"))?;
    let shader = glCreateShader(kind);
    if shader == 0 {
        return Err(format!("HUD: glCreateShader failed for {label}"));
    }
    let source_ptr = source.as_ptr();
    glShaderSource(shader, 1, &source_ptr, ptr::null());
    glCompileShader(shader);
    let mut status = 0;
    glGetShaderiv(shader, GL_COMPILE_STATUS, &mut status);
    if status == 0 {
        glDeleteShader(shader);
        return Err(format!("HUD: {label} shader compilation failed"));
    }
    Ok(shader)
}

unsafe fn create_program() -> Result<(c_uint, c_int, c_int, c_int, c_int, c_int), String> {
    let vs = r#"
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
    "#;
    let fs = r#"
        precision mediump float;
        varying vec2 v_uv;
        varying vec4 v_col;
        uniform sampler2D u_tex;
        void main() {
            gl_FragColor = texture2D(u_tex, v_uv) * v_col;
        }
    "#;
    let vertex = compile_shader(GL_VERTEX_SHADER, vs, "vertex")?;
    let fragment = match compile_shader(GL_FRAGMENT_SHADER, fs, "fragment") {
        Ok(shader) => shader,
        Err(error) => {
            glDeleteShader(vertex);
            return Err(error);
        }
    };
    let program = glCreateProgram();
    if program == 0 {
        glDeleteShader(vertex);
        glDeleteShader(fragment);
        return Err("HUD: glCreateProgram failed".to_string());
    }
    glAttachShader(program, vertex);
    glAttachShader(program, fragment);
    glLinkProgram(program);
    glDeleteShader(vertex);
    glDeleteShader(fragment);
    let mut status = 0;
    glGetProgramiv(program, GL_LINK_STATUS, &mut status);
    if status == 0 {
        glDeleteProgram(program);
        return Err("HUD: shader program link failed".to_string());
    }

    let u_screen_name = CString::new("u_screen").unwrap();
    let u_tex_name = CString::new("u_tex").unwrap();
    let a_pos_name = CString::new("a_pos").unwrap();
    let a_uv_name = CString::new("a_uv").unwrap();
    let a_col_name = CString::new("a_col").unwrap();
    let u_screen = glGetUniformLocation(program, u_screen_name.as_ptr());
    let u_tex = glGetUniformLocation(program, u_tex_name.as_ptr());
    let a_pos = glGetAttribLocation(program, a_pos_name.as_ptr());
    let a_uv = glGetAttribLocation(program, a_uv_name.as_ptr());
    let a_col = glGetAttribLocation(program, a_col_name.as_ptr());
    if u_screen < 0 || u_tex < 0 || a_pos < 0 || a_uv < 0 || a_col < 0 {
        glDeleteProgram(program);
        return Err("HUD: required shader uniform or attribute was optimized out".to_string());
    }
    Ok((program, u_screen, u_tex, a_pos, a_uv, a_col))
}

unsafe fn upload_rgba_texture(width: u32, height: u32, rgba: &[u8]) -> Result<c_uint, String> {
    let expected = checked_rgba_len(width, height, "GL texture upload")?;
    if rgba.len() != expected {
        return Err(format!("GL texture upload: got {} bytes, expected {expected}", rgba.len()));
    }
    let width_i = c_int::try_from(width).map_err(|_| "GL texture width exceeds GLint".to_string())?;
    let height_i = c_int::try_from(height).map_err(|_| "GL texture height exceeds GLint".to_string())?;
    let mut texture = 0;
    glGenTextures(1, &mut texture);
    if texture == 0 {
        return Err("HUD: glGenTextures returned 0".to_string());
    }
    crate::count_gl_bind_texture();
    glBindTexture(GL_TEXTURE_2D, texture);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    glTexImage2D(
        GL_TEXTURE_2D,
        0,
        GL_RGBA as c_int,
        width_i,
        height_i,
        0,
        GL_RGBA,
        GL_UNSIGNED_BYTE,
        rgba.as_ptr() as *const c_void,
    );
    Ok(texture)
}

unsafe fn create_buffers() -> Result<(c_uint, c_uint), String> {
    let mut vbo = 0;
    let mut ibo = 0;
    glGenBuffers(1, &mut vbo);
    glGenBuffers(1, &mut ibo);
    if vbo == 0 || ibo == 0 {
        return Err("HUD: glGenBuffers returned 0".to_string());
    }

    let vertex_bytes = MAX_HUD_QUADS
        .checked_mul(4)
        .and_then(|n| n.checked_mul(std::mem::size_of::<HudVert>()))
        .ok_or_else(|| "HUD: vertex buffer size overflow".to_string())?;
    glBindBuffer(GL_ARRAY_BUFFER, vbo);
    glBufferData(
        GL_ARRAY_BUFFER,
        isize::try_from(vertex_bytes).map_err(|_| "HUD: vertex buffer too large".to_string())?,
        ptr::null(),
        GL_DYNAMIC_DRAW,
    );

    let mut indices = Vec::with_capacity(MAX_HUD_QUADS * 6);
    for quad in 0..MAX_HUD_QUADS as u16 {
        let base = quad * 4;
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, ibo);
    glBufferData(
        GL_ELEMENT_ARRAY_BUFFER,
        isize::try_from(indices.len() * std::mem::size_of::<u16>())
            .map_err(|_| "HUD: index buffer too large".to_string())?,
        indices.as_ptr() as *const c_void,
        GL_DYNAMIC_DRAW,
    );
    glBindBuffer(GL_ARRAY_BUFFER, 0);
    glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, 0);
    Ok((vbo, ibo))
}

impl Hud {
    /// Load the gameplay HUD's VUI1 texture bundle and nine optional VFN1 files.
    pub fn load(dir: &str) -> Result<Hud, String> {
        Self::load_with_vuis(dir, &["hud_main_menu.vui"])
    }

    /// Load multiple UI-bake VUI1 bundles into one renderer and one font table.
    pub fn load_with_vuis(dir: &str, vui_files: &[&str]) -> Result<Hud, String> {
        let root = Path::new(dir);
        if vui_files.is_empty() {
            return Err("HUD: at least one VUI1 input file is required".to_owned());
        }
        let mut ui_pixels = Vec::new();
        for vui_file in vui_files {
            let vui_path = root.join(*vui_file);
            let vui_bytes = fs::read(&vui_path)
                .map_err(|e| format!("{}: {e}", vui_path.display()))?;
            ui_pixels.extend(
                parse_vui1_textures(&vui_bytes)
                    .map_err(|e| format!("{}: {e}", vui_path.display()))?,
            );
        }
        let mut assets: [Option<FontAsset>; 9] = std::array::from_fn(|_| None);
        for index in 1..=9 {
            let path = root.join(format!("font_{index}.vfn"));
            match fs::read(&path) {
                Ok(bytes) => {
                    let parsed = parse_vfn1(&bytes)
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    assets[index - 1] = Some(parsed);
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("{}: {error}", path.display())),
            }
        }

        // The GL context is required from this point onward; callers invoke
        // load on the same thread that will call begin/quad/text/flush.
        let (program, u_screen, u_tex, a_pos, a_uv, a_col) = unsafe { create_program()? };
        let mut textures = Vec::with_capacity(ui_pixels.len());
        let mut texture_names = Vec::with_capacity(ui_pixels.len());
        for pixels in ui_pixels {
            let texture = unsafe { upload_rgba_texture(pixels.width, pixels.height, &pixels.rgba)? };
            texture_names.push(normalize_texture_path(&pixels.source_path));
            textures.push(GpuTexture { texture, width: pixels.width, height: pixels.height, dynamic: false });
        }
        let mut fonts: [Option<Font>; 9] = std::array::from_fn(|_| None);
        for (index, asset) in assets.into_iter().enumerate() {
            let Some(asset) = asset else { continue };
            let mut atlases = Vec::with_capacity(asset.atlases.len());
            for atlas in asset.atlases {
                let texture = unsafe { upload_rgba_texture(atlas.width, atlas.height, &atlas.rgba)? };
                atlases.push(GpuAtlas {
                    texture,
                    width: atlas.width,
                    height: atlas.height,
                });
            }
            fonts[index] = Some(Font {
                font_height: asset.font_height,
                line_spacing: asset.line_spacing,
                baseline: asset.baseline,
                max_drop: asset.max_drop,
                atlases,
                glyphs: asset.glyphs,
            });
        }

        let (vbo, ibo) = unsafe { create_buffers()? };
        let vertices = Vec::with_capacity(MAX_HUD_QUADS * 4);
        let runs = Vec::with_capacity(MAX_HUD_QUADS);
        Ok(Hud {
            program,
            u_screen,
            u_tex,
            a_pos,
            a_uv,
            a_col,
            vbo,
            ibo,
            textures,
            texture_names,
            fonts,
            vertices,
            runs,
            debug_draws: Vec::with_capacity(MAX_HUD_DEBUG_ITEMS),
            debug_draws_omitted: 0,
        })
    }

    /// Start a new submission list. Existing buffer capacity is retained.
    pub fn begin(&mut self) {
        self.vertices.clear();
        self.runs.clear();
        self.debug_draws.clear();
        self.debug_draws_omitted = 0;
    }
    fn push_debug_draw(&mut self, mut item: HudDebugItem, text: &str) {
        if self.debug_draws.len() >= MAX_HUD_DEBUG_ITEMS {
            self.debug_draws_omitted = self.debug_draws_omitted.saturating_add(1);
            return;
        }
        let mut len = text.len().min(HUD_DEBUG_TEXT_BYTES);
        while !text.is_char_boundary(len) { len -= 1; }
        item.text[..len].copy_from_slice(&text.as_bytes()[..len]);
        item.text_len = len as u8;
        self.debug_draws.push(item);
    }
    pub(crate) fn write_debug_snapshot(&self, out: &mut String) {
        let _ = writeln!(
            out,
            "renderer_hud_draws count={} omitted={} capacity={}",
            self.debug_draws.len(), self.debug_draws_omitted, MAX_HUD_DEBUG_ITEMS,
        );
        for (index, item) in self.debug_draws.iter().enumerate() {
            let text = std::str::from_utf8(&item.text[..item.text_len as usize]).unwrap_or("");
            if item.kind == 0 {
                let texture = self.texture_names.get(item.texture as usize).map(String::as_str).unwrap_or("<unknown-texture>");
                let _ = writeln!(
                    out,
                    "  item={} tile_path=<renderer-quad> x={} y={} w={} h={} alpha={} texture={:?}",
                    index, item.x, item.y, item.w, item.h, item.alpha, texture,
                );
            } else {
                let _ = writeln!(
                    out,
                    "  item={} tile_path=<renderer-text> x={} y={} w={} h={} alpha={} font={} string={:?}",
                    index, item.x, item.y, item.w, item.h, item.alpha, item.font, text,
                );
            }
        }
    }
    /// Queue a full-texture quad. Invalid texture-table indices are ignored.
    pub fn quad(&mut self, q: &HudQuad) {
        let Some(texture) = self.textures.get(q.texture as usize) else {
            return;
        };
        let gpu_texture = texture.texture;
        if gpu_texture == 0 {
            return;
        }
        self.push_debug_draw(HudDebugItem {
            kind: 0, texture: q.texture, font: 0, x: q.x, y: q.y,
            w: q.w, h: q.h, alpha: q.alpha, ..HudDebugItem::EMPTY
        }, "");
        emit_quad(
            &mut self.vertices,
            &mut self.runs,
            gpu_texture,
            q.x,
            q.y,
            q.w,
            q.h,
            0.0,
            0.0,
            1.0,
            1.0,
            [q.rgb[0], q.rgb[1], q.rgb[2], alpha_byte(q.alpha)],
        );
    }
    /// Queue a full-texture quad rotated around its centre, without changing UVs.
    pub fn quad_rotated(&mut self, q: &HudQuad, angle: f32) {
        let first_vertex = self.vertices.len();
        self.quad(q);
        if self.vertices.len() != first_vertex + 4 {
            return;
        }
        rotate_quad_vertices(
            &mut self.vertices[first_vertex..first_vertex + 4],
            q.x + q.w * 0.5,
            q.y + q.h * 0.5,
            angle,
        );
    }
    /// Queue a string using the baked glyph metrics. `y` is the top of the
    /// line box; the glyph baseline is `y + VFN1.baseline`. New lines advance
    /// by VFN1.line_spacing. UTF-8 code points above U+00FF become '?'.
    pub fn text(&mut self, t: &HudText<'_>) {
        if !(1..=9).contains(&t.font) {
            return;
        }
        if self.fonts[t.font as usize - 1].is_none() {
            return;
        }
        let debug_width = self.text_width(t.font, t.text);
        let debug_height = self.line_height(t.font) * t.text.split('\n').count() as f32;
        self.push_debug_draw(HudDebugItem {
            kind: 1, texture: 0, font: t.font, x: t.x, y: t.y,
            w: debug_width, h: debug_height, alpha: t.alpha, ..HudDebugItem::EMPTY
        }, t.text);
        let Some(font) = self.fonts[t.font as usize - 1].as_ref() else {
            return;
        };
        let color = [t.rgb[0], t.rgb[1], t.rgb[2], alpha_byte(t.alpha)];
        let s = if t.scale.is_finite() && t.scale > 0.0 { t.scale } else { 1.0 };
        // c-269: engine pitch = base line + GetLinePadding (ui::text_layout).
        let line_spacing = ::ui::text_layout::line_pitch(t.font, font.baseline) * s;
        let baseline = font.baseline * s;
        let vertices = &mut self.vertices;
        let runs = &mut self.runs;

        let mut line_y = t.y;
        for line in t.text.split('\n') {
            let measured = line_width(font, line) * s;
            let measured_i = measured as i32;
            let align_offset = match t.justify {
                2 => -((measured_i / 2) as f32),
                4 => -(measured_i as f32),
                _ => 0.0,
            };
            let mut pen_x = t.x + align_offset;
            let line_baseline = line_y + baseline;
            for ch in line.chars() {
                if ch == '\t' {
                    let rem = pen_x.rem_euclid(75.0 * s);
                    pen_x += if rem == 0.0 { 75.0 * s } else { 75.0 * s - rem };
                    continue;
                }
                let glyph = font.glyphs[text_byte(ch) as usize];
                pen_x += glyph.leading_edge * s;
                if glyph.atlas_index >= 0 && glyph.w != 0 && glyph.h != 0 {
                    if let Some(atlas) = font.atlases.get(glyph.atlas_index as usize) {
                        let x1 = glyph.x.saturating_add(glyph.w);
                        let y1 = glyph.y.saturating_add(glyph.h);
                        let u0 = glyph.x as f32 / atlas.width as f32;
                        let v0 = glyph.y as f32 / atlas.height as f32;
                        let u1 = x1 as f32 / atlas.width as f32;
                        let v1 = y1 as f32 / atlas.height as f32;
                        // Font::AddChar places the top at pen.z + top_edge and
                        // the bottom one glyph height below. HUD y grows down.
                        let glyph_y = line_baseline - glyph.top_edge * s;
                        emit_quad(
                            vertices,
                            runs,
                            atlas.texture,
                            pen_x,
                            glyph_y,
                            glyph.width * s,
                            glyph.height * s,
                            u0,
                            v0,
                            u1,
                            v1,
                            color,
                        );
                    }
                }
                // Font::AddChar suppresses spacing for zero/negative widths.
                let spacing = if glyph.width > 0.0 { glyph.spacing } else { 0.0 };
                pen_x += (glyph.width as f64 + spacing as f64) as f32 * s;
                if vertices.len() / 4 >= MAX_HUD_QUADS {
                    return;
                }
            }
            line_y += line_spacing;
        }
    }

    /// Width of the widest line using Font::PrepText's per-character
    /// `_ftol2(width + spacing)` advance. Leading edge affects drawing, not
    /// this measurement, as in the original preparation routine.
    /// c-166: the font's line advance (VFN1 line spacing), 0 for a missing font.
    pub fn line_height(&self, font: u8) -> f32 {
        if !(1..=9).contains(&font) {
            return 0.0;
        }
        self.fonts[font as usize - 1].as_ref().map_or(0.0, |f| f.line_spacing)
    }

    pub fn text_width(&self, font: u8, text: &str) -> f32 {
        if !(1..=9).contains(&font) {
            return 0.0;
        }
        let Some(font) = self.fonts[font as usize - 1].as_ref() else {
            return 0.0;
        };
        text.split('\n')
            .map(|line| line_width(font, line))
            .fold(0.0f32, f32::max)
    }
    /// Find a VUI1 texture by the original source path in its texture row.
    /// The normalized name table is built once by `load`; this lookup allocates
    /// only when the menu is re-evaluated, never in the steady-state draw pass.
    pub fn texture_index(&self, source_path: &str) -> Option<u32> {
        let wanted = ::ui::texture_key(source_path)?;
        self.texture_names.iter().position(|name| name == &wanted)
            .and_then(|index| u32::try_from(index).ok())
    }
    /// Natural pixel dimensions for a VUI1 texture-table index.
    pub fn texture_size(&self, index: u32) -> Option<(f32, f32)> {
        let texture = self.textures.get(index as usize)?;
        if texture.texture == 0 {
            return None;
        }
        Some((texture.width as f32, texture.height as f32))
    }
    /// Bytes in currently uploaded RGBA UI textures, including font atlases.
    /// Reserved GL names are excluded until their first pixel upload.
    pub fn resident_texture_bytes(&self) -> usize {
        let texture_bytes = self.textures.iter()
            .filter(|texture| texture.texture != 0)
            .map(|texture| {
                (texture.width as usize)
                    .saturating_mul(texture.height as usize)
                    .saturating_mul(4)
            })
            .fold(0usize, |total, bytes| total.saturating_add(bytes));
        self.fonts.iter()
            .flatten()
            .flat_map(|font| font.atlases.iter())
            .filter(|atlas| atlas.texture != 0)
            .map(|atlas| {
                (atlas.width as usize)
                    .saturating_mul(atlas.height as usize)
                    .saturating_mul(4)
            })
            .fold(texture_bytes, |total, bytes| total.saturating_add(bytes))
    }
    /// Reserve `N` reusable GL names and append them to the HUD texture table.
    /// The returned values are table indices accepted by `quad` and `texture_size`.
    /// Call once while the HUD GL context is current, not from the frame loop.
    pub fn reserve_dynamic_textures<const N: usize>(&mut self) -> Result<[u32; N], String> {
        let gl_count = c_int::try_from(N)
            .map_err(|_| "HUD: dynamic texture count exceeds GLsizei".to_string())?;
        let count = u32::try_from(N)
            .map_err(|_| "HUD: dynamic texture count exceeds u32".to_string())?;
        let first = u32::try_from(self.textures.len())
            .map_err(|_| "HUD: texture table exceeds u32 indices".to_string())?;
        first.checked_add(count)
            .ok_or_else(|| "HUD: dynamic texture table index overflow".to_string())?;
        if N == 0 {
            return Ok([0; N]);
        }

        self.textures.reserve(N);
        self.texture_names.reserve(N);
        let mut names = [0u32; N];
        unsafe { glGenTextures(gl_count, names.as_mut_ptr()); }
        if names.iter().any(|name| *name == 0) {
            return Err("HUD: glGenTextures returned 0 for a dynamic texture".to_string());
        }

        let mut indices = [0u32; N];
        for (slot, texture) in names.into_iter().enumerate() {
            unsafe {
                crate::count_gl_bind_texture();
                glBindTexture(GL_TEXTURE_2D, texture);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            }
            let offset = u32::try_from(slot)
                .map_err(|_| "HUD: dynamic texture slot exceeds u32".to_string())?;
            let table_index = first + offset;
            self.textures.push(GpuTexture {
                texture,
                width: 0,
                height: 0,
                dynamic: true,
            });
            // Dynamic entries deliberately have no source path: they must not
            // participate in normal VUI1 filename lookup.
            self.texture_names.push("\0dynamic".to_owned());
            indices[slot] = table_index;
        }
        Ok(indices)
    }
    /// Reserve one menu-owned texture slot, reusing a released dynamic slot.
    fn reserve_menu_texture_slot(&mut self) -> Result<u32, String> {
        if let Some(index) = self.textures.iter()
            .position(|entry| entry.dynamic && entry.texture == 0)
        {
            let table_index = u32::try_from(index)
                .map_err(|_| "HUD: reusable texture index exceeds u32".to_string())?;
            let mut names = [0u32; 1];
            unsafe { glGenTextures(1, names.as_mut_ptr()); }
            let texture = names[0];
            if texture == 0 {
                return Err("HUD: glGenTextures returned 0 for a menu texture".to_string());
            }
            unsafe {
                crate::count_gl_bind_texture();
                glBindTexture(GL_TEXTURE_2D, texture);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
                glTexParameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
            }
            let entry = &mut self.textures[index];
            entry.texture = texture;
            entry.width = 0;
            entry.height = 0;
            self.texture_names[index].clear();
            self.texture_names[index].push_str("\0dynamic");
            return Ok(table_index);
        }
        Ok(self.reserve_dynamic_textures::<1>()?[0])
    }
    /// Replace the pixels in a previously reserved dynamic texture name.
    /// This never creates a GL name or changes the texture-table index.
    pub fn update_dynamic_texture(
        &mut self,
        texture_index: u32,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<(), String> {
        let expected = checked_rgba_len(width, height, "HUD dynamic texture")?;
        if rgba.len() != expected {
            return Err(format!(
                "HUD dynamic texture: got {} bytes, expected {expected}",
                rgba.len()
            ));
        }
        let width_i = c_int::try_from(width)
            .map_err(|_| "HUD dynamic texture width exceeds GLint".to_string())?;
        let height_i = c_int::try_from(height)
            .map_err(|_| "HUD dynamic texture height exceeds GLint".to_string())?;
        let index = usize::try_from(texture_index)
            .map_err(|_| "HUD dynamic texture index exceeds usize".to_string())?;
        let entry = self.textures.get_mut(index)
            .ok_or_else(|| format!("HUD dynamic texture index {texture_index} is out of range"))?;
        if !entry.dynamic || entry.texture == 0 {
            return Err(format!("HUD texture index {texture_index} was not dynamically reserved"));
        }
        unsafe {
            crate::count_gl_bind_texture();
            glBindTexture(GL_TEXTURE_2D, entry.texture);
            glTexImage2D(
                GL_TEXTURE_2D,
                0,
                GL_RGBA as c_int,
                width_i,
                height_i,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                rgba.as_ptr() as *const c_void,
            );
        }
        entry.width = width;
        entry.height = height;
        Ok(())
    }
    /// Load a menu-owned VUI1 table when its menu opens, not from the frame loop.
    /// The returned indices are the only dynamic slots this menu owns.
    pub fn load_vui1_file(&mut self, path: &Path) -> Result<Vec<u32>, String> {
        let bytes = fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let pixels = parse_vui1_textures(&bytes)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let mut lease = Vec::with_capacity(pixels.len());
        for texture in pixels {
            let Some(key) = ::ui::texture_key(&texture.source_path) else { continue };
            if self.texture_names.iter().any(|name| name == &key) {
                continue;
            }
            let index = match self.reserve_menu_texture_slot() {
                Ok(index) => index,
                Err(error) => {
                    self.release_dynamic_textures(&lease);
                    return Err(error);
                }
            };
            if let Err(error) = self.update_dynamic_texture(
                index, texture.width, texture.height, &texture.rgba,
            ) {
                self.release_dynamic_textures(&lease);
                self.release_dynamic_textures(&[index]);
                return Err(error);
            }
            self.texture_names[index as usize] = key;
            lease.push(index);
        }
        Ok(lease)
    }
    /// Delete only menu-owned GL textures; indices stay stable and slots are reusable.
    pub fn release_dynamic_textures(&mut self, indices: &[u32]) {
        for &texture_index in indices {
            let index = texture_index as usize;
            let name = match self.textures.get(index) {
                Some(entry) if entry.dynamic && entry.texture != 0 => entry.texture,
                _ => continue,
            };
            unsafe { glDeleteTextures(1, &name); }
            let entry = &mut self.textures[index];
            entry.texture = 0;
            entry.width = 0;
            entry.height = 0;
            self.texture_names[index].clear();
        }
    }
    /// Upload the queued vertices and issue one draw per contiguous texture
    /// run, preserving submission order. GL calls occur only here (and load).
    pub fn flush(&mut self, screen_w: f32, screen_h: f32) {
        if self.vertices.is_empty() || !screen_w.is_finite() || !screen_h.is_finite() || screen_w <= 0.0 || screen_h <= 0.0 {
            return;
        }
        let render = crate::render_size();
        for vertex in &mut self.vertices {
            let position = render.map_hud_point(vertex.x, vertex.y, screen_w, screen_h);
            vertex.x = position[0];
            vertex.y = position[1];
        }
        let stride = std::mem::size_of::<HudVert>() as c_int;
        let byte_len = self.vertices.len() * std::mem::size_of::<HudVert>();
        unsafe {
            glDisable(GL_DEPTH_TEST);
            glDisable(GL_CULL_FACE);
            glEnable(GL_BLEND);
            glBlendFunc(GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA);
            glDepthMask(0);
            glUseProgram(self.program);
            glUniform2f(self.u_screen, render.width as f32, render.height as f32);
            glUniform1i(self.u_tex, 0);
            glActiveTexture(GL_TEXTURE0);
            glBindBuffer(GL_ARRAY_BUFFER, self.vbo);
            glBufferSubData(
                GL_ARRAY_BUFFER,
                0,
                byte_len as isize,
                self.vertices.as_ptr() as *const c_void,
            );
            glBindBuffer(GL_ELEMENT_ARRAY_BUFFER, self.ibo);

            glEnableVertexAttribArray(self.a_pos as c_uint);
            glVertexAttribPointer(self.a_pos as c_uint, 2, GL_FLOAT, 0, stride, 0 as *const c_void);
            glEnableVertexAttribArray(self.a_uv as c_uint);
            glVertexAttribPointer(self.a_uv as c_uint, 2, GL_FLOAT, 0, stride, 8 as *const c_void);
            glEnableVertexAttribArray(self.a_col as c_uint);
            glVertexAttribPointer(self.a_col as c_uint, 4, GL_UNSIGNED_BYTE, 1, stride, 16 as *const c_void);
            for run in &self.runs {
                crate::count_gl_bind_texture();
                glBindTexture(GL_TEXTURE_2D, run.texture);
                let index_offset = (run.first_quad * 6 * std::mem::size_of::<u16>()) as *const c_void;
                crate::count_gl_draw_elements();
                glDrawElements(
                    GL_TRIANGLES,
                    (run.quad_count * 6) as c_int,
                    GL_UNSIGNED_SHORT,
                    index_offset,
                );
            }

            glDepthMask(1);
            glDisable(GL_BLEND);
            glEnable(GL_DEPTH_TEST);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotates_quad_positions_about_center_and_preserves_uvs() {
        let mut vertices = [
            HudVert { x: 0.0, y: 0.0, u: 0.0, v: 0.0, rgba: [255; 4] },
            HudVert { x: 2.0, y: 0.0, u: 1.0, v: 0.0, rgba: [255; 4] },
            HudVert { x: 2.0, y: 2.0, u: 1.0, v: 1.0, rgba: [255; 4] },
            HudVert { x: 0.0, y: 2.0, u: 0.0, v: 1.0, rgba: [255; 4] },
        ];
        let original_uvs = vertices.map(|vertex| [vertex.u, vertex.v]);
        rotate_quad_vertices(
            &mut vertices,
            1.0,
            1.0,
            std::f32::consts::FRAC_PI_2,
        );
        assert!((vertices[0].x - 2.0).abs() < 0.0001);
        assert!(vertices[0].y.abs() < 0.0001);
        assert!((vertices[1].x - 2.0).abs() < 0.0001);
        assert!((vertices[1].y - 2.0).abs() < 0.0001);
        assert_eq!(vertices.map(|vertex| [vertex.u, vertex.v]), original_uvs);
    }

    fn push_u16(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn push_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn push_i32(out: &mut Vec<u8>, value: i32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn push_f32(out: &mut Vec<u8>, value: f32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn synthetic_vfn() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"VFN1");
        push_u32(&mut out, 1);
        push_u32(&mut out, 2);
        push_f32(&mut out, 30.0);
        push_f32(&mut out, 35.0);
        push_f32(&mut out, 31.0);
        push_f32(&mut out, 2.0);

        // Atlas 0: a 2x2 RGBA texture. Atlas 1: a 1x1 texture.
        push_u32(&mut out, 2);
        push_u32(&mut out, 2);
        out.extend_from_slice(&[255; 16]);
        push_u32(&mut out, 1);
        push_u32(&mut out, 1);
        out.extend_from_slice(&[255, 255, 255, 255]);

        for index in 0..VFN_GLYPH_COUNT {
            if index == b'A' as usize {
                push_i32(&mut out, 1);
                push_u32(&mut out, 0);
                push_u32(&mut out, 0);
                push_u32(&mut out, 1);
                push_u32(&mut out, 1);
                push_f32(&mut out, 5.9);
                push_f32(&mut out, 8.0);
                push_f32(&mut out, 0.5);
                push_f32(&mut out, 1.3);
                push_f32(&mut out, 9.0);
            } else if index == b'B' as usize {
                push_i32(&mut out, 0);
                push_u32(&mut out, 1);
                push_u32(&mut out, 1);
                push_u32(&mut out, 1);
                push_u32(&mut out, 1);
                push_f32(&mut out, 3.0);
                push_f32(&mut out, 7.0);
                push_f32(&mut out, 0.0);
                push_f32(&mut out, 0.8);
                push_f32(&mut out, 8.0);
            } else {
                push_i32(&mut out, -1);
                for _ in 0..4 {
                    push_u32(&mut out, 0);
                }
                for _ in 0..5 {
                    push_f32(&mut out, 0.0);
                }
            }
        }
        out
    }

    fn synthetic_vui1() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"VUI1");
        push_u16(&mut out, 1);
        push_u16(&mut out, VUI_HEADER_SIZE as u16);
        push_u32(&mut out, 960);
        push_u32(&mut out, 544);
        push_u32(&mut out, 1); // one tile row, ignored by the HUD loader
        push_u32(&mut out, 1); // one texture
        push_u32(&mut out, VUI_HEADER_SIZE as u32);
        push_u32(&mut out, (VUI_HEADER_SIZE + VUI_TILE_SIZE) as u32);
        push_u32(&mut out, (VUI_HEADER_SIZE + VUI_TILE_SIZE + VUI_TEXTURE_SIZE) as u32);
        let pixel_offset = (VUI_HEADER_SIZE + VUI_TILE_SIZE + VUI_TEXTURE_SIZE + 13) as u32;
        push_u32(&mut out, pixel_offset);
        push_u32(&mut out, pixel_offset + 8);

        out.extend_from_slice(&[0; VUI_TILE_SIZE]);
        push_u32(&mut out, 2); // width
        push_u32(&mut out, 1); // height
        push_u32(&mut out, pixel_offset);
        push_u32(&mut out, 8);
        push_u32(&mut out, (VUI_HEADER_SIZE + VUI_TILE_SIZE + VUI_TEXTURE_SIZE) as u32);
        push_u32(&mut out, 13);
        out.extend_from_slice(b"hud\\meter.tex");
        out.extend_from_slice(&[255, 0, 0, 255, 0, 255, 0, 255]);
        out
    }

    #[test]
    fn parses_full_vfn1_header_atlases_and_256_glyphs() {
        let bytes = synthetic_vfn();
        assert_eq!(bytes.len(), VFN_HEADER_SIZE + 2 * 8 + 16 + 4 + VFN_GLYPH_COUNT * VFN_GLYPH_SIZE);
        let parsed = parse_vfn1(&bytes).unwrap();
        assert_eq!(parsed.font_height, 30.0);
        assert_eq!(parsed.line_spacing, 35.0);
        assert_eq!(parsed.baseline, 31.0);
        assert_eq!(parsed.max_drop, 2.0);
        assert_eq!(parsed.atlases.len(), 2);
        assert_eq!((parsed.atlases[0].width, parsed.atlases[0].height), (2, 2));
        assert_eq!((parsed.atlases[1].width, parsed.atlases[1].height), (1, 1));
        assert_eq!(parsed.glyphs[b'A' as usize].atlas_index, 1);
        assert_eq!(parsed.glyphs[b'A' as usize].leading_edge, 0.5);
        assert_eq!(parsed.glyphs[b'B' as usize].spacing, 0.8);
        assert_eq!(parsed.glyphs[0].atlas_index, -1);
    }

    #[test]
    fn rejects_truncated_vfn1_and_glyph_outside_atlas() {
        let mut truncated = synthetic_vfn();
        truncated.pop();
        assert!(parse_vfn1(&truncated).is_err());

        let mut bad_rect = synthetic_vfn();
        // Header + two 2x2/1x1 RGBA atlases + glyph 'A' starts here.
        let glyph_a = VFN_HEADER_SIZE + 2 * 8 + 16 + 4 + (b'A' as usize) * VFN_GLYPH_SIZE;
        // x = 1 is valid only for a zero-width rect in the 1x1 atlas;
        // set x=1 and w=1 so the rect exceeds its selected atlas.
        bad_rect[glyph_a + 4..glyph_a + 8].copy_from_slice(&1u32.to_le_bytes());
        assert!(parse_vfn1(&bad_rect).is_err());
    }

    #[test]
    fn parses_vui1_texture_table_with_tile_and_path_sections() {
        let bytes = synthetic_vui1();
        let parsed = parse_vui1_textures(&bytes).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!((parsed[0].width, parsed[0].height), (2, 1));
        assert_eq!(parsed[0].source_path, "hud\\meter.tex");
        assert_eq!(parsed[0].rgba.as_slice(), &[255, 0, 0, 255, 0, 255, 0, 255]);
    }
    #[test]
    fn texture_paths_match_case_separators_and_data_textures_prefixes() {
        assert_eq!(
            normalize_texture_path("Data/Textures/Interface/HUD/compass.dds"),
            normalize_texture_path("interface\\hud\\COMPASS.dds"),
        );
        assert_eq!(normalize_texture_path("textures\\hud\\meter.dds"), "textures\\hud\\meter.dds");
        assert_eq!(
            normalize_texture_path("Data//Textures/Interface/HUD/./compass.dds"),
            normalize_texture_path("\"textures\\\\interface\\\\hud\\\\COMPASS.dds\""),
        );
        assert_eq!(normalize_texture_path("data\\textures\\interface\\hud\\..\\hud\\meter.dds"), "textures\\interface\\hud\\meter.dds");
        assert_eq!(normalize_texture_path("solid.dds"), "textures\\interface\\shared\\solid.dds");
        assert_eq!(
            normalize_texture_path("Interface\\Shared\\Background\\pipboy.dds"),
            "textures\\interface\\shared\\background\\pipboy.dds",
        );
    }
    #[test]
    fn rejects_bad_vui1_pixel_length_and_out_of_bounds_pixels() {
        let mut bad_len = synthetic_vui1();
        let row = VUI_HEADER_SIZE + VUI_TILE_SIZE;
        bad_len[row + 12..row + 16].copy_from_slice(&7u32.to_le_bytes());
        assert!(parse_vui1_textures(&bad_len).is_err());

        let mut bad_offset = synthetic_vui1();
        bad_offset[row + 8..row + 12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_vui1_textures(&bad_offset).is_err());
    }

    #[test]
    fn text_width_uses_per_glyph_truncated_width_plus_spacing_and_widest_line() {
        let asset = parse_vfn1(&synthetic_vfn()).unwrap();
        let atlases = asset
            .atlases
            .iter()
            .map(|a| GpuAtlas {
                texture: 1,
                width: a.width,
                height: a.height,
            })
            .collect();
        let font = Font {
            font_height: asset.font_height,
            line_spacing: asset.line_spacing,
            baseline: asset.baseline,
            max_drop: asset.max_drop,
            atlases,
            glyphs: asset.glyphs,
        };
        let mut fonts: [Option<Font>; 9] = std::array::from_fn(|_| None);
        fonts[0] = Some(font);
        let hud = Hud {
            program: 0,
            u_screen: -1,
            u_tex: -1,
            a_pos: -1,
            a_uv: -1,
            a_col: -1,
            vbo: 0,
            ibo: 0,
            textures: vec![
                GpuTexture { texture: 1, width: 2, height: 3, dynamic: false },
                GpuTexture { texture: 2, width: 4, height: 1, dynamic: true },
                GpuTexture { texture: 0, width: 99, height: 99, dynamic: true },
            ],
            texture_names: Vec::new(),
            fonts,
            vertices: Vec::with_capacity(MAX_HUD_QUADS * 4),
            runs: Vec::with_capacity(MAX_HUD_QUADS),
        };
        // A: trunc(5.9 + 1.3) = 7; B: trunc(3.0 + 0.8) = 3.
        // The final line is narrower, so the widest line is 10.
        assert_eq!(hud.text_width(1, "AB\nA"), 10.0);
        assert_eq!(hud.text_width(0, "AB"), 0.0);
        assert_eq!(hud.text_width(2, "AB"), 0.0);
        assert_eq!(hud.resident_texture_bytes(), 60); // 24 + 16 + (16 + 4) font-atlas bytes
    }
}
// c-164: real-data probe hooks (PC harness only; not called on the Vita)
#[doc(hidden)]
pub fn test_parse_vfn1(bytes: &[u8]) -> Result<String, String> {
    let f = parse_vfn1(bytes)?;
    Ok(format!("glyphs ok, {} atlas(es)", f.atlases.len()))
}
#[doc(hidden)]
pub fn test_parse_vui(bytes: &[u8]) -> Result<usize, String> { parse_vui1_textures(bytes).map(|t| t.len()) }

/// c-307: the font metrics alone (no GL atlases), so menus can be built and measured on a worker
/// thread while the main menu runs (the three gameplay menus took ~30 s on the main thread).
#[derive(Clone)]
pub(crate) struct FontMetrics { fonts: Vec<Option<(f32, [Glyph; VFN_GLYPH_COUNT])>> }

impl Hud {
    pub(crate) fn font_metrics(&self) -> FontMetrics {
        FontMetrics { fonts: self.fonts.iter().map(|font| font.as_ref().map(|font| (font.baseline, font.glyphs))).collect() }
    }
}

impl ::ui::text_layout::TextMeasure for FontMetrics {
    fn advance(&self, font: u8, code: u8) -> Option<f32> {
        let (_, glyphs) = self.fonts.get(usize::from(font).checked_sub(1)?)?.as_ref()?;
        Some(letter_advance_for_measurement(glyphs[usize::from(code)]) * ::ui::text_layout::UI_TEXT_DPI)
    }
    fn tallest_glyph(&self, font: u8) -> Option<f32> {
        let (_, glyphs) = self.fonts.get(usize::from(font).checked_sub(1)?)?.as_ref()?;
        Some(glyphs.iter().map(|glyph| glyph.height).fold(0.0f32, f32::max) * ::ui::text_layout::UI_TEXT_DPI)
    }
    fn base_line(&self, font: u8) -> Option<f32> {
        Some(self.fonts.get(usize::from(font).checked_sub(1)?)?.as_ref()?.0 * ::ui::text_layout::UI_TEXT_DPI)
    }
}
