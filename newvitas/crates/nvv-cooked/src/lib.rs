//! Cooked cells: everything static in one exterior cell, baked on the PC into a few GPU-ready
//! batches (one per texture, alpha mode and tier), so the Vita draws a cell in a few calls and
//! parses no NIF. Derived from the user's own game files; never distributed.
//!
//! Layout (little endian):
//! ```text
//! "NVC1" u32 version | u32 world | i32 x | i32 y | f32 origin[3]
//! u32 n_textures, then per texture: u16 len + UTF-8 file name (in the cooked tex/ folder)
//! u8 has_heights, then 33*33 f32 heights (world units) when set
//! u32 n_batches, then per batch:
//!   u16 texture (0xFFFF = none) | u8 alpha kind (0 opaque, 1 test, 2 blend) | u8 alpha ref
//!   u8 tier | 3 pad | f32 center[3] (cell-local) | f32 radius
//!   u32 n_vertices | u32 n_indices | vertices (24 B each) | u16 indices
//! ```
//! Vertex (24 B): i16 position[3] in cell-local units × 2 (0.5-unit steps, ±16384 units around
//! the origin), i16 pad, i8 normal[3] + pad (normalized), f32 uv[2], u8 colour[4].

use std::io::{self, Read, Write};

pub const MAGIC: &[u8; 4] = b"NVC1";
pub const VERSION: u32 = 1;
pub const VERTEX_BYTES: usize = 24;
/// World units per stored position step.
pub const POS_SCALE: f32 = 0.5;
pub const NO_TEXTURE: u16 = 0xFFFF;
/// `Batch::cell` for a batch that belongs to no single cell.
pub const NO_CELL: u8 = 0xFF;
pub const LAND_VERTS: usize = 33 * 33;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Tier {
    TerrainBase = 0,
    TerrainLayer = 1,
    /// Objects drawn to the fog distance.
    Large = 2,
    /// Small objects (clutter, plants), drawn only near the camera.
    Small = 3,
    /// Medium objects (bushes, groups of plants, carts), drawn to a middle distance.
    Medium = 4,
}

impl Tier {
    pub fn from_u8(v: u8) -> Tier {
        match v {
            0 => Tier::TerrainBase,
            1 => Tier::TerrainLayer,
            3 => Tier::Small,
            4 => Tier::Medium,
            _ => Tier::Large,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AlphaKind {
    Opaque = 0,
    Test = 1,
    Blend = 2,
    /// Additive (NiAlphaProperty's destination factor ONE).
    Add = 3,
}

#[derive(Clone, Debug)]
pub struct Batch {
    pub texture: u16,
    pub alpha: AlphaKind,
    pub alpha_ref: u8,
    pub tier: Tier,
    /// The batch's cell inside its square: for cooked cells the 1024-unit chunk (0..15); for
    /// LOD squares the cell an object block segment belongs to, as (dx << 2) | dy (x-major,
    /// world.md §7), or NO_CELL for the terrain.
    pub cell: u8,
    pub center: [f32; 3],
    pub radius: f32,
    pub vertices: Vec<u8>,
    pub indices: Vec<u16>,
}

impl Batch {
    pub fn vertex_count(&self) -> usize {
        self.vertices.len() / VERTEX_BYTES
    }
}

#[derive(Clone, Debug, Default)]
pub struct CookedCell {
    pub world: u32,
    pub grid: (i32, i32),
    pub origin: [f32; 3],
    pub textures: Vec<String>,
    pub heights: Option<Vec<f32>>,
    pub batches: Vec<Batch>,
}

/// Appends one vertex. `pos` is cell-local (world minus origin).
pub fn pack_vertex(out: &mut Vec<u8>, pos: [f32; 3], normal: [f32; 3], uv: [f32; 2], color: [u8; 4]) {
    for p in pos {
        let q = (p / POS_SCALE).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16;
        out.extend_from_slice(&q.to_le_bytes());
    }
    out.extend_from_slice(&0i16.to_le_bytes());
    for n in normal {
        out.push(((n.clamp(-1.0, 1.0) * 127.0).round() as i8) as u8);
    }
    out.push(0);
    out.extend_from_slice(&uv[0].to_le_bytes());
    out.extend_from_slice(&uv[1].to_le_bytes());
    out.extend_from_slice(&color);
}

/// Cell-local positions this format can hold.
pub fn fits(pos: [f32; 3]) -> bool {
    let limit = i16::MAX as f32 * POS_SCALE;
    pos.iter().all(|p| p.abs() <= limit)
}

pub fn file_name(world: u32, grid: (i32, i32)) -> String {
    format!("{world:08X}_{}_{}.nvc", grid.0, grid.1)
}

/// Folders of the cooked exterior cells and of the distant LOD squares.
pub const EXTERIOR_DIR: &str = "exterior";
pub const DISTANT_DIR: &str = "distant";

/// Cells per side of the folders a worldspace's cooked files are spread over.
pub const SHARD_CELLS: i32 = 8;

/// A cooked exterior cell's or LOD square's file: `<sub>/<x div 8>_<y div 8>/<file name>`, so
/// no folder holds more than 64 files (opening files in big folders is slow on the Vita's card).
pub fn cell_path(dir: &std::path::Path, sub: &str, world: u32, grid: (i32, i32)) -> std::path::PathBuf {
    let shard = format!("{}_{}", grid.0.div_euclid(SHARD_CELLS), grid.1.div_euclid(SHARD_CELLS));
    dir.join(sub).join(shard).join(file_name(world, grid))
}

/// Magic of a packed (zlib-compressed) cooked file: `NVZ1`, the unpacked length (u32), then the
/// zlib stream. Cooked cells pack to about 42% of their size.
const PACK_MAGIC: &[u8; 4] = b"NVZ1";

/// Packs a cooked file's bytes.
pub fn pack(bytes: &[u8]) -> Vec<u8> {
    use flate2::write::ZlibEncoder;
    let mut out = Vec::with_capacity(bytes.len() / 2 + 16);
    out.extend_from_slice(PACK_MAGIC);
    out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    let mut z = ZlibEncoder::new(out, flate2::Compression::new(6));
    z.write_all(bytes).expect("writing to memory");
    z.finish().expect("writing to memory")
}

/// The bytes of a cooked file, unpacked when it is packed.
pub fn unpack(bytes: &[u8]) -> io::Result<std::borrow::Cow<'_, [u8]>> {
    if bytes.len() < 8 || &bytes[..4] != PACK_MAGIC {
        return Ok(std::borrow::Cow::Borrowed(bytes));
    }
    let len = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let mut out = Vec::with_capacity(len);
    flate2::read::ZlibDecoder::new(&bytes[8..]).read_to_end(&mut out)?;
    if out.len() != len {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "packed file: wrong unpacked length"));
    }
    Ok(std::borrow::Cow::Owned(out))
}

