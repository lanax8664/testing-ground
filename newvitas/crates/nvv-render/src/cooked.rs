//! Cooked cells on the GPU.
//!
//! - [`CookedScene`]: a fixed block loaded at once (PC preview, tests).
//! - [`CookedWorld`]: cells streamed around the camera. A worker reads and parses a cell file
//!   and the textures it names that are not loaded yet; the main thread (the only one allowed to
//!   call GL) uploads batches under a time budget per frame; cells beyond the unload ring are
//!   freed.
//!
//! Drawing culls per batch (frustum and distance by tier: small, medium, large).

use crate::{GpuPart, Lighting, Renderer};
use glam::{Mat4, Vec3, Vec4};
use nvv_cooked::{AlphaKind, CookedCell, Tier};
use nvv_mesh::Alpha;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub struct Batch {
    pub part: GpuPart,
    pub tier: Tier,
    /// The cooked batch's cell byte (LOD squares: the cell of an object block segment).
    pub cell: u8,
    pub center: Vec3,
    pub radius: f32,
}

pub struct Cell {
    pub grid: (i32, i32),
    pub matrix: Mat4,
    pub batches: Vec<Batch>,
    /// Unique texture slots retained by this cell (released when the cell is freed).
    tex_ids: Vec<usize>,
    /// Vertex + index bytes uploaded for this cell.
    pub gpu_bytes: usize,
    heights: Option<Vec<f32>>,
}

#[derive(Default, Clone, Debug)]
pub struct CookedStats {
    pub cells: usize,
    pub cells_missing: usize,
    pub batches: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub file_bytes: usize,
    pub textures: usize,
    pub textures_missing: usize,
    pub texture_bytes: usize,
    pub ms: f32,
}

/// Where cooked cells live: `<dir>/cells/*.nvc`, `<dir>/tex/*.dds`.
pub fn available(dir: &Path) -> bool {
    dir.join(nvv_cooked::EXTERIOR_DIR).is_dir() && dir.join(nvv_cooked::TEXTURE_DIR).is_dir()
}

fn to_alpha(b: &nvv_cooked::Batch) -> Alpha {
    match b.alpha {
        AlphaKind::Opaque => Alpha::Opaque,
        AlphaKind::Test => Alpha::Test(b.alpha_ref),
        AlphaKind::Blend => Alpha::Blend,
        AlphaKind::Add => Alpha::Add,
    }
}

/// Uploads a texture file already read (falling back to disk if evicted between read and
/// upload, or marks it missing); returns its index.
fn texture_from(r: &mut Renderer, dir: &Path, name: &str, data: Option<&[u8]>, streamed: bool, st: &mut CookedStats) -> Option<usize> {
    let known = if streamed { r.textures.lookup_shared(name) } else { r.textures.lookup(name) };
    if let Some(known) = known {
        return known;
    }
    let fallback = if data.is_none() { nvv_cooked::read_texture(dir, name) } else { None };
    let bytes = data.or(fallback.as_deref());
    match bytes {
        Some(bytes) => {
            let before = r.textures.bytes;
            let id = if streamed {
                r.textures.load_dds_streamed(&r.gl, name, bytes, 0)
            } else {
                r.textures.load_dds(&r.gl, name, bytes, 0)
            };
            match id {
                Some(_) => {
                    st.textures += 1;
                    st.texture_bytes += r.textures.bytes.saturating_sub(before);
                }
                None => st.textures_missing += 1,
            }
            id
        }
        None => {
            r.textures.mark_missing(name);
            st.textures_missing += 1;
            None
        }
    }
}

fn retain_cell_textures(r: &mut Renderer, ids: &[Option<usize>]) -> Vec<usize> {
    let mut retained: Vec<usize> = ids.iter().flatten().copied().collect();
    retained.sort_unstable();
    retained.dedup();
    for &id in &retained {
        r.textures.retain(id);
    }
    retained
}

fn free_cell(r: &mut Renderer, cell: Cell) {
    for b in cell.batches {
        r.delete_part(b.part);
    }
    for id in cell.tex_ids {
        r.textures.release(id);
    }
}

fn new_cell(cooked: &CookedCell) -> Cell {
    let origin = Vec3::from(cooked.origin);
    Cell {
        grid: cooked.grid,
        matrix: Mat4::from_translation(origin) * Mat4::from_scale(Vec3::splat(nvv_cooked::POS_SCALE)),
        batches: Vec::with_capacity(cooked.batches.len()),
        tex_ids: Vec::new(),
        gpu_bytes: 0,
        heights: cooked.heights.clone(),
    }
}

