//! Minimal NIF (Gamebryo 20.2.0.7, user version 11, BS version 34) header/block reader.
//! Std only, no unsafe, no panics on malformed input.
use std::fmt;

#[derive(Debug)]
pub enum NifError {
    Eof { at: usize, need: usize },
    BadMagic,
    Version(u32),
    Size { block: usize, expected: u32, consumed: usize },
    Other(String),
}

impl fmt::Display for NifError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NifError::Eof { at, need } => write!(f, "Eof at {} need {}", at, need),
            NifError::BadMagic => write!(f, "BadMagic"),
            NifError::Version(v) => write!(f, "Version 0x{:08x}", v),
            NifError::Size { block, expected, consumed } => {
                write!(f, "Size block {} expected {} consumed {}", block, expected, consumed)
            }
            NifError::Other(s) => write!(f, "Other {}", s),
        }
    }
}
impl std::error::Error for NifError {}

/// Short stable name of the error variant (for histograms).
pub fn error_kind(e: &NifError) -> &'static str {
    match e {
        NifError::Eof { .. } => "Eof",
        NifError::BadMagic => "BadMagic",
        NifError::Version(_) => "Version",
        NifError::Size { .. } => "Size",
        NifError::Other(_) => "Other",
    }
}

#[derive(Debug, Clone)]
pub struct BlockInfo {
    pub type_name: String,
    pub offset: usize,
    pub size: u32,
}

#[derive(Debug, Clone)]
pub struct Nif {
    pub version: u32,
    pub user_version: u32,
    pub bs_version: u32,
    pub block_types: Vec<String>,
    pub blocks: Vec<BlockInfo>,
    pub strings: Vec<String>,
    pub roots: Vec<i32>,
    pub file_len: usize,
}

#[derive(Debug, Clone, Default)]
pub struct GeomData {
    pub num_vertices: u16,
    pub has_normals: bool,
    pub has_tangents: bool,
    pub has_colors: bool,
    pub num_uv_sets: u8,
    pub num_triangles: u32,
    pub strips: bool,
    pub bytes_positions: u32,
    pub bytes_normals: u32,
    pub bytes_tangents: u32,
    pub bytes_colors: u32,
    pub bytes_uvs: u32,
    pub bytes_indices: u32,
}

struct Rd<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Rd<'a> {
    fn new(b: &'a [u8], p: usize) -> Self {
        Rd { b, p }
    }
    fn need(&self, n: usize) -> Result<(), NifError> {
        match self.p.checked_add(n) {
            Some(e) if e <= self.b.len() => Ok(()),
            _ => Err(NifError::Eof { at: self.p, need: n }),
        }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], NifError> {
        self.need(n)?;
        let s = &self.b[self.p..self.p + n];
        self.p += n;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, NifError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, NifError> {
        let s = self.take(2)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }
    fn u32(&mut self) -> Result<u32, NifError> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn i32(&mut self) -> Result<i32, NifError> {
        Ok(self.u32()? as i32)
    }
    fn skip(&mut self, n: usize) -> Result<(), NifError> {
        self.take(n).map(|_| ())
    }
    fn skip_n(&mut self, count: usize, each: usize) -> Result<(), NifError> {
        let n = count
            .checked_mul(each)
            .ok_or_else(|| NifError::Other("length overflow".to_string()))?;
        self.skip(n)
    }
    fn sized(&mut self) -> Result<String, NifError> {
        let n = self.u32()? as usize;
        let s = self.take(n)?;
        Ok(String::from_utf8_lossy(s).into_owned())
    }
    fn left(&self) -> usize {
        self.b.len().saturating_sub(self.p)
    }
}

