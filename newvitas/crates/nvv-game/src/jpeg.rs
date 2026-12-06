//! A baseline JPEG decoder (sequential, Huffman, 8 bits, one to three components, restart
//! markers) and the film file the intro is kept in (`video/intro.nvj`: its pictures as JPEGs).
//! Written for the Vita's intro film, whose system player never showed a picture: the pictures
//! are decoded here, on a thread of their own, and drawn as a texture. No outside code: the
//! format is the standard's (ITU T.81), and the chroma is upsampled by repetition.

use std::io::{Read, Seek, SeekFrom};

/// A decoded picture, 8 bits a channel, rows top to bottom.
pub struct Image {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22, 15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];

/// A Huffman table: the codes of up to 9 bits looked up at once, the rest by their lengths.
struct Huff {
    fast: [u16; 512],
    maxcode: [i32; 18],
    valptr: [i32; 17],
    mincode: [i32; 17],
    vals: Vec<u8>,
}

impl Huff {
    fn new(counts: &[u8; 16], vals: Vec<u8>) -> Huff {
        let mut h = Huff { fast: [0; 512], maxcode: [-1; 18], valptr: [0; 17], mincode: [0; 17], vals };
        let (mut code, mut k) = (0i32, 0usize);
        for len in 1..=16usize {
            let n = counts[len - 1] as usize;
            h.valptr[len] = k as i32;
            h.mincode[len] = code;
            for i in 0..n {
                if len <= 9 {
                    let sym = h.vals.get(k + i).copied().unwrap_or(0);
                    let base = ((code + i as i32) as usize) << (9 - len);
                    for e in 0..(1usize << (9 - len)) {
                        if let Some(slot) = h.fast.get_mut(base + e) {
                            *slot = ((len as u16) << 8) | u16::from(sym);
                        }
                    }
                }
            }
            code += n as i32;
            k += n;
            h.maxcode[len] = if n > 0 { code - 1 } else { -1 };
            code <<= 1;
        }
        h.maxcode[17] = i32::MAX;
        h
    }
}

/// The entropy-coded bits: a 0xFF byte is followed by a stuffed 0, or is a marker that ends the data.
struct Bits<'a> {
    d: &'a [u8],
    pos: usize,
    buf: u32,
    n: u32,
    /// A marker was met (the bits after it are zeros).
    marker: bool,
}

impl<'a> Bits<'a> {
    fn fill(&mut self) {
        while self.n <= 24 {
            let mut b = 0u8;
            if !self.marker && self.pos < self.d.len() {
                b = self.d[self.pos];
                if b == 0xFF {
                    match self.d.get(self.pos + 1) {
                        Some(0) => self.pos += 2,
                        _ => {
                            self.marker = true;
                            b = 0;
                        }
                    }
                } else {
                    self.pos += 1;
                }
            }
            self.buf |= u32::from(b) << (24 - self.n);
            self.n += 8;
        }
    }

    fn take(&mut self, k: u32) -> u32 {
        if k == 0 {
            return 0;
        }
        if self.n < k {
            self.fill();
        }
        let v = self.buf >> (32 - k);
        self.buf <<= k;
        self.n -= k;
        v
    }

    fn symbol(&mut self, h: &Huff) -> Result<u8, String> {
        if self.n < 16 {
            self.fill();
        }
        let look = h.fast[(self.buf >> 23) as usize];
        if look != 0 {
            let len = u32::from(look >> 8);
            self.buf <<= len;
            self.n -= len;
            return Ok(look as u8);
        }
        for len in 10..=16u32 {
            let code = (self.buf >> (32 - len)) as i32;
            if code <= h.maxcode[len as usize] {
                let k = h.valptr[len as usize] + code - h.mincode[len as usize];
                self.buf <<= len;
                self.n -= len;
                return h.vals.get(k as usize).copied().ok_or_else(|| "a Huffman code with no symbol".to_string());
            }
        }
        Err("a Huffman code that is none".into())
    }