/// Cells per side of a LOD square (the game's level-4 terrain chunks and object blocks).
pub const LOD_CELLS: i32 = 4;

impl CookedCell {
    pub fn write(&self, w: &mut impl Write) -> io::Result<()> {
        w.write_all(MAGIC)?;
        w.write_all(&VERSION.to_le_bytes())?;
        w.write_all(&self.world.to_le_bytes())?;
        w.write_all(&self.grid.0.to_le_bytes())?;
        w.write_all(&self.grid.1.to_le_bytes())?;
        for o in self.origin {
            w.write_all(&o.to_le_bytes())?;
        }
        w.write_all(&(self.textures.len() as u32).to_le_bytes())?;
        for t in &self.textures {
            w.write_all(&(t.len() as u16).to_le_bytes())?;
            w.write_all(t.as_bytes())?;
        }
        match &self.heights {
            Some(h) if h.len() == LAND_VERTS => {
                w.write_all(&[1])?;
                for v in h {
                    w.write_all(&v.to_le_bytes())?;
                }
            }
            _ => w.write_all(&[0])?,
        }
        w.write_all(&(self.batches.len() as u32).to_le_bytes())?;
        for b in &self.batches {
            w.write_all(&b.texture.to_le_bytes())?;
            w.write_all(&[b.alpha as u8, b.alpha_ref, b.tier as u8, b.cell, 0, 0])?;
            for c in b.center {
                w.write_all(&c.to_le_bytes())?;
            }
            w.write_all(&b.radius.to_le_bytes())?;
            w.write_all(&(b.vertex_count() as u32).to_le_bytes())?;
            w.write_all(&(b.indices.len() as u32).to_le_bytes())?;
            w.write_all(&b.vertices)?;
            for i in &b.indices {
                w.write_all(&i.to_le_bytes())?;
            }
        }
        Ok(())
    }

    /// Reads a cooked file's bytes, packed or not.
    pub fn from_bytes(bytes: &[u8]) -> io::Result<CookedCell> {
        let raw = unpack(bytes)?;
        CookedCell::read(&mut &raw[..])
    }

    /// The file bytes of this cell, packed.
    pub fn to_packed(&self) -> io::Result<Vec<u8>> {
        let mut raw = Vec::new();
        self.write(&mut raw)?;
        Ok(pack(&raw))
    }

