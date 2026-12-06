//! A small DXT1 (BC1) encoder for the textures the cooker makes itself (an NPC's face with
//! its FaceGen tint): each 4 × 4 block's colours along their main axis (the endpoints
//! where the block's colours spread most, pulled in by a sixteenth), four-colour mode,
//! each texel the nearest of the four [documented: Microsoft, "Block Compression
//! (Direct3D 10)", BC1]. Written as a DDS with every mip level (box-filtered).

/// RGB565 of a colour (0-255 a channel), rounded.
fn to565(c: [f32; 3]) -> u16 {
    let r = (c[0].clamp(0.0, 255.0) * 31.0 / 255.0).round() as u16;
    let g = (c[1].clamp(0.0, 255.0) * 63.0 / 255.0).round() as u16;
    let b = (c[2].clamp(0.0, 255.0) * 31.0 / 255.0).round() as u16;
    (r << 11) | (g << 5) | b
}

fn from565(v: u16) -> [f32; 3] {
    let (r, g, b) = ((v >> 11) & 31, (v >> 5) & 63, v & 31);
    [(r << 3 | r >> 2) as f32, (g << 2 | g >> 4) as f32, (b << 3 | b >> 2) as f32]
}

/// One block (16 texels, RGB) as its 8 bytes.
fn block(px: &[[f32; 3]; 16]) -> [u8; 8] {
    let mut mean = [0f32; 3];
    for p in px {
        for k in 0..3 {
            mean[k] += p[k] / 16.0;
        }
    }
    // The main axis: the covariance's largest eigenvector, by a few power steps.
    let mut cov = [[0f32; 3]; 3];
    for p in px {
        let d = [p[0] - mean[0], p[1] - mean[1], p[2] - mean[2]];
        for i in 0..3 {
            for j in 0..3 {
                cov[i][j] += d[i] * d[j];
            }
        }
    }
    let mut axis = [1.0f32, 1.0, 1.0];
    for _ in 0..8 {
        let n = [0, 1, 2].map(|i| cov[i][0] * axis[0] + cov[i][1] * axis[1] + cov[i][2] * axis[2]);
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if len < 1e-6 {
            break;
        }
        axis = n.map(|v| v / len);
    }
    let proj = |p: &[f32; 3]| (p[0] - mean[0]) * axis[0] + (p[1] - mean[1]) * axis[1] + (p[2] - mean[2]) * axis[2];
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for p in px {
        let t = proj(p);
        lo = lo.min(t);
        hi = hi.max(t);
    }
    // Pulled in a sixteenth of the range each side (the endpoints are rarely hit exactly).
    let inset = (hi - lo) / 16.0;
    let (lo, hi) = (lo + inset, hi - inset);
    let at = |t: f32| [mean[0] + axis[0] * t, mean[1] + axis[1] * t, mean[2] + axis[2] * t];
    let (mut c0, mut c1) = (to565(at(hi)), to565(at(lo)));
    if c0 < c1 {
        std::mem::swap(&mut c0, &mut c1);
    }
    let mut out = [0u8; 8];
    out[0..2].copy_from_slice(&c0.to_le_bytes());
    out[2..4].copy_from_slice(&c1.to_le_bytes());
    if c0 == c1 {
        return out; // one colour: every index 0
    }
    let (a, b) = (from565(c0), from565(c1));
    let pal = [a, b, [0, 1, 2].map(|k| (2.0 * a[k] + b[k]) / 3.0), [0, 1, 2].map(|k| (a[k] + 2.0 * b[k]) / 3.0)];
    let mut idx = 0u32;
    for (i, p) in px.iter().enumerate() {
        let mut best = (f32::MAX, 0u32);
        for (j, c) in pal.iter().enumerate() {
            let d = (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2);
            if d < best.0 {
                best = (d, j as u32);
            }
        }
        idx |= best.1 << (2 * i);
    }
    out[4..8].copy_from_slice(&idx.to_le_bytes());
    out
}

