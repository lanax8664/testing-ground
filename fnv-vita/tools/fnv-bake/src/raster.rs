//! Software rasteriser for VPAK preview (nearest-texel DXT, z-buffer).

use crate::dxt::{decode_dxt1_block, decode_dxt5_block};
use crate::cell::LightInstance;
use std::fs;
use std::path::Path;
use vpak::Pak;

pub fn run_render(vpak_path: &str, out_dir: &Path, width: u32, height: u32) -> Result<(), String> {
    let bytes = fs::read(vpak_path).map_err(|e| e.to_string())?;
    let pak = Pak::parse(&bytes).map_err(|e| e.to_string())?;

    // scene AABB
    let mut amin = [f32::MAX; 3];
    let mut amax = [f32::MIN; 3];
    for c in &pak.chunks {
        for i in 0..3 {
            amin[i] = amin[i].min(c.aabb_min[i]);
            amax[i] = amax[i].max(c.aabb_max[i]);
        }
    }
    let center = [
        (amin[0] + amax[0]) * 0.5,
        (amin[1] + amax[1]) * 0.5,
        (amin[2] + amax[2]) * 0.5,
    ];
    let extent = [
        amax[0] - amin[0],
        amax[1] - amin[1],
        amax[2] - amin[2],
    ];
    // look along longest axis
    // top-down cutaway (check C-09): look down -Z, ceilings/roof above 55 % of the height are removed
    let axis = 2usize;
    let cut_z = amin[2] + extent[2] * 0.55;

    let w = width as usize;
    let h = height as usize;
    let mut color = vec![30u8; w * h * 3]; // dark bg
    let mut zbuf = vec![f32::INFINITY; w * h];

    // decode first mip of each texture to RGBA
    let mut tex_rgba: Vec<Option<(u32, u32, Vec<u8>)>> = Vec::new();
    for (i, te) in pak.textures.iter().enumerate() {
        let data = pak.texture_data(i).unwrap_or(&[]);
        let fourcc = std::str::from_utf8(&te.fourcc).unwrap_or("");
        let rgba = match fourcc {
            "DXT1" | "DXT5" | "DXT3" => {
                let mut img = vec![0u8; te.width as usize * te.height as usize * 4];
                let bs = if fourcc == "DXT1" { 8 } else { 16 };
                let bw = ((te.width + 3) / 4) as usize;
                let bh = ((te.height + 3) / 4) as usize;
                for by in 0..bh {
                    for bx in 0..bw {
                        let off = (by * bw + bx) * bs;
                        if off + bs > data.len() {
                            continue;
                        }
                        let px = if fourcc == "DXT1" {
                            decode_dxt1_block(&data[off..off + 8])
                        } else {
                            decode_dxt5_block(&data[off..off + 16])
                        };
                        for py in 0..4 {
                            for px_i in 0..4 {
                                let x = bx * 4 + px_i;
                                let y = by * 4 + py;
                                if x < te.width as usize && y < te.height as usize {
                                    let dst = (y * te.width as usize + x) * 4;
                                    img[dst..dst + 4].copy_from_slice(&px[py * 4 + px_i]);
                                }
                            }
                        }
                    }
                }
                Some((te.width as u32, te.height as u32, img))
            }
            "RGBA" => Some((
                te.width as u32,
                te.height as u32,
                data[..(te.width as usize * te.height as usize * 4).min(data.len())].to_vec(),
            )),
            _ => None,
        };
        tex_rgba.push(rgba);
    }

    // simple orthographic-ish projection along look axis
    let half_w = extent[(axis + 1) % 3].max(extent[(axis + 2) % 3]) * 0.6;
    let half_h = half_w * (h as f32 / w as f32);

    for ch in &pak.chunks {
        let mat = &pak.materials[ch.material as usize];
        let tex = if mat.diffuse_tex != u32::MAX {
            tex_rgba.get(mat.diffuse_tex as usize).and_then(|t| t.as_ref())
        } else {
            None
        };
        let alpha_test = mat.flags & 1 != 0;
        let alpha_ref = mat.alpha_ref;

        for t in 0..(ch.index_count / 3) {
            let mut screen = [[0.0f32; 3]; 3]; // x,y,z
            let mut uvs = [[0.0f32; 2]; 3];
            let mut cols = [[255u8; 4]; 3];
            let mut ok = true;
            for k in 0..3 {
                let ioff = (ch.first_index + t * 3 + k as u32) as usize * 2;
                if ioff + 2 > pak.indices.len() {
                    ok = false;
                    break;
                }
                let idx = u16::from_le_bytes([pak.indices[ioff], pak.indices[ioff + 1]]) as u32;
                let voff = (ch.first_vertex + idx) as usize * 16;
                if voff + 16 > pak.vertices.len() {
                    ok = false;
                    break;
                }
                let qx = i16::from_le_bytes([pak.vertices[voff], pak.vertices[voff + 1]]);
                let qy = i16::from_le_bytes([pak.vertices[voff + 2], pak.vertices[voff + 3]]);
                let qz = i16::from_le_bytes([pak.vertices[voff + 4], pak.vertices[voff + 5]]);
                let px = ch.quant_origin[0] + qx as f32 * ch.quant_scale;
                let py = ch.quant_origin[1] + qy as f32 * ch.quant_scale;
                let pz = ch.quant_origin[2] + qz as f32 * ch.quant_scale;
                // project
                // screen axes must match the centre/extent indices used below
                let p = [px, py, pz];
                let (sx, sy, sz) = (p[(axis + 1) % 3], p[(axis + 2) % 3], p[axis]);
                screen[k][0] = (sx - center[(axis + 1) % 3]) / half_w * 0.5 + 0.5;
                screen[k][1] = (sy - center[(axis + 2) % 3]) / half_h * 0.5 + 0.5;
                screen[k][2] = -sz;
                if pz > cut_z { ok = false; }
                let u = vpak::f32_from_f16(u16::from_le_bytes([
                    pak.vertices[voff + 8],
                    pak.vertices[voff + 9],
                ]));
                let v = vpak::f32_from_f16(u16::from_le_bytes([
                    pak.vertices[voff + 10],
                    pak.vertices[voff + 11],
                ]));
                uvs[k] = [u, v];
                cols[k] = [
                    pak.vertices[voff + 12],
                    pak.vertices[voff + 13],
                    pak.vertices[voff + 14],
                    pak.vertices[voff + 15],
                ];
            }
            if !ok {
                continue;
            }
            // barycentric raster
            let (x0, y0) = (screen[0][0] * w as f32, screen[0][1] * h as f32);
            let (x1, y1) = (screen[1][0] * w as f32, screen[1][1] * h as f32);
            let (x2, y2) = (screen[2][0] * w as f32, screen[2][1] * h as f32);
            let minx = x0.min(x1).min(x2).floor().max(0.0) as usize;
            let maxx = x0.max(x1).max(x2).ceil().min(w as f32 - 1.0) as usize;
            let miny = y0.min(y1).min(y2).floor().max(0.0) as usize;
            let maxy = y0.max(y1).max(y2).ceil().min(h as f32 - 1.0) as usize;
            let area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0);
            if area.abs() < 1e-6 {
                continue;
            }
            for y in miny..=maxy {
                for x in minx..=maxx {
                    let px = x as f32 + 0.5;
                    let py = y as f32 + 0.5;
                    let w0 = ((x1 - px) * (y2 - py) - (x2 - px) * (y1 - py)) / area;
                    let w1 = ((x2 - px) * (y0 - py) - (x0 - px) * (y2 - py)) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    let z = w0 * screen[0][2] + w1 * screen[1][2] + w2 * screen[2][2];
                    let zi = y * w + x;
                    if z >= zbuf[zi] {
                        continue;
                    }
                    let u = w0 * uvs[0][0] + w1 * uvs[1][0] + w2 * uvs[2][0];
                    let v = w0 * uvs[0][1] + w1 * uvs[1][1] + w2 * uvs[2][1];
                    let mut r = (w0 * cols[0][0] as f32
                        + w1 * cols[1][0] as f32
                        + w2 * cols[2][0] as f32) as u8;
                    let mut g = (w0 * cols[0][1] as f32
                        + w1 * cols[1][1] as f32
                        + w2 * cols[2][1] as f32) as u8;
                    let mut b = (w0 * cols[0][2] as f32
                        + w1 * cols[1][2] as f32
                        + w2 * cols[2][2] as f32) as u8;
                    let _a = (w0 * cols[0][3] as f32
                        + w1 * cols[1][3] as f32
                        + w2 * cols[2][3] as f32) as u8;
                    if let Some((tw, th, img)) = tex {
                        let tx = ((u.fract().abs() * *tw as f32) as usize).min(*tw as usize - 1);
                        let ty = ((v.fract().abs() * *th as f32) as usize).min(*th as usize - 1);
                        let toff = (ty * *tw as usize + tx) * 4;
                        if toff + 4 <= img.len() {
                            r = ((r as u16 * img[toff] as u16) / 255) as u8;
                            g = ((g as u16 * img[toff + 1] as u16) / 255) as u8;
                            b = ((b as u16 * img[toff + 2] as u16) / 255) as u8;
                            let ta = img[toff + 3];
                            if alpha_test && ta < alpha_ref {
                                continue;
                            }
                        }
                    }
                    // preview exposure x4 (render only; the pack keeps the baked values)
                    let (r, g, b) = ((r as u16 * 4).min(255) as u8, (g as u16 * 4).min(255) as u8, (b as u16 * 4).min(255) as u8);
                    zbuf[zi] = z;
                    let coff = zi * 3;
                    color[coff] = r;
                    color[coff + 1] = g;
                    color[coff + 2] = b;
                }
            }
        }
    }

    // coverage
    let mut covered = 0u32;
    for i in 0..w * h {
        if color[i * 3] != 30 || color[i * 3 + 1] != 30 || color[i * 3 + 2] != 30 {
            covered += 1;
        }
    }
    let coverage = 100.0 * covered as f64 / (w * h) as f64;
    println!("coverage_pct: {coverage:.2}");

    // write PNG (minimal uncompressed)
    let name = Path::new(vpak_path)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "render".into());
    let png_path = out_dir.join(format!("{name}_render.png"));
    write_png(&png_path, width, height, &color)?;
    Ok(())
}