    pub fn read(r: &mut impl Read) -> io::Result<CookedCell> {
        let bad = |m: &str| io::Error::new(io::ErrorKind::InvalidData, m.to_string());
        let mut b4 = [0u8; 4];
        let mut u32_ = |r: &mut dyn Read| -> io::Result<u32> {
            r.read_exact(&mut b4)?;
            Ok(u32::from_le_bytes(b4))
        };
        let mut magic = [0u8; 4];
        r.read_exact(&mut magic)?;
        if &magic != MAGIC {
            return Err(bad("not a cooked cell"));
        }
        if u32_(r)? != VERSION {
            return Err(bad("cooked cell version"));
        }
        let world = u32_(r)?;
        let grid = (u32_(r)? as i32, u32_(r)? as i32);
        let origin = [f32::from_bits(u32_(r)?), f32::from_bits(u32_(r)?), f32::from_bits(u32_(r)?)];
        let n_tex = u32_(r)? as usize;
        let mut textures = Vec::with_capacity(n_tex);
        for _ in 0..n_tex {
            let mut l = [0u8; 2];
            r.read_exact(&mut l)?;
            let mut s = vec![0u8; u16::from_le_bytes(l) as usize];
            r.read_exact(&mut s)?;
            textures.push(String::from_utf8(s).map_err(|_| bad("texture name"))?);
        }
        let mut flag = [0u8; 1];
        r.read_exact(&mut flag)?;
        let heights = if flag[0] == 1 {
            let mut raw = vec![0u8; LAND_VERTS * 4];
            r.read_exact(&mut raw)?;
            Some(raw.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect())
        } else {
            None
        };
        let n_batches = u32_(r)? as usize;
        let mut batches = Vec::with_capacity(n_batches);
        for _ in 0..n_batches {
            let mut head = [0u8; 8];
            r.read_exact(&mut head)?;
            let texture = u16::from_le_bytes([head[0], head[1]]);
            let alpha = match head[2] {
                1 => AlphaKind::Test,
                2 => AlphaKind::Blend,
                3 => AlphaKind::Add,
                _ => AlphaKind::Opaque,
            };
            let center = [f32::from_bits(u32_(r)?), f32::from_bits(u32_(r)?), f32::from_bits(u32_(r)?)];
            let radius = f32::from_bits(u32_(r)?);
            let nv = u32_(r)? as usize;
            let ni = u32_(r)? as usize;
            let mut vertices = vec![0u8; nv * VERTEX_BYTES];
            r.read_exact(&mut vertices)?;
            let mut raw = vec![0u8; ni * 2];
            r.read_exact(&mut raw)?;
            let indices = raw.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            batches.push(Batch { texture, alpha, alpha_ref: head[3], tier: Tier::from_u8(head[4]), cell: head[5], center, radius, vertices, indices });
        }
        Ok(CookedCell { world, grid, origin, textures, heights, batches })
    }
}

/// Folder of the cooked textures inside the cooked folder.
pub const TEXTURE_DIR: &str = "textures";

/// A cooked texture's file under the cooked folder: `textures/<first two letters>/<name>`.
/// Spread over up to 256 folders because opening a file in a folder of thousands is slow on
/// the Vita's memory card (Doc Mitchell's 146 textures took 19.6 s to read from one folder of
/// 2,188 files the first time, 1.8 s once cached).
pub fn texture_path(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let shard = name.get(..2).unwrap_or("00");
    dir.join(TEXTURE_DIR).join(shard).join(name)
}

/// A cooked texture's bytes: from the texture pack when there is one (`texpak`, made by
/// `nvv-texpak`), else from its loose file (`texture_path`).
pub fn read_texture(dir: &std::path::Path, name: &str) -> Option<Vec<u8>> {
    if let Some(b) = texpak::prefetched_texture(name) {
        return Some(b);
    }
    texpak::pack(dir).and_then(|p| p.read(name)).or_else(|| std::fs::read(texture_path(dir, name)).ok())
}

pub mod actors;
pub mod blastfx;
pub mod cjk;
pub mod text;
pub mod collision;
pub mod interiors;
pub mod loose;
pub mod objects;
pub mod nav;
pub mod sky;
pub mod texpak;
pub mod lips;
pub mod face;
pub mod water;
pub mod worlds;
pub mod game_profile;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_round_trip() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        let p = pack(&data);
        assert!(p.len() < data.len() / 4);
        assert_eq!(&unpack(&p).unwrap()[..], &data[..]);
        assert_eq!(&unpack(&data).unwrap()[..], &data[..]); // unpacked files pass through
    }

    #[test]
    fn round_trip() {
        let mut v = Vec::new();
        pack_vertex(&mut v, [1.0, -2.5, 300.0], [0.0, 0.0, 1.0], [0.25, 4.0], [1, 2, 3, 4]);
        let cell = CookedCell {
            world: 0xDA726,
            grid: (-18, 0),
            origin: [-73728.0, 0.0, 8000.0],
            textures: vec!["abc.dds".into()],
            heights: Some(vec![1.5; LAND_VERTS]),
            batches: vec![Batch {
                texture: 0,
                alpha: AlphaKind::Test,
                alpha_ref: 128,
                tier: Tier::Small,
                cell: 7,
                center: [1.0, 2.0, 3.0],
                radius: 9.0,
                vertices: v.clone(),
                indices: vec![0, 0, 0],
            }],
        };
        let mut bytes = Vec::new();
        cell.write(&mut bytes).unwrap();
        let back = CookedCell::read(&mut bytes.as_slice()).unwrap();
        assert_eq!(back.grid, (-18, 0));
        assert_eq!(back.textures, vec!["abc.dds".to_string()]);
        assert_eq!(back.batches[0].vertices, v);
        assert_eq!(back.batches[0].tier, Tier::Small);
        assert_eq!(back.batches[0].cell, 7);
        assert_eq!(back.batches[0].alpha, AlphaKind::Test);
        assert_eq!(back.heights.unwrap()[5], 1.5);
        assert_eq!(i16::from_le_bytes([v[0], v[1]]), 2); // 1.0 / 0.5
        assert_eq!(v[8] as i8, 0);
        assert_eq!(v[10] as i8, 127);
    }
}
