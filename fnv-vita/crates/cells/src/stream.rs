//! Main-thread GPU streaming; one CPU-only worker.
//! PackDecoder is the seam for the sidecar formats omitted from the interface
//! brief. It must copy every borrowed Pak byte range into owned Vecs.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::{Cell, Door, Gl, GpuChunk, GC_FRAMES};
use crate::timing::{CellLoadTimings, StepTimer};

/// The FNV interior MRU buffer. `active_name` represents the currently loaded
/// interior, so it consumes one of the executable's configured buffer slots
/// without moving the active `Cell` out of the app's normal owner.
pub struct InteriorCellBuffer {
    capacity: usize,
    active_name: Option<String>,
    cells: VecDeque<Cell>,
}

impl InteriorCellBuffer {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            active_name: None,
            cells: VecDeque::with_capacity(capacity),
        }
    }

    /// Mark the current interior. The active cell counts toward `capacity`;
    /// if it takes a slot from the inactive MRU list, the oldest inactive cell
    /// is returned to the caller for GL deletion.
    pub fn set_active(&mut self, name: Option<&str>) -> Option<Cell> {
        self.active_name = name.map(str::to_owned);
        let active_slots = if self.active_name.is_some() { 1 } else { 0 };
        let inactive_limit = self.capacity.saturating_sub(active_slots);
        if self.cells.len() > inactive_limit {
            self.cells.pop_back()
        } else {
            None
        }
    }

    /// Insert a cell that was the active interior. An already-cached copy of
    /// the same name is replaced; otherwise the least-recently-used tail is
    /// returned when the configured capacity is exceeded.
    pub fn insert(&mut self, cell: Cell) -> Option<Cell> {
        if self.active_name.as_deref() == Some(cell.name.as_str()) {
            self.active_name = None;
        }
        let existing = self.cells.iter().position(|cached| cached.name == cell.name);
        let replaced = existing.and_then(|index| self.cells.remove(index));
        self.cells.push_front(cell);
        if let Some(old) = replaced {
            return Some(old);
        }
        let active_slots = if self.active_name.is_some() { 1 } else { 0 };
        let inactive_limit = self.capacity.saturating_sub(active_slots);
        if self.cells.len() > inactive_limit {
            self.cells.pop_back()
        } else {
            None
        }
    }

    /// Remove a cached interior for activation. The caller must then call
    /// `set_active(Some(name))` so the active cell is counted in the capacity.
    pub fn take(&mut self, name: &str) -> Option<Cell> {
        let index = self.cells.iter().position(|cached| cached.name == name)?;
        self.cells.remove(index)
    }

    pub fn active_name(&self) -> Option<&str> {
        self.active_name.as_deref()
    }

    pub fn inactive_len(&self) -> usize {
        self.cells.len()
    }

    pub fn resident_len(&self) -> usize {
        self.cells.len() + if self.active_name.is_some() { 1 } else { 0 }
    }
}

const MAX_WANTED_CELLS: usize = 4;
const MAX_HEADING_CANDIDATES: usize = 9 + 2; // c-327 O2
const HEADING_SPEED_THRESHOLD: f32 = 64.0;
const HEADING_LOOKAHEAD_SECONDS: f32 = 4.0;
const MAX_CELLS: usize = MAX_WANTED_CELLS + 1;
const MISSING_CACHE: usize = 64;
const CELL_UNITS: f32 = 4096.0;
const MAX_RESIDENT_CPU_BYTES: usize = 24 * 1024 * 1024;
pub const UPLOAD_BUDGET: Duration = Duration::from_millis(3);
#[cfg(target_os = "vita")]
#[link(name = "SceKernelThreadMgr_stub")] // c-139: VitaSDK stub name (was SceThreadmgr_stub: link error)
extern "C" {
    fn sceKernelChangeThreadCpuAffinityMask(thread_id: i32, mask: i32) -> i32;
    fn sceKernelGetThreadCurrentPriority() -> i32;
    fn sceKernelChangeThreadPriority(thread_id: i32, priority: i32) -> i32;
}

#[cfg(target_os = "vita")]
pub fn configure_worker_thread() {
    // User core 1 | user core 2. Thread ID 0 means the calling thread.
    unsafe {
        let affinity = sceKernelChangeThreadCpuAffinityMask(0, 0x0002_0000 | 0x0004_0000);
        if affinity < 0 {
            eprintln!("stream worker: affinity change failed ({affinity})");
        }

        // Vita uses lower numeric values for higher priority.
        // Move this worker eight steps below its inherited priority.
        let current = sceKernelGetThreadCurrentPriority();
        if (64..=191).contains(&current) {
            let lower = current.saturating_add(8).min(191);
            let result = sceKernelChangeThreadPriority(0, lower);
            if result < 0 {
                eprintln!("stream worker: priority change failed ({result})");
            }
        } else {
            eprintln!("stream worker: could not read a valid current priority ({current})");
        }
    }
}

#[cfg(not(target_os = "vita"))]
#[inline]
pub fn configure_worker_thread() {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key { gx: i32, gy: i32 }
impl Key {
    fn name(self, world: &str) -> String {
        format!("{}_{}_{}", world, self.gx, self.gy)
    }
}

fn parse_pack_key(file_name: &str, prefix: &str, geometry_extension: &str) -> Option<Key> {
    let suffix = format!(".{geometry_extension}");
    let stem = file_name.strip_suffix(&suffix)?;
    let coords = stem.strip_prefix(prefix)?;
    let (gx, gy) = coords.split_once('_')?;
    Some(Key { gx: gx.parse().ok()?, gy: gy.parse().ok()? })
}

/// Snapshot existing exterior packs once at streamer construction. Missing
/// files therefore never consume a wanted slot or enter the request queue.
fn scan_pack_index(dir: &str, world: &str, geometry_extension: &str) -> HashSet<Key> {
    let mut packs = HashSet::new();
    let prefix = format!("{world}_");
    // c-280: the worldspace subfolder when present, else the flat folder.
    let folder = crate::cell_dir(dir, &format!("{world}_0_0"));
    // c-284: archive index first (no folder listing at all).
    for name in crate::archive::list(&folder) {
        if let Some(key) = parse_pack_key(&name, &prefix, geometry_extension) { packs.insert(key); }
    }
    if !packs.is_empty() { return packs; }
    let Ok(entries) = fs::read_dir(&folder) else { return packs; };
    // c-279: names only — DirEntry::file_type() stats each entry on the Vita, and each
    // stat rescans the folder (thousands of packs → quadratic, froze cell loading).
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else { continue; };
        if let Some(key) = parse_pack_key(file_name, &prefix, geometry_extension) {
            packs.insert(key);
        }
    }
    packs
}

#[derive(Clone, Copy, Debug)]
pub struct StreamBudget { pub max_chunks: u32, pub max_textures: u32 }

pub enum CpuTexture {
    Dxt { fmt: u32, width: u32, height: u32, bytes: Vec<u8> },
    Rgba { width: u32, height: u32, bytes: Vec<u8> },
}
pub struct CpuChunk {
    pub vertices: Vec<u8>,
    pub indices: Vec<u8>,
    pub index_count: i32,
    pub material: u32,
    pub aabb_min: [f32; 3],
    pub aabb_max: [f32; 3],
    pub lod1_offset: i32,
    pub lod1_count: i32,
    pub size_class: u8,
    pub flags: u8,
    pub far_group: u16,
    pub group_center: [f32; 3],
}
pub struct CpuRender {
    pub textures: Vec<CpuTexture>,
    pub materials: Vec<vpak::MaterialEntry>,
    pub chunks: Vec<CpuChunk>,
    pub aabb: ([f32; 3], [f32; 3]),
}
pub struct CpuCell {
    pub render: CpuRender,
    pub world: collide::World,
    pub spawn: Option<[f32; 3]>,
    pub doors: Vec<Door>,
    pub actor_data: Vec<u8>,
    timings: CellLoadTimings,
    estimated_bytes: usize,
    retained_estimated_bytes: usize,
}
/// Implement with Pak::parse and the existing .doors/.spawn decoders.
/// All returned data must own its bytes; no borrowed pack slice may escape.
pub trait PackDecoder: Send + Sync + 'static {
    /// c-340 S4: geometry sidecar extension (".vpak" packs, ".plc" shared-store placements).
    fn geometry_extension(&self) -> &'static str { "vpak" }
    fn decode_vpak(&self, bytes: &[u8]) -> Result<CpuRender, String>;
    fn decode_doors(&self, bytes: &[u8]) -> Result<Vec<Door>, String>;
    fn decode_spawn(&self, bytes: &[u8]) -> Result<Option<[f32; 3]>, String>;
}