// Frame-cost uses the same packed vertex layout and barycentric coverage model
// as the preview above, but deliberately does not decode colour textures.
#[derive(Clone, Copy, Debug, Default)]
struct MaterialFrameStats {
    pixels_drawn: u64,
    pixels_x_chunk_light_proxy: u64,
    blended_pixels: u64,
    discard_test_candidates: u64,
    non_hsr_pixels: u64,
    non_hsr_pixels_x_chunk_light_proxy: u64,
    opaque_hsr_pixels: u64,
    opaque_hsr_pixels_x_chunk_light_proxy: u64,
    depth_pass_fragments: u64,
}
// vita-house bakes object-local lighting into vertex colours; its GLSL fragment
// shader samples the texture, applies alpha discard and fog, but has no light loop.
const FRAGMENT_SHADER_LOCAL_LIGHT_EVALS_PER_PIXEL: u64 = 0;
// After all triangles have been rasterised, charge each pixel to the nearest
// ordinary opaque fragment. Blended/discard-tested candidates are kept
// separately because their texture-dependent visibility is not known here.
fn finish_opaque_hsr(
    material_stats: &mut [MaterialFrameStats],
    opaque_owner: &[usize],
    opaque_chunk_light_proxy: &[u64],
) {
    for (&material_index, &chunk_aabb_light_proxy) in opaque_owner.iter().zip(opaque_chunk_light_proxy.iter()) {
        if material_index == usize::MAX {
            continue;
        }
        if let Some(stats) = material_stats.get_mut(material_index) {
            stats.opaque_hsr_pixels = stats.opaque_hsr_pixels.saturating_add(1);
            stats.opaque_hsr_pixels_x_chunk_light_proxy = stats
                .opaque_hsr_pixels_x_chunk_light_proxy
                .saturating_add(chunk_aabb_light_proxy);
        }
    }
}
fn clip_depth(
    input: &[[f32; 3]],
    output: &mut Vec<[f32; 3]>,
    plane: f32,
    keep_greater: bool,
) {
    output.clear();
    if input.is_empty() {
        return;
    }
    let inside = |p: [f32; 3]| {
        if keep_greater { p[2] >= plane } else { p[2] <= plane }
    };
    let mut previous = input[input.len() - 1];
    let mut previous_inside = inside(previous);
    for &current in input {
        let current_inside = inside(current);
        if current_inside != previous_inside {
            let denom = current[2] - previous[2];
            if denom.abs() > 1.0e-8 {
                let t = (plane - previous[2]) / denom;
                output.push([
                    previous[0] + (current[0] - previous[0]) * t,
                    previous[1] + (current[1] - previous[1]) * t,
                    plane,
                ]);
            }
        }
        if current_inside {
            output.push(current);
        }
        previous = current;
        previous_inside = current_inside;
    }
}