/// LAND uses world-space repeats. Removing a whole number of tiles per batch preserves
/// GL_REPEAT and the mip derivatives while keeping fractional UVs precise on the Vita.
fn rebase_land_uvs(vertices: &mut [u8]) {
    const UV: usize = 12;
    const STRIDE: usize = nvv_cooked::VERTEX_BYTES;
    let Some(first) = vertices.get(..STRIDE) else { return };
    let uv = |vertex: &[u8], axis: usize| f32::from_le_bytes(vertex[axis..axis + 4].try_into().unwrap());
    let origin = [uv(first, UV).floor(), uv(first, UV + 4).floor()];
    for vertex in vertices.chunks_exact_mut(STRIDE) {
        for (axis, tile) in origin.iter().enumerate() {
            let offset = UV + axis * 4;
            let local = uv(vertex, offset) - tile;
            vertex[offset..offset + 4].copy_from_slice(&local.to_le_bytes());
        }
    }
}

fn upload_batch(r: &mut Renderer, cell: &mut Cell, origin: Vec3, b: &nvv_cooked::Batch, tex_ids: &[Option<usize>], st: &mut CookedStats) {
    let texture = tex_ids.get(b.texture as usize).copied().flatten();
    if let Ok(part) = r.upload_cooked(&b.vertices, &b.indices, texture, to_alpha(b)) {
        st.batches += 1;
        st.vertices += b.vertex_count();
        st.triangles += b.indices.len() / 3;
        cell.gpu_bytes += b.vertices.len() + b.indices.len() * 2;
        cell.batches.push(Batch { part, tier: b.tier, cell: b.cell, center: origin + Vec3::from(b.center), radius: b.radius });
    }
}

#[derive(Default)]
pub struct CookedScene {
    pub cells: Vec<Cell>,
    pub stats: CookedStats,
}

impl CookedScene {
    pub fn load(r: &mut Renderer, dir: &Path, world: u32, centre: (i32, i32), radius: i32) -> CookedScene {
        let t = Instant::now();
        let mut scene = CookedScene::default();
        let mut st = CookedStats::default();
        for dy in -radius..=radius {
            for dx in -radius..=radius {
                let grid = (centre.0 + dx, centre.1 + dy);
                let Some(load) = read_cell(dir, world, grid, None) else {
                    st.cells_missing += 1;
                    continue;
                };
                st.file_bytes += load.file_bytes;
                let tex_ids: Vec<Option<usize>> = load
                    .cooked
                    .textures
                    .iter()
                    .map(|n| {
                        let data = load.textures.iter().find(|(name, _)| name == n).and_then(|(_, d)| d.as_deref());
                        texture_from(r, dir, n, data, false, &mut st)
                    })
                    .collect();
                let mut cell = new_cell(&load.cooked);
                let origin = Vec3::from(load.cooked.origin);
                for b in &load.cooked.batches {
                    upload_batch(r, &mut cell, origin, b, &tex_ids, &mut st);
                }
                st.cells += 1;
                scene.cells.push(cell);
            }
        }
        st.ms = t.elapsed().as_secs_f32() * 1000.0;
        scene.stats = st;
        scene
    }

    pub fn height_at(&self, x: f32, y: f32) -> Option<f32> {
        height_in(self.cells.iter(), x, y)
    }

    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, camera: Vec3, light: &Lighting, clear: [f32; 4], small_distance: f32) {
        draw_cells(self.cells.iter(), r, viewproj, camera, light, clear, small_distance);
    }

    /// A cooked interior (`interiors/<FormID>.nvc`), read and uploaded whole on this thread;
    /// None when it has no file.
    pub fn load_interior(r: &mut Renderer, dir: &Path, cell: u32) -> Option<CookedScene> {
        let t = Instant::now();
        let bytes = std::fs::read(dir.join("interiors").join(nvv_cooked::interiors::file_name(cell))).ok()?;
        let cooked = CookedCell::from_bytes(&bytes).ok()?;
        let mut st = CookedStats { file_bytes: bytes.len(), ..Default::default() };
        let tex_ids: Vec<Option<usize>> = cooked
            .textures
            .iter()
            .map(|n| {
                if let Some(known) = r.textures.lookup_shared(n) {
                    return known;
                }
                let data = nvv_cooked::read_texture(dir, n);
                texture_from(r, dir, n, data.as_deref(), true, &mut st)
            })
            .collect();
        let mut c = new_cell(&cooked);
        c.tex_ids = retain_cell_textures(r, &tex_ids);
        let origin = Vec3::from(cooked.origin);
        for b in &cooked.batches {
            upload_batch(r, &mut c, origin, b, &tex_ids, &mut st);
        }
        st.cells = 1;
        st.ms = t.elapsed().as_secs_f32() * 1000.0;
        Some(CookedScene { cells: vec![c], stats: st })
    }

    /// GPU bytes of the scene's vertex and index buffers.
    pub fn gpu_bytes(&self) -> usize {
        self.cells.iter().map(|c| c.gpu_bytes).sum()
    }

    /// Frees the scene's buffers and releases its streamed textures.
    pub fn free(self, r: &mut Renderer) {
        for c in self.cells {
            free_cell(r, c);
        }
        r.textures.prune(&r.gl, r.textures.budget_bytes);
    }
}