    /// The restart marker is next: the bits left in the byte are dropped, the marker taken.
    fn restart(&mut self) {
        self.buf = 0;
        self.n = 0;
        self.marker = false;
        // To the marker (it may follow stuffed bytes), then past it.
        while self.pos + 1 < self.d.len() {
            if self.d[self.pos] == 0xFF && (0xD0..=0xD7).contains(&self.d[self.pos + 1]) {
                self.pos += 2;
                return;
            }
            self.pos += 1;
        }
    }
}

fn extend(v: u32, s: u32) -> i32 {
    if s == 0 {
        0
    } else if v < (1 << (s - 1)) {
        v as i32 - (1 << s) + 1
    } else {
        v as i32
    }
}

struct Comp {
    id: u8,
    h: usize,
    v: usize,
    tq: usize,
    dc: usize,
    ac: usize,
    pred: i32,
    /// Blocks across and down, as the MCUs cover them.
    bw: usize,
    plane: Vec<u8>,
}

/// The colour conversion's terms by the chroma value (0 to 255): red from Cr, blue from Cb, and
/// the two parts of green (kept in 16 bits of fraction).
fn colour_tables() -> ([i32; 256], [i32; 256], [i32; 256], [i32; 256]) {
    let (mut r_cr, mut b_cb, mut g_cb, mut g_cr) = ([0i32; 256], [0i32; 256], [0i32; 256], [0i32; 256]);
    for i in 0..256 {
        let c = i as i32 - 128;
        r_cr[i] = (91881 * c) >> 16;
        b_cb[i] = (116130 * c) >> 16;
        g_cb[i] = 22554 * c;
        g_cr[i] = 46802 * c;
    }
    (r_cr, b_cb, g_cb, g_cr)
}

/// The cosines of the inverse transform: `C[u][x] = c(u) / 2 cos((2x + 1) u pi / 16)`.
fn cosines() -> [[f32; 8]; 8] {
    let mut c = [[0f32; 8]; 8];
    for (u, row) in c.iter_mut().enumerate() {
        for (x, v) in row.iter_mut().enumerate() {
            let k = if u == 0 { std::f32::consts::FRAC_1_SQRT_2 } else { 1.0 };
            *v = 0.5 * k * (((2 * x + 1) as f32 * u as f32 * std::f32::consts::PI) / 16.0).cos();
        }
    }
    c
}

