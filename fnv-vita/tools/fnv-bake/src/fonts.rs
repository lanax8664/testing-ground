//! Bake Fallout: New Vegas font files into the Vita VFN1 format.
//!
//! Source layout follows `Font::Load` in nv-rs, translated from
//! FalloutNV.exe 1.4.0.525. The VFN1 container written here is:
//!   header: "VFN1", u32 version, u32 atlas count, f32 font height,
//!           f32 line spacing, f32 baseline, f32 max drop
//!   atlas:  u32 width, u32 height, width*height RGBA8 bytes
//!   glyph:  i32 atlas index, u32 x/y/width/height, then five f32 metrics
//!           (width, height, leading edge, spacing, top edge)
//!
//! TEX channel order is an explicit assumption until checked against a
//! rendered real-game glyph. UVs are converted to a covering pixel rectangle
//! with floor(min) and ceil(max), clamped to the atlas dimensions.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::bake::ArchiveSet;

const FONT_HEADER_SIZE: usize = 0x128;
const FONT_LETTER_SIZE: usize = 0x38;
const FONT_LETTER_COUNT: usize = 256;
const FONT_TEXTURE_NAME_OFFSET: usize = 0x0c;
const FONT_TEXTURE_NAME_STRIDE: usize = 0x24;
const FONT_MAX_TEXTURES: usize = 8;
const FONT_FILE_SIZE: usize = FONT_HEADER_SIZE + FONT_LETTER_SIZE * FONT_LETTER_COUNT;
const TEX_HEADER_SIZE: usize = 8;

// UNVERIFIED: nv-rs identifies the engine's static format as four-channel,
// 4-byte pixels, but does not publish its channel masks. This is the expected
// RGBA byte order and is intentionally isolated here for the device check.
const TEX_CHANNEL_ORDER: [usize; 4] = [0, 1, 2, 3];

const FONT_FILES: [&str; 9] = [
    "glow_monofonto_large.fnt",
    "monofonto_large.fnt",
    "glow_monofonto_medium.fnt",
    "monofonto_verylarge02_dialogs2.fnt",
    "fixedsys_comp_uniform_width.fnt",
    "glow_monofonto_vl_dialogs.fnt",
    "baked-in_monofonto_large.fnt",
    "glow_futura_caps_large.fnt",
    "nvfont_test.fnt",
];

#[derive(Clone, Copy, Debug, Default)]
struct Rect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

#[derive(Clone, Debug)]
struct Glyph {
    texture_index: i32,
    uv: [f32; 8],
    width: f32,
    height: f32,
    leading_edge: f32,
    spacing: f32,
    top_edge: f32,
    rect: Rect,
}

#[derive(Clone, Debug)]
struct Font {
    baseline: f32,
    font_height: f32,
    max_drop: f32,
    line_spacing: f32,
    glyphs: Vec<Glyph>,
}