/// A cell file and the texture files it names, read off the main thread.
pub struct CellLoad {
    pub grid: (i32, i32),
    pub cooked: CookedCell,
    /// (name, bytes) for textures not known to be loaded when the read started.
    pub textures: Vec<(String, Option<Vec<u8>>)>,
    pub file_bytes: usize,
    pub read_ms: f32,
}

/// Reads and parses one cooked cell; None when there is no file for it (or it is damaged).
pub fn read_cell(dir: &Path, world: u32, grid: (i32, i32), known: Option<&Mutex<HashSet<String>>>) -> Option<CellLoad> {
    read_in(dir, nvv_cooked::EXTERIOR_DIR, world, grid, known)
}

/// As [`read_cell`], from a sub-folder of the cooked folder (`cells` or `lod`).
pub fn read_in(dir: &Path, sub: &str, world: u32, grid: (i32, i32), known: Option<&Mutex<HashSet<String>>>) -> Option<CellLoad> {
    read_path(dir, &nvv_cooked::cell_path(dir, sub, world, grid), grid, known)
}

/// Texture files are read by this many threads at once: opening many small files one after
/// the other on the memory card is what makes a cell slow to read.
const TEXTURE_READERS: usize = 3;
/// A texture reader thread's stack: a file read and a Vec, far below the 2 MiB default.
const READER_STACK: usize = 128 * 1024;

/// Reads one cooked file of `dir/sub` and the textures it names that are not `known`.
fn read_path(dir: &Path, path: &Path, grid: (i32, i32), known: Option<&Mutex<HashSet<String>>>) -> Option<CellLoad> {
    let t = Instant::now();
    let bytes = std::fs::read(path).ok()?;
    let mut cooked = CookedCell::from_bytes(&bytes).ok()?;
    if cooked.heights.is_some() {
        for batch in &mut cooked.batches {
            if matches!(batch.tier, Tier::TerrainBase | Tier::TerrainLayer) {
                rebase_land_uvs(&mut batch.vertices);
            }
        }
    }
    let names: Vec<&String> = cooked.textures.iter().filter(|n| !known.is_some_and(|k| k.lock().unwrap().contains(*n))).collect();
    let read = |chunk: &[&String]| -> Vec<(String, Option<Vec<u8>>)> { chunk.iter().map(|n| ((*n).clone(), nvv_cooked::read_texture(dir, n))).collect() };
    let textures = if names.len() < 8 {
        read(&names)
    } else {
        // The readers on small stacks (a file read needs little), and a chunk read here
        // when its thread cannot be made: three cells read at once made nine threads with
        // the default 2 MiB stacks, more than the Vita had left at boot, and the failed
        // thread aborted the run (crash dump 2026-11-29 19:08).
        let per = names.len().div_ceil(TEXTURE_READERS);
        std::thread::scope(|s| {
            let mut here = Vec::new();
            let mut handles = Vec::new();
            for c in names.chunks(per) {
                match std::thread::Builder::new().name("nv_texread".into()).stack_size(READER_STACK).spawn_scoped(s, move || read(c)) {
                    Ok(h) => handles.push(h),
                    Err(_) => here.extend(read(c)),
                }
            }
            here.extend(handles.into_iter().flat_map(|h| h.join().unwrap_or_default()));
            here
        })
    };
    Some(CellLoad { grid, cooked, textures, file_bytes: bytes.len(), read_ms: t.elapsed().as_secs_f32() * 1000.0 })
}