fn project_view_point(
    p: [f32; 3],
    width: usize,
    height: usize,
    aspect: f32,
    tan_half_fov: f32,
) -> [f32; 3] {
    let nx = p[0] / (p[2] * tan_half_fov * aspect);
    let ny = p[1] / (p[2] * tan_half_fov);
    [
        (nx * 0.5 + 0.5) * width as f32,
        (0.5 - ny * 0.5) * height as f32,
        p[2],
    ]
}

fn raster_cost_triangle(
    screen: [[f32; 3]; 3],
    width: usize,
    height: usize,
    material_flags: u16,
    material_index: usize,
    chunk_aabb_light_proxy: u64,
    zbuf: &mut [f32],
    overdraw: &mut [u32],
    opaque_depth: &mut [f32],
    opaque_owner: &mut [usize],
    opaque_chunk_light_proxy: &mut [u64],
    stats: &mut MaterialFrameStats,
) {
    let (x0, y0) = (screen[0][0], screen[0][1]);
    let (x1, y1) = (screen[1][0], screen[1][1]);
    let (x2, y2) = (screen[2][0], screen[2][1]);
    let area = (x1 - x0) * (y2 - y0) - (x2 - x0) * (y1 - y0);
    if area.abs() < 1.0e-6 {
        return;
    }
    // The Vita app defaults to GL_CCW back-face culling. Screen Y is inverted
    // from NDC, so a CCW front face has a negative screen-space signed area.
    if material_flags & 4 == 0 && area >= 0.0 {
        return;
    }
    let min_x_f = x0.min(x1).min(x2);
    let max_x_f = x0.max(x1).max(x2);
    let min_y_f = y0.min(y1).min(y2);
    let max_y_f = y0.max(y1).max(y2);
    if max_x_f < 0.0 || max_y_f < 0.0
        || min_x_f > (width - 1) as f32
        || min_y_f > (height - 1) as f32
    {
        return;
    }
    let min_x = min_x_f.floor().max(0.0) as usize;
    let max_x = max_x_f.ceil().min((width - 1) as f32) as usize;
    let min_y = min_y_f.floor().max(0.0) as usize;
    let max_y = max_y_f.ceil().min((height - 1) as f32) as usize;
    let depth_test = material_flags & (1 << 6) == 0;
    let depth_write = material_flags & (1 << 7) == 0;
    let blended = material_flags & ((1 << 1) | (1 << 5)) != 0;
    let alpha_test = material_flags & 1 != 0;
    // Blend-only draws also enable the runtime 8/255 alpha discard.
    let discard_test = alpha_test || material_flags & (1 << 1) != 0;
    let hsr_eligible = !alpha_test && !blended && depth_test && depth_write;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
            let w0 = ((x1 - px) * (y2 - py) - (x2 - px) * (y1 - py)) / area;
            let w1 = ((x2 - px) * (y0 - py) - (x0 - px) * (y2 - py)) / area;
            let w2 = 1.0 - w0 - w1;
            if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                continue;
            }
            let depth = w0 * screen[0][2] + w1 * screen[1][2] + w2 * screen[2][2];
            let pixel = y * width + x;
            overdraw[pixel] = overdraw[pixel].saturating_add(1);
            stats.pixels_drawn = stats.pixels_drawn.saturating_add(1);
            stats.pixels_x_chunk_light_proxy = stats.pixels_x_chunk_light_proxy.saturating_add(chunk_aabb_light_proxy);
            if discard_test {
                // Count covered fragments entering the shader discard predicate;
                // actual rejected texels require sampling the source alpha texture.
                stats.discard_test_candidates = stats.discard_test_candidates.saturating_add(1);
            }
            if blended {
                stats.blended_pixels = stats.blended_pixels.saturating_add(1);
            }
            if hsr_eligible {
                if depth < opaque_depth[pixel] {
                    opaque_depth[pixel] = depth;
                    opaque_owner[pixel] = material_index;
                    opaque_chunk_light_proxy[pixel] = chunk_aabb_light_proxy;
                }
            } else {
                // Count every covered blend/alpha-test fragment (and opaque
                // fragments without normal depth test+write) as shader work.
                stats.non_hsr_pixels = stats.non_hsr_pixels.saturating_add(1);
                stats.non_hsr_pixels_x_chunk_light_proxy = stats
                    .non_hsr_pixels_x_chunk_light_proxy
                    .saturating_add(chunk_aabb_light_proxy);
            }
            let depth_pass = !depth_test || depth < zbuf[pixel];
            if depth_pass {
                stats.depth_pass_fragments = stats.depth_pass_fragments.saturating_add(1);
                if depth_test && depth_write {
                    zbuf[pixel] = depth;
                }
            }
        }
    }
}

