//! Collision of a cooked cell or interior (`collision/x_y/<world>_<x>_<y>.nvx`,
//! `collision/interiors/<FormID>.nvx`): the solid Havok shapes of its static references as
//! triangles, relative to an origin. The landscape is not in it (its heights are in the cell).

use std::io;

pub const COLLISION_DIR: &str = "collision";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct CollisionFile {
    pub origin: [f32; 3],
    /// Triangles, relative to `origin`.
    pub triangles: Vec<[[f32; 3]; 3]>,
    /// How many of the last triangles are see-through: solid to bodies, passed by shots
    /// and sight (Havok's TRANSPARENT_SMALL layer: chain-link fences, grating).
    pub see_through: u32,
}

/// A cell's collision file.
pub fn cell_path(dir: &std::path::Path, world: u32, grid: (i32, i32)) -> std::path::PathBuf {
    crate::cell_path(dir, COLLISION_DIR, world, grid).with_extension("nvx")
}

/// An interior's collision file.
pub fn interior_path(dir: &std::path::Path, cell: u32) -> std::path::PathBuf {
    dir.join(COLLISION_DIR).join("interiors").join(format!("{cell:08X}.nvx"))
}

impl CollisionFile {
    pub fn to_packed(&self) -> Vec<u8> {
        let mut w = b"NVX2".to_vec();
        for v in self.origin {
            w.extend_from_slice(&v.to_le_bytes());
        }
        w.extend_from_slice(&(self.triangles.len() as u32).to_le_bytes());
        w.extend_from_slice(&self.see_through.min(self.triangles.len() as u32).to_le_bytes());
        for t in &self.triangles {
            for p in t {
                for v in p {
                    w.extend_from_slice(&v.to_le_bytes());
                }
            }
        }
        crate::pack(&w)
    }

    pub fn from_bytes(bytes: &[u8]) -> io::Result<CollisionFile> {
        let raw = crate::unpack(bytes)?;
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "collision file");
        // NVX1 (before 2026-12-02) has no see-through count.
        let v2 = raw.len() >= 24 && &raw[..4] == b"NVX2";
        if !v2 && (raw.len() < 20 || &raw[..4] != b"NVX1") {
            return Err(bad());
        }
        let f = |o: usize| f32::from_le_bytes([raw[o], raw[o + 1], raw[o + 2], raw[o + 3]]);
        let u = |o: usize| u32::from_le_bytes([raw[o], raw[o + 1], raw[o + 2], raw[o + 3]]);
        let origin = [f(4), f(8), f(12)];
        let n = u(16) as usize;
        let (see_through, start) = if v2 { (u(20), 24) } else { (0, 20) };
        if raw.len() < start + n * 36 || see_through as usize > n {
            return Err(bad());
        }
        let triangles = (0..n)
            .map(|i| {
                let o = start + i * 36;
                [[f(o), f(o + 4), f(o + 8)], [f(o + 12), f(o + 16), f(o + 20)], [f(o + 24), f(o + 28), f(o + 32)]]
            })
            .collect();
        Ok(CollisionFile { origin, triangles, see_through })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let t = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let c = CollisionFile { origin: [1.0, 2.0, 3.0], triangles: vec![t, t], see_through: 1 };
        assert_eq!(CollisionFile::from_bytes(&c.to_packed()).unwrap(), c);
    }
}