#[cfg(test)]
#[test]
fn land_rebase_preserves_repeat_phase_and_uv_gradients() {
    let mut packed = Vec::new();
    for uv in [[-947.0, 1040.0], [-946.5, 1040.5], [-947.5, 1041.0]] {
        nvv_cooked::pack_vertex(&mut packed, [0.0; 3], [0.0, 0.0, 1.0], uv, [255; 4]);
    }
    rebase_land_uvs(&mut packed);
    for (vertex, expected) in packed.chunks_exact(nvv_cooked::VERTEX_BYTES)
        .zip([[0.0, 0.0], [0.5, 0.5], [-0.5, 1.0]])
    {
        let u = f32::from_le_bytes(vertex[12..16].try_into().unwrap());
        let v = f32::from_le_bytes(vertex[16..20].try_into().unwrap());
        assert_eq!([u, v], expected);
    }
}

#[derive(Default, Clone, Debug)]
pub struct StreamStats {
    pub resident: usize,
    pub resident_gpu_bytes: usize,
    pub loaded: usize,
    pub unloaded: usize,
    pub requested: usize,
    pub missing: usize,
    pub read_ms_max: f32,
    /// Longest time spent uploading in one frame since the last `take_frame_stats`.
    pub upload_ms_max: f32,
    pub queued: usize,
    pub totals: CookedStats,
}

struct Uploading {
    load: CellLoad,
    cell: Cell,
    tex_ids: Vec<Option<usize>>,
    next: usize,
}

pub struct StreamConfig {
    /// Cells kept loaded around the camera's cell (1 = 3×3).
    pub radius: i32,
    /// Cells are freed beyond this ring (radius + 1 avoids loading back and forth on a border).
    pub unload_radius: i32,
    /// Time the main thread may spend uploading per frame.
    pub upload_budget_ms: f32,
    /// Cells read but not uploaded yet, at most (they wait in the heap: a dense cell is ~8 MiB).
    pub max_in_flight: usize,
}

/// What a streamed world holds: exterior cells, or the game's distant LOD squares (4 × 4 cells).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Cells,
    Lod,
    /// One interior cell (its file under `interiors/`), streamed like a cell at grid (0, 0).
    Interior(u32),
}

impl Kind {
    /// Cells per grid step.
    fn step(self) -> i32 {
        match self {
            Kind::Cells | Kind::Interior(_) => 1,
            Kind::Lod => nvv_cooked::LOD_CELLS,
        }
    }
    fn folder(self) -> &'static str {
        match self {
            Kind::Cells => nvv_cooked::EXTERIOR_DIR,
            Kind::Lod => nvv_cooked::DISTANT_DIR,
            Kind::Interior(_) => "interiors",
        }
    }
}

pub struct CookedWorld {
    dir: PathBuf,
    world: u32,
    kind: Kind,
    cfg: StreamConfig,
    cells: HashMap<(i32, i32), Cell>,
    pending: HashSet<(i32, i32)>,
    missing: HashSet<(i32, i32)>,
    known_textures: Arc<Mutex<HashSet<String>>>,
    tx: Sender<((i32, i32), Option<CellLoad>)>,
    rx: Receiver<((i32, i32), Option<CellLoad>)>,
    queue: VecDeque<CellLoad>,
    uploading: Option<Uploading>,
    pub stats: StreamStats,
}

impl CookedWorld {
    pub fn new(dir: &Path, world: u32, cfg: StreamConfig) -> CookedWorld {
        CookedWorld::with_kind(dir, world, cfg, Kind::Cells)
    }

    /// One interior, read on a worker and uploaded within the frame budget like a cell
    /// (`cfg.radius` 0). Draw it with [`Self::draw`]; [`Self::settled`] says when it is in.
    pub fn new_interior(dir: &Path, cell: u32, cfg: StreamConfig) -> CookedWorld {
        CookedWorld::with_kind(dir, 0, cfg, Kind::Interior(cell))
    }

    /// Streams the distant LOD squares (`lod/`); `cfg.radius` counts squares.
    pub fn new_lod(dir: &Path, world: u32, cfg: StreamConfig) -> CookedWorld {
        CookedWorld::with_kind(dir, world, cfg, Kind::Lod)
    }

    fn with_kind(dir: &Path, world: u32, cfg: StreamConfig, kind: Kind) -> CookedWorld {
        let (tx, rx) = channel();
        CookedWorld {
            dir: dir.to_path_buf(),
            world,
            kind,
            cfg,
            cells: HashMap::new(),
            pending: HashSet::new(),
            missing: HashSet::new(),
            known_textures: Arc::new(Mutex::new(HashSet::new())),
            tx,
            rx,
            queue: VecDeque::new(),
            uploading: None,
            stats: StreamStats::default(),
        }
    }

