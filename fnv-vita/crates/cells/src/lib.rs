//! Cell load / unload + door triggers for the Vita app.
//! GL work goes through the `Gl` trait so PC unit tests can mock it.

pub mod archive;
pub mod store_cell; // c-340 S4
pub mod stream;
pub mod timing;
use std::fs;
use std::io;
use std::path::Path;

use collide::World;
use vpak::{f32_from_f16, MaterialEntry, Pak};
use timing::{CellLoadTimings, StepTimer};

// Vita's newlib `fs::read` path performs multiple small reads. For the larger
// baked cell assets, open once, size once, allocate once, and issue one read.
#[cfg(target_os = "vita")]
mod vita_file_io {
    use std::ffi::CString;
    use std::io::{self, Error, ErrorKind};
    use std::os::raw::{c_char, c_int, c_void};
    use std::path::Path;

    const SCE_O_RDONLY: c_int = 0x0001;
    const SCE_SEEK_SET: c_int = 0;
    const SCE_SEEK_END: c_int = 2;

    #[link(name = "SceIofilemgr_stub")] // c-250: no kind=static in a lib crate (search path only at final link)
    extern "C" {
        fn sceIoOpen(file: *const c_char, flags: c_int, mode: u32) -> c_int;
        fn sceIoClose(fd: c_int) -> c_int;
        fn sceIoRead(fd: c_int, buf: *mut c_void, nbyte: u32) -> c_int;
        fn sceIoLseek(fd: c_int, offset: i64, whence: c_int) -> i64;
    }

    fn vita_error(operation: &str, code: i64) -> io::Error {
        // c-314: SCE_ERROR_ERRNO_ENOENT (0x80010002) is NotFound, so callers can tell "absent" from "failed".
        let kind = if (code & 0xffff_ffff) == 0x8001_0002 { ErrorKind::NotFound } else { ErrorKind::Other };
        Error::new(kind, format!("{operation} failed ({code:#x})"))
    }

    fn read_open_file(fd: c_int) -> io::Result<Vec<u8>> {
        let end = unsafe { sceIoLseek(fd, 0, SCE_SEEK_END) };
        if end < 0 {
            return Err(vita_error("sceIoLseek(SEEK_END)", end));
        }
        let len = usize::try_from(end)
            .map_err(|_| Error::new(ErrorKind::InvalidData, "negative file size"))?;
        // sceIoRead returns a signed SceSSize, so reject sizes it cannot report.
        if len > i32::MAX as usize {
            return Err(Error::new(ErrorKind::InvalidData, "file exceeds one-read limit"));
        }
        let read_len = u32::try_from(len)
            .map_err(|_| Error::new(ErrorKind::InvalidData, "file exceeds SceSize"))?;

        let start = unsafe { sceIoLseek(fd, 0, SCE_SEEK_SET) };
        if start < 0 {
            return Err(vita_error("sceIoLseek(SEEK_SET)", start));
        }
        if start != 0 {
            return Err(Error::new(ErrorKind::InvalidData, "file seek did not return offset zero"));
        }

        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len)
            .map_err(|e| Error::new(ErrorKind::Other, format!("allocate file buffer: {e}")))?;
        bytes.resize(len, 0);

        // A single full-size call is intentional. A short read is an error,
        // not an invitation to fall back to a series of slow small reads.
        let read = unsafe { sceIoRead(fd, bytes.as_mut_ptr() as *mut c_void, read_len) };
        if read < 0 {
            return Err(vita_error("sceIoRead", read as i64));
        }
        if read as usize != len {
            return Err(Error::new(
                ErrorKind::UnexpectedEof,
                format!("short Vita read: got {read} of {len} bytes"),
            ));
        }
        Ok(bytes)
    }

    pub(super) fn read_whole(path: &Path) -> io::Result<Vec<u8>> {
        let path_text = path.to_str()
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "Vita path is not valid UTF-8"))?;
        let c_path = CString::new(path_text)
            .map_err(|_| Error::new(ErrorKind::InvalidInput, "Vita path contains NUL"))?;
        let fd = unsafe { sceIoOpen(c_path.as_ptr(), SCE_O_RDONLY, 0) };
        if fd < 0 {
            return Err(vita_error("sceIoOpen", fd as i64));
        }

        let result = read_open_file(fd);
        let close = unsafe { sceIoClose(fd) };
        match result {
            Err(error) => Err(error),
            Ok(_) if close < 0 => Err(vita_error("sceIoClose", close as i64)),
            Ok(bytes) => Ok(bytes),
        }
    }
}

