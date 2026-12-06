//! Cooked navmeshes (`nav/`): one file per exterior cell (`ext/<x>_<y>.nvn`) and per cooked
//! interior (`int/<cell>.nvn`), made by `nvv-navcook` from NVForever's nav graph
//! (`fnv_nav::NavGraph`). Every navmesh of the cell in one file: its vertices, and its
//! triangles with their ids in the cook's graph and the triangle beyond each edge (by id,
//! in this cell or a neighbouring one; [`NONE`] for an edge that leads nowhere walkable:
//! a boundary, a ledge, a door, a navmesh not cooked).
//!
//! Binary, little endian, packed (`crate::pack`): `NVN1`, vertex count u32, triangle count
//! u32, vertices (3 f32 each), triangles (id u32, 3 × vertex u16, 3 × next u32, flags u16).

use std::io;

pub const NAV_DIR: &str = "nav";
pub const NONE: u32 = u32::MAX;
const MAGIC: &[u8; 4] = b"NVN1";
const TRI_BYTES: usize = 4 + 6 + 12 + 2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavTri {
    pub id: u32,
    pub v: [u16; 3],
    pub next: [u32; 3],
    pub flags: u16,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NavFile {
    pub vertices: Vec<[f32; 3]>,
    pub tris: Vec<NavTri>,
}

/// The Mojave (WastelandNV): its cells' files keep their first names.
const MOJAVE: u32 = 0x000D_A726;

/// File of an exterior cell of worldspace `world`, relative to the cooked folder.
pub fn exterior_path(world: u32, x: i32, y: i32) -> String {
    if world == MOJAVE {
        format!("{NAV_DIR}/ext/{x}_{y}.nvn")
    } else {
        format!("{NAV_DIR}/ext/{world:08X}_{x}_{y}.nvn")
    }
}

/// File of an interior cell, relative to the cooked folder.
pub fn interior_path(cell: u32) -> String {
    format!("{NAV_DIR}/int/{cell:08X}.nvn")
}

impl NavFile {
    pub fn to_packed(&self) -> Vec<u8> {
        let mut b = Vec::with_capacity(12 + self.vertices.len() * 12 + self.tris.len() * TRI_BYTES);
        b.extend_from_slice(MAGIC);
        b.extend_from_slice(&(self.vertices.len() as u32).to_le_bytes());
        b.extend_from_slice(&(self.tris.len() as u32).to_le_bytes());
        for v in &self.vertices {
            for c in v {
                b.extend_from_slice(&c.to_le_bytes());
            }
        }
        for t in &self.tris {
            b.extend_from_slice(&t.id.to_le_bytes());
            for v in t.v {
                b.extend_from_slice(&v.to_le_bytes());
            }
            for n in t.next {
                b.extend_from_slice(&n.to_le_bytes());
            }
            b.extend_from_slice(&t.flags.to_le_bytes());
        }
        crate::pack(&b)
    }

    pub fn from_bytes(bytes: &[u8]) -> io::Result<NavFile> {
        let b = crate::unpack(bytes)?;
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "navmesh file");
        if b.len() < 12 || &b[0..4] != MAGIC {
            return Err(bad());
        }
        let u32_at = |o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        let (nv, nt) = (u32_at(4) as usize, u32_at(8) as usize);
        if b.len() != 12 + nv * 12 + nt * TRI_BYTES {
            return Err(bad());
        }
        let f32_at = |o: usize| f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        let u16_at = |o: usize| u16::from_le_bytes([b[o], b[o + 1]]);
        let vertices = (0..nv).map(|i| [f32_at(12 + i * 12), f32_at(16 + i * 12), f32_at(20 + i * 12)]).collect();
        let base = 12 + nv * 12;
        let tris = (0..nt)
            .map(|i| {
                let o = base + i * TRI_BYTES;
                NavTri {
                    id: u32_at(o),
                    v: [u16_at(o + 4), u16_at(o + 6), u16_at(o + 8)],
                    next: [u32_at(o + 10), u32_at(o + 14), u32_at(o + 18)],
                    flags: u16_at(o + 22),
                }
            })
            .collect::<Vec<_>>();
        if tris.iter().any(|t: &NavTri| t.v.iter().any(|&v| v as usize >= nv)) {
            return Err(bad());
        }
        Ok(NavFile { vertices, tris })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let f = NavFile {
            vertices: vec![[0.0, 0.0, 1.0], [100.0, 0.0, 2.0], [0.0, 100.0, 3.0]],
            tris: vec![NavTri { id: 7, v: [0, 1, 2], next: [NONE, 9, NONE], flags: 0x40 }],
        };
        assert_eq!(NavFile::from_bytes(&f.to_packed()).unwrap(), f);
        assert!(NavFile::from_bytes(b"nope").is_err());
    }
}