    pub fn grid_of(p: Vec3) -> (i32, i32) {
        ((p.x / 4096.0).floor() as i32, (p.y / 4096.0).floor() as i32)
    }

    /// The grid key of the square (or cell) holding `p`: its south-west cell.
    fn key_of(&self, p: Vec3) -> (i32, i32) {
        if let Kind::Interior(_) = self.kind {
            return (0, 0);
        }
        let (x, y) = Self::grid_of(p);
        let st = self.kind.step();
        (x.div_euclid(st) * st, y.div_euclid(st) * st)
    }

    /// Cells loaded (for LOD: the main world's), as grid keys.
    pub fn loaded(&self) -> impl Iterator<Item = &(i32, i32)> {
        self.cells.keys()
    }

    pub fn is_loaded(&self, g: (i32, i32)) -> bool {
        self.cells.contains_key(&g)
    }

    /// Frees every loaded cell and drops queued reads (reads still running are dropped when
    /// they come back far from the camera). Streaming starts again on the next `update`.
    pub fn clear(&mut self, r: &mut Renderer) {
        for (_, cell) in self.cells.drain() {
            free_cell(r, cell);
            self.stats.unloaded += 1;
        }
        if let Some(u) = self.uploading.take() {
            free_cell(r, u.cell);
        }
        self.queue.clear();
        self.stats.resident = 0;
        self.stats.resident_gpu_bytes = 0;
        r.textures.prune(&r.gl, r.textures.budget_bytes);
    }

    /// Requests, uploads (within the budget) and frees cells for a camera position.
    /// `spawn` runs a job on a worker thread.
    pub fn update(&mut self, r: &mut Renderer, camera: Vec3, spawn: &dyn Fn(Box<dyn FnOnce() + Send>)) {
        // Share the live resident set with TextureCache so workers skip only textures that are
        // currently resident and re-read any that were evicted.
        if !Arc::ptr_eq(&self.known_textures, &r.textures.resident_set()) {
            self.known_textures = r.textures.resident_set();
        }
        let centre = self.key_of(camera);
        let st = self.kind.step();
        let mut tex_changed = false;

        // Free what is beyond the unload ring.
        let far: Vec<(i32, i32)> = self
            .cells
            .keys()
            .copied()
            .filter(|g| (g.0 - centre.0).abs() > self.cfg.unload_radius * st || (g.1 - centre.1).abs() > self.cfg.unload_radius * st)
            .collect();
        for g in far {
            if let Some(cell) = self.cells.remove(&g) {
                free_cell(r, cell);
                self.stats.unloaded += 1;
                tex_changed = true;
            }
        }

        // Request what is missing, nearest first.
        let mut wanted = Vec::new();
        for dy in -self.cfg.radius..=self.cfg.radius {
            for dx in -self.cfg.radius..=self.cfg.radius {
                let g = (centre.0 + dx * st, centre.1 + dy * st);
                let busy = self.uploading.as_ref().is_some_and(|u| u.load.grid == g) || self.queue.iter().any(|l| l.grid == g);
                if !self.cells.contains_key(&g) && !self.pending.contains(&g) && !self.missing.contains(&g) && !busy {
                    wanted.push((dx * dx + dy * dy, g));
                }
            }
        }
        wanted.sort();
        let in_flight = self.pending.len() + self.queue.len() + usize::from(self.uploading.is_some());
        for (_, g) in wanted.into_iter().take(self.cfg.max_in_flight.saturating_sub(in_flight)) {
            self.pending.insert(g);
            self.stats.requested += 1;
            let (dir, world, tx, known) = (self.dir.clone(), self.world, self.tx.clone(), self.known_textures.clone());
            let folder = self.kind.folder();
            let path = match self.kind {
                Kind::Interior(cell) => dir.join(folder).join(nvv_cooked::interiors::file_name(cell)),
                _ => nvv_cooked::cell_path(&dir, folder, world, g),
            };
            spawn(Box::new(move || {
                let load = read_path(&dir, &path, g, Some(&known));
                let _ = tx.send((g, load));
            }));
        }

        // Collect finished reads.
        while let Ok((g, load)) = self.rx.try_recv() {
            self.pending.remove(&g);
            match load {
                Some(l) => {
                    self.stats.read_ms_max = self.stats.read_ms_max.max(l.read_ms);
                    self.stats.totals.file_bytes += l.file_bytes;
                    self.queue.push_back(l);
                }
                None => {
                    self.missing.insert(g);
                    self.stats.missing += 1;
                }
            }
        }

        // Upload within the budget: textures of a cell first, then its batches.
        let t = Instant::now();
        let budget = self.cfg.upload_budget_ms;
        while t.elapsed().as_secs_f32() * 1000.0 < budget {
            if self.uploading.is_none() {
                // Nearest queued cell still wanted; drop the ones the camera left behind.
                let reach = self.cfg.unload_radius * st;
                self.queue.retain(|l| (l.grid.0 - centre.0).abs() <= reach && (l.grid.1 - centre.1).abs() <= reach);
                let Some(i) = (0..self.queue.len()).min_by_key(|&i| {
                    let g = self.queue[i].grid;
                    (g.0 - centre.0).pow(2) + (g.1 - centre.1).pow(2)
                }) else {
                    break;
                };
                let load = self.queue.remove(i).unwrap();
                let mut st = std::mem::take(&mut self.stats.totals);
                let dir = &self.dir;
                let tex_ids: Vec<Option<usize>> = load
                    .cooked
                    .textures
                    .iter()
                    .map(|n| {
                        let data = load.textures.iter().find(|(name, _)| name == n).and_then(|(_, d)| d.as_deref());
                        texture_from(r, dir, n, data, true, &mut st)
                    })
                    .collect();
                self.stats.totals = st;
                let mut cell = new_cell(&load.cooked);
                cell.tex_ids = retain_cell_textures(r, &tex_ids);
                tex_changed = true;
                self.uploading = Some(Uploading { load, cell, tex_ids, next: 0 });
                continue;
            }
            let u = self.uploading.as_mut().unwrap();
            if u.next < u.load.cooked.batches.len() {
                let origin = Vec3::from(u.load.cooked.origin);
                let mut st = std::mem::take(&mut self.stats.totals);
                upload_batch(r, &mut u.cell, origin, &u.load.cooked.batches[u.next], &u.tex_ids, &mut st);
                self.stats.totals = st;
                u.next += 1;
            } else {
                let done = self.uploading.take().unwrap();
                self.stats.totals.cells += 1;
                self.stats.loaded += 1;
                self.cells.insert(done.cell.grid, done.cell);
            }
        }
        if tex_changed {
            r.textures.prune(&r.gl, r.textures.budget_bytes);
        }
        self.stats.upload_ms_max = self.stats.upload_ms_max.max(t.elapsed().as_secs_f32() * 1000.0);
        self.stats.resident = self.cells.len();
        self.stats.resident_gpu_bytes = self.cells.values().map(|c| c.gpu_bytes).sum();
        self.stats.queued = self.queue.len() + self.pending.len() + usize::from(self.uploading.is_some());
    }