/// Read a complete file. Vita uses one Sce I/O read into a pre-sized buffer;
/// host builds keep the standard-library implementation for tests.
/// c-284: cell files come from the worldspace archive (VCA1) when there is one.
pub fn read_file(path: &Path) -> io::Result<Vec<u8>> { archive::read(path, read_loose) }
/// c-284: `read_file` as UTF-8 text.
pub fn read_string(path: &Path) -> io::Result<String> {
    String::from_utf8(read_file(path)?).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}
/// c-284: existence in the archive or on disk.
pub fn file_exists(path: &Path) -> bool { archive::exists(path) }

pub(crate) fn read_whole(path: &Path) -> io::Result<Vec<u8>> { read_file(path) }

fn read_loose(path: &Path) -> io::Result<Vec<u8>> {
    #[cfg(target_os = "vita")]
    {
        vita_file_io::read_whole(path)
    }
    #[cfg(not(target_os = "vita"))]
    {
        fs::read(path)
    }
}

/// Minimal GL surface used by the cell loader.
pub trait Gl {
    fn gen_texture(&mut self) -> u32;
    fn delete_texture(&mut self, id: u32);
    fn upload_dxt_level0(
        &mut self,
        id: u32,
        fourcc: [u8; 4],
        w: u32,
        h: u32,
        data: &[u8],
    ) -> Result<(), String>;
    fn upload_rgba(&mut self, id: u32, w: u32, h: u32, data: &[u8]) -> Result<(), String>;
    fn gen_buffer(&mut self) -> u32;
    fn delete_buffer(&mut self, id: u32);
    fn buffer_data(&mut self, target_is_index: bool, id: u32, bytes: &[u8]);
    /// Clear + swap so vitaGL's GC can reclaim deleted objects.
    fn present_blank_frame(&mut self);
}

/// How many blank frames to present after deleting GL objects (vitaGL GC lag).
pub const GC_FRAMES: usize = 3;

#[derive(Clone, Debug)]
pub struct Door {
    pub form_id: u32,
    pub pos: [f32; 3],
    pub radius: f32,
    pub dest_cell: String,
    /// Destination CELL FULL name, or the destination WRLD FULL name for exterior doors.
    /// Older `.doors` sidecars fall back to `dest_cell`.
    pub dest_name: String,
    pub dest_pos: [f32; 3],
    pub dest_yaw: f32,
}

pub struct GpuChunk {
    pub vbo: u32,
    pub ibo: u32,
    pub index_count: i32,
    pub material: u32,
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
    // c-053 LOD (pack v2): the IBO holds the union of both ranges; LOD0 = [0, index_count), LOD1 = [lod1_offset, +lod1_count)
    pub lod1_offset: i32,
    pub lod1_count: i32,
    pub size_class: u8,
    pub flags: u8,
    pub far_group: u16,
    pub group_center: [f32; 3],
    /// c-053: runtime LOD tier with hysteresis (0 LOD0, 1 LOD1, 2 hidden); interior mutability → no per-frame arrays
    pub lod_state: std::cell::Cell<u8>,
}

/// c-053: index range [start, end) of a chunk covering LOD0 and LOD1 (they overlap; LOD1 may extend past LOD0).
pub fn chunk_index_span(ch: &vpak::ChunkEntry) -> (u32, u32) {
    let start = ch.first_index.min(ch.lod1_first_index);
    let end = (ch.first_index + ch.index_count).max(ch.lod1_first_index + ch.lod1_index_count);
    (start, end)
}

pub struct Cell {
    pub name: String,
    pub textures: Vec<u32>,
    pub materials: Vec<MaterialEntry>,
    pub actor_data: Vec<u8>,
    pub chunks: Vec<GpuChunk>,
    pub world: Option<World>,
    pub spawn: Option<[f32; 3]>,
    pub doors: Vec<Door>,
    pub aabb: ([f32; 3], [f32; 3]),
}

