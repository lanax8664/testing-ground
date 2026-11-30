//! Minimal DXT1/DXT3/DXT5 decode + DDS mip stripping. std only.

pub fn decode_dxt1_block(block: &[u8]) -> [[u8; 4]; 16] {
    let c0 = u16::from_le_bytes([block[0], block[1]]);
    let c1 = u16::from_le_bytes([block[2], block[3]]);
    let bits = u32::from_le_bytes([block[4], block[5], block[6], block[7]]);
    let rgb = |c: u16| -> [u8; 3] {
        let r = (((c >> 11) & 0x1f) as u32 * 255 / 31) as u8;
        let g = (((c >> 5) & 0x3f) as u32 * 255 / 63) as u8;
        let b = ((c & 0x1f) as u32 * 255 / 31) as u8;
        [r, g, b]
    };
    let a = rgb(c0);
    let b = rgb(c1);
    let palette = if c0 > c1 {
        [
            [a[0], a[1], a[2], 255],
            [b[0], b[1], b[2], 255],
            [
                ((2 * a[0] as u16 + b[0] as u16) / 3) as u8,
                ((2 * a[1] as u16 + b[1] as u16) / 3) as u8,
                ((2 * a[2] as u16 + b[2] as u16) / 3) as u8,
                255,
            ],
            [
                ((a[0] as u16 + 2 * b[0] as u16) / 3) as u8,
                ((a[1] as u16 + 2 * b[1] as u16) / 3) as u8,
                ((a[2] as u16 + 2 * b[2] as u16) / 3) as u8,
                255,
            ],
        ]
    } else {
        [
            [a[0], a[1], a[2], 255],
            [b[0], b[1], b[2], 255],
            [
                ((a[0] as u16 + b[0] as u16) / 2) as u8,
                ((a[1] as u16 + b[1] as u16) / 2) as u8,
                ((a[2] as u16 + b[2] as u16) / 2) as u8,
                255,
            ],
            [0, 0, 0, 0],
        ]
    };
    let mut out = [[0u8; 4]; 16];
    for i in 0..16 {
        let idx = ((bits >> (i * 2)) & 3) as usize;
        out[i] = palette[idx];
    }
    out
}

pub fn decode_dxt5_block(block: &[u8]) -> [[u8; 4]; 16] {
    // alpha
    let a0 = block[0];
    let a1 = block[1];
    let mut abits: u64 = 0;
    for i in 0..6 {
        abits |= (block[2 + i] as u64) << (8 * i);
    }
    let mut alpha = [0u8; 8];
    alpha[0] = a0;
    alpha[1] = a1;
    if a0 > a1 {
        for i in 1..7 {
            alpha[i + 1] = (((7 - i) as u16 * a0 as u16 + i as u16 * a1 as u16) / 7) as u8;
        }
    } else {
        for i in 1..5 {
            alpha[i + 1] = (((5 - i) as u16 * a0 as u16 + i as u16 * a1 as u16) / 5) as u8;
        }
        alpha[6] = 0;
        alpha[7] = 255;
    }
    // color (same as DXT1 but always 4-colour)
    let c0 = u16::from_le_bytes([block[8], block[9]]);
    let c1 = u16::from_le_bytes([block[10], block[11]]);
    let bits = u32::from_le_bytes([block[12], block[13], block[14], block[15]]);
    let rgb = |c: u16| -> [u8; 3] {
        [
            (((c >> 11) & 0x1f) as u32 * 255 / 31) as u8,
            (((c >> 5) & 0x3f) as u32 * 255 / 63) as u8,
            ((c & 0x1f) as u32 * 255 / 31) as u8,
        ]
    };
    let ca = rgb(c0);
    let cb = rgb(c1);
    let palette = [
        [ca[0], ca[1], ca[2]],
        [cb[0], cb[1], cb[2]],
        [
            ((2 * ca[0] as u16 + cb[0] as u16) / 3) as u8,
            ((2 * ca[1] as u16 + cb[1] as u16) / 3) as u8,
            ((2 * ca[2] as u16 + cb[2] as u16) / 3) as u8,
        ],
        [
            ((ca[0] as u16 + 2 * cb[0] as u16) / 3) as u8,
            ((ca[1] as u16 + 2 * cb[1] as u16) / 3) as u8,
            ((ca[2] as u16 + 2 * cb[2] as u16) / 3) as u8,
        ],
    ];
    let mut out = [[0u8; 4]; 16];
    for i in 0..16 {
        let aidx = ((abits >> (i * 3)) & 7) as usize;
        let cidx = ((bits >> (i * 2)) & 3) as usize;
        out[i] = [palette[cidx][0], palette[cidx][1], palette[cidx][2], alpha[aidx]];
    }
    out
}

/// Strip mips larger than `cap`. Returns (new_width, new_height, new_mips, data).
pub fn strip_mips(
    fourcc: &str,
    width: u32,
    height: u32,
    mips: u32,
    data: &[u8],
    cap: u32,
) -> (u32, u32, u32, Vec<u8>) {
    let block_size = match fourcc {
        "DXT1" => 8usize,
        "DXT3" | "DXT5" => 16,
        _ => return (width, height, mips, data.to_vec()),
    };
    let mut w = width;
    let mut h = height;
    let mut offset = 0usize;
    let mut start_off = 0usize;
    let mut out_w = width;
    let mut out_h = height;
    let mut kept = 0u32;
    let mut found = false;
    for level in 0..mips {
        let bw = ((w + 3) / 4).max(1) as usize;
        let bh = ((h + 3) / 4).max(1) as usize;
        let size = bw * bh * block_size;
        if w.max(h) <= cap {
            if !found {
                start_off = offset;
                out_w = w;
                out_h = h;
                found = true;
            }
            kept += 1;
        }
        offset += size;
        w = (w / 2).max(1);
        h = (h / 2).max(1);
        let _ = level;
    }
    if !found {
        // no mip ≤ cap — keep whole chain
        return (width, height, mips, data.to_vec());
    }
    let end = offset.min(data.len());
    (out_w, out_h, kept, data[start_off..end].to_vec())
}

pub fn decode_mip0_rgba(
    fourcc: &str,
    width: u32,
    height: u32,
    data: &[u8],
) -> Option<Vec<u8>> {
    let block_size = match fourcc {
        "DXT1" => 8usize,
        "DXT5" | "DXT3" => 16,
        "RGBA" => {
            let need = (width * height * 4) as usize;
            if data.len() >= need {
                return Some(data[..need].to_vec());
            }
            return None;
        }
        _ => return None,
    };
    let bw = ((width + 3) / 4) as usize;
    let bh = ((height + 3) / 4) as usize;
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    for by in 0..bh {
        for bx in 0..bw {
            let off = (by * bw + bx) * block_size;
            if off + block_size > data.len() {
                return None;
            }
            let pixels = if fourcc == "DXT1" {
                decode_dxt1_block(&data[off..off + 8])
            } else {
                decode_dxt5_block(&data[off..off + 16])
            };
            for py in 0..4 {
                for px in 0..4 {
                    let x = bx * 4 + px;
                    let y = by * 4 + py;
                    if x < width as usize && y < height as usize {
                        let dst = (y * width as usize + x) * 4;
                        rgba[dst..dst + 4].copy_from_slice(&pixels[py * 4 + px]);
                    }
                }
            }
        }
    }
    Some(rgba)
}