    /// True when every wanted cell around `camera` is loaded (or has no file).
    pub fn settled(&self, camera: Vec3) -> bool {
        let c = self.key_of(camera);
        let st = self.kind.step();
        (-self.cfg.radius..=self.cfg.radius).all(|dy| {
            (-self.cfg.radius..=self.cfg.radius).all(|dx| {
                let g = (c.0 + dx * st, c.1 + dy * st);
                self.cells.contains_key(&g) || self.missing.contains(&g)
            })
        })
    }

    /// Returns and resets the per-frame maxima (for a periodic report).
    pub fn take_frame_stats(&mut self) -> (f32, f32) {
        let r = (self.stats.upload_ms_max, self.stats.read_ms_max);
        self.stats.upload_ms_max = 0.0;
        self.stats.read_ms_max = 0.0;
        r
    }

    pub fn height_at(&self, x: f32, y: f32) -> Option<f32> {
        height_in(self.cells.values(), x, y)
    }

    pub fn draw(&self, r: &mut Renderer, viewproj: &Mat4, camera: Vec3, light: &Lighting, clear: [f32; 4], small_distance: f32) {
        draw_cells(self.cells.values(), r, viewproj, camera, light, clear, small_distance);
    }
}

/// The near world and the distant LOD in one frame: near objects; LOD objects except the
/// segments of loaded cells; near terrain; LOD terrain sunk 2,000 units under the loaded cells
/// (NVForever's rule, layer3.md, done in the vertex shader); near terrain layers; near blends.
/// `object_far` limits the near world's large objects; the fog (and the LOD) reach `light.fog_far`.
#[allow(clippy::too_many_arguments)]
/// What is drawn around the cooked world besides its cells and LOD.
#[derive(Default)]
pub struct Environment<'a> {
    pub sky: Option<(&'a crate::sky::Sky, &'a crate::sky::SkyFrame)>,
    pub water: Option<&'a crate::water::Water>,
    /// Placed actors, and the place drawn (their exterior or interior).
    pub actors: Option<(&'a std::cell::RefCell<crate::actors::ActorSet>, nvv_cooked::interiors::Place)>,
    /// Runs a job on a worker (actor models are read there).
    pub spawn: Option<&'a dyn Fn(Box<dyn FnOnce() + Send>)>,
    /// Real seconds since start (water ripples).
    pub seconds: f32,
}