// ---------------------------------------------------------------------------
// Door file parsing
// ---------------------------------------------------------------------------
pub fn parse_doors(text: &str, log: &mut dyn FnMut(&str)) -> Vec<Door> {
    let mut out = Vec::new();
    for (lineno, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (field_text, display_text) = line.split_once('\t').unwrap_or((line, ""));
        let parts: Vec<&str> = field_text.split_whitespace().collect();
        if parts.len() < 9 {
            log(&format!(
                "doors: skip line {}: expected ≥9 fields",
                lineno + 1
            ));
            continue;
        }
        let parse_f = |s: &str| s.parse::<f32>().ok();
        // Field 4 is the destination pack key; optional trailing fields carry its display name.
        let nums: Option<Vec<f32>> = parts[..4]
            .iter()
            .chain(parts[5..9].iter())
            .map(|s| parse_f(s))
            .collect();
        match nums {
            Some(n) if n.iter().all(|v| v.is_finite()) && n[3] > 0.0 => {
                let parsed_form_id = parts.get(9).and_then(|s| u32::from_str_radix(s, 16).ok());
                let (form_id, name_tail) = match parsed_form_id {
                    Some(id) => (id, &parts[10..]),
                    None => (0, &parts[9..]),
                };
                let display_text = display_text.trim();
                let dest_name = if !display_text.is_empty() {
                    display_text.to_owned()
                } else if !name_tail.is_empty() {
                    name_tail.join(" ")
                } else {
                    parts[4].to_string()
                };
                out.push(Door {
                    form_id,
                    pos: [n[0], n[1], n[2]],
                    radius: n[3],
                    dest_cell: parts[4].to_string(),
                    dest_name,
                    dest_pos: [n[4], n[5], n[6]],
                    dest_yaw: n[7],
                });
            }
            _ => log(&format!("doors: skip line {}: bad numbers", lineno + 1)),
        }
    }
    out
}