/// Estimate one frame from a camera eye position and yaw/pitch in radians.
/// FOV/clip planes match vita-house defaults: 70 degrees, 5..6000 world units.
pub fn run_frame_cost(
    vpak_path: &str,
    eye: [f32; 3],
    yaw: f32,
    pitch: f32,
    width: u32,
    height: u32,
) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("frame-cost: width and height must be nonzero".into());
    }
    if !eye.iter().all(|v| v.is_finite()) || !yaw.is_finite() || !pitch.is_finite() {
        return Err("frame-cost: camera values must be finite".into());
    }
    let w = width as usize;
    let h = height as usize;
    let pixel_count = w.checked_mul(h).ok_or("frame-cost: resolution overflow")?;
    let bytes = fs::read(vpak_path).map_err(|e| e.to_string())?;
    let pak = Pak::parse(&bytes).map_err(|e| e.to_string())?;

    let forward = [yaw.cos() * pitch.cos(), yaw.sin() * pitch.cos(), pitch.sin()];
    let right = [yaw.sin(), -yaw.cos(), 0.0];
    let up = [
        -yaw.cos() * pitch.sin(),
        -yaw.sin() * pitch.sin(),
        pitch.cos(),
    ];
    let aspect = w as f32 / h as f32;
    let tan_half_fov = (70.0f32.to_radians() * 0.5).tan();
    let mut zbuf = vec![f32::INFINITY; pixel_count];
    let mut overdraw = vec![0u32; pixel_count];
    let mut opaque_depth = vec![f32::INFINITY; pixel_count];
    let mut opaque_owner = vec![usize::MAX; pixel_count];
    let mut opaque_chunk_light_proxy = vec![0u64; pixel_count];
    let mut material_stats = vec![MaterialFrameStats::default(); pak.materials.len()];
    let lights: Vec<LightInstance> = pak.lights.iter().map(|light| LightInstance {
        pos: light.position,
        radius: light.radius,
        color: light.color,
        falloff: light.falloff,
        flags: light.flags,
    }).collect();
    let mut poly_a = Vec::with_capacity(6);
    let mut poly_b = Vec::with_capacity(6);
    let mut triangles = 0u64;
    let mut chunks = 0u64;
    let mut chunk_light_refs = 0u64;
    let mut max_chunk_lights = 0usize;

    for chunk in &pak.chunks {
        let material_index = chunk.material as usize;
        let material = pak.materials[material_index];
        let lo = chunk.aabb_min;
        let hi = chunk.aabb_max;
        let corners = [
            [lo[0], lo[1], lo[2]], [hi[0], lo[1], lo[2]],
            [lo[0], hi[1], lo[2]], [hi[0], hi[1], lo[2]],
            [lo[0], lo[1], hi[2]], [hi[0], lo[1], hi[2]],
            [lo[0], hi[1], hi[2]], [hi[0], hi[1], hi[2]],
        ];
        // VPAK stores the CELL-ordered lights but not the source-object lists.
        // Re-run the Z4 selector on this chunk's AABB as a documented proxy.
        let chunk_light_count = crate::bake::select_object_lights(&lights, corners.into_iter()).len();
        chunk_light_refs += chunk_light_count as u64;
        max_chunk_lights = max_chunk_lights.max(chunk_light_count);
        chunks += 1;

        for tri in 0..(chunk.index_count / 3) {
            poly_a.clear();
            poly_b.clear();
            for corner in 0..3 {
                let index_offset = (chunk.first_index + tri * 3 + corner) as usize * 2;
                let local_index = u16::from_le_bytes([
                    pak.indices[index_offset],
                    pak.indices[index_offset + 1],
                ]) as u32;
                let vertex_offset = (chunk.first_vertex + local_index) as usize * 16;
                let qx = i16::from_le_bytes([pak.vertices[vertex_offset], pak.vertices[vertex_offset + 1]]);
                let qy = i16::from_le_bytes([pak.vertices[vertex_offset + 2], pak.vertices[vertex_offset + 3]]);
                let qz = i16::from_le_bytes([pak.vertices[vertex_offset + 4], pak.vertices[vertex_offset + 5]]);
                let world = [
                    chunk.quant_origin[0] + qx as f32 * chunk.quant_scale,
                    chunk.quant_origin[1] + qy as f32 * chunk.quant_scale,
                    chunk.quant_origin[2] + qz as f32 * chunk.quant_scale,
                ];
                let delta = [world[0] - eye[0], world[1] - eye[1], world[2] - eye[2]];
                poly_a.push([
                    delta[0] * right[0] + delta[1] * right[1] + delta[2] * right[2],
                    delta[0] * up[0] + delta[1] * up[1] + delta[2] * up[2],
                    delta[0] * forward[0] + delta[1] * forward[1] + delta[2] * forward[2],
                ]);
            }
            clip_depth(&poly_a, &mut poly_b, 5.0, true);
            std::mem::swap(&mut poly_a, &mut poly_b);
            clip_depth(&poly_a, &mut poly_b, 6000.0, false);
            std::mem::swap(&mut poly_a, &mut poly_b);
            if poly_a.len() < 3 {
                continue;
            }
            triangles += (poly_a.len() - 2) as u64;
            let first = project_view_point(poly_a[0], w, h, aspect, tan_half_fov);
            for fan in 1..(poly_a.len() - 1) {
                let screen = [
                    first,
                    project_view_point(poly_a[fan], w, h, aspect, tan_half_fov),
                    project_view_point(poly_a[fan + 1], w, h, aspect, tan_half_fov),
                ];
                raster_cost_triangle(
                    screen,
                    w,
                    h,
                    material.flags,
                    material_index,
                    chunk_light_count as u64,
                    &mut zbuf,
                    &mut overdraw,
                    &mut opaque_depth,
                    &mut opaque_owner,
                    &mut opaque_chunk_light_proxy,
                    &mut material_stats[material_index],
                );
            }
        }
    }
    finish_opaque_hsr(&mut material_stats, &opaque_owner, &opaque_chunk_light_proxy);
    let total_pixels: u64 = material_stats.iter().map(|s| s.pixels_drawn).sum();
    let total_raw_chunk_light_proxy_work: u64 = material_stats.iter().map(|s| s.pixels_x_chunk_light_proxy).sum();
    let total_blended: u64 = material_stats.iter().map(|s| s.blended_pixels).sum();
    let total_discard_candidates: u64 = material_stats.iter().map(|s| s.discard_test_candidates).sum();
    let total_opaque_hsr: u64 = material_stats.iter().map(|s| s.opaque_hsr_pixels).sum();
    let total_post_hsr_pixels: u64 = material_stats
        .iter()
        .map(|s| s.non_hsr_pixels + s.opaque_hsr_pixels)
        .sum();
    let total_post_hsr_chunk_light_proxy_work: u64 = material_stats
        .iter()
        .map(|s| s.non_hsr_pixels_x_chunk_light_proxy + s.opaque_hsr_pixels_x_chunk_light_proxy)
        .sum();
    let avg_chunk_aabb_proxy_after_hsr = if total_post_hsr_pixels == 0 {
        0.0
    } else {
        total_post_hsr_chunk_light_proxy_work as f64 / total_post_hsr_pixels as f64
    };
    let total_depth_pass: u64 = material_stats.iter().map(|s| s.depth_pass_fragments).sum();
    let covered = overdraw.iter().filter(|&&n| n != 0).count() as u64;
    let overdraw_extra = total_pixels.saturating_sub(covered);
    let max_fragments = overdraw.iter().copied().max().unwrap_or(0);
    println!("frame-cost: {}", vpak_path);
    println!("camera_eye={eye:?} yaw={yaw:.4} pitch={pitch:.4} size={}x{} fov_y=70 near=5 far=6000", w, h);
    println!("chunks={chunks} triangles={triangles} lights={} max_chunk_aabb_light_proxy={} chunk_aabb_light_proxy_refs={chunk_light_refs}", lights.len(), max_chunk_lights);
    println!("material flags diffuse raw_px raw_chunk_aabb_proxy blend_px discard_candidates opaque_hsr_px opaque_hsr_chunk_aabb_proxy post_hsr_px post_hsr_chunk_aabb_proxy avg_chunk_aabb_proxy_per_px fragment_local_light_evals_per_px depth_pass");
    for (id, (material, stats)) in pak.materials.iter().zip(material_stats.iter()).enumerate() {
        let post_hsr_pixels = stats.non_hsr_pixels + stats.opaque_hsr_pixels;
        let post_hsr_chunk_light_proxy_work =
            stats.non_hsr_pixels_x_chunk_light_proxy + stats.opaque_hsr_pixels_x_chunk_light_proxy;
        let avg_chunk_aabb_proxy_after_hsr = if post_hsr_pixels == 0 {
            0.0
        } else {
            post_hsr_chunk_light_proxy_work as f64 / post_hsr_pixels as f64
        };
        println!("{:8} {:#06x} {:8} {:10} {:13} {:9} {:13} {:13} {:18} {:11} {:16} {:14.2} {:10} {:10}",
            id, material.flags, material.diffuse_tex, stats.pixels_drawn,
            stats.pixels_x_chunk_light_proxy, stats.blended_pixels, stats.discard_test_candidates,
            stats.opaque_hsr_pixels, stats.opaque_hsr_pixels_x_chunk_light_proxy,
            post_hsr_pixels, post_hsr_chunk_light_proxy_work, avg_chunk_aabb_proxy_after_hsr, FRAGMENT_SHADER_LOCAL_LIGHT_EVALS_PER_PIXEL,
            stats.depth_pass_fragments);
    }
    println!("total: raw_pixels={total_pixels} covered_pixels={covered} overdraw_extra={overdraw_extra} max_fragments_per_pixel={max_fragments} raw_pixels_x_chunk_aabb_proxy={total_raw_chunk_light_proxy_work} blended_pixels={total_blended} discard_test_candidates={total_discard_candidates} opaque_hsr_pixels={total_opaque_hsr} post_hsr_shader_pixels={total_post_hsr_pixels} post_hsr_chunk_aabb_proxy_work={total_post_hsr_chunk_light_proxy_work} avg_chunk_aabb_proxy_per_post_hsr_pixel={avg_chunk_aabb_proxy_after_hsr:.2} fragment_local_light_evaluations_per_pixel={FRAGMENT_SHADER_LOCAL_LIGHT_EVALS_PER_PIXEL} fragment_local_light_evaluations_after_hsr=0 depth_pass={total_depth_pass}");
    println!("estimate_only: discard_test_candidates count covered fragments entering the shader discard predicate (explicit alpha-test and blend-only 8/255 cutoff, not sampled-texture holes); HSR keeps the nearest depth-tested/depth-writing non-blended opaque fragment per pixel and counts every blend/alpha-test fragment; per-chunk light counts are Z4 first-three sphere/AABB proxies because VPAK has no source-object light mapping");
    Ok(())
}