pub fn draw_world(
    r: &mut Renderer,
    near: &CookedWorld,
    lod: Option<&CookedWorld>,
    viewproj: &Mat4,
    camera: Vec3,
    light: &Lighting,
    clear: [f32; 4],
    small_distance: f32,
    object_far: f32,
    env: &Environment,
) {
    let planes = frustum_planes(viewproj);
    let medium_distance = (small_distance * 1.8).min(object_far);
    let near_visible = |b: &Batch| -> bool {
        let limit = match b.tier {
            Tier::Small => small_distance,
            Tier::Medium => medium_distance,
            _ => object_far,
        };
        b.center.distance(camera) - b.radius < limit && sphere_visible(&planes, b.center, b.radius)
    };
    let far_visible = |b: &Batch| b.center.distance(camera) - b.radius < light.fog_far && sphere_visible(&planes, b.center, b.radius);
    let is_object = |b: &Batch| matches!(b.tier, Tier::Large | Tier::Medium | Tier::Small);
    let is_test = |b: &Batch| matches!(b.part.alpha, Alpha::Test(_));
    r.begin(viewproj, camera, light, clear);

    // Opaque first (the plain shader keeps the GPU's hidden-surface removal), then alpha-tested
    // parts (the cutout shader) over the depth already laid down, then terrain layers and blends.
    for cell in near.cells.values() {
        for b in cell.batches.iter().filter(|b| is_object(b) && b.part.alpha == Alpha::Opaque && near_visible(b)) {
            r.draw(&b.part, &cell.matrix, false);
        }
    }
    for cell in near.cells.values() {
        for b in cell.batches.iter().filter(|b| b.tier == Tier::TerrainBase && near_visible(b)) {
            r.draw(&b.part, &cell.matrix, false);
        }
    }
    let lod_object_shown = |sq: &Cell, b: &Batch| -> bool {
        if b.cell == nvv_cooked::NO_CELL {
            !(0..4).any(|dx| (0..4).any(|dy| near.is_loaded((sq.grid.0 + dx, sq.grid.1 + dy))))
        } else {
            !near.is_loaded((sq.grid.0 + (b.cell >> 2) as i32, sq.grid.1 + (b.cell & 3) as i32))
        }
    };
    if let Some(lod) = lod {
        for sq in lod.cells.values() {
            for b in sq.batches.iter().filter(|b| is_object(b) && !is_test(b) && far_visible(b) && lod_object_shown(sq, b)) {
                r.draw(&b.part, &sq.matrix, false);
            }
        }
        // Rectangle around the loaded cells.
        let mut rect = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for g in near.cells.keys() {
            rect = [rect[0].min(g.0 as f32 * 4096.0), rect[1].min(g.1 as f32 * 4096.0), rect[2].max((g.0 + 1) as f32 * 4096.0), rect[3].max((g.1 + 1) as f32 * 4096.0)];
        }
        if near.cells.is_empty() {
            rect = [0.0; 4];
        }
        r.set_sink(rect, 2000.0);
        for sq in lod.cells.values() {
            for b in sq.batches.iter().filter(|b| b.tier == Tier::TerrainBase && far_visible(b)) {
                r.draw(&b.part, &sq.matrix, false);
            }
        }
        r.set_sink([0.0; 4], 0.0);
    }
    if let Some((sky, frame)) = env.sky {
        sky.draw(r, frame, camera, light.fog_far);
    }
    for cell in near.cells.values() {
        for b in cell.batches.iter().filter(|b| is_object(b) && is_test(b) && near_visible(b)) {
            r.draw(&b.part, &cell.matrix, false);
        }
    }
    if let Some(lod) = lod {
        for sq in lod.cells.values() {
            for b in sq.batches.iter().filter(|b| is_object(b) && is_test(b) && far_visible(b) && lod_object_shown(sq, b)) {
                r.draw(&b.part, &sq.matrix, false);
            }
        }
    }
    for cell in near.cells.values() {
        for b in cell.batches.iter().filter(|b| b.tier == Tier::TerrainLayer && near_visible(b)) {
            r.draw(&b.part, &cell.matrix, true);
        }
    }
    if let Some((actors, place)) = env.actors {
        let inline = |job: Box<dyn FnOnce() + Send>| job();
        actors.borrow_mut().draw(r, place, viewproj, &planes, camera, light, env.seconds, env.spawn.unwrap_or(&inline));
    }
    if let Some(water) = env.water {
        let sky = env.sky.map_or([light.fog_col.x, light.fog_col.y, light.fog_col.z], |(_, f)| crate::sky::Sky::horizon(f));
        water.draw(r, viewproj, &planes, camera, light, &crate::water::WaterLight { sky, seconds: env.seconds });
    }
    for cell in near.cells.values() {
        for b in cell.batches.iter().filter(|b| is_object(b) && b.part.alpha.blended() && near_visible(b)) {
            r.draw(&b.part, &cell.matrix, false);
        }
    }
    r.end();
}