enum Job { Load(Key), Stop }
struct Loaded { key: Key, result: Result<Box<CpuCell>, String> }
struct Partial {
    cpu: Box<CpuCell>,
    textures: Vec<u32>,
    chunks: Vec<GpuChunk>,
    texture_at: usize,
    chunk_at: usize,
    chunk_uploaded: Vec<bool>,
    timings: CellLoadTimings,
}

/// Work performed by one call to `update_profiled` on the main thread.
#[derive(Clone, Copy, Debug, Default)]
pub struct StreamFrameTimings {
    pub worker_receive: Duration,
    pub gl_delete: Duration,
    pub gl_rgba: Duration,
    pub gl_dxt: Duration,
    pub gl_mesh: Duration,
    pub upload_total: Duration,
    pub update_total: Duration,
    pub bytes_uploaded: usize,
    pub upload_queue_len: usize,
}
pub const DEFAULT_UPLOAD_BYTES_PER_FRAME: usize = 64 * 1024;

#[derive(Clone, Copy, Debug)]
pub struct StreamUploadConfig {
    pub max_bytes_per_frame: usize,
}

impl Default for StreamUploadConfig {
    fn default() -> Self {
        Self {
            // Bootstrap cap only. It is replaced by the measured bytes/sec rate
            // after the first successful GL upload sample.
            max_bytes_per_frame: DEFAULT_UPLOAD_BYTES_PER_FRAME,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UploadJobKind {
    Texture,
    Chunk,
}

#[derive(Clone, Copy, Debug)]
struct UploadJob {
    kind: UploadJobKind,
    slot: usize,
    index: usize,
    distance_sq: f32,
}

#[derive(Clone, Copy, Debug)]
struct AdaptiveUploadBudget {
    max_bytes: usize,
    current_bytes: usize,
    bytes_per_second: f64,
}

impl AdaptiveUploadBudget {
    fn new(max_bytes: usize) -> Self {
        let max_bytes = max_bytes.max(1);
        Self {
            max_bytes,
            current_bytes: max_bytes,
            bytes_per_second: 0.0,
        }
    }

    fn set_max_bytes(&mut self, max_bytes: usize) {
        self.max_bytes = max_bytes.max(1);
        self.current_bytes = self.current_bytes.min(self.max_bytes).max(1);
    }

    fn frame_limit(&mut self, last_frame_ms: f32) -> usize {
        if last_frame_ms.is_finite() && last_frame_ms > 33.0 {
            // A missed 30 fps frame is a strong signal to back off immediately.
            self.current_bytes = (self.current_bytes / 2).max(1);
        } else if self.bytes_per_second.is_finite() && self.bytes_per_second > 0.0 {
            let measured = (self.bytes_per_second * UPLOAD_BUDGET.as_secs_f64()) as usize;
            let target = measured.max(1).min(self.max_bytes);
            if target < self.current_bytes {
                self.current_bytes = target;
            } else {
                // Recover slowly after a clean frame; do not jump straight to
                // the configured ceiling after one unusually fast upload.
                let step = (self.current_bytes / 8).max(1);
                self.current_bytes = self.current_bytes.saturating_add(step).min(target);
            }
        }
        self.current_bytes = self.current_bytes.max(1).min(self.max_bytes);
        self.current_bytes
    }

    fn observe_upload(&mut self, bytes: usize, elapsed: Duration) {
        if bytes == 0 || elapsed.is_zero() {
            return;
        }
        let sample = bytes as f64 / elapsed.as_secs_f64();
        if !sample.is_finite() || sample <= 0.0 {
            return;
        }
        self.bytes_per_second = if self.bytes_per_second <= 0.0 {
            sample
        } else {
            self.bytes_per_second * 0.75 + sample * 0.25
        };
    }
}

fn sort_upload_jobs(jobs: &mut [UploadJob]) {
    jobs.sort_unstable_by(|a, b| {
        let phase = |kind: UploadJobKind| match kind {
            UploadJobKind::Texture => 0u8,
            UploadJobKind::Chunk => 1u8,
        };
        phase(a.kind)
            .cmp(&phase(b.kind))
            .then_with(|| {
                a.distance_sq
                    .partial_cmp(&b.distance_sq)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.slot.cmp(&b.slot))
            .then_with(|| a.index.cmp(&b.index))
    });
}

fn point_distance_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    let distance = dx * dx + dy * dy + dz * dz;
    if distance.is_finite() {
        distance
    } else {
        f32::INFINITY
    }
}
struct Slot {
    key: Option<Key>,
    ready: Option<Cell>,
    partial: Option<Partial>,
    requested: bool,
    failed: bool,
    retire_at: Option<u32>,
    estimated_bytes: usize,
}
impl Slot {
    fn empty() -> Self {
        Self { key: None, ready: None, partial: None, requested: false,
               failed: false, retire_at: None, estimated_bytes: 0 }
    }
}
struct Worker {
    tx: SyncSender<Job>,
    rx: Receiver<Loaded>,
    thread: Option<JoinHandle<()>>,
    in_flight: Option<Key>,
}
impl Worker {
    fn start(dir: String, world: String, decoder: Box<dyn PackDecoder>) -> Self {
        let (job_tx, job_rx) = mpsc::sync_channel::<Job>(1);
        let (done_tx, done_rx) = mpsc::sync_channel::<Loaded>(1);
        let worker = thread::spawn(move || {
            configure_worker_thread();
            while let Ok(job) = job_rx.recv() {
                match job {
                    Job::Stop => break,
                    Job::Load(key) => {
                        let result = load_cpu(&dir, &world, key, decoder.as_ref()).map(Box::new);
                        if done_tx.send(Loaded { key, result }).is_err() { break; }
                    }
                }
            }
        });
        Self { tx: job_tx, rx: done_rx, thread: Some(worker), in_flight: None }
    }
    fn stop(&mut self) {
        let _ = self.tx.send(Job::Stop);
        if let Some(t) = self.thread.take() { let _ = t.join(); }
    }
}
impl Drop for Worker { fn drop(&mut self) { self.stop(); } }

fn read_sidecar(dir: &str, base: &str, ext: &str, optional: bool, file_read: &mut Duration)
    -> Result<Vec<u8>, String>
{
    let mut p = crate::cell_dir(dir, base); // c-280: per-worldspace folders
    p.push(format!("{base}.{ext}"));
    let timer = StepTimer::start();
    let result = crate::read_whole(&p);
    *file_read += timer.elapsed();
    match result {
        Ok(v) => Ok(v),
        Err(e) if optional && e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}
fn load_cpu(dir: &str, world: &str, key: Key, decoder: &dyn PackDecoder)
    -> Result<CpuCell, String>
{
    let base = key.name(world);
    // Whole-file reads keep card I/O sequential rather than random 4 KB reads.
    let mut file_read = Duration::ZERO;
    let geometry_bytes = read_sidecar(dir, &base, decoder.geometry_extension(), false, &mut file_read)?;
    let vcol = read_sidecar(dir, &base, "vcol", false, &mut file_read)?;
    let doors_b = read_sidecar(dir, &base, "doors", true, &mut file_read)?;
    let spawn_b = read_sidecar(dir, &base, "spawn", true, &mut file_read)?;
    let actor_data = read_sidecar(dir, &base, "act1", true, &mut file_read)?;
    let timer = StepTimer::start();
    let render = decoder.decode_vpak(&geometry_bytes)?;
    let parse = timer.elapsed();
    let timer = StepTimer::start();
    let world = collide::World::from_bytes(&vcol).map_err(|e| format!("vcol: {e}"))?;
    let physics = timer.elapsed();
    let timer = StepTimer::start();
    let doors = decoder.decode_doors(&doors_b)?;
    let spawn = decoder.decode_spawn(&spawn_b)?;
    let sidecars = timer.elapsed();

    // A conservative resident estimate: decoded texture and mesh payloads,
    // plus a multiplier for the collision representation built from .vcol.
    // The source sidecar lengths are included as additional temporary headroom.
    let texture_bytes = render.textures.iter().fold(0usize, |n, t| {
        n.saturating_add(match t {
            CpuTexture::Dxt { bytes, .. } | CpuTexture::Rgba { bytes, .. } => bytes.capacity(),
        })
    });
    let mesh_bytes = render.chunks.iter().fold(0usize, |n, c| {
        n.saturating_add(c.vertices.capacity())
            .saturating_add(c.indices.capacity())
    });
    let material_bytes = render.materials.capacity()
        .saturating_mul(std::mem::size_of::<vpak::MaterialEntry>());
    let door_bytes = doors.capacity().saturating_mul(std::mem::size_of::<Door>());
    // These allocations survive the GPU upload: collision, material records,
    // doors, and the CPU-side metadata/vectors retained by the ready Cell.
    let retained_estimated_bytes = material_bytes
        .saturating_add(vcol.len().saturating_mul(4))
        .saturating_add(door_bytes)
        // c-275: actor_data is not retained — the app moves it into the NPC runtime
        // (npc_runtime sync_cells mem::take); it is charged below while partial only.
        .saturating_add(render.chunks.capacity().saturating_mul(std::mem::size_of::<GpuChunk>()))
        .saturating_add(render.textures.capacity().saturating_mul(std::mem::size_of::<u32>()));

    // While partial, also charge decoded texture and mesh payloads plus the
    // temporary sidecar headroom. Those payloads are released on GPU-ready.
    let estimated_bytes = texture_bytes
        .saturating_add(mesh_bytes)
        .saturating_add(retained_estimated_bytes)
        .saturating_add(doors_b.len())
        .saturating_add(actor_data.len())
        .saturating_add(spawn_b.len());

    let timings = CellLoadTimings {
        file_read,
        parse,
        physics,
        sidecars,
        ..CellLoadTimings::default()
    };
    Ok(CpuCell { render, world, doors, spawn, actor_data, timings, estimated_bytes, retained_estimated_bytes })
}
fn cell_distance_sq(p: [f32; 3], key: Key) -> f32 {
    let min_x = key.gx as f32 * CELL_UNITS;
    let min_y = key.gy as f32 * CELL_UNITS;
    let max_x = min_x + CELL_UNITS;
    let max_y = min_y + CELL_UNITS;
    let dx = if p[0] < min_x {
        min_x - p[0]
    } else if p[0] > max_x {
        p[0] - max_x
    } else {
        0.0
    };
    let dy = if p[1] < min_y {
        min_y - p[1]
    } else if p[1] > max_y {
        p[1] - max_y
    } else {
        0.0
    };
    dx * dx + dy * dy
}

/// Rank only pack-backed cells in the player's 3x3 grid ring. Distance is to
/// the cell rectangle, so the current cell has distance zero. No frame alloc.
fn ranked_pack_keys(
    p: [f32; 3],
    exclude: Option<Key>,
    packs: &HashSet<Key>,
) -> ([Option<Key>; MAX_HEADING_CANDIDATES], usize) {
    let cx = (p[0] / CELL_UNITS).floor() as i32;
    let cy = (p[1] / CELL_UNITS).floor() as i32;
    let mut candidates = [(f32::MAX, Key { gx: 0, gy: 0 }); 9];
    let mut count = 0usize;
    for dy in -1..=1 {
        for dx in -1..=1 {
            let key = Key { gx: cx + dx, gy: cy + dy };
            if Some(key) == exclude || !packs.contains(&key) {
                continue;
            }
            candidates[count] = (cell_distance_sq(p, key), key);
            count += 1;
        }
    }
    // Stable insertion sort: equal-distance cells retain deterministic ring order.
    for i in 1..count {
        let candidate = candidates[i];
        let mut j = i;
        while j > 0 && candidate.0 < candidates[j - 1].0 {
            candidates[j] = candidates[j - 1];
            j -= 1;
        }
        candidates[j] = candidate;
    }

    let mut ranked = [None; MAX_HEADING_CANDIDATES];
    for i in 0..count {
        ranked[i] = Some(candidates[i].1);
    }
    (ranked, count)
}

/// Return the nearest existing packs up to the requested target count.
fn prefetch_wanted(
    p: [f32; 3],
    exclude: Option<Key>,
    max_cells: usize,
    packs: &HashSet<Key>,
) -> [Option<Key>; MAX_WANTED_CELLS] {
    let (ranked, count) = ranked_pack_keys(p, exclude, packs);
    let limit = count.min(max_cells.max(1).min(MAX_WANTED_CELLS));
    let mut wanted = [None; MAX_WANTED_CELLS];
    for i in 0..limit {
        wanted[i] = ranked[i];
    }
    wanted
}

fn heading_is_active(velocity_xy: [f32; 2]) -> bool {
    if !velocity_xy[0].is_finite() || !velocity_xy[1].is_finite() {
        return false;
    }
    let speed_sq = velocity_xy[0] * velocity_xy[0]
        + velocity_xy[1] * velocity_xy[1];
    speed_sq.is_finite()
        && speed_sq > HEADING_SPEED_THRESHOLD * HEADING_SPEED_THRESHOLD
}

/// Rank the player's 3x3 ring plus up to two cells along the current heading.
/// The order is measured from the predicted player position. Candidate storage
/// is fixed-size; no allocation occurs in the frame update.
fn ranked_pack_keys_with_heading(
    p: [f32; 3],
    velocity_xy: [f32; 2],
    exclude: Option<Key>,
    packs: &HashSet<Key>,
) -> ([Option<Key>; MAX_HEADING_CANDIDATES], usize) {
    if !heading_is_active(velocity_xy) {
        return ranked_pack_keys(p, exclude, packs);
    }

    let speed = (velocity_xy[0] * velocity_xy[0]
        + velocity_xy[1] * velocity_xy[1]).sqrt();
    let dir_x = velocity_xy[0] / speed;
    let dir_y = velocity_xy[1] / speed;
    // Advance one grid cell along the dominant axis per sample. For a diagonal
    // heading this advances one diagonal cell, rather than sampling the same
    // diagonal cell twice with a 4096-unit Euclidean step.
    let dominant = dir_x.abs().max(dir_y.abs());
    let cell_step = CELL_UNITS / dominant;
    let predicted = [
        p[0] + velocity_xy[0] * HEADING_LOOKAHEAD_SECONDS,
        p[1] + velocity_xy[1] * HEADING_LOOKAHEAD_SECONDS,
        p[2],
    ];

    let cx = (p[0] / CELL_UNITS).floor() as i32;
    let cy = (p[1] / CELL_UNITS).floor() as i32;
    let mut candidates = [(f32::MAX, Key { gx: 0, gy: 0 }); MAX_HEADING_CANDIDATES];
    let mut count = 0usize;

    // Preserve the original 3x3 candidate ring and its deterministic order.
    for dy in -1..=1 {
        for dx in -1..=1 {
            let key = Key { gx: cx + dx, gy: cy + dy };
            if Some(key) == exclude || !packs.contains(&key) {
                continue;
            }
            candidates[count] = (0.0, key);
            count += 1;
        }
    }

    // Add the next one and two grid cells along the heading. The first is
    // commonly already in the 3x3 ring; the duplicate check keeps it once.
    for step in 1..=2 {
        let distance = cell_step * step as f32;
        let sample_x = p[0] + dir_x * distance;
        let sample_y = p[1] + dir_y * distance;
        let key = Key {
            gx: (sample_x / CELL_UNITS).floor() as i32,
            gy: (sample_y / CELL_UNITS).floor() as i32,
        };
        if Some(key) == exclude || !packs.contains(&key)
            || candidates[..count].iter().any(|(_, existing)| *existing == key)
        {
            continue;
        }
        candidates[count] = (0.0, key);
        count += 1;
    }

    // Rank the whole union by distance to player + velocity * lookahead.
    for candidate in candidates[..count].iter_mut() {
        candidate.0 = cell_distance_sq(predicted, candidate.1);
    }
    // Stable insertion sort: ties retain ring order, then forward-sample order.
    for i in 1..count {
        let candidate = candidates[i];
        let mut j = i;
        while j > 0 && candidate.0 < candidates[j - 1].0 {
            candidates[j] = candidates[j - 1];
            j -= 1;
        }
        candidates[j] = candidate;
    }

    let mut ranked = [None; MAX_HEADING_CANDIDATES];
    for i in 0..count {
        ranked[i] = Some(candidates[i].1);
    }
    (ranked, count)
}

/// Select at most `max_cells` existing packs, using the old ring order while
/// stationary and the predicted-position order while moving quickly.
fn prefetch_wanted_with_heading(
    p: [f32; 3],
    velocity_xy: [f32; 2],
    exclude: Option<Key>,
    max_cells: usize,
    packs: &HashSet<Key>,
) -> [Option<Key>; MAX_WANTED_CELLS] {
    if !heading_is_active(velocity_xy) {
        return prefetch_wanted(p, exclude, max_cells, packs);
    }
    let (ranked, count) = ranked_pack_keys_with_heading(p, velocity_xy, exclude, packs);
    let limit = count.min(max_cells.max(1).min(MAX_WANTED_CELLS));
    let mut wanted = [None; MAX_WANTED_CELLS];
    for i in 0..limit {
        wanted[i] = ranked[i];
    }
    wanted
}

fn keep_for_hysteresis(
    key: Key,
    ranked: &[Option<Key>; MAX_HEADING_CANDIDATES],
    count: usize,
    max_cells: usize,
) -> bool {
    let keep_count = count.min(max_cells.max(1).min(MAX_WANTED_CELLS) + 1);
    ranked[..keep_count].contains(&Some(key))
}

pub struct ExteriorStreamer {
    world: String,
    max_cells: usize,
    slots: [Slot; MAX_CELLS],
    wanted: [Option<Key>; MAX_WANTED_CELLS],
    heading_velocity_xy: [f32; 2],
    packs: HashSet<Key>,
    missing: [Option<Key>; MISSING_CACHE],
    missing_next: usize,
    exclude: Option<Key>,
    suspended: bool,
    frame: u32,
    worker: Worker,
    upload_queue: Vec<UploadJob>,
    upload_budget: AdaptiveUploadBudget,
    last_frame_ms: f32,
}
impl ExteriorStreamer {
    /// c-276: the worldspace this streamer serves (e.g. WastelandNV, FreesideWorld).
    pub fn world_name(&self) -> &str { &self.world }
pub fn new(dir: &str, world: &str, max_cells: usize,
           decoder: Box<dyn PackDecoder>) -> Self {
    let dir = dir.to_owned();
    let world = world.to_owned();
    let geometry_extension = decoder.geometry_extension(); // c-340 S4
    let packs = scan_pack_index(&dir, &world, geometry_extension);
    let upload_config = StreamUploadConfig::default();
    Self {
        worker: Worker::start(dir.clone(), world.clone(), decoder),
        world,
        max_cells: max_cells.max(1).min(MAX_WANTED_CELLS),
        slots: std::array::from_fn(|_| Slot::empty()),
        wanted: [None; MAX_WANTED_CELLS],
        heading_velocity_xy: [0.0; 2],
        packs,
        missing: [None; MISSING_CACHE],
        missing_next: 0,
        exclude: None,
        suspended: false,
        frame: 0,
        upload_queue: Vec::new(),
        upload_budget: AdaptiveUploadBudget::new(upload_config.max_bytes_per_frame),
        last_frame_ms: 0.0,
    }
}

pub fn set_upload_config(&mut self, config: StreamUploadConfig) {
    self.upload_budget.set_max_bytes(config.max_bytes_per_frame);
}

pub fn set_last_frame_ms(&mut self, frame_ms: f32) {
    self.last_frame_ms = if frame_ms.is_finite() && frame_ms >= 0.0 {
        frame_ms
    } else {
        0.0
    };
}

fn build_upload_queue(&mut self, player: [f32; 3]) {
    self.upload_queue.clear();

    // Texture jobs are dependencies of their cell's mesh jobs. Queue them
    // first, with nearer cells ahead of farther cells.
    for slot in 0..self.slots.len() {
        if self.slots[slot].failed {
            continue;
        }
        let Some(key) = self.slots[slot].key else {
            continue;
        };
        let pending = self.slots[slot].partial.as_ref().map(|p| {
            (p.texture_at, p.cpu.render.textures.len())
        });
        if let Some((first, end)) = pending {
            let distance_sq = cell_distance_sq(player, key);
            for index in first..end {
                self.upload_queue.push(UploadJob {
                    kind: UploadJobKind::Texture,
                    slot,
                    index,
                    distance_sq,
                });
            }
        }
    }

    // Only queue a cell's chunks after all its textures are resident. Chunk
    // priority is the distance from the player to the chunk's baked group centre.
    for slot in 0..self.slots.len() {
        if self.slots[slot].failed {
            continue;
        }
        let chunk_count = self.slots[slot]
            .partial
            .as_ref()
            .filter(|p| p.texture_at == p.cpu.render.textures.len())
            .map_or(0, |p| p.cpu.render.chunks.len());
        for index in 0..chunk_count {
            let center = self.slots[slot]
                .partial
                .as_ref()
                .and_then(|p| {
                    if p.chunk_uploaded[index] {
                        None
                    } else {
                        Some(p.cpu.render.chunks[index].group_center)
                    }
                });
            if let Some(center) = center {
                self.upload_queue.push(UploadJob {
                    kind: UploadJobKind::Chunk,
                    slot,
                    index,
                    distance_sq: point_distance_sq(player, center),
                });
            }
        }
    }

    sort_upload_jobs(&mut self.upload_queue);
}

fn pending_upload_count(&self) -> usize {
    self.slots.iter().fold(0usize, |total, slot| {
        if slot.failed {
            return total;
        }
        let Some(p) = slot.partial.as_ref() else {
            return total;
        };
        let textures_left = p.cpu.render.textures.len().saturating_sub(p.texture_at);
        let chunks_left = p.chunk_uploaded.iter().filter(|uploaded| !**uploaded).count();
        total
            .saturating_add(textures_left)
            .saturating_add(chunks_left)
    })
}

fn make_wanted(&mut self, p: [f32; 3]) {
    self.wanted = prefetch_wanted_with_heading(
        p, self.heading_velocity_xy, self.exclude, self.max_cells, &self.packs,
    );
}

    /// Set the player's world-unit-per-second XY velocity. Call before `update` or
    /// `update_profiled` each frame. At or below the speed threshold, the original
    /// stationary 3x3-ring selection is used unchanged.
    pub fn set_heading(&mut self, velocity_xy: [f32; 2]) {
        self.heading_velocity_xy = if velocity_xy[0].is_finite() && velocity_xy[1].is_finite() {
            velocity_xy
        } else {
            [0.0; 2]
        };
    }
    #[allow(dead_code)]
    fn wanted(&self, key: Key) -> bool {
        self.wanted.iter().flatten().any(|&k| k == key)
    }
    fn missing(&self, key: Key) -> bool {
        self.missing.iter().flatten().any(|&k| k == key)
    }
    fn remember_missing(&mut self, key: Key) {
        self.missing[self.missing_next] = Some(key);
        self.missing_next = (self.missing_next + 1) % MISSING_CACHE;
    }
    /// c-038: every wanted cell is either GPU-ready or known missing (loading screen can end).
    pub fn settled(&self) -> bool {
        self.frame > 0 && self.wanted.iter().flatten().all(|&k| self.missing(k) || self.slot_for(k).map_or(false, |i| self.slots[i].ready.is_some() && self.slots[i].retire_at.is_none()))
    }

    fn slot_for(&self, key: Key) -> Option<usize> {
        self.slots.iter().position(|s| s.key == Some(key))
    }
    fn resident_cpu_bytes(&self) -> usize {
        // Partial slots pay the full decoded estimate; ready slots are reduced
        // to the CPU data that remains after texture/mesh upload.
        self.slots.iter().fold(0usize, |n, s| {
            n.saturating_add(s.estimated_bytes)
        })
    }
    fn free_slot(&self) -> Option<usize> {
        self.slots.iter().position(|s| s.key.is_none())
    }
fn drain_worker(&mut self, log: &mut dyn FnMut(&str)) {
    match self.worker.rx.try_recv() {
        Ok(msg) => {
            self.worker.in_flight = None;
            if let Some(i) = self.slot_for(msg.key) {
                match msg.result {
                    Ok(cpu) => {
                        let nt = cpu.render.textures.len();
                        let nc = cpu.render.chunks.len();
                        let timings = cpu.timings;
                        self.slots[i].estimated_bytes = cpu.estimated_bytes;
                        self.slots[i].partial = Some(Partial {
                            cpu,
                            textures: Vec::with_capacity(nt),
                            chunks: Vec::with_capacity(nc),
                            texture_at: 0,
                            chunk_at: 0,
                            chunk_uploaded: vec![false; nc],
                            timings,
                        });
                        log("CPU pack ready; GPU upload queued");
                    }
                    Err(e) => {
                        self.remember_missing(msg.key);
                        self.slots[i] = Slot::empty();
                        log(&e);
                    }
                }
            }
        }
        Err(TryRecvError::Empty) => {}
        Err(TryRecvError::Disconnected) => log("stream worker disconnected"),
    }
}
    fn schedule_one(&mut self, log: &mut dyn FnMut(&str)) {
        // Soft cap: one cell may cross the threshold, but no further cell is
        // admitted until retirement brings the estimate back below the limit.
        if self.worker.in_flight.is_some()
            || self.resident_cpu_bytes() >= MAX_RESIDENT_CPU_BYTES { return; }
        for key in self.wanted.iter().flatten().copied() {
            if self.missing(key) || self.slot_for(key).is_some() { continue; }
            let Some(i) = self.free_slot() else { return; };
            self.slots[i] = Slot::empty();
            self.slots[i].key = Some(key);
            match self.worker.tx.try_send(Job::Load(key)) {
                Ok(()) => {
                    self.slots[i].requested = true;
                    self.worker.in_flight = Some(key);
                    log("requested exterior pack");
                }
                Err(TrySendError::Full(_)) => { self.slots[i] = Slot::empty(); return; }
                Err(TrySendError::Disconnected(_)) => {
                    self.slots[i].failed = true; log("stream worker unavailable"); return;
                }
            }
            return;
        }
    }
fn retire_unwanted(&mut self, player: [f32; 3]) {
    let (ranked, count) = ranked_pack_keys_with_heading(
        player, self.heading_velocity_xy, self.exclude, &self.packs,
    );
    for s in &mut self.slots {
        if let Some(k) = s.key {
            let keep = Some(k) != self.exclude
                && keep_for_hysteresis(k, &ranked, count, self.max_cells);
            if !keep && s.retire_at.is_none() {
                s.retire_at = Some(self.frame + GC_FRAMES as u32);
            } else if keep {
                s.retire_at = None;
            }
        }
    }
}
    fn collect_retired(&mut self, gl: &mut dyn Gl) {
        for s in &mut self.slots {
            if s.retire_at.map_or(false, |at| self.frame >= at) {
                if let Some(c) = s.ready.take() { crate::delete_cell_gl(gl, c); } // c-036: no blank frames mid-walk
                if let Some(p) = s.partial.take() {
                    for id in p.textures { gl.delete_texture(id); }
                    for c in p.chunks {
                        gl.delete_buffer(c.vbo); gl.delete_buffer(c.ibo);
                    }
                }
                *s = Slot::empty();
            }
        }
    }
fn upload(&mut self, gl: &mut dyn Gl, player: [f32; 3], budget: StreamBudget,
          log: &mut dyn FnMut(&str)) -> StreamFrameTimings {
    let upload_started = StepTimer::start();
    let mut timings = StreamFrameTimings::default();
    let mut tex_left = budget.max_textures;
    let mut chunk_left = budget.max_chunks;
    let byte_limit = self.upload_budget.frame_limit(self.last_frame_ms);
    self.build_upload_queue(player);

    for queue_index in 0..self.upload_queue.len() {
        if upload_started.elapsed() >= UPLOAD_BUDGET {
            break;
        }
        let job = self.upload_queue[queue_index];
        if self.slots[job.slot].failed {
            continue;
        }
        match job.kind {
            UploadJobKind::Texture if tex_left == 0 => continue,
            UploadJobKind::Chunk if chunk_left == 0 => continue,
            _ => {}
        }

        let job_bytes = match job.kind {
            UploadJobKind::Texture => self.slots[job.slot]
                .partial
                .as_ref()
                .and_then(|p| p.cpu.render.textures.get(job.index))
                .map_or(0, |texture| match texture {
                    CpuTexture::Dxt { bytes, .. } | CpuTexture::Rgba { bytes, .. } => bytes.len(),
                }),
            UploadJobKind::Chunk => self.slots[job.slot]
                .partial
                .as_ref()
                .and_then(|p| p.cpu.render.chunks.get(job.index))
                .map_or(0, |chunk| chunk.vertices.len().saturating_add(chunk.indices.len())),
        };
        let bytes_left = byte_limit.saturating_sub(timings.bytes_uploaded);
        if timings.bytes_uploaded != 0 && job_bytes > bytes_left {
            break;
        }
        // A GL texture/buffer upload is atomic in the current Gl trait. Permit
        // one over-limit item on an otherwise idle frame so a large asset cannot
        // remain queued forever; the next frame is rate-limited from its sample.

        match job.kind {
            UploadJobKind::Texture => {
                let texture_at = self.slots[job.slot]
                    .partial
                    .as_ref()
                    .map_or(usize::MAX, |p| p.texture_at);
                if texture_at != job.index {
                    continue;
                }

                let timer = StepTimer::start();
                let id = gl.gen_texture();
                let (result, is_dxt) = {
                    let p = self.slots[job.slot].partial.as_ref().unwrap();
                    match &p.cpu.render.textures[job.index] {
                        CpuTexture::Dxt { fmt, width, height, bytes } => (
                            gl.upload_dxt_level0(id, fmt.to_le_bytes(), *width, *height, bytes),
                            true,
                        ),
                        CpuTexture::Rgba { width, height, bytes } => (
                            gl.upload_rgba(id, *width, *height, bytes),
                            false,
                        ),
                    }
                };
                let elapsed = timer.elapsed();
                if let Err(error) = result {
                    gl.delete_texture(id);
                    self.slots[job.slot].failed = true;
                    log(&error);
                    continue;
                }

                self.upload_budget.observe_upload(job_bytes, elapsed);
                timings.bytes_uploaded = timings.bytes_uploaded.saturating_add(job_bytes);
                if is_dxt {
                    timings.gl_dxt += elapsed;
                } else {
                    timings.gl_rgba += elapsed;
                }
                let p = self.slots[job.slot].partial.as_mut().unwrap();
                if is_dxt {
                    p.timings.gl_dxt += elapsed;
                } else {
                    p.timings.gl_rgba += elapsed;
                }
                p.textures.push(id);
                p.texture_at += 1;
                tex_left -= 1;
            }
            UploadJobKind::Chunk => {
                let can_upload = self.slots[job.slot].partial.as_ref().map_or(false, |p| {
                    p.texture_at == p.cpu.render.textures.len()
                        && !p.chunk_uploaded[job.index]
                });
                if !can_upload {
                    continue;
                }

                let (gpu_chunk, elapsed) = {
                    let p = self.slots[job.slot].partial.as_ref().unwrap();
                    let c = &p.cpu.render.chunks[job.index];
                    let timer = StepTimer::start();
                    let vbo = gl.gen_buffer();
                    let ibo = gl.gen_buffer();
                    gl.buffer_data(false, vbo, &c.vertices);
                    gl.buffer_data(true, ibo, &c.indices);
                    let elapsed = timer.elapsed();
                    let gpu_chunk = GpuChunk {
                        vbo,
                        ibo,
                        index_count: c.index_count,
                        material: c.material,
                        aabb_min: c.aabb_min,
                        aabb_max: c.aabb_max,
                        lod1_offset: c.lod1_offset,
                        lod1_count: c.lod1_count,
                        size_class: c.size_class,
                        flags: c.flags,
                        far_group: c.far_group,
                        group_center: c.group_center,
                        lod_state: std::cell::Cell::new(0),
                    };
                    (gpu_chunk, elapsed)
                };

                self.upload_budget.observe_upload(job_bytes, elapsed);
                timings.bytes_uploaded = timings.bytes_uploaded.saturating_add(job_bytes);
                timings.gl_mesh += elapsed;
                let p = self.slots[job.slot].partial.as_mut().unwrap();
                p.timings.gl_mesh += elapsed;
                p.chunks.push(gpu_chunk);
                p.chunk_uploaded[job.index] = true;
                p.chunk_at += 1;
                chunk_left -= 1;
            }
        }
    }

    // Publication remains atomic: no Cell enters `ready` until every texture
    // and every chunk has its GPU object. The renderer therefore cannot see a
    // half-uploaded cell.
    for i in 0..self.slots.len() {
        let complete = self.slots[i].partial.as_ref().map_or(false, |p| {
            p.texture_at == p.cpu.render.textures.len()
                && p.chunk_at == p.cpu.render.chunks.len()
        });
        if !complete || self.slots[i].failed {
            continue;
        }
        let p = self.slots[i].partial.take().unwrap();
        self.slots[i].estimated_bytes = p.cpu.retained_estimated_bytes;
        let key = self.slots[i].key.unwrap();
        let name = key.name(&self.world);
        log(&format!(
            "stream-cell {name} file_read={:.2}ms parse={:.2}ms physics={:.2}ms actors=deferred sidecars={:.2}ms gl_rgba={:.2}ms gl_dxt={:.2}ms gl_mesh={:.2}ms audio=deferred",
            p.timings.file_read.as_secs_f64() * 1000.0,
            p.timings.parse.as_secs_f64() * 1000.0,
            p.timings.physics.as_secs_f64() * 1000.0,
            p.timings.sidecars.as_secs_f64() * 1000.0,
            p.timings.gl_rgba.as_secs_f64() * 1000.0,
            p.timings.gl_dxt.as_secs_f64() * 1000.0,
            p.timings.gl_mesh.as_secs_f64() * 1000.0,
        ));
        self.slots[i].ready = Some(Cell {
            name,
            textures: p.textures,
            materials: p.cpu.render.materials,
            chunks: p.chunks,
            world: Some(p.cpu.world),
            spawn: p.cpu.spawn,
            doors: p.cpu.doors,
            actor_data: p.cpu.actor_data,
            aabb: p.cpu.render.aabb,
        });
        log("exterior cell GPU-ready");
    }

    timings.upload_queue_len = self.pending_upload_count();
    timings.upload_total = upload_started.elapsed();
    timings
}

    fn cleanup_failed(&mut self, gl: &mut dyn Gl) {
        let mut failed_keys = [None; MAX_CELLS];
        let mut failed_count = 0usize;
        for s in &mut self.slots {
            if !s.failed { continue; }
            if let Some(key) = s.key {
                failed_keys[failed_count] = Some(key);
                failed_count += 1;
            }
            if let Some(c) = s.ready.take() {
                crate::delete_cell_gl(gl, c);
            }
            if let Some(p) = s.partial.take() {
                for id in p.textures { gl.delete_texture(id); }
                for c in p.chunks {
                    gl.delete_buffer(c.vbo);
                    gl.delete_buffer(c.ibo);
                }
            }
            *s = Slot::empty();
        }
        for key in failed_keys[..failed_count].iter().flatten().copied() {
            self.remember_missing(key);
        }
    }

    /// Main-thread call once per frame. No GL call occurs on the worker.
    pub fn update(&mut self, gl: &mut dyn Gl, player: [f32; 3],
                  budget: StreamBudget, log: &mut dyn FnMut(&str)) -> Duration {
        self.update_profiled(gl, player, budget, log).upload_total
    }

pub fn update_profiled(&mut self, gl: &mut dyn Gl, player: [f32; 3],
                       budget: StreamBudget, log: &mut dyn FnMut(&str)) -> StreamFrameTimings {
    let update_started = StepTimer::start();
    let mut timings = StreamFrameTimings::default();
    if self.suspended {
        timings.update_total = update_started.elapsed();
        return timings;
    }
    self.frame = self.frame.wrapping_add(1);
    self.make_wanted(player);
    let timer = StepTimer::start();
    self.drain_worker(log);
    timings.worker_receive = timer.elapsed();
    self.retire_unwanted(player);
    let timer = StepTimer::start();
    self.collect_retired(gl);
    timings.gl_delete += timer.elapsed();
    self.schedule_one(log);
    let upload = self.upload(gl, player, budget, log);
    timings.gl_rgba = upload.gl_rgba;
    timings.gl_dxt = upload.gl_dxt;
    timings.gl_mesh = upload.gl_mesh;
    timings.upload_total = upload.upload_total;
    timings.bytes_uploaded = upload.bytes_uploaded;
    timings.upload_queue_len = upload.upload_queue_len;
    if self.frame % 60 == 0 {
        log(&format!(
            "stream-upload frame={} bytes={} queue={} byte_cap={} measured_Bps={:.0}",
            self.frame,
            timings.bytes_uploaded,
            timings.upload_queue_len,
            self.upload_budget.current_bytes,
            self.upload_budget.bytes_per_second,
        ));
    }
    let timer = StepTimer::start();
    self.cleanup_failed(gl);
    timings.gl_delete += timer.elapsed();
    timings.update_total = update_started.elapsed();
    timings
}
    /// c-036: the app already holds this grid cell (entered by a door); never load it here.
    pub fn set_exclude(&mut self, gx_gy: Option<(i32, i32)>) { self.exclude = gx_gy.map(|(gx, gy)| Key { gx, gy }); }
    /// c-036: drop every resident or half-uploaded cell now (going indoors). Worker results still in flight are ignored later.
    pub fn unload_all(&mut self, gl: &mut dyn Gl) {
        for s in &mut self.slots {
            if let Some(c) = s.ready.take() { crate::delete_cell_gl(gl, c); }
            if let Some(p) = s.partial.take() { for id in p.textures { gl.delete_texture(id); } for c in p.chunks { gl.delete_buffer(c.vbo); gl.delete_buffer(c.ibo); } }
            *s = Slot::empty();
        }
    }

/// Retain all ready/partial slots while indoors, but stop selecting new
/// exterior cells, retiring existing ones, receiving worker results or uploads.
pub fn set_suspended(&mut self, suspended: bool) {
    self.suspended = suspended;
}

pub fn is_suspended(&self) -> bool {
    self.suspended
}

pub fn cells(&self) -> impl Iterator<Item = &Cell> {
    let visible = !self.suspended;
    self.slots.iter()
        .filter(move |slot| visible && slot.retire_at.is_none())
        .filter_map(|slot| slot.ready.as_ref())
}
    /// Ready cells retained for the GC grace period, including cells marked for retirement.
    pub fn resident_cells(&self) -> impl Iterator<Item = &Cell> {
        self.slots.iter().filter_map(|s| s.ready.as_ref())
    }
    /// Mutable access used to transfer ACT1 bytes into deferred upload jobs.
    pub fn resident_cells_mut(&mut self) -> impl Iterator<Item = &mut Cell> {
        self.slots.iter_mut().filter_map(|s| s.ready.as_mut())
    }
    /// Door's concrete fields were not supplied; reuse the project's exact hit
    /// predicate instead of guessing its geometry representation.
    pub fn door_hit_by<F>(&self, feet: [f32; 3], mut hit: F) -> Option<&Door>
    where F: FnMut(&Door, [f32; 3]) -> bool {
        for s in &self.slots {
            if s.retire_at.is_some() { continue; }
            if let Some(c) = &s.ready {
                if let Some(d) = c.doors.iter().find(|d| hit(d, feet)) { return Some(d); }
            }
        }
        None
    }

    /// Collision dispatch adapter: apply movement once in the first world,
    /// then ask other overlapping worlds for zero-delta depenetration. Replace
    /// with the exact existing move_capsule signature when that declaration
    /// is available; it was not included in the interface excerpt.
    pub fn move_capsule_with<R, F>(&self, feet: [f32; 3], radius: f32,
                                   mut apply: F) -> Option<R>
    where F: FnMut(&collide::World, bool) -> R {
        let mut order = [0usize; MAX_CELLS];
        let mut count = 0;
        for (i, s) in self.slots.iter().enumerate() {
            if s.retire_at.is_some() { continue; }
            let Some(c) = &s.ready else { continue; };
            let (lo, hi) = c.aabb;
            if feet[0] + radius < lo[0] || feet[0] - radius > hi[0]
                || feet[1] + radius < lo[1] || feet[1] - radius > hi[1] { continue; }
            order[count] = i; count += 1;
        }
        if count == 0 { return None; }
        let first = self.slots[order[0]].ready.as_ref().unwrap();
        let out = apply(first.world.as_ref()?, true);
        for n in 1..count {
            let c = self.slots[order[n]].ready.as_ref().unwrap();
            let _ = apply(c.world.as_ref()?, false);
        }
        Some(out)
    }
}

// Claude (round 15 reconcile): walk across the 3 real baked exterior packs with the counting MockGl.
#[cfg(test)]
mod tests_walk {
    use super::*;
    use crate::tests::MockGl;

    fn run(s: &mut ExteriorStreamer, gl: &mut MockGl, p: [f32; 3], frames: usize) {
        for _ in 0..frames {
            s.update(gl, p, StreamBudget { max_chunks: 8, max_textures: 4 }, &mut |m| eprintln!("{m}"));
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    // c-038: stepping out of Doc Mitchell's house (left half of -18_0) must stream the saloon side (-17_0, -17_1)
    #[test]
    fn docs_door_window_faces_baked_cells() {
        let dir = "../../../logs/bake";
        if !std::path::Path::new(dir).join("WastelandNV_-17_0.vpak").exists() { return; }
        let mut gl = MockGl::new();
        let mut s = ExteriorStreamer::new(dir, "WastelandNV", 4, Box::new(crate::VpakDecoder));
        s.set_exclude(Some((-18, 0)));
        let door = [-73162.93, 1312.4, 8686.4];
        let mut frames = 0;
        while !s.settled() && frames < 3000 { run(&mut s, &mut gl, door, 1); frames += 1; }
        let names: Vec<&str> = s.cells().map(|c| c.name.as_str()).collect();
        eprintln!("doc door: settled after {frames} frames, streamed {names:?}");
        assert!(s.settled());
        // Every selected pack-backed key must be GPU-ready, not merely present
        // in the missing cache. This catches capacity/accounting stalls and bad packs.
        for key in s.wanted.iter().flatten().copied() {
            let name = key.name("WastelandNV");
            assert!(names.contains(&name.as_str()), "wanted pack {name} did not become ready");
        }
        s.unload_all(&mut gl);
        assert_eq!(gl.live_tex.len() + gl.live_buf.len(), 0);
    }

    #[test]
    fn walk_real_packs_bounded_and_clean() {
        let dir = "../../../logs/bake";
        if !std::path::Path::new(dir).join("WastelandNV_-18_0.vpak").exists() { eprintln!("skip: no baked packs"); return; }
        let mut gl = MockGl::new();
        let mut s = ExteriorStreamer::new(dir, "WastelandNV", 4, Box::new(crate::VpakDecoder));
        let (a, b) = ([-18.0 * 4096.0 + 2048.0, 2048.0], [-17.0 * 4096.0 + 2048.0, 4096.0 + 2048.0]);
        let (mut max_live, mut max_ready) = (0usize, 0usize);
        for step in 0..=400 {
            let t = step as f32 / 400.0;
            run(&mut s, &mut gl, [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, 8400.0], 4);
            max_live = max_live.max(gl.live_tex.len() + gl.live_buf.len());
            max_ready = max_ready.max(s.cells().count());
        }
        run(&mut s, &mut gl, [b[0], b[1], 8400.0], 600);
        let names: Vec<&str> = s.cells().map(|c| c.name.as_str()).collect();
        eprintln!("walk: max_live_gl_ids={max_live} max_ready={max_ready} ready_at_end={names:?}");
        assert!(names.contains(&"WastelandNV_-17_1"), "destination cell never became ready");
        // Four wanted cells plus the single resident hysteresis slot.
        assert!(max_ready <= MAX_CELLS);
        run(&mut s, &mut gl, [400000.0, 400000.0, 0.0], 600);
        assert_eq!(s.cells().count(), 0, "cells still resident far away");
        assert_eq!(gl.live_tex.len() + gl.live_buf.len(), 0, "GL ids leaked");
    }
}

#[cfg(test)]
mod tests_prefetch {
    use super::*;

    fn pack_set(keys: &[(i32, i32)]) -> HashSet<Key> {
        keys.iter().map(|&(gx, gy)| Key { gx, gy }).collect()
    }

    #[test]
    fn prefetches_neighbour_before_crossing() {
        let packs = pack_set(&[(0, 0), (1, 0)]);
        let wanted = prefetch_wanted(
            [CELL_UNITS - 200.0, CELL_UNITS * 0.5, 0.0],
            None,
            MAX_WANTED_CELLS,
            &packs,
        );
        assert_eq!(wanted[0], Some(Key { gx: 0, gy: 0 }));
        assert_eq!(wanted[1], Some(Key { gx: 1, gy: 0 }));
        assert_eq!(wanted[2], None);
    }

    #[test]
    fn fills_from_existing_packs_even_at_cell_center() {
        let packs = pack_set(&[(0, 0), (1, 0), (0, 1), (1, 1)]);
        let wanted = prefetch_wanted(
            [CELL_UNITS * 0.5, CELL_UNITS * 0.5, 0.0],
            None,
            MAX_WANTED_CELLS,
            &packs,
        );
        assert_eq!(wanted[0], Some(Key { gx: 0, gy: 0 }));
        assert_eq!(wanted.iter().flatten().count(), MAX_WANTED_CELLS);
        assert_eq!(wanted[1], Some(Key { gx: 1, gy: 0 }));
        assert_eq!(wanted[2], Some(Key { gx: 0, gy: 1 }));
        assert_eq!(wanted[3], Some(Key { gx: 1, gy: 1 }));
    }

    #[test]
    fn excludes_the_door_entry_cell() {
        let current = Key { gx: 0, gy: 0 };
        let packs = pack_set(&[(0, 0), (1, 0)]);
        let wanted = prefetch_wanted(
            [CELL_UNITS - 200.0, CELL_UNITS * 0.5, 0.0],
            Some(current),
            MAX_WANTED_CELLS,
            &packs,
        );
        assert_eq!(wanted[0], Some(Key { gx: 1, gy: 0 }));
        assert!(wanted[1].is_none());
    }

    #[test]
    fn partial_ring_uses_only_existing_packs_and_fills_available_capacity() {
        let packs = pack_set(&[(-1, 0), (0, 0), (1, 1)]);
        let wanted = prefetch_wanted(
            [CELL_UNITS * 0.5, CELL_UNITS * 0.5, 0.0],
            None,
            MAX_WANTED_CELLS,
            &packs,
        );
        assert_eq!(wanted.iter().flatten().count(), 3);
        assert!(wanted.iter().flatten().all(|key| packs.contains(key)));
        assert!(wanted.contains(&Some(Key { gx: -1, gy: 0 })));
        assert!(wanted.contains(&Some(Key { gx: 0, gy: 0 })));
        assert!(wanted.contains(&Some(Key { gx: 1, gy: 1 })));
        assert!(wanted[3].is_none());
    }

    #[test]
    fn retirement_keeps_nearest_max_plus_one_but_not_the_next_pack() {
        let mut keys = Vec::new();
        for gy in -1..=1 {
            for gx in -1..=1 {
                keys.push((gx, gy));
            }
        }
        let packs = pack_set(&keys);
        let (ranked, count) = ranked_pack_keys(
            [CELL_UNITS * 0.5, CELL_UNITS * 0.5, 0.0],
            None,
            &packs,
        );
        assert_eq!(count, 9);
        let max_cells = MAX_WANTED_CELLS;
        let retained = ranked[max_cells].unwrap();
        let retired = ranked[max_cells + 1].unwrap();
        assert!(keep_for_hysteresis(retained, &ranked, count, max_cells));
        assert!(!keep_for_hysteresis(retired, &ranked, count, max_cells));
    }

    #[test]
    fn heading_at_threshold_preserves_stationary_ring_order() {
        let packs = pack_set(&[
            (-1, -1), (0, -1), (1, -1),
            (-1, 0),  (0, 0),  (1, 0),
            (-1, 1),  (0, 1),  (1, 1),
            (2, 0),
        ]);
        let player = [CELL_UNITS * 0.5, CELL_UNITS * 0.5, 0.0];
        let (normal, normal_count) = ranked_pack_keys(player, None, &packs);
        let (at_threshold, threshold_count) = ranked_pack_keys_with_heading(
            player,
            [HEADING_SPEED_THRESHOLD, 0.0],
            None,
            &packs,
        );
        assert_eq!(threshold_count, normal_count);
        assert_eq!(&at_threshold[..threshold_count], &normal[..normal_count]);
    }

    #[test]
    fn heading_selection_respects_max_cells() {
        let packs = pack_set(&[
            (-1, -1), (0, -1), (1, -1),
            (-1, 0),  (0, 0),  (1, 0),
            (-1, 1),  (0, 1),  (1, 1),
            (2, 0),
        ]);
        let wanted = prefetch_wanted_with_heading(
            [CELL_UNITS - 196.0, CELL_UNITS * 0.5, 0.0],
            [300.0, 0.0],
            None,
            2,
            &packs,
        );
        assert_eq!(wanted.iter().flatten().count(), 2);
    }

    #[test]
    fn heading_rank_advances_one_diagonal_grid_cell_per_sample() {
        let packs = pack_set(&[
            (-1, -1), (0, -1), (1, -1),
            (-1, 0),  (0, 0),  (1, 0),
            (-1, 1),  (0, 1),  (1, 1),
            (2, 2),
        ]);
        let player = [CELL_UNITS * 0.5, CELL_UNITS * 0.5, 0.0];
        let (ranked, count) = ranked_pack_keys_with_heading(player, [200.0, 200.0], None, &packs);
    
        assert_eq!(count, 10);
        assert!(ranked[..count].contains(&Some(Key { gx: 1, gy: 1 })));
        assert!(ranked[..count].contains(&Some(Key { gx: 2, gy: 2 })));
    }

    #[test]
    fn heading_rank_adds_forward_cells_and_sorts_toward_prediction() {
        let packs = pack_set(&[
            (-1, -1), (0, -1), (1, -1),
            (-1, 0),  (0, 0),  (1, 0),
            (-1, 1),  (0, 1),  (1, 1),
            (2, 0),
        ]);
        let player = [CELL_UNITS - 196.0, CELL_UNITS * 0.5, 0.0];
        let velocity = [300.0, 0.0];
        let (ranked, count) = ranked_pack_keys_with_heading(player, velocity, None, &packs);
    
        // The first forward cell is already in the original ring; the second is added.
        assert_eq!(count, 10);
        assert_eq!(ranked[0], Some(Key { gx: 1, gy: 0 }));
        assert!(ranked[..count].contains(&Some(Key { gx: 2, gy: 0 })));
    
        let predicted = [
            player[0] + velocity[0] * HEADING_LOOKAHEAD_SECONDS,
            player[1] + velocity[1] * HEADING_LOOKAHEAD_SECONDS,
            player[2],
        ];
        assert!(ranked[..count].windows(2).all(|pair| {
            let a = cell_distance_sq(predicted, pair[0].unwrap());
            let b = cell_distance_sq(predicted, pair[1].unwrap());
            a <= b
        }));
    }
}
#[cfg(test)]
mod tests_upload_budget {
    use super::*;

    #[test]
    fn queue_uploads_textures_then_nearest_chunks() {
        let mut jobs = [
            UploadJob {
                kind: UploadJobKind::Chunk,
                slot: 0,
                index: 0,
                distance_sq: 1.0,
            },
            UploadJob {
                kind: UploadJobKind::Texture,
                slot: 1,
                index: 0,
                distance_sq: 400.0,
            },
            UploadJob {
                kind: UploadJobKind::Chunk,
                slot: 0,
                index: 1,
                distance_sq: 900.0,
            },
            UploadJob {
                kind: UploadJobKind::Texture,
                slot: 0,
                index: 0,
                distance_sq: 4.0,
            },
        ];

        sort_upload_jobs(&mut jobs);

        assert_eq!(jobs.len(), 4);
        assert_eq!(jobs[0].kind, UploadJobKind::Texture);
        assert_eq!(jobs[0].distance_sq, 4.0);
        assert_eq!(jobs[1].kind, UploadJobKind::Texture);
        assert_eq!(jobs[1].distance_sq, 400.0);
        assert_eq!(jobs[2].kind, UploadJobKind::Chunk);
        assert_eq!(jobs[2].distance_sq, 1.0);
        assert_eq!(jobs[3].kind, UploadJobKind::Chunk);
        assert_eq!(jobs[3].distance_sq, 900.0);
    }

    #[test]
    fn measured_rate_caps_upload_bytes_to_three_ms() {
        let mut budget = AdaptiveUploadBudget::new(64 * 1024);
        budget.observe_upload(32 * 1024, Duration::from_millis(6));

        // 32 KiB / 6 ms means a 3 ms budget of 16 KiB.
        assert_eq!(budget.frame_limit(16.0), 16 * 1024);
    }

    #[test]
    fn frame_over_33_ms_halves_the_current_byte_budget() {
        let mut budget = AdaptiveUploadBudget::new(1024 * 1024);
        budget.observe_upload(512 * 1024, Duration::from_millis(1));
        let before = budget.frame_limit(16.0);
        let after = budget.frame_limit(34.0);

        assert!(before > 1);
        assert_eq!(after, before / 2);
    }

    #[test]
    fn slow_upload_rate_shrinks_below_bootstrap_cap() {
        let mut budget = AdaptiveUploadBudget::new(DEFAULT_UPLOAD_BYTES_PER_FRAME);
        budget.observe_upload(8 * 1024, Duration::from_millis(6));
        let allowed = budget.frame_limit(16.0);

        assert!(allowed > 0);
        assert!(allowed < DEFAULT_UPLOAD_BYTES_PER_FRAME);
    }
}
#[cfg(test)]
mod tests_interior_cell_buffer {
    use super::*;

    fn cell(name: &str, marker: u8) -> Cell {
        Cell {
            name: name.to_owned(),
            textures: Vec::new(),
            materials: Vec::new(),
            actor_data: vec![marker],
            chunks: Vec::new(),
            world: None,
            spawn: None,
            doors: Vec::new(),
            aabb: ([0.0; 3], [0.0; 3]),
        }
    }

    #[test]
    fn active_interior_counts_toward_three_and_oldest_inactive_is_evicted() {
        let mut buffer = InteriorCellBuffer::new(3);

        buffer.set_active(Some("A"));
        assert_eq!(buffer.resident_len(), 1);
        assert!(buffer.insert(cell("A", 1)).is_none());

        buffer.set_active(Some("B"));
        assert!(buffer.insert(cell("B", 2)).is_none());
        buffer.set_active(Some("C"));
        assert!(buffer.insert(cell("C", 3)).is_none());
        assert_eq!(buffer.inactive_len(), 3);

        let evicted = buffer.set_active(Some("D")).expect("oldest interior must leave the buffer");
        assert_eq!(evicted.name, "A");
        assert_eq!(buffer.active_name(), Some("D"));
        assert_eq!(buffer.resident_len(), 3);

        assert!(buffer.insert(cell("D", 4)).is_none());
        let reentered = buffer.take("B").expect("B remains cached");
        assert_eq!(reentered.name, "B");
        let evicted = buffer.set_active(Some("B"));
        assert!(evicted.is_none());
        assert_eq!(buffer.active_name(), Some("B"));
        assert_eq!(buffer.resident_len(), 3);
    }

    #[test]
    fn reinserting_an_existing_cell_replaces_it_and_moves_it_to_mru_front() {
        let mut buffer = InteriorCellBuffer::new(3);
        let old = buffer.insert(cell("A", 1));
        assert!(old.is_none());
        buffer.insert(cell("B", 2));
        let replaced = buffer.insert(cell("A", 9)).expect("the old A payload is replaced");
        assert_eq!(replaced.actor_data, vec![1]);

        buffer.insert(cell("C", 3));
        let evicted = buffer.set_active(Some("D")).expect("least-recent B is now the tail");
        assert_eq!(evicted.name, "B");
        let active_again = buffer.take("A").expect("refreshed A remains cached");
        assert_eq!(active_again.actor_data, vec![9]);
    }
}