#[derive(Clone, Debug)]
struct Atlas {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn u32_at(bytes: &[u8], offset: usize, what: &str) -> Result<u32, String> {
    let end = offset
        .checked_add(4)
        .ok_or_else(|| format!("{what}: offset overflow"))?;
    let raw = bytes
        .get(offset..end)
        .ok_or_else(|| format!("{what}: truncated at 0x{offset:x}"))?;
    Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
}

fn i32_at(bytes: &[u8], offset: usize, what: &str) -> Result<i32, String> {
    Ok(u32_at(bytes, offset, what)? as i32)
}

fn f32_at(bytes: &[u8], offset: usize, what: &str) -> Result<f32, String> {
    Ok(f32::from_bits(u32_at(bytes, offset, what)?))
}

fn put_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_i32(out: &mut Vec<u8>, value: i32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn put_f32(out: &mut Vec<u8>, value: f32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn c_string(bytes: &[u8], offset: usize, limit: usize, what: &str) -> Result<String, String> {
    if offset >= limit || limit > bytes.len() {
        return Err(format!("{what}: invalid string bounds"));
    }
    let field = &bytes[offset..limit];
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    if end == 0 {
        return Err(format!("{what}: empty texture name"));
    }
    let name = std::str::from_utf8(&field[..end])
        .map_err(|_| format!("{what}: texture name is not UTF-8/ASCII"))?;
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return Err(format!("{what}: unexpected path component in texture name {name:?}"));
    }
    Ok(name.to_owned())
}

fn parse_font(bytes: &[u8], font_number: u32) -> Result<(Font, Vec<String>), String> {
    if bytes.len() < FONT_FILE_SIZE {
        return Err(format!(
            ".fnt is {} bytes; need at least {FONT_FILE_SIZE} (0x{FONT_FILE_SIZE:x})",
            bytes.len()
        ));
    }

    let baseline = f32_at(bytes, 0, "font baseline")?;
    if !baseline.is_finite() {
        return Err("font baseline is not finite".to_owned());
    }
    let texture_count = i32_at(bytes, 4, "texture count")?;
    if !(0..=FONT_MAX_TEXTURES as i32).contains(&texture_count) {
        return Err(format!(
            "font declares {texture_count} textures; original loader supports 0..={FONT_MAX_TEXTURES}"
        ));
    }

    let mut texture_names = Vec::with_capacity(texture_count as usize);
    for index in 0..texture_count as usize {
        let start = FONT_TEXTURE_NAME_OFFSET + index * FONT_TEXTURE_NAME_STRIDE;
        // c-160: the engine formats "TEXTURES\\FONTS\\%s.TEX" from the slot address, so a
        // name longer than its 0x24 slot runs on to its NUL (vanilla font 4: "..._lod_a").
        // Bounded by the header end (0x128).
        let limit = FONT_HEADER_SIZE;
        let name = c_string(bytes, start, limit, &format!("texture name {index}"))?;
        texture_names.push(name);
    }

    let mut glyphs = Vec::with_capacity(FONT_LETTER_COUNT);
    for index in 0..FONT_LETTER_COUNT {
        let base = FONT_HEADER_SIZE + index * FONT_LETTER_SIZE;
        let texture_index = i32_at(bytes, base, "glyph texture index")?;
        let uv_offsets = [0x04, 0x08, 0x14, 0x18, 0x0c, 0x10, 0x1c, 0x20];
        let mut uv = [0.0f32; 8];
        for (i, offset) in uv_offsets.iter().enumerate() {
            uv[i] = f32_at(bytes, base + offset, "glyph UV")?;
        }
        let glyph = Glyph {
            texture_index,
            uv,
            width: f32_at(bytes, base + 0x24, "glyph width")?,
            height: f32_at(bytes, base + 0x28, "glyph height")?,
            leading_edge: f32_at(bytes, base + 0x2c, "glyph leading edge")?,
            spacing: f32_at(bytes, base + 0x30, "glyph spacing")?,
            top_edge: f32_at(bytes, base + 0x34, "glyph top edge")?,
            rect: Rect::default(),
        };
        if glyph.texture_index >= 0
            && (!glyph.width.is_finite()
                || !glyph.height.is_finite()
                || !glyph.leading_edge.is_finite()
                || !glyph.spacing.is_finite()
                || !glyph.top_edge.is_finite()
                || glyph.uv.iter().any(|v| !v.is_finite()))
        {
            return Err(format!("glyph {index} has non-finite UV or metrics"));
        }
        glyphs.push(glyph);
    }

    // Reproduce Font::Load's maxima over all 256 letter records. The two
    // arithmetic stages intentionally round through f32 like the x87 FLD/FSTP
    // operations documented by nv-rs.
    let mut font_height = 0.0f32;
    let mut tallest = 0.0f32;
    let mut max_drop = 0.0f32;
    for glyph in &glyphs {
        let reach0 = (baseline as f64 - glyph.top_edge as f64) as f32;
        let reach = (reach0 as f64 + glyph.height as f64) as f32;
        if !((reach as f64) < (font_height as f64)) {
            font_height = reach;
        }
        if !((glyph.height as f64) < (tallest as f64)) {
            tallest = glyph.height;
        }
        let candidate = (glyph.top_edge as f64 - glyph.height as f64) as f32;
        if !((candidate as f64) > (max_drop as f64)) {
            max_drop = candidate;
        }
    }

    // Font::Load's space-glyph normalization.
    let space_width = glyphs[0x20].width;
    glyphs[0x20].width = glyphs[0x20].spacing;
    glyphs[0x20].spacing = space_width;
    glyphs[0x20].height = tallest;
    let normalized_top = (max_drop as f64 + tallest as f64) as f32;
    glyphs[0x20].top_edge = normalized_top;

    // The original copies the space metrics into glyph 0xA0.
    glyphs[0xa0].width = glyphs[0x20].width;
    glyphs[0xa0].spacing = glyphs[0x20].spacing;
    glyphs[0xa0].height = glyphs[0x20].height;
    glyphs[0xa0].top_edge = glyphs[0x20].top_edge;

    // These are the exact source/destination metric offsets copied by the
    // translated loader: 0x1c6c..0x1c7c -> 0x1d14..0x1d24. With the 0x128
    // letter-array base these offsets address records 0x7c and 0x7f.
    glyphs[0x7f].width = glyphs[0x7c].width;
    glyphs[0x7f].height = glyphs[0x7c].height;
    glyphs[0x7f].leading_edge = glyphs[0x7c].leading_edge;
    glyphs[0x7f].spacing = glyphs[0x7c].spacing;
    glyphs[0x7f].top_edge = glyphs[0x7c].top_edge;

    // Font::Load clears glyph zero's UVs, width and spacing, then gives it
    // the tallest-glyph height and normalized top edge.
    glyphs[0].uv = [0.0; 8];
    glyphs[0].width = 0.0;
    glyphs[0].height = tallest;
    glyphs[0].spacing = 0.0;
    glyphs[0].top_edge = normalized_top;

    let padding = match font_number {
        2 | 6 => 4.0,
        3 => 6.0,
        7 => 2.0,
        _ => 0.0,
    };
    let line_spacing = (font_height as f64 + padding as f64) as f32;

    Ok((
        Font {
            baseline,
            font_height,
            max_drop,
            line_spacing,
            glyphs,
        },
        texture_names,
    ))
}

fn parse_tex(bytes: &[u8], what: &str) -> Result<Atlas, String> {
    if bytes.len() < TEX_HEADER_SIZE {
        return Err(format!("{what}: truncated TEX header"));
    }
    let width = u32_at(bytes, 0, "TEX width")?;
    let height = u32_at(bytes, 4, "TEX height")?;
    if width == 0 || height == 0 {
        return Err(format!("{what}: zero-sized texture {width}x{height}"));
    }
    let pixel_bytes = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| format!("{what}: texture dimensions overflow"))?;
    let expected = TEX_HEADER_SIZE
        .checked_add(pixel_bytes)
        .ok_or_else(|| format!("{what}: texture size overflow"))?;
    if bytes.len() < expected {
        return Err(format!(
            "{what}: {} bytes, expected at least {expected} for {width}x{height} RGBA32",
            bytes.len()
        ));
    }

    let mut rgba = Vec::with_capacity(pixel_bytes);
    for source in bytes[TEX_HEADER_SIZE..expected].chunks_exact(4) {
        rgba.push(source[TEX_CHANNEL_ORDER[0]]);
        rgba.push(source[TEX_CHANNEL_ORDER[1]]);
        rgba.push(source[TEX_CHANNEL_ORDER[2]]);
        rgba.push(source[TEX_CHANNEL_ORDER[3]]);
    }
    Ok(Atlas {
        width,
        height,
        rgba,
    })
}

fn uv_to_pixel(value: f32, extent: u32, round_up: bool) -> u32 {
    let scaled = value.clamp(0.0, 1.0) * extent as f32;
    let pixel = if round_up { scaled.ceil() } else { scaled.floor() };
    (pixel as u32).min(extent)
}

fn glyph_rect(uv: [f32; 8], atlas: &Atlas) -> Rect {
    let u_min = uv[0].min(uv[2]).min(uv[4]).min(uv[6]);
    let u_max = uv[0].max(uv[2]).max(uv[4]).max(uv[6]);
    let v_min = uv[1].min(uv[3]).min(uv[5]).min(uv[7]);
    let v_max = uv[1].max(uv[3]).max(uv[5]).max(uv[7]);
    let x0 = uv_to_pixel(u_min, atlas.width, false);
    let x1 = uv_to_pixel(u_max, atlas.width, true);
    let y0 = uv_to_pixel(v_min, atlas.height, false);
    let y1 = uv_to_pixel(v_max, atlas.height, true);
    Rect {
        x: x0,
        y: y0,
        width: x1.saturating_sub(x0),
        height: y1.saturating_sub(y0),
    }
}

fn assign_glyph_rects(font: &mut Font, atlases: &[Atlas]) -> Result<(), String> {
    for (index, glyph) in font.glyphs.iter_mut().enumerate() {
        if glyph.texture_index < 0 {
            glyph.rect = Rect::default();
            continue;
        }
        let atlas = atlases
            .get(glyph.texture_index as usize)
            .ok_or_else(|| {
                format!(
                    "glyph {index} references texture {}, but the font has {} textures",
                    glyph.texture_index,
                    atlases.len()
                )
            })?;
        glyph.rect = glyph_rect(glyph.uv, atlas);
    }
    Ok(())
}

fn encode_vfn(font: &Font, atlases: &[Atlas]) -> Result<Vec<u8>, String> {
    if atlases.len() > FONT_MAX_TEXTURES {
        return Err(format!("VFN1 supports at most {FONT_MAX_TEXTURES} atlases"));
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"VFN1");
    put_u32(&mut out, 1);
    put_u32(&mut out, atlases.len() as u32);
    put_f32(&mut out, font.font_height);
    put_f32(&mut out, font.line_spacing);
    put_f32(&mut out, font.baseline);
    put_f32(&mut out, font.max_drop);

    for atlas in atlases {
        let expected = (atlas.width as usize)
            .checked_mul(atlas.height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| "atlas pixel size overflow while writing VFN1".to_owned())?;
        if atlas.rgba.len() != expected {
            return Err("atlas RGBA buffer size does not match its dimensions".to_owned());
        }
        put_u32(&mut out, atlas.width);
        put_u32(&mut out, atlas.height);
        out.extend_from_slice(&atlas.rgba);
    }

    for glyph in &font.glyphs {
        put_i32(&mut out, glyph.texture_index);
        put_u32(&mut out, glyph.rect.x);
        put_u32(&mut out, glyph.rect.y);
        put_u32(&mut out, glyph.rect.width);
        put_u32(&mut out, glyph.rect.height);
        put_f32(&mut out, glyph.width);
        put_f32(&mut out, glyph.height);
        put_f32(&mut out, glyph.leading_edge);
        put_f32(&mut out, glyph.spacing);
        put_f32(&mut out, glyph.top_edge);
    }
    Ok(out)
}

fn texture_archive_path(name: &str) -> String {
    format!("textures\\fonts\\{}.tex", name.to_ascii_lowercase())
}

fn bake_one(
    arch: &ArchiveSet,
    output_dir: &Path,
    font_number: u32,
    file_name: &str,
) -> Result<String, String> {
    let fnt_path = format!("textures\\fonts\\{file_name}");
    let (fnt_bytes, _) = arch
        .read(&fnt_path)
        .ok_or_else(|| format!("missing {fnt_path}"))?;
    let (mut font, texture_names) = parse_font(&fnt_bytes, font_number)?;

    let mut atlases = Vec::with_capacity(texture_names.len());
    for (index, name) in texture_names.iter().enumerate() {
        let path = texture_archive_path(name);
        let (tex_bytes, _) = arch
            .read(&path)
            .ok_or_else(|| format!("missing font texture {path} (atlas {index})"))?;
        atlases.push(parse_tex(&tex_bytes, &path)?);
    }
    assign_glyph_rects(&mut font, &atlases)?;

    let bytes = encode_vfn(&font, &atlases)?;
    let output_path = output_dir.join(format!("font_{font_number}.vfn"));
    let mut file = fs::File::create(&output_path)
        .map_err(|e| format!("create {}: {e}", output_path.display()))?;
    file.write_all(&bytes)
        .map_err(|e| format!("write {}: {e}", output_path.display()))?;

    let glyph_count = font
        .glyphs
        .iter()
        .filter(|g| g.texture_index >= 0 && g.rect.width > 0 && g.rect.height > 0)
        .count();
    let atlas_sizes = atlases
        .iter()
        .map(|a| format!("{}x{}", a.width, a.height))
        .collect::<Vec<_>>()
        .join(",");
    Ok(format!(
        "font {font_number}: {file_name}: {glyph_count}/256 glyphs, {} atlas(es) [{atlas_sizes}], height {:.2}, line {:.2} -> {}",
        atlases.len(),
        font.font_height,
        font.line_spacing,
        output_path.display()
    ))
}

/// Bake all nine Fallout_default.ini font slots into `out/ui`.
pub fn run(data: &PathBuf, out: &PathBuf) -> Result<String, String> {
    let arch = ArchiveSet::open(
        data,
        &[
            "Fallout - Textures2.bsa",
            "Fallout - Textures.bsa",
            "Update.bsa",
        ],
    )?;
    let output_dir = out.join("ui");
    fs::create_dir_all(&output_dir)
        .map_err(|e| format!("create {}: {e}", output_dir.display()))?;

    let mut report = Vec::with_capacity(FONT_FILES.len());
    for (index, file_name) in FONT_FILES.iter().enumerate() {
        let font_number = index as u32 + 1;
        match bake_one(&arch, &output_dir, font_number, file_name) {
            Ok(line) => report.push(line),
            Err(error) => report.push(format!("font {font_number}: FAILED: {error}")),
        }
    }
    Ok(report.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_u32(bytes: &mut [u8], offset: usize, value: u32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn write_f32(bytes: &mut [u8], offset: usize, value: f32) {
        write_u32(bytes, offset, value.to_bits());
    }

    fn write_name(bytes: &mut [u8], index: usize, value: &str) {
        let start = FONT_TEXTURE_NAME_OFFSET + index * FONT_TEXTURE_NAME_STRIDE;
        let limit = (start + FONT_TEXTURE_NAME_STRIDE).min(FONT_HEADER_SIZE);
        let name = value.as_bytes();
        assert!(name.len() + 1 <= limit - start);
        bytes[start..start + name.len()].copy_from_slice(name);
        bytes[start + name.len()] = 0;
    }

    fn write_glyph(
        bytes: &mut [u8],
        index: usize,
        texture_index: i32,
        uv: [f32; 8],
        metrics: [f32; 5],
    ) {
        let base = FONT_HEADER_SIZE + index * FONT_LETTER_SIZE;
        bytes[base..base + 4].copy_from_slice(&texture_index.to_le_bytes());
        for (value, offset) in uv
            .iter()
            .zip([0x04usize, 0x08, 0x14, 0x18, 0x0c, 0x10, 0x1c, 0x20])
        {
            write_f32(bytes, base + offset, *value);
        }
        for (value, offset) in metrics.iter().zip([0x24usize, 0x28, 0x2c, 0x30, 0x34]) {
            write_f32(bytes, base + offset, *value);
        }
    }

    fn synthetic_fnt() -> Vec<u8> {
        let mut bytes = vec![0u8; FONT_FILE_SIZE];
        write_f32(&mut bytes, 0, 20.0);
        write_u32(&mut bytes, 4, 2);
        write_name(&mut bytes, 0, "Monofonto_Large_0_LOD_A");
        write_name(&mut bytes, 1, "Monofonto_Large_1_LOD_A");
        for index in 0..FONT_LETTER_COUNT {
            write_glyph(
                &mut bytes,
                index,
                -1,
                [0.0; 8],
                [5.0, 7.0, 1.0, 6.0, 2.0],
            );
        }
        write_glyph(
            &mut bytes,
            65,
            0,
            [0.25, 0.25, 0.25, 0.75, 0.75, 0.25, 0.75, 0.75],
            [5.0, 7.0, 1.0, 6.0, 2.0],
        );
        write_glyph(
            &mut bytes,
            66,
            1,
            [0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 1.0, 1.0],
            [4.0, 8.0, 2.0, 5.0, 3.0],
        );
        bytes
    }

    fn synthetic_tex(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&width.to_le_bytes());
        bytes.extend_from_slice(&height.to_le_bytes());
        bytes.extend_from_slice(pixels);
        bytes
    }

    #[test]
    fn parses_full_0x128_plus_256_letter_layout_and_loader_metrics() {
        let bytes = synthetic_fnt();
        assert_eq!(bytes.len(), 0x128 + 256 * 0x38);
        let (font, names) = parse_font(&bytes, 2).unwrap();
        assert_eq!(names, vec![String::from("Monofonto_Large_0_LOD_A"), String::from("Monofonto_Large_1_LOD_A")]);
        assert_eq!(font.baseline, 20.0);
        assert_eq!(font.font_height, 25.0);
        assert_eq!(font.max_drop, -5.0);
        assert_eq!(font.line_spacing, 29.0);
        assert_eq!(font.glyphs.len(), 256);
        assert_eq!(font.glyphs[0x20].width, 6.0);
        assert_eq!(font.glyphs[0x20].spacing, 5.0);
        assert_eq!(font.glyphs[0x20].height, 8.0);
        assert_eq!(font.glyphs[0xa0].width, font.glyphs[0x20].width);
        assert_eq!(font.glyphs[0].width, 0.0);
        assert_eq!(font.glyphs[0].height, 8.0);
        assert_eq!(font.glyphs[0x7f].width, font.glyphs[0x7c].width);
        assert_eq!(font.glyphs[0x7f].top_edge, font.glyphs[0x7c].top_edge);
    }

    #[test]
    fn parses_tex_header_and_converts_channel_order() {
        let tex = synthetic_tex(2, 1, &[10, 20, 30, 40, 50, 60, 70, 80]);
        let atlas = parse_tex(&tex, "synthetic.tex").unwrap();
        assert_eq!(atlas.width, 2);
        assert_eq!(atlas.height, 1);
        assert_eq!(atlas.rgba, vec![10, 20, 30, 40, 50, 60, 70, 80]);
    }

    #[test]
    fn builds_rectangles_from_all_four_uv_corners_and_encodes_vfn1() {
        let bytes = synthetic_fnt();
        let (mut font, names) = parse_font(&bytes, 1).unwrap();
        assert_eq!(names.len(), 2);
        let atlas0 = parse_tex(&synthetic_tex(4, 4, &[255; 4 * 4 * 4]), "a0.tex").unwrap();
        let atlas1 = parse_tex(&synthetic_tex(2, 2, &[128; 2 * 2 * 4]), "a1.tex").unwrap();
        let atlases = [atlas0, atlas1];
        assign_glyph_rects(&mut font, &atlases).unwrap();
        assert_eq!(font.glyphs[65].rect.x, 1);
        assert_eq!(font.glyphs[65].rect.y, 1);
        assert_eq!(font.glyphs[65].rect.width, 2);
        assert_eq!(font.glyphs[65].rect.height, 2);
        assert_eq!(font.glyphs[66].rect.width, 2);
        assert_eq!(font.glyphs[66].rect.height, 2);

        let encoded = encode_vfn(&font, &atlases).unwrap();
        assert_eq!(&encoded[..4], b"VFN1");
        assert_eq!(u32::from_le_bytes(encoded[4..8].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(encoded[8..12].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(encoded[28..32].try_into().unwrap()), 4);
        assert_eq!(u32::from_le_bytes(encoded[32..36].try_into().unwrap()), 4);
        assert_eq!(encoded.len(), 28 + 2 * 8 + 4 * 4 * 4 + 2 * 2 * 4 + 256 * 40);
    }

    #[test]
    fn applies_font_manager_line_padding_by_font_number() {
        let bytes = synthetic_fnt();
        let (font1, _) = parse_font(&bytes, 1).unwrap();
        let (font2, _) = parse_font(&bytes, 2).unwrap();
        let (font3, _) = parse_font(&bytes, 3).unwrap();
        let (font6, _) = parse_font(&bytes, 6).unwrap();
        let (font7, _) = parse_font(&bytes, 7).unwrap();
        let (font9, _) = parse_font(&bytes, 9).unwrap();
        assert_eq!(font1.line_spacing, font1.font_height);
        assert_eq!(font2.line_spacing, font2.font_height + 4.0);
        assert_eq!(font3.line_spacing, font3.font_height + 6.0);
        assert_eq!(font6.line_spacing, font6.font_height + 4.0);
        assert_eq!(font7.line_spacing, font7.font_height + 2.0);
        assert_eq!(font9.line_spacing, font9.font_height);
    }

    #[test]
    fn reads_all_eight_name_slots_and_zero_texture_fonts() {
        let mut bytes = synthetic_fnt();
        write_u32(&mut bytes, 4, 8);
        for index in 2..8 {
            write_name(&mut bytes, index, &format!("Font_Atlas_{index}"));
        }
        let (_, names) = parse_font(&bytes, 4).unwrap();
        assert_eq!(names.len(), 8);
        assert_eq!(names[7], "Font_Atlas_7");

        write_u32(&mut bytes, 4, 0);
        let (_, names) = parse_font(&bytes, 4).unwrap();
        assert!(names.is_empty());
    }

    #[test]
    fn rejects_truncated_font_and_texture_payloads() {
        assert!(parse_font(&vec![0; FONT_FILE_SIZE - 1], 1).is_err());
        assert!(parse_tex(&synthetic_tex(2, 2, &[0; 15]), "short.tex").is_err());
    }
}