#[cfg(test)]
mod frame_cost_tests {
    use super::{finish_opaque_hsr, raster_cost_triangle, MaterialFrameStats};
    fn draw_quad(
        quad: [[f32; 3]; 4],
        material_flags: u16,
        material_index: usize,
        chunk_aabb_light_proxy: u64,
        stats: &mut MaterialFrameStats,
        zbuf: &mut [f32],
        overdraw: &mut [u32],
        opaque_depth: &mut [f32],
        opaque_owner: &mut [usize],
        opaque_chunk_light_proxy: &mut [u64],
    ) {
        raster_cost_triangle(
            [quad[0], quad[1], quad[2]], 12, 12, material_flags, material_index, chunk_aabb_light_proxy,
            zbuf, overdraw, opaque_depth, opaque_owner, opaque_chunk_light_proxy, stats,
        );
        raster_cost_triangle(
            [quad[0], quad[2], quad[3]], 12, 12, material_flags, material_index, chunk_aabb_light_proxy,
            zbuf, overdraw, opaque_depth, opaque_owner, opaque_chunk_light_proxy, stats,
        );
    }

    #[test]
    fn two_quad_scene_reports_two_fragments_in_the_overlap() {
        // c-268 (I1): updated to the HSR-aware rasteriser signature.
        let mut zbuf = vec![f32::INFINITY; 12 * 12];
        let mut overdraw = vec![0u32; 12 * 12];
        let mut opaque_depth = vec![f32::INFINITY; 12 * 12];
        let mut opaque_owner = vec![usize::MAX; 12 * 12];
        let mut opaque_proxy = vec![0u64; 12 * 12];
        let mut stats = [MaterialFrameStats::default(), MaterialFrameStats::default()];
        // The small fractional offset keeps pixel centres off each quad's
        // shared diagonal, so each quad contributes exactly one fragment.
        {
            let (first, _) = stats.split_at_mut(1);
            draw_quad(
                [[1.1, 1.2, 10.0], [1.1, 6.2, 10.0], [6.1, 6.2, 10.0], [6.1, 1.2, 10.0]],
                2 | 4, 0, 3, &mut first[0], &mut zbuf, &mut overdraw,
                &mut opaque_depth, &mut opaque_owner, &mut opaque_proxy,
            );
        }
        draw_quad(
            [[3.1, 3.2, 5.0], [3.1, 8.2, 5.0], [8.1, 8.2, 5.0], [8.1, 3.2, 5.0]],
            4, 1, 2, &mut stats[1], &mut zbuf, &mut overdraw,
            &mut opaque_depth, &mut opaque_owner, &mut opaque_proxy,
        );
        assert!(overdraw.iter().any(|&n| n == 2));
        assert_eq!(overdraw.iter().copied().max(), Some(2));
        assert_eq!(overdraw.iter().filter(|&&n| n == 2).count(), 9);
        let (first, second) = (&stats[0], &stats[1]);
        assert!(first.pixels_drawn > 0);
        assert!(second.pixels_drawn > 0);
        assert_eq!(first.pixels_x_chunk_light_proxy, first.pixels_drawn * 3);
        assert_eq!(second.pixels_x_chunk_light_proxy, second.pixels_drawn * 2);
        assert_eq!(first.blended_pixels, first.pixels_drawn);
        // Only the opaque quad takes part in hidden-surface removal.
        finish_opaque_hsr(&mut stats, &opaque_owner, &opaque_proxy);
        assert_eq!(stats[0].opaque_hsr_pixels, 0);
        assert_eq!(stats[1].opaque_hsr_pixels, stats[1].pixels_drawn);
    }
}