pub fn parse_header(bytes: &[u8]) -> Result<Nif, NifError> {
    const MAGIC: &[u8] = b"Gamebryo File Format, Version ";
    if !bytes.starts_with(MAGIC) {
        return Err(NifError::BadMagic);
    }
    let nl = bytes
        .iter()
        .take(256)
        .position(|&c| c == b'\n')
        .ok_or(NifError::BadMagic)?;
    let mut r = Rd::new(bytes, nl + 1);
    let version = r.u32()?;
    let legacy_kf = version == 0x1400_0004;
    if version < 0x1402_0005 && !legacy_kf {
        return Err(NifError::Version(version));
    }
    let _endian = r.u8()?;
    let user_version = r.u32()?;
    let num_blocks = r.u32()? as usize;
    let mut bs_version = 0u32;
    if user_version >= 3 {
        bs_version = r.u32()?;
        for _ in 0..3 {
            let n = r.u8()? as usize;
            r.skip(n)?;
        }
    }
    let nt = r.u16()? as usize;
    let mut block_types = Vec::with_capacity(nt);
    for _ in 0..nt {
        block_types.push(r.sized()?);
    }
    r.need(num_blocks.saturating_mul(if legacy_kf { 2 } else { 6 }))?;
    let mut tidx = Vec::with_capacity(num_blocks);
    for _ in 0..num_blocks {
        tidx.push((r.u16()? & 0x7FFF) as usize);
    }
    if legacy_kf {
        // 20.0.0.4 predates both the block-size array (20.2.0.5) and
        // the header string table (20.1.0.1). KF blocks are self-delimiting
        // and must be walked in file order to recover their byte ranges.
        let ng = r.u32()? as usize;
        r.skip_n(ng, 4)?;
        let header_end = r.p;
        let blocks = crate::kf::scan_legacy_blocks(bytes, header_end, &block_types, &tidx)?;
        let blocks_end = blocks
            .last()
            .map(|b| b.offset.saturating_add(b.size as usize))
            .unwrap_or(header_end);
        if blocks_end > bytes.len() {
            return Err(NifError::Other(format!(
                "legacy KF blocks end {} beyond file length {}",
                blocks_end,
                bytes.len()
            )));
        }
        let mut fr = Rd::new(bytes, blocks_end);
        let nroots = fr.u32()? as usize;
        fr.need(nroots.saturating_mul(4))?;
        let mut roots = Vec::with_capacity(nroots);
        for _ in 0..nroots {
            roots.push(fr.i32()?);
        }
        if fr.p != bytes.len() {
            return Err(NifError::Other(format!(
                "legacy KF size mismatch: blocks end {} + footer {} != file_len {}",
                blocks_end,
                fr.p - blocks_end,
                bytes.len()
            )));
        }
        return Ok(Nif {
            version,
            user_version,
            bs_version,
            block_types,
            blocks,
            strings: Vec::new(),
            roots,
            file_len: bytes.len(),
        });
    }
    let mut sizes = Vec::with_capacity(num_blocks);
    for _ in 0..num_blocks {
        sizes.push(r.u32()?);
    }
    let ns = r.u32()? as usize;
    let _max_len = r.u32()?;
    let mut strings = Vec::with_capacity(ns.min(65536));
    for _ in 0..ns {
        strings.push(r.sized()?);
    }
    let ng = r.u32()? as usize;
    r.skip_n(ng, 4)?;
    let header_end = r.p;

    let total: u64 = sizes.iter().map(|&s| s as u64).sum();
    let blocks_end = header_end as u64 + total;
    if blocks_end + 4 > bytes.len() as u64 {
        return Err(NifError::Other(format!(
            "blocks overrun file: header_end {} + blocks {} + 4 > file_len {}",
            header_end,
            total,
            bytes.len()
        )));
    }
    let mut blocks = Vec::with_capacity(num_blocks);
    let mut off = header_end;
    for i in 0..num_blocks {
        let t = tidx[i];
        let type_name = block_types
            .get(t)
            .cloned()
            .ok_or_else(|| NifError::Other(format!("block {} has bad type index {}", i, t)))?;
        blocks.push(BlockInfo { type_name, offset: off, size: sizes[i] });
        off += sizes[i] as usize;
    }
    let mut fr = Rd::new(bytes, blocks_end as usize);
    let nroots = fr.u32()? as usize;
    fr.need(nroots.saturating_mul(4))?;
    let mut roots = Vec::with_capacity(nroots);
    for _ in 0..nroots {
        roots.push(fr.i32()?);
    }
    if fr.p != bytes.len() {
        return Err(NifError::Other(format!(
            "size mismatch: header_end {} + blocks {} + footer {} != file_len {}",
            header_end,
            total,
            fr.p - blocks_end as usize,
            bytes.len()
        )));
    }
    Ok(Nif { version, user_version, bs_version, block_types, blocks, strings, roots, file_len: bytes.len() })
}

pub fn block_bytes<'a>(nif: &Nif, bytes: &'a [u8], i: usize) -> &'a [u8] {
    match nif.blocks.get(i) {
        Some(b) => {
            let s = b.offset;
            let e = s.saturating_add(b.size as usize);
            bytes.get(s..e).unwrap_or(&[])
        }
        None => &[],
    }
}