/// One level (RGBA8, top row first) as DXT1 blocks.
fn level(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(w.div_ceil(4) * h.div_ceil(4) * 8);
    for by in 0..h.div_ceil(4) {
        for bx in 0..w.div_ceil(4) {
            let mut px = [[0f32; 3]; 16];
            for (i, p) in px.iter_mut().enumerate() {
                let (x, y) = ((bx * 4 + i % 4).min(w - 1), (by * 4 + i / 4).min(h - 1));
                let o = (y * w + x) * 4;
                *p = [rgba[o] as f32, rgba[o + 1] as f32, rgba[o + 2] as f32];
            }
            out.extend_from_slice(&block(&px));
        }
    }
    out
}

/// Half the size, each texel the mean of its four.
fn half(rgba: &[u8], w: usize, h: usize) -> (Vec<u8>, usize, usize) {
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut out = vec![0u8; nw * nh * 4];
    for y in 0..nh {
        for x in 0..nw {
            for k in 0..4 {
                let mut s = 0u32;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (sx, sy) = ((x * 2 + dx).min(w - 1), (y * 2 + dy).min(h - 1));
                    s += rgba[(sy * w + sx) * 4 + k] as u32;
                }
                out[(y * nw + x) * 4 + k] = ((s + 2) / 4) as u8;
            }
        }
    }
    (out, nw, nh)
}

/// A DDS file (DXT1, every mip level) of an RGBA8 picture `w` × `h`, top row first.
pub fn dds_dxt1(rgba: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut levels = Vec::new();
    let (mut cur, mut cw, mut ch) = (rgba.to_vec(), w, h);
    loop {
        levels.push(level(&cur, cw, ch));
        if cw == 1 && ch == 1 {
            break;
        }
        let (n, nw, nh) = half(&cur, cw, ch);
        (cur, cw, ch) = (n, nw, nh);
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"DDS ");
    let mut hdr = [0u32; 31];
    hdr[0] = 124;
    // CAPS | HEIGHT | WIDTH | PIXELFORMAT | MIPMAPCOUNT | LINEARSIZE
    hdr[1] = 0x1 | 0x2 | 0x4 | 0x1000 | 0x2_0000 | 0x8_0000;
    hdr[2] = h as u32;
    hdr[3] = w as u32;
    hdr[4] = levels[0].len() as u32;
    hdr[6] = levels.len() as u32;
    // The pixel format at word 18: size, FOURCC flag, "DXT1".
    hdr[18] = 32;
    hdr[19] = 0x4;
    hdr[20] = u32::from_le_bytes(*b"DXT1");
    // TEXTURE | MIPMAP | COMPLEX
    hdr[26] = 0x1000 | 0x40_0000 | 0x8;
    for v in hdr {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for l in levels {
        out.extend_from_slice(&l);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_comes_back_close_through_the_header_and_blocks() {
        // A smooth skin-like gradient 16 × 8.
        let (w, h) = (16, 8);
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let o = (y * w + x) * 4;
                rgba[o] = 150 + (x * 5) as u8;
                rgba[o + 1] = 100 + (y * 6) as u8;
                rgba[o + 2] = 80 + (x * 2) as u8;
                rgba[o + 3] = 255;
            }
        }
        let dds = dds_dxt1(&rgba, w, h);
        let hd = fnv_dds::DdsHeader::parse(&dds).expect("header");
        assert_eq!(hd.levels(), 5, "16x8 down to 1x1");
        let f = hd.format().expect("format");
        let top = &dds[hd.data_offset()..hd.data_offset() + f.level_size(16, 8)];
        let back = fnv_dds::decode_blocks(f, 16, 8, top).expect("decode");
        let worst = rgba.iter().zip(&back).enumerate().filter(|(i, _)| i % 4 != 3).map(|(_, (a, b))| (*a as i32 - *b as i32).abs()).max().unwrap();
        assert!(worst <= 12, "worst channel error {worst}");
    }
}
