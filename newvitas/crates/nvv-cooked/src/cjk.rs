//! The Chinese characters of a cook's text, drawn ahead (`nvv-cjkfont`, from a font of the
//! PC's own: Microsoft YaHei, SimHei or SimSun) into one alpha picture: the game's interface
//! fonts have 256 glyphs, none of them a Chinese character, so a translation's text would
//! be drawn blank (NVForever's fonts.md §2.3 draws them from a system font at run time; the
//! Vita has none it can read, so they are drawn on the PC, the ones the text uses).
//!
//! Layout (little endian):
//! ```text
//! "NVCJK1\0\0" | f32 line (the pixels the glyphs were drawn for: a line's height)
//! u32 width | u32 height | u32 n_glyphs
//! n_glyphs × (u32 char | u16 x, y, w, h (in the picture) | i16 left (from the pen),
//!             top (above the base line) | f32 advance)    in pixels at `line`
//! width × height alpha bytes, rows from the top
//! ```

use std::io::{self, Read, Write};

pub const MAGIC: &[u8; 8] = b"NVCJK1\0\0";
/// The file, under the cooked folder.
pub const FILE: &str = "ui/fonts/cjk.bin";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Glyph {
    pub ch: char,
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub left: i16,
    pub top: i16,
    pub advance: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Atlas {
    pub line: f32,
    pub width: u32,
    pub height: u32,
    pub glyphs: Vec<Glyph>,
    pub alpha: Vec<u8>,
}

/// One drawn character before packing: its mask (`w` × `h` alpha bytes) and placing.
pub struct Mask {
    pub ch: char,
    pub w: u16,
    pub h: u16,
    pub left: i16,
    pub top: i16,
    pub advance: f32,
    pub alpha: Vec<u8>,
}

impl Atlas {
    /// Packs the masks in rows (the tallest first) into a picture `width` wide, with a
    /// texel between them; None when they need more than `max_height` rows.
    pub fn pack(line: f32, mut masks: Vec<Mask>, width: u32, max_height: u32) -> Option<Atlas> {
        masks.sort_by(|a, b| b.h.cmp(&a.h).then(a.ch.cmp(&b.ch)));
        let (mut x, mut y, mut row) = (1u32, 1u32, 0u32);
        let mut placed = Vec::with_capacity(masks.len());
        for m in &masks {
            let (w, h) = (m.w as u32, m.h as u32);
            if w + 2 > width {
                return None;
            }
            if x + w + 1 > width {
                x = 1;
                y += row + 1;
                row = 0;
            }
            placed.push((x, y));
            x += w + 1;
            row = row.max(h);
        }
        let height = (y + row + 1).next_multiple_of(16);
        if height > max_height {
            return None;
        }
        let mut alpha = vec![0u8; (width * height) as usize];
        let mut glyphs = Vec::with_capacity(masks.len());
        for (m, (gx, gy)) in masks.iter().zip(placed) {
            for r in 0..m.h as usize {
                let from = r * m.w as usize;
                let to = (gy as usize + r) * width as usize + gx as usize;
                alpha[to..to + m.w as usize].copy_from_slice(&m.alpha[from..from + m.w as usize]);
            }
            glyphs.push(Glyph { ch: m.ch, x: gx as u16, y: gy as u16, w: m.w, h: m.h, left: m.left, top: m.top, advance: m.advance });
        }
        glyphs.sort_by_key(|g| g.ch);
        Some(Atlas { line, width, height, glyphs, alpha })
    }

    /// The glyph of a character, if drawn.
    pub fn glyph(&self, c: char) -> Option<&Glyph> {
        self.glyphs.binary_search_by_key(&c, |g| g.ch).ok().map(|i| &self.glyphs[i])
    }

    pub fn write(&self, w: &mut impl Write) -> io::Result<()> {
        w.write_all(MAGIC)?;
        w.write_all(&self.line.to_le_bytes())?;
        for v in [self.width, self.height, self.glyphs.len() as u32] {
            w.write_all(&v.to_le_bytes())?;
        }
        for g in &self.glyphs {
            w.write_all(&(g.ch as u32).to_le_bytes())?;
            for v in [g.x, g.y, g.w, g.h] {
                w.write_all(&v.to_le_bytes())?;
            }
            w.write_all(&g.left.to_le_bytes())?;
            w.write_all(&g.top.to_le_bytes())?;
            w.write_all(&g.advance.to_le_bytes())?;
        }
        w.write_all(&self.alpha)
    }

    pub fn read(r: &mut impl Read) -> io::Result<Atlas> {
        let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, m.to_string());
        let mut magic = [0u8; 8];
        r.read_exact(&mut magic)?;
        if &magic != MAGIC {
            return Err(bad("not a CJK glyph file"));
        }
        let mut b4 = [0u8; 4];
        let mut u32_ = |r: &mut dyn Read| -> io::Result<u32> {
            r.read_exact(&mut b4)?;
            Ok(u32::from_le_bytes(b4))
        };
        let line = f32::from_bits(u32_(r)?);
        let (width, height, n) = (u32_(r)?, u32_(r)?, u32_(r)?);
        if width == 0 || height == 0 || width > 4096 || height > 4096 || n > 65536 {
            return Err(bad("CJK glyph file: sizes out of range"));
        }
        let mut glyphs = Vec::with_capacity(n as usize);
        let mut e = [0u8; 20];
        for _ in 0..n {
            r.read_exact(&mut e)?;
            let u16_at = |o: usize| u16::from_le_bytes([e[o], e[o + 1]]);
            let ch = char::from_u32(u32::from_le_bytes([e[0], e[1], e[2], e[3]])).ok_or_else(|| bad("CJK glyph file: not a character"))?;
            let g = Glyph {
                ch,
                x: u16_at(4),
                y: u16_at(6),
                w: u16_at(8),
                h: u16_at(10),
                left: u16_at(12) as i16,
                top: u16_at(14) as i16,
                advance: f32::from_le_bytes([e[16], e[17], e[18], e[19]]),
            };
            if g.x as u32 + g.w as u32 > width || g.y as u32 + g.h as u32 > height {
                return Err(bad("CJK glyph file: a glyph outside the picture"));
            }
            glyphs.push(g);
        }
        let mut alpha = vec![0u8; (width * height) as usize];
        r.read_exact(&mut alpha)?;
        glyphs.sort_by_key(|g| g.ch);
        Ok(Atlas { line, width, height, glyphs, alpha })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(ch: char, w: u16, h: u16) -> Mask {
        Mask { ch, w, h, left: 1, top: h as i16 - 2, advance: w as f32 + 2.0, alpha: (0..w as usize * h as usize).map(|i| (i % 251) as u8 + 1).collect() }
    }

    #[test]
    fn packs_and_round_trips() {
        let masks = vec![mask('中', 30, 31), mask('文', 29, 30), mask('，', 8, 10), mask('。', 9, 9)];
        let atlas = Atlas::pack(32.0, masks, 64, 4096).unwrap();
        assert_eq!(atlas.width, 64);
        assert_eq!(atlas.height % 16, 0);
        // Each glyph's texels are where it says.
        let g = *atlas.glyph('文').unwrap();
        assert_eq!(atlas.alpha[g.y as usize * 64 + g.x as usize], 1);
        let mut bytes = Vec::new();
        atlas.write(&mut bytes).unwrap();
        let back = Atlas::read(&mut bytes.as_slice()).unwrap();
        assert_eq!(back, atlas);
        assert!(back.glyph('中').is_some() && back.glyph('A').is_none());
        // Too narrow or too short a picture.
        assert!(Atlas::pack(32.0, vec![mask('中', 70, 31)], 64, 4096).is_none());
        assert!(Atlas::pack(32.0, vec![mask('中', 30, 31), mask('文', 30, 31), mask('字', 30, 31)], 64, 48).is_none());
    }
}