fn parse_spawn(text: &str) -> Option<[f32; 3]> {
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let p: Vec<f32> = line
            .split_whitespace()
            .filter_map(|s| s.parse().ok())
            .collect();
        if p.len() >= 3 {
            return Some([p[0], p[1], p[2]]);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Vertex conversion (16-byte vpak → 24-byte GPU)
// ---------------------------------------------------------------------------
fn decode_chunk_vertices(pak: &Pak, ch: &vpak::ChunkEntry) -> (Vec<u8>, Vec<u8>) {
    let mut verts = Vec::with_capacity(ch.vertex_count as usize * 24);
    for v in 0..ch.vertex_count {
        let off = (ch.first_vertex + v) as usize * 16;
        if off + 16 > pak.vertices.len() {
            break;
        }
        let qx = i16::from_le_bytes([pak.vertices[off], pak.vertices[off + 1]]);
        let qy = i16::from_le_bytes([pak.vertices[off + 2], pak.vertices[off + 3]]);
        let qz = i16::from_le_bytes([pak.vertices[off + 4], pak.vertices[off + 5]]);
        let px = ch.quant_origin[0] + qx as f32 * ch.quant_scale;
        let py = ch.quant_origin[1] + qy as f32 * ch.quant_scale;
        let pz = ch.quant_origin[2] + qz as f32 * ch.quant_scale;
        let u = f32_from_f16(u16::from_le_bytes([
            pak.vertices[off + 8],
            pak.vertices[off + 9],
        ]));
        let vv = f32_from_f16(u16::from_le_bytes([
            pak.vertices[off + 10],
            pak.vertices[off + 11],
        ]));
        verts.extend_from_slice(&px.to_le_bytes());
        verts.extend_from_slice(&py.to_le_bytes());
        verts.extend_from_slice(&pz.to_le_bytes());
        verts.extend_from_slice(&u.to_le_bytes());
        verts.extend_from_slice(&vv.to_le_bytes());
        verts.extend_from_slice(&pak.vertices[off + 12..off + 16]); // rgba
    }
    let (s, e) = chunk_index_span(ch); // c-053
    let mut inds = Vec::with_capacity((e - s) as usize * 2);
    for i in s..e {
        let ioff = i as usize * 2;
        if ioff + 2 > pak.indices.len() {
            break;
        }
        inds.push(pak.indices[ioff]);
        inds.push(pak.indices[ioff + 1]);
    }
    (verts, inds)
}

// ---------------------------------------------------------------------------
// Load / unload
// ---------------------------------------------------------------------------
pub fn load_cell(
    gl: &mut dyn Gl,
    dir: &str,
    name: &str,
    log: &mut dyn FnMut(&str),
) -> Result<Cell, String> {
    load_cell_timed(gl, dir, name, log, &mut CellLoadTimings::default())
}

/// Timed variant used by the app's transition profiler. The original entry
/// point remains intact for all existing callers.
pub fn load_cell_timed(
    gl: &mut dyn Gl,
    dir: &str,
    name: &str,
    log: &mut dyn FnMut(&str),
    timings: &mut CellLoadTimings,
) -> Result<Cell, String> {
    let base = cell_dir(dir, name).join(name); // c-280: per-worldspace folders
    log(&format!("load_cell {}", base.display()));
    // --- vpak ---
    let vpak_path = base.with_extension("vpak");
    let timer = StepTimer::start();
    let read_result = read_whole(&vpak_path);
    timings.file_read += timer.elapsed();
    let bytes = read_result.map_err(|e| format!("read {}: {e}", vpak_path.display()))?;
    let timer = StepTimer::start();
    let parse_result = Pak::parse(&bytes);
    timings.parse += timer.elapsed();
    let pak = parse_result.map_err(|e| format!("parse vpak: {e:?}"))?;
    log(&format!(
        "  vpak: {} tex, {} mat, {} chunks",
        pak.textures.len(),
        pak.materials.len(),
        pak.chunks.len()
    ));

    // On any error, delete every GL object created so far (no leak on a failed load).
    let mut cell = Cell {
        name: name.to_string(),
        textures: Vec::with_capacity(pak.textures.len()),
        materials: pak.materials.clone(),
        actor_data: Vec::new(),
        chunks: Vec::with_capacity(pak.chunks.len()),
        world: None,
        spawn: None,
        doors: Vec::new(),
        aabb: ([0.0; 3], [0.0; 3]),
    };
    if let Err(e) = upload_all(gl, &pak, &mut cell, timings) {
        log(&format!("  load failed ({e}); rolling back"));
        unload_cell(gl, cell);
        return Err(e);
    }
    drop(bytes);
    load_side_files(&base, &mut cell, log, timings);
    Ok(cell)
}
fn upload_all(
    gl: &mut dyn Gl,
    pak: &Pak,
    cell: &mut Cell,
    timings: &mut CellLoadTimings,
) -> Result<(), String> {
    // textures — level 0 only (per-level compressed uploads corrupt vitaGL heap)
    let textures = &mut cell.textures;
    for (i, te) in pak.textures.iter().enumerate() {
        let id = gl.gen_texture();
        textures.push(id); // owned by the cell before upload, so rollback deletes it too
        let data = pak
            .texture_data(i)
            .ok_or_else(|| format!("missing tex data {i}"))?;
        let fourcc = te.fourcc;
        if &fourcc == b"RGBA" {
            let need = (te.width as usize) * (te.height as usize) * 4;
            let slice = if data.len() >= need {
                &data[..need]
            } else {
                data
            };
            let timer = StepTimer::start();
            let result = gl.upload_rgba(id, te.width as u32, te.height as u32, slice);
            timings.gl_rgba += timer.elapsed();
            result?;
        } else {
            // DXT1/3/5 — level 0 size
            let block = if &fourcc == b"DXT1" { 8 } else { 16 };
            let bw = ((te.width as u32 + 3) / 4).max(1);
            let bh = ((te.height as u32 + 3) / 4).max(1);
            let size = (bw * bh * block) as usize;
            let slice = if data.len() >= size {
                &data[..size]
            } else {
                data
            };
            let timer = StepTimer::start();
            let result = gl.upload_dxt_level0(id, fourcc, te.width as u32, te.height as u32, slice);
            timings.gl_dxt += timer.elapsed();
            result?;
        }
    }

    // geometry (reject out-of-range chunks instead of silently truncating: a short VBO = GPU reads garbage)
    let mut amin = [f32::MAX; 3];
    let mut amax = [f32::MIN; 3];
    for (ci, ch) in pak.chunks.iter().enumerate() {
        let vend = (ch.first_vertex as usize + ch.vertex_count as usize) * 16;
        let iend = chunk_index_span(ch).1 as usize * 2;
        if vend > pak.vertices.len() || iend > pak.indices.len() {
            return Err(format!("chunk {ci}: vertex/index range outside the pack"));
        }
        let (vbytes, ibytes) = decode_chunk_vertices(pak, ch);
        if ibytes.chunks_exact(2).any(|b| u16::from_le_bytes([b[0], b[1]]) as u32 >= ch.vertex_count) {
            return Err(format!("chunk {ci}: index >= vertex_count"));
        }
        let upload_timer = StepTimer::start();
        let vbo = gl.gen_buffer();
        let ibo = gl.gen_buffer();
        cell.chunks.push(GpuChunk {
            vbo,
            ibo,
            index_count: ch.index_count as i32,
            material: ch.material,
            aabb_min: ch.aabb_min,
            aabb_max: ch.aabb_max,
            lod1_offset: (ch.lod1_first_index - chunk_index_span(ch).0) as i32,
            lod1_count: ch.lod1_index_count as i32,
            size_class: ch.size_class,
            flags: ch.flags,
            far_group: ch.far_group,
            group_center: ch.group_center,
            lod_state: std::cell::Cell::new(0),
        });
        gl.buffer_data(false, vbo, &vbytes);
        gl.buffer_data(true, ibo, &ibytes);
        timings.gl_mesh += upload_timer.elapsed();
        for i in 0..3 {
            amin[i] = amin[i].min(ch.aabb_min[i]);
            amax[i] = amax[i].max(ch.aabb_max[i]);
        }
    }
    if !pak.chunks.is_empty() {
        cell.aabb = (amin, amax);
    }
    Ok(())
}

/// .vcol / .spawn / .doors are optional: a missing or bad file is logged, never fatal.
fn load_side_files(
    base: &Path,
    cell: &mut Cell,
    log: &mut dyn FnMut(&str),
    timings: &mut CellLoadTimings,
) {
    let p = base.with_extension("vcol");
    let timer = StepTimer::start();
    let vcol_result = read_whole(&p);
    timings.file_read += timer.elapsed();
    let timer = StepTimer::start();
    cell.world = match vcol_result {
        Ok(b) => match World::from_bytes(&b) {
            Ok(w) => {
                log(&format!("  vcol: {} tris", w.tri_count()));
                Some(w)
            }
            Err(e) => {
                log(&format!("  vcol parse fail: {e}"));
                None
            }
        },
        Err(_) => {
            log("  no .vcol");
            None
        }
    };
    timings.physics += timer.elapsed();

    let timer = StepTimer::start();
    let spawn_result = read_string(&base.with_extension("spawn"));
    timings.file_read += timer.elapsed();
    let timer = StepTimer::start();
    cell.spawn = spawn_result.ok().and_then(|t| parse_spawn(&t));
    timings.sidecars += timer.elapsed();

    let timer = StepTimer::start();
    let doors_result = read_string(&base.with_extension("doors"));
    timings.file_read += timer.elapsed();
    let timer = StepTimer::start();
    cell.doors = match doors_result {
        Ok(t) => parse_doors(&t, log),
        Err(_) => {
            log("  no .doors");
            Vec::new()
        }
    };
    timings.sidecars += timer.elapsed();
    log(&format!("  spawn: {:?}, doors: {}", cell.spawn, cell.doors.len()));
}

/// c-036: delete a cell's GL objects WITHOUT blank frames (streaming: normal frames keep running, so vitaGL's GC still drains).
pub fn delete_cell_gl(gl: &mut dyn Gl, cell: Cell) {
    for id in cell.textures { gl.delete_texture(id); }
    for ch in cell.chunks { gl.delete_buffer(ch.vbo); gl.delete_buffer(ch.ibo); }
}

pub fn unload_cell(gl: &mut dyn Gl, cell: Cell) {
    for id in cell.textures {
        gl.delete_texture(id);
    }
    for ch in cell.chunks {
        gl.delete_buffer(ch.vbo);
        gl.delete_buffer(ch.ibo);
    }
    // let vitaGL's GC drain
    for _ in 0..GC_FRAMES {
        gl.present_blank_frame();
    }
    // Cell dropped here — CPU copies freed
}

pub fn door_hit(cell: &Cell, feet: [f32; 3]) -> Option<&Door> {
    for d in &cell.doors {
        let dx = feet[0] - d.pos[0];
        let dy = feet[1] - d.pos[1];
        let dz = feet[2] - d.pos[2];
        if dx * dx + dy * dy + dz * dz <= d.radius * d.radius {
            return Some(d);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Tests (PC)
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    pub(crate) struct MockGl {
        pub(crate) live_tex: HashSet<u32>,
        pub(crate) live_buf: HashSet<u32>,
        next_id: u32,
        pub(crate) frames: u32,
        pub(crate) fail_dxt_after: Option<u32>, // fail the Nth DXT upload (rollback test)
    }
    impl MockGl {
        pub(crate) fn new() -> Self {
            Self {
                live_tex: HashSet::new(),
                live_buf: HashSet::new(),
                next_id: 1,
                frames: 0,
                fail_dxt_after: None,
            }
        }
    }
    impl Gl for MockGl {
        fn gen_texture(&mut self) -> u32 {
            let id = self.next_id;
            self.next_id += 1;
            self.live_tex.insert(id);
            id
        }
        fn delete_texture(&mut self, id: u32) {
            self.live_tex.remove(&id);
        }
        fn upload_dxt_level0(
            &mut self,
            _id: u32,
            _fourcc: [u8; 4],
            _w: u32,
            _h: u32,
            _data: &[u8],
        ) -> Result<(), String> {
            if let Some(n) = self.fail_dxt_after.as_mut() {
                if *n == 0 { return Err("mock upload failure".into()); }
                *n -= 1;
            }
            Ok(())
        }
        fn upload_rgba(
            &mut self,
            _id: u32,
            _w: u32,
            _h: u32,
            _data: &[u8],
        ) -> Result<(), String> {
            Ok(())
        }
        fn gen_buffer(&mut self) -> u32 {
            let id = self.next_id;
            self.next_id += 1;
            self.live_buf.insert(id);
            id
        }
        fn delete_buffer(&mut self, id: u32) {
            self.live_buf.remove(&id);
        }
        fn buffer_data(&mut self, _idx: bool, _id: u32, _bytes: &[u8]) {}
        fn present_blank_frame(&mut self) {
            self.frames += 1;
        }
    }

    #[test]
    fn doors_parse_and_hit() {
        let text = "\
# comment
10 20 30 80 GSGeneralStore 1 2 3 1.57 Goodsprings General Store
bad line
40 50 60 5 OtherCell 0 0 0 0
";
        let mut logs = Vec::new();
        let mut log = |s: &str| logs.push(s.to_string());
        let doors = parse_doors(text, &mut log);
        assert_eq!(doors.len(), 2);
        assert_eq!(doors[0].dest_cell, "GSGeneralStore");
        assert_eq!(doors[0].dest_name, "Goodsprings General Store");
        assert_eq!(doors[1].dest_name, "OtherCell"); // old nine-field lines remain valid
        assert!(logs.iter().any(|l| l.contains("skip")));
        let cell = Cell {
            name: "t".into(),
            textures: vec![],
            materials: vec![],
            actor_data: vec![],
            chunks: vec![],
            world: None,
            spawn: None,
            doors,
            aabb: ([0.0; 3], [0.0; 3]),
        };
        assert!(door_hit(&cell, [10.0, 20.0, 30.0]).is_some());
        assert!(door_hit(&cell, [1000.0, 1000.0, 1000.0]).is_none());
    }

    #[test]
    fn load_unload_cleans_gl() {
        // Prefer a real bake artefact if present; otherwise synthesise nothing
        // and just verify the mock accounting path via a minimal empty cell.
        let dir = "../../../logs/bake";
        let name = "GSGeneralStore";
        let path = Path::new(dir).join(format!("{name}.vpak"));
        if !path.exists() {
            // no artefact — still test unload accounting with a hand-built cell
            let mut gl = MockGl::new();
            let tex = gl.gen_texture();
            let vbo = gl.gen_buffer();
            let ibo = gl.gen_buffer();
            let cell = Cell {
                name: "fake".into(),
                textures: vec![tex],
                materials: vec![],
                actor_data: Vec::new(),
                chunks: vec![GpuChunk {
                    vbo,
                    ibo,
                    index_count: 0,
                    material: 0,
                    aabb_min: [0.0; 3],
                    aabb_max: [1.0; 3],
                    lod1_offset: 0,
                    lod1_count: 0,
                    size_class: vpak::CLASS_NONE,
                    flags: 0,
                    far_group: vpak::FAR_NONE,
                    group_center: [0.5; 3],
                    lod_state: std::cell::Cell::new(0),
                }],
                world: None,
                spawn: None,
                doors: vec![],
                aabb: ([0.0; 3], [1.0; 3]),
            };
            unload_cell(&mut gl, cell);
            assert!(gl.live_tex.is_empty());
            assert!(gl.live_buf.is_empty());
            assert!(gl.frames >= GC_FRAMES as u32);
            return;
        }
        let mut gl = MockGl::new();
        let mut logs = Vec::new();
        let mut log = |s: &str| logs.push(s.to_string());
        let cell = load_cell(&mut gl, dir, name, &mut log).expect("load");
        assert!(!cell.textures.is_empty() || !cell.chunks.is_empty());
        unload_cell(&mut gl, cell);
        assert!(gl.live_tex.is_empty(), "textures leaked");
        assert!(gl.live_buf.is_empty(), "buffers leaked");
        assert!(gl.frames >= GC_FRAMES as u32);
    }
}

#[cfg(test)]
mod tests_r11 {
    //! Claude's additions: real-pack load/unload, rollback on a failed upload, door parsing edge cases.
    use super::*;

    const DIR: &str = "../../../logs/bake";

    #[test]
    fn door_fields_and_malformed_lines() {
        let text = "# x\n1 2 3 80 GSGeneralStore 4 5 6 1.5\n1 2 3 80 OnlyEightFields 4 5 6\nnan 2 3 80 C 4 5 6 0\n1 2 3 -5 C 4 5 6 0\n";
        let mut logs = Vec::new();
        let d = parse_doors(text, &mut |s: &str| logs.push(s.to_string()));
        assert_eq!(d.len(), 1, "{logs:?}");
        assert_eq!((d[0].pos, d[0].radius, d[0].dest_cell.as_str(), d[0].dest_pos, d[0].dest_yaw),
                   ([1., 2., 3.], 80., "GSGeneralStore", [4., 5., 6.], 1.5));
        assert_eq!(logs.len(), 3, "{logs:?}");
    }

    #[test]
    fn real_packs_load_unload_and_rollback() {
        use super::tests::MockGl;
        let mut seen = 0;
        for name in ["GSDocMitchellHouse", "GSGeneralStore", "GSProspectorSaloonInterior"] {
            if !Path::new(DIR).join(format!("{name}.vpak")).exists() { continue; }
            seen += 1;
            let mut gl = MockGl::new();
            let cell = load_cell(&mut gl, DIR, name, &mut |_| {}).expect("load");
            assert!(!cell.textures.is_empty() && !cell.chunks.is_empty() && cell.world.is_some() && cell.spawn.is_some(), "{name}");
            assert_eq!(gl.live_tex.len(), cell.textures.len());
            unload_cell(&mut gl, cell);
            assert!(gl.live_tex.is_empty() && gl.live_buf.is_empty(), "{name} leaked");
            assert_eq!(gl.frames, GC_FRAMES as u32);
            // fail half way through the texture uploads: nothing may stay alive
            let mut gl = MockGl::new();
            gl.fail_dxt_after = Some(5);
            let mut logs = Vec::new();
            assert!(load_cell(&mut gl, DIR, name, &mut |s| logs.push(s.to_string())).is_err());
            assert!(gl.live_tex.is_empty() && gl.live_buf.is_empty(), "{name} leaked on failed load");
            assert!(logs.iter().any(|l| l.contains("rolling back")));
        }
        if seen == 0 { eprintln!("SKIP: no baked packs in {DIR}"); }
    }
}

/// Claude (round 15 reconcile): the `stream::PackDecoder` for our real pack format. Same validation as `upload_all`
/// (texture level-0 sizes, chunk ranges, index < vertex_count), but it only copies bytes into owned vectors: no GL.
pub struct VpakDecoder;
impl stream::PackDecoder for VpakDecoder {
    fn decode_vpak(&self, bytes: &[u8]) -> Result<stream::CpuRender, String> {
        let pak = Pak::parse(bytes).map_err(|e| format!("parse vpak: {e:?}"))?;
        let mut textures = Vec::with_capacity(pak.textures.len());
        for (i, te) in pak.textures.iter().enumerate() {
            let data = pak.texture_data(i).ok_or_else(|| format!("missing tex data {i}"))?;
            let (w, h) = (te.width as u32, te.height as u32);
            if &te.fourcc == b"RGBA" {
                let need = (w * h * 4) as usize;
                textures.push(stream::CpuTexture::Rgba { width: w, height: h, bytes: data[..need.min(data.len())].to_vec() });
            } else {
                let block = if &te.fourcc == b"DXT1" { 8 } else { 16 };
                let size = (((w + 3) / 4).max(1) * ((h + 3) / 4).max(1) * block) as usize;
                textures.push(stream::CpuTexture::Dxt { fmt: u32::from_le_bytes(te.fourcc), width: w, height: h, bytes: data[..size.min(data.len())].to_vec() });
            }
        }
        let (mut amin, mut amax) = ([f32::MAX; 3], [f32::MIN; 3]);
        let mut chunks = Vec::with_capacity(pak.chunks.len());
        for (ci, ch) in pak.chunks.iter().enumerate() {
            let vend = (ch.first_vertex as usize + ch.vertex_count as usize) * 16;
            let iend = chunk_index_span(ch).1 as usize * 2;
            if vend > pak.vertices.len() || iend > pak.indices.len() { return Err(format!("chunk {ci}: range outside the pack")); }
            let (vertices, indices) = decode_chunk_vertices(&pak, ch);
            if indices.chunks_exact(2).any(|b| u16::from_le_bytes([b[0], b[1]]) as u32 >= ch.vertex_count) { return Err(format!("chunk {ci}: index >= vertex_count")); }
            for k in 0..3 { amin[k] = amin[k].min(ch.aabb_min[k]); amax[k] = amax[k].max(ch.aabb_max[k]); }
            chunks.push(stream::CpuChunk { vertices, indices, index_count: ch.index_count as i32, material: ch.material, aabb_min: ch.aabb_min, aabb_max: ch.aabb_max, lod1_offset: (ch.lod1_first_index - chunk_index_span(ch).0) as i32, lod1_count: ch.lod1_index_count as i32, size_class: ch.size_class, flags: ch.flags, far_group: ch.far_group, group_center: ch.group_center });
        }
        let aabb = if chunks.is_empty() { ([0.0; 3], [0.0; 3]) } else { (amin, amax) };
        Ok(stream::CpuRender { textures, materials: pak.materials.clone(), chunks, aabb })
    }
    fn decode_doors(&self, bytes: &[u8]) -> Result<Vec<Door>, String> {
        Ok(parse_doors(&String::from_utf8_lossy(bytes), &mut |_| {}))
    }
    fn decode_spawn(&self, bytes: &[u8]) -> Result<Option<[f32; 3]>, String> {
        Ok(parse_spawn(&String::from_utf8_lossy(bytes)))
    }
}

#[cfg(all(test, not(target_os = "vita")))]
mod read_whole_tests {
    use super::read_whole;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static NEXT_TEST_FILE: AtomicUsize = AtomicUsize::new(0);

    fn test_path() -> PathBuf {
        let id = NEXT_TEST_FILE.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "fnv_cells_read_whole_{}_{}.bin",
            std::process::id(),
            id,
        ))
    }

    #[test]
    fn reads_entire_binary_file_empty_file_and_missing_file() {
        let path = test_path();
        // Larger than a typical small stdio buffer, with non-text bytes and a
        // deterministic pattern so truncation or accidental text handling is visible.
        let expected: Vec<u8> = (0..1_048_579usize)
            .map(|i| ((i * 37 + i / 251) & 0xff) as u8)
            .collect();
        fs::write(&path, &expected).unwrap();
        assert_eq!(read_whole(&path).unwrap(), expected);

        let empty = path.with_extension("empty");
        fs::write(&empty, b"").unwrap();
        assert!(read_whole(&empty).unwrap().is_empty());

        let missing = path.with_extension("missing");
        assert_eq!(read_whole(&missing).unwrap_err().kind(), std::io::ErrorKind::NotFound);

        fs::remove_file(path).unwrap();
        fs::remove_file(empty).unwrap();
    }
}

/// c-280: an exterior grid cell `<World>_<x>_<y>` → its worldspace name.
pub fn exterior_world(name: &str) -> Option<&str> {
    let mut parts = name.rsplitn(3, '_');
    parts.next()?.parse::<i32>().ok()?;
    parts.next()?.parse::<i32>().ok()?;
    parts.next().filter(|world| !world.is_empty())
}

/// c-280: folder that holds a cell's files. Exterior cells may live in a
/// per-worldspace subfolder (`<dir>/<World>/`) so the card never holds tens of
/// thousands of files in one folder (exFAT scans a folder on every lookup); the
/// subfolder check runs once per worldspace and is cached. Interiors stay flat.
pub fn cell_dir(dir: &str, name: &str) -> std::path::PathBuf {
    use std::sync::Mutex;
    static KNOWN: Mutex<Vec<(String, bool)>> = Mutex::new(Vec::new());
    let base = std::path::PathBuf::from(dir);
    let Some(world) = exterior_world(name) else { return base };
    let key = format!("{dir}/{world}");
    let mut known = KNOWN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let has = match known.iter().find(|(k, _)| *k == key) {
        Some((_, has)) => *has,
        None => {
            let has = base.join(world).is_dir() || archive::has_archive(&base.join(world)); // c-284
            known.push((key, has));
            has
        }
    };
    if has { base.join(world) } else { base }
}
pub mod asset_cache; // c-327 R1 shared ASIX store reader