fn write_png(path: &Path, w: u32, h: u32, rgb: &[u8]) -> Result<(), String> {
    // minimal PNG encoder (no compression = store filter 0)
    
    let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
    for y in 0..h as usize {
        raw.push(0); // filter none
        let start = y * w as usize * 3;
        raw.extend_from_slice(&rgb[start..start + w as usize * 3]);
    }
    let mut zlib = Vec::new();
    // zlib header + uncompressed blocks
    zlib.push(0x78);
    zlib.push(0x01);
    let mut pos = 0;
    while pos < raw.len() {
        let chunk = (raw.len() - pos).min(65535);
        let last = pos + chunk >= raw.len();
        zlib.push(if last { 0x01 } else { 0x00 });
        zlib.push((chunk & 0xff) as u8);
        zlib.push((chunk >> 8) as u8);
        let nchunk = !chunk as u16;
        zlib.push((nchunk & 0xff) as u8);
        zlib.push((nchunk >> 8) as u8);
        zlib.extend_from_slice(&raw[pos..pos + chunk]);
        pos += chunk;
    }
    // adler32
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &b in &raw {
        s1 = (s1 + b as u32) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    let adler = (s2 << 16) | s1;
    zlib.extend_from_slice(&adler.to_be_bytes());

    let mut out = Vec::new();
    out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]); // sig
    // IHDR
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
    write_chunk(&mut out, b"IHDR", &ihdr);
    write_chunk(&mut out, b"IDAT", &zlib);
    write_chunk(&mut out, b"IEND", &[]);
    fs::write(path, out).map_err(|e| e.to_string())?;
    Ok(())
}

fn write_chunk(out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(ty);
    out.extend_from_slice(data);
    let mut crc = crc32_update(0xffffffff, ty);
    crc = crc32_update(crc, data) ^ 0xffffffff;
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32(data: &[u8]) -> u32 {
    crc32_update(0xffffffff, data) ^ 0xffffffff
}
fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xedb88320;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}