fn check_consumed(r: &Rd, len: usize) -> Result<(), NifError> {
    if r.p != len {
        Err(NifError::Size { block: 0, expected: len as u32, consumed: r.p })
    } else {
        Ok(())
    }
}

pub fn parse_geom_data(type_name: &str, block: &[u8]) -> Result<GeomData, NifError> {
    let strips = match type_name {
        "NiTriShapeData" => false,
        "NiTriStripsData" => true,
        _ => return Err(NifError::Other(format!("not geometry data: {}", type_name))),
    };
    let mut r = Rd::new(block, 0);
    let mut g = GeomData { strips, ..Default::default() };
    r.skip(4)?; // group id
    let nv = r.u16()? as usize;
    g.num_vertices = nv as u16;
    r.skip(2)?; // keep + compress flags
    if r.u8()? != 0 {
        r.skip_n(nv, 12)?;
        g.bytes_positions = (nv * 12) as u32;
    }
    let flags = r.u16()?;
    g.num_uv_sets = (flags & 1) as u8;
    let want_tangents = flags & 0x1000 != 0;
    if r.u8()? != 0 {
        g.has_normals = true;
        r.skip_n(nv, 12)?;
        g.bytes_normals = (nv * 12) as u32;
        if want_tangents {
            g.has_tangents = true;
            r.skip_n(nv, 24)?; // tangents + bitangents
            g.bytes_tangents = (nv * 24) as u32;
        }
    }
    r.skip(16)?; // center + radius
    if r.u8()? != 0 {
        g.has_colors = true;
        r.skip_n(nv, 16)?;
        g.bytes_colors = (nv * 16) as u32;
    }
    let uvn = nv * g.num_uv_sets as usize;
    r.skip_n(uvn, 8)?;
    g.bytes_uvs = (uvn * 8) as u32;
    r.skip(2 + 4)?; // consistency flags + additional data ref
    let nt = r.u16()? as u32;
    g.num_triangles = nt;
    if !strips {
        let _pts = r.u32()?;
        if r.u8()? != 0 {
            r.skip_n(nt as usize, 6)?;
            g.bytes_indices = nt * 6;
        }
        let groups = r.u16()? as usize;
        for _ in 0..groups {
            let c = r.u16()? as usize;
            r.skip_n(c, 2)?;
        }
    } else {
        let ns = r.u16()? as usize;
        let mut lens = Vec::with_capacity(ns.min(65536));
        for _ in 0..ns {
            lens.push(r.u16()? as u32);
        }
        let total: u32 = lens.iter().sum();
        if r.u8()? != 0 {
            r.skip_n(total as usize, 2)?;
            g.bytes_indices = total * 2;
        }
        g.num_triangles = lens.iter().map(|&l| l.saturating_sub(2)).sum();
    }
    check_consumed(&r, block.len())?;
    Ok(g)
}

pub fn parse_texture_set(block: &[u8]) -> Result<Vec<String>, NifError> {
    let mut r = Rd::new(block, 0);
    let n = r.i32()?;
    if n < 0 || (n as usize) > r.left() / 4 {
        return Err(NifError::Other(format!("bad texture count {}", n)));
    }
    let mut v = Vec::with_capacity(n as usize);
    for _ in 0..n {
        v.push(r.sized()?);
    }
    check_consumed(&r, block.len())?;
    Ok(v)
}

pub fn parse_bsx_flags(block: &[u8]) -> Result<u32, NifError> {
    if block.len() != 8 {
        return Err(NifError::Size { block: 0, expected: 8, consumed: block.len() });
    }
    let mut r = Rd::new(block, 0);
    let _name = r.i32()?;
    r.u32()
}

/// First i32 of an NiObjectNET-derived block is the name string index.
pub fn node_name(nif: &Nif, block: &[u8]) -> Option<String> {
    let mut r = Rd::new(block, 0);
    let idx = r.i32().ok()?;
    if idx < 0 {
        return None;
    }
    nif.strings.get(idx as usize).cloned()
}

pub mod scene;
pub mod kf; // c-136 (45-B)
pub mod spt; // c-151 (48-A) SpeedTree reader
pub mod anim;
pub mod skin;
pub mod gpu_skin; // c-269 (I4)
pub mod egm; // c-318 M3