fn height_in<'a>(cells: impl Iterator<Item = &'a Cell>, x: f32, y: f32) -> Option<f32> {
    let grid = ((x / 4096.0).floor() as i32, (y / 4096.0).floor() as i32);
    let mut cells = cells;
    let cell = cells.find(|c| c.grid == grid)?;
    let h = cell.heights.as_ref()?;
    // Bilinear between the four LAND vertices around the point (128 units apart).
    let fx = ((x - grid.0 as f32 * 4096.0) / 128.0).clamp(0.0, 32.0);
    let fy = ((y - grid.1 as f32 * 4096.0) / 128.0).clamp(0.0, 32.0);
    let (c0, r0) = ((fx.floor() as usize).min(31), (fy.floor() as usize).min(31));
    let (u, v) = (fx - c0 as f32, fy - r0 as f32);
    let at = |r: usize, c: usize| h.get(r * 33 + c).copied();
    let (a, b, c, d) = (at(r0, c0)?, at(r0, c0 + 1)?, at(r0 + 1, c0)?, at(r0 + 1, c0 + 1)?);
    Some((a * (1.0 - u) + b * u) * (1.0 - v) + (c * (1.0 - u) + d * u) * v)
}

/// Opaque and alpha-tested objects, terrain bases, terrain layers, then blended objects.
fn draw_cells<'a>(
    cells: impl Iterator<Item = &'a Cell> + Clone,
    r: &mut Renderer,
    viewproj: &Mat4,
    camera: Vec3,
    light: &Lighting,
    clear: [f32; 4],
    small_distance: f32,
) {
    let planes = frustum_planes(viewproj);
    let medium_distance = (small_distance * 1.8).min(light.fog_far);
    let visible = |b: &Batch| -> bool {
        let limit = match b.tier {
            Tier::Small => small_distance,
            Tier::Medium => medium_distance,
            _ => light.fog_far,
        };
        b.center.distance(camera) - b.radius < limit && sphere_visible(&planes, b.center, b.radius)
    };
    r.begin(viewproj, camera, light, clear);
    // Opaque first (the plain shader keeps the GPU's hidden-surface removal), then alpha-tested
    // objects, terrain layers and blends (as in draw_world).
    let object = |b: &Batch| matches!(b.tier, Tier::Large | Tier::Medium | Tier::Small);
    let passes: [&dyn Fn(&Batch) -> bool; 5] = [
        &|b| object(b) && b.part.alpha == Alpha::Opaque,
        &|b| b.tier == Tier::TerrainBase,
        &|b| object(b) && matches!(b.part.alpha, Alpha::Test(_)),
        &|b| b.tier == Tier::TerrainLayer,
        &|b| object(b) && b.part.alpha.blended(),
    ];
    for (pass, wanted) in passes.iter().enumerate() {
        for cell in cells.clone() {
            for b in cell.batches.iter().filter(|b| wanted(b) && visible(b)) {
                r.draw(&b.part, &cell.matrix, pass == 3);
            }
        }
    }
    r.end();
}

pub fn frustum_planes(m: &Mat4) -> [Vec4; 6] {
    let row = |i: usize| Vec4::new(m.x_axis[i], m.y_axis[i], m.z_axis[i], m.w_axis[i]);
    let (r0, r1, r2, r3) = (row(0), row(1), row(2), row(3));
    [r3 + r0, r3 - r0, r3 + r1, r3 - r1, r3 + r2, r3 - r2]
}

fn sphere_visible(planes: &[Vec4; 6], c: Vec3, r: f32) -> bool {
    planes.iter().all(|p| p.truncate().dot(c) + p.w >= -r * p.truncate().length())
}
