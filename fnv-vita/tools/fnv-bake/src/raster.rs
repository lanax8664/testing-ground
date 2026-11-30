//! Software rasteriser for VPAK preview (nearest-texel DXT, z-buffer).

use crate::dxt::{decode_dxt1_block, decode_dxt5_block};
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