/// The inverse transform of a block (row-major, dequantised) into 8 x 8 bytes at `out`, a
/// plane `stride` wide; zero rows are skipped.
fn idct(f: &[f32; 64], c: &[[f32; 8]; 8], out: &mut [u8], stride: usize) {
    let mut rows = [false; 8];
    for v in 0..8 {
        rows[v] = f[v * 8..v * 8 + 8].iter().any(|&x| x != 0.0);
    }
    let any_ac = rows[1..].iter().any(|&r| r) || f[1..8].iter().any(|&x| x != 0.0);
    if !any_ac {
        let v = (f[0] * 0.125 + 128.0).round().clamp(0.0, 255.0) as u8;
        for y in 0..8 {
            out[y * stride..y * stride + 8].fill(v);
        }
        return;
    }
    let mut t = [[0f32; 8]; 8];
    for v in 0..8 {
        if !rows[v] {
            continue;
        }
        for x in 0..8 {
            let mut s = 0.0;
            for u in 0..8 {
                s += f[v * 8 + u] * c[u][x];
            }
            t[v][x] = s;
        }
    }
    for y in 0..8 {
        for x in 0..8 {
            let mut s = 128.0;
            for v in 0..8 {
                if rows[v] {
                    s += c[v][y] * t[v][x];
                }
            }
            out[y * stride + x] = s.round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// The cosines of the 4-point inverse transform that takes the 4 x 4 lowest frequencies of a block
/// to the 4 x 4 pixels of its half-size picture: `C[k][n] = a(k) cos((2n + 1) k pi / 8)`, a(0) =
/// 0.35355 and the rest 0.5 (the 8-point values scaled by one over the root of 2 a side).
fn cosines4() -> [[f32; 4]; 4] {
    let mut c = [[0f32; 4]; 4];
    for (k, row) in c.iter_mut().enumerate() {
        for (n, v) in row.iter_mut().enumerate() {
            let a = if k == 0 { 0.353_553_4 } else { 0.5 };
            *v = a * (((2 * n + 1) as f32 * k as f32 * std::f32::consts::PI) / 8.0).cos();
        }
    }
    c
}

/// The half-size transform of a block (row-major 8 x 8 coefficients, only the top-left 4 x 4
/// used) into 4 x 4 bytes at `out`.
fn idct4(f: &[f32; 64], c: &[[f32; 4]; 4], out: &mut [u8], stride: usize) {
    let mut any = false;
    for v in 0..4 {
        for u in 0..4 {
            if (u > 0 || v > 0) && f[v * 8 + u] != 0.0 {
                any = true;
            }
        }
    }
    if !any {
        let v = (f[0] * 0.125 + 128.0).round().clamp(0.0, 255.0) as u8;
        for y in 0..4 {
            out[y * stride..y * stride + 4].fill(v);
        }
        return;
    }
    let mut t = [[0f32; 4]; 4];
    for v in 0..4 {
        for x in 0..4 {
            t[v][x] = (0..4).map(|u| f[v * 8 + u] * c[u][x]).sum();
        }
    }
    for y in 0..4 {
        for x in 0..4 {
            let s: f32 = (0..4).map(|v| c[v][y] * t[v][x]).sum::<f32>() + 128.0;
            out[y * stride + x] = s.round().clamp(0.0, 255.0) as u8;
        }
    }
}

fn be16(d: &[u8], at: usize) -> Result<usize, String> {
    d.get(at..at + 2).map(|b| (usize::from(b[0]) << 8) | usize::from(b[1])).ok_or_else(|| "the file ends in a marker".to_string())
}

/// Decodes a baseline JPEG.
pub fn decode(d: &[u8]) -> Result<Image, String> {
    decode_sized(d, false)
}

/// Decodes a baseline JPEG at half its size each way (`half`): only the 4 x 4 lowest
/// frequencies of each block are transformed, which is about a third of the work.
pub fn decode_sized(d: &[u8], half: bool) -> Result<Image, String> {
    if d.len() < 4 || d[0] != 0xFF || d[1] != 0xD8 {
        return Err("not a JPEG".into());
    }
    let mut q = [[0f32; 64]; 4];
    let mut dc: [Option<Huff>; 4] = [None, None, None, None];
    let mut ac: [Option<Huff>; 4] = [None, None, None, None];
    let mut comps: Vec<Comp> = Vec::new();
    let (mut w, mut h) = (0usize, 0usize);
    let mut restart = 0usize;
    let mut at = 2;
    loop {
        while at < d.len() && d[at] != 0xFF {
            at += 1;
        }
        while at < d.len() && d[at] == 0xFF {
            at += 1;
        }
        let m = *d.get(at).ok_or("the file ends before the picture")?;
        at += 1;
        if m == 0xD9 {
            return Err("no picture data".into());
        }
        if m == 0x01 || (0xD0..=0xD8).contains(&m) {
            continue;
        }
        let len = be16(d, at)?;
        let body = d.get(at + 2..at + len).ok_or("a marker runs past the file")?;
        match m {
            0xDB => {
                let mut p = 0;
                while p < body.len() {
                    let (pq, tq) = (body[p] >> 4, usize::from(body[p] & 15));
                    p += 1;
                    if tq > 3 {
                        return Err("a quantisation table past 3".into());
                    }
                    for k in 0..64 {
                        let v = if pq == 0 {
                            *body.get(p + k).ok_or("a short quantisation table")? as f32
                        } else {
                            (usize::from(*body.get(p + 2 * k).ok_or("a short quantisation table")?) << 8 | usize::from(*body.get(p + 2 * k + 1).ok_or("a short quantisation table")?)) as f32
                        };
                        q[tq][k] = v;
                    }
                    p += if pq == 0 { 64 } else { 128 };
                }
            }
            0xC4 => {
                let mut p = 0;
                while p + 17 <= body.len() {
                    let (class, id) = (body[p] >> 4, usize::from(body[p] & 15));
                    let mut counts = [0u8; 16];
                    counts.copy_from_slice(&body[p + 1..p + 17]);
                    let n: usize = counts.iter().map(|&c| usize::from(c)).sum();
                    let vals = body.get(p + 17..p + 17 + n).ok_or("a short Huffman table")?.to_vec();
                    p += 17 + n;
                    if id > 3 {
                        return Err("a Huffman table past 3".into());
                    }
                    let t = Huff::new(&counts, vals);
                    if class == 0 {
                        dc[id] = Some(t);
                    } else {
                        ac[id] = Some(t);
                    }
                }
            }
            0xC0 | 0xC1 => {
                if body.first() != Some(&8) {
                    return Err("only 8-bit pictures".into());
                }
                h = (usize::from(body[1]) << 8) | usize::from(body[2]);
                w = (usize::from(body[3]) << 8) | usize::from(body[4]);
                let n = usize::from(body[5]);
                if w == 0 || h == 0 || !(n == 1 || n == 3) || body.len() < 6 + 3 * n {
                    return Err("a picture size or component count not handled".into());
                }
                comps = (0..n).map(|i| Comp { id: body[6 + 3 * i], h: usize::from(body[7 + 3 * i] >> 4), v: usize::from(body[7 + 3 * i] & 15), tq: usize::from(body[8 + 3 * i] & 3), dc: 0, ac: 0, pred: 0, bw: 0, plane: Vec::new() }).collect();
                if comps.iter().any(|c| c.h == 0 || c.v == 0 || c.h > 4 || c.v > 4) {
                    return Err("a sampling factor not handled".into());
                }
            }
            0xC2 | 0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return Err("only baseline (sequential Huffman) JPEG".into()),
            0xDD => restart = be16(body, 0)?,
            0xDA => {
                if comps.is_empty() {
                    return Err("a scan before the frame".into());
                }
                let ns = usize::from(body[0]);
                if ns != comps.len() {
                    return Err("only one interleaved scan".into());
                }
                for i in 0..ns {
                    let cid = body[1 + 2 * i];
                    let c = comps.iter_mut().find(|c| c.id == cid).ok_or("a scan component not in the frame")?;
                    c.dc = usize::from(body[2 + 2 * i] >> 4) & 3;
                    c.ac = usize::from(body[2 + 2 * i] & 15) & 3;
                }
                return scan(&d[at + len..], &mut comps, &q, &dc, &ac, w, h, restart, half);
            }
            _ => {}
        }
        at += len;
    }
}

#[allow(clippy::too_many_arguments)]
fn scan(data: &[u8], comps: &mut [Comp], q: &[[f32; 64]; 4], dc: &[Option<Huff>; 4], ac: &[Option<Huff>; 4], w: usize, h: usize, restart: usize, half: bool) -> Result<Image, String> {
    // The side of a block's pixels in the planes: 8, or 4 for the half-size picture.
    let bs = if half { 4 } else { 8 };
    let (hmax, vmax) = (comps.iter().map(|c| c.h).max().unwrap_or(1), comps.iter().map(|c| c.v).max().unwrap_or(1));
    let single = comps.len() == 1;
    let (mcu_w, mcu_h) = if single { (8, 8) } else { (8 * hmax, 8 * vmax) };
    let (mx, my) = (w.div_ceil(mcu_w), h.div_ceil(mcu_h));
    for c in comps.iter_mut() {
        if single {
            c.h = 1;
            c.v = 1;
        }
        c.bw = mx * c.h;
        c.plane = vec![0; c.bw * bs * my * c.v * bs];
    }
    let cos = cosines();
    let cos4 = cosines4();
    let mut bits = Bits { d: data, pos: 0, buf: 0, n: 0, marker: false };
    let mut f = [0f32; 64];
    let mut count = 0usize;
    for r in 0..my {
        for cx in 0..mx {
            if restart > 0 && count > 0 && count % restart == 0 {
                bits.restart();
                for c in comps.iter_mut() {
                    c.pred = 0;
                }
            }
            count += 1;
            for c in comps.iter_mut() {
                let (dct, act) = match (dc[c.dc].as_ref(), ac[c.ac].as_ref()) {
                    (Some(a), Some(b)) => (a, b),
                    _ => return Err("a Huffman table that was never defined".into()),
                };
                let qt = &q[c.tq];
                for by in 0..c.v {
                    for bx in 0..c.h {
                        f.fill(0.0);
                        let s = bits.symbol(dct)?;
                        let diff = extend(bits.take(u32::from(s & 15)), u32::from(s & 15));
                        c.pred += diff;
                        f[0] = c.pred as f32 * qt[0];
                        let mut k = 1;
                        while k < 64 {
                            let rs = bits.symbol(act)?;
                            let (run, size) = (usize::from(rs >> 4), u32::from(rs & 15));
                            if size == 0 {
                                if run == 15 {
                                    k += 16;
                                    continue;
                                }
                                break;
                            }
                            k += run;
                            if k > 63 {
                                break;
                            }
                            f[ZIGZAG[k]] = extend(bits.take(size), size) as f32 * qt[k];
                            k += 1;
                        }
                        let (bxx, byy) = (cx * c.h + bx, r * c.v + by);
                        let stride = c.bw * bs;
                        if half {
                            idct4(&f, &cos4, &mut c.plane[byy * bs * stride + bxx * bs..], stride);
                        } else {
                            idct(&f, &cos, &mut c.plane[byy * bs * stride + bxx * bs..], stride);
                        }
                    }
                }
            }
        }
    }
    // The planes to RGBA, a row at a time: the colour terms from tables, no division per pixel.
    let (w, h) = if half { (w.div_ceil(2), h.div_ceil(2)) } else { (w, h) };
    let mut rgba = vec![255u8; w * h * 4];
    let strides: Vec<usize> = comps.iter().map(|c| c.bw * bs).collect();
    if single {
        for y in 0..h {
            let row = &comps[0].plane[y * strides[0]..y * strides[0] + w];
            for (o, &l) in rgba[y * w * 4..(y + 1) * w * 4].chunks_exact_mut(4).zip(row) {
                o[..3].fill(l);
            }
        }
        return Ok(Image { w, h, rgba });
    }
    let (r_cr, b_cb, g_cb, g_cr) = colour_tables();
    let shift = |i: usize| -> (usize, usize) { ((hmax / comps[i].h).trailing_zeros() as usize, (vmax / comps[i].v).trailing_zeros() as usize) };
    let ((sx1, sy1), (sx2, sy2)) = (shift(1), shift(2));
    for y in 0..h {
        let yrow = &comps[0].plane[y * strides[0]..y * strides[0] + w];
        let cb_row = &comps[1].plane[(y >> sy1) * strides[1]..];
        let cr_row = &comps[2].plane[(y >> sy2) * strides[2]..];
        for (x, (o, &l)) in rgba[y * w * 4..(y + 1) * w * 4].chunks_exact_mut(4).zip(yrow).enumerate() {
            let (cb, cr) = (cb_row[x >> sx1] as usize, cr_row[x >> sx2] as usize);
            let l = i32::from(l);
            o[0] = (l + r_cr[cr]).clamp(0, 255) as u8;
            o[1] = (l - ((g_cb[cb] + g_cr[cr]) >> 16)).clamp(0, 255) as u8;
            o[2] = (l + b_cb[cb]).clamp(0, 255) as u8;
        }
    }
    Ok(Image { w, h, rgba })
}

/// The film file: `NVJ1`, then width, height, frames a second times 1000 and the number of
/// pictures (each a u32 little endian), then per picture its offset and length, then the JPEGs.
pub struct Film {
    file: std::fs::File,
    pub w: usize,
    pub h: usize,
    pub fps: f32,
    index: Vec<(u32, u32)>,
}

impl Film {
    pub fn open(path: &std::path::Path) -> Result<Film, String> {
        let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut head = [0u8; 20];
        file.read_exact(&mut head).map_err(|e| e.to_string())?;
        if &head[0..4] != b"NVJ1" {
            return Err("not a film file".into());
        }
        let u = |at: usize| u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        let (w, h, fps, n) = (u(4) as usize, u(8) as usize, u(12) as f32 / 1000.0, u(16) as usize);
        if w == 0 || h == 0 || fps <= 0.0 || n == 0 || n > 1_000_000 {
            return Err("a film header that is no good".into());
        }
        let mut raw = vec![0u8; n * 8];
        file.read_exact(&mut raw).map_err(|e| e.to_string())?;
        let index = raw.chunks_exact(8).map(|c| (u32::from_le_bytes([c[0], c[1], c[2], c[3]]), u32::from_le_bytes([c[4], c[5], c[6], c[7]]))).collect();
        Ok(Film { file, w, h, fps, index })
    }

    pub fn frames(&self) -> usize {
        self.index.len()
    }

    pub fn seconds(&self) -> f32 {
        self.index.len() as f32 / self.fps
    }

    /// Picture `i` decoded (`half`: at half its size each way, about a third of the work).
    pub fn frame(&mut self, i: usize, half: bool) -> Result<Image, String> {
        let &(off, len) = self.index.get(i).ok_or("a picture past the end")?;
        let mut jpeg = vec![0u8; len as usize];
        self.file.seek(SeekFrom::Start(u64::from(off))).map_err(|e| e.to_string())?;
        self.file.read_exact(&mut jpeg).map_err(|e| e.to_string())?;
        decode_sized(&jpeg, half)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Peak signal to noise ratio between two RGBA pictures against an RGB reference.
    fn psnr(img: &Image, rgb: &[u8]) -> f64 {
        let mut se = 0f64;
        for i in 0..img.w * img.h {
            for c in 0..3 {
                let d = f64::from(img.rgba[i * 4 + c]) - f64::from(rgb[i * 3 + c]);
                se += d * d;
            }
        }
        let mse = se / (img.w * img.h * 3) as f64;
        if mse == 0.0 {
            99.0
        } else {
            10.0 * (255.0f64 * 255.0 / mse).log10()
        }
    }

    #[test]
    fn a_420_picture_matches_the_reference_decoder() {
        let img = decode(include_bytes!("../tests/data/sample420.jpg")).expect("decode");
        assert_eq!((img.w, img.h), (98, 66));
        let p = psnr(&img, include_bytes!("../tests/data/sample420.rgb"));
        assert!(p > 30.0, "PSNR {p}");
    }

    #[test]
    fn a_444_picture_matches_the_reference_decoder() {
        let img = decode(include_bytes!("../tests/data/sample444.jpg")).expect("decode");
        assert_eq!((img.w, img.h), (64, 48));
        let p = psnr(&img, include_bytes!("../tests/data/sample444.rgb"));
        assert!(p > 38.0, "PSNR {p}");
    }

    #[test]
    fn a_half_size_picture_is_the_picture_made_smaller() {
        let full = decode(include_bytes!("../tests/data/sample420.jpg")).expect("full");
        let half = decode_sized(include_bytes!("../tests/data/sample420.jpg"), true).expect("half");
        assert_eq!((half.w, half.h), (49, 33));
        // Against the full picture averaged two by two: near (the test picture is all sharp edges and
        // text, which a truncated transform rings on: 17 dB here, 38 dB on a film picture).
        let mut se = 0f64;
        for y in 0..half.h {
            for x in 0..half.w {
                for c in 0..3 {
                    let at = |xx: usize, yy: usize| f64::from(full.rgba[(yy.min(full.h - 1) * full.w + xx.min(full.w - 1)) * 4 + c]);
                    let avg = (at(2 * x, 2 * y) + at(2 * x + 1, 2 * y) + at(2 * x, 2 * y + 1) + at(2 * x + 1, 2 * y + 1)) / 4.0;
                    let d = avg - f64::from(half.rgba[(y * half.w + x) * 4 + c]);
                    se += d * d;
                }
            }
        }
        let mse = se / (half.w * half.h * 3) as f64;
        let psnr = 10.0 * (255.0f64 * 255.0 / mse.max(1e-9)).log10();
        assert!(psnr > 15.0, "PSNR {psnr}");
        // The 444 picture too.
        let h444 = decode_sized(include_bytes!("../tests/data/sample444.jpg"), true).expect("half 444");
        assert_eq!((h444.w, h444.h), (32, 24));
    }

    #[test]
    fn garbage_is_refused() {
        assert!(decode(&[1, 2, 3, 4, 5]).is_err());
        assert!(decode(&[0xFF, 0xD8, 0xFF, 0xD9]).is_err());
        let truncated = &include_bytes!("../tests/data/sample420.jpg")[..300];
        // A short file ends in an error or in zeros, never a panic.
        let _ = decode(truncated);
    }
}
