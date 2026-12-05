//! Main-thread GPU streaming; one CPU-only worker.
//! PackDecoder is the seam for the sidecar formats omitted from the interface
//! brief. It must copy every borrowed Pak byte range into owned Vecs.

use std::collections::HashSet;
use std::fs;
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::{Cell, Door, Gl, GpuChunk, GC_FRAMES};
use crate::timing::{CellLoadTimings, StepTimer};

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

fn parse_pack_key(file_name: &str, prefix: &str) -> Option<Key> {
    let stem = file_name.strip_suffix(".vpak")?;
    let coords = stem.strip_prefix(prefix)?;
    let (gx, gy) = coords.split_once('_')?;
    Some(Key { gx: gx.parse().ok()?, gy: gy.parse().ok()? })
}

/// Snapshot existing exterior packs once at streamer construction. Missing
/// files therefore never consume a wanted slot or enter the request queue.
fn scan_pack_index(dir: &str, world: &str) -> HashSet<Key> {
    let mut packs = HashSet::new();
    let prefix = format!("{world}_");
    // c-280: the worldspace subfolder when present, else the flat folder.
    let folder = crate::cell_dir(dir, &format!("{world}_0_0"));
    // c-284: archive index first (no folder listing at all).
    for name in crate::archive::list(&folder) {
        if let Some(key) = parse_pack_key(&name, &prefix) { packs.insert(key); }
    }
    if !packs.is_empty() { return packs; }
    let Ok(entries) = fs::read_dir(&folder) else { return packs; };
    // c-279: names only — DirEntry::file_type() stats each entry on the Vita, and each
    // stat rescans the folder (thousands of packs → quadratic, froze cell loading).
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else { continue; };
        if let Some(key) = parse_pack_key(file_name, &prefix) {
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
    let vpak = read_sidecar(dir, &base, "vpak", false, &mut file_read)?;
    let vcol = read_sidecar(dir, &base, "vcol", false, &mut file_read)?;
    let doors_b = read_sidecar(dir, &base, "doors", true, &mut file_read)?;
    let spawn_b = read_sidecar(dir, &base, "spawn", true, &mut file_read)?;
    let actor_data = read_sidecar(dir, &base, "act1", true, &mut file_read)?;
    let timer = StepTimer::start();
    let render = decoder.decode_vpak(&vpak)?;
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
    heading_velocity_xy: [f32; 2], // c-327 O2
    packs: HashSet<Key>,
    missing: [Option<Key>; MISSING_CACHE],
    missing_next: usize,
    exclude: Option<Key>, // c-036: the door-entry cell the app already holds
    frame: u32,
    worker: Worker,
}
impl ExteriorStreamer {
    /// c-276: the worldspace this streamer serves (e.g. WastelandNV, FreesideWorld).
    pub fn world_name(&self) -> &str { &self.world }
pub fn new(dir: &str, world: &str, max_cells: usize,
           decoder: Box<dyn PackDecoder>) -> Self {
    let dir = dir.to_owned();
    let world = world.to_owned();
    let packs = scan_pack_index(&dir, &world);
    Self {
        worker: Worker::start(dir.clone(), world.clone(), decoder),
        world, max_cells: max_cells.max(1).min(MAX_WANTED_CELLS),
        slots: std::array::from_fn(|_| Slot::empty()),
        wanted: [None; MAX_WANTED_CELLS],
        heading_velocity_xy: [0.0; 2],
        packs,
        missing: [None; MISSING_CACHE],
        missing_next: 0, exclude: None, frame: 0,
    }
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
                                cpu, textures: Vec::with_capacity(nt),
                                chunks: Vec::with_capacity(nc),
                                texture_at: 0, chunk_at: 0,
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
    fn upload(&mut self, gl: &mut dyn Gl, budget: StreamBudget,
              log: &mut dyn FnMut(&str)) -> StreamFrameTimings {
        let upload_started = StepTimer::start();
        let mut timings = StreamFrameTimings::default();
        let mut tex_left = budget.max_textures;
        let mut chunk_left = budget.max_chunks;
        for s in &mut self.slots {
            if upload_started.elapsed() >= UPLOAD_BUDGET {
                timings.upload_total = upload_started.elapsed();
                return timings;
            }
            let Some(p) = s.partial.as_mut() else { continue; };
            while tex_left > 0 && p.texture_at < p.cpu.render.textures.len() {
                if upload_started.elapsed() >= UPLOAD_BUDGET {
                    timings.upload_total = upload_started.elapsed();
                    return timings;
                }
                let t = &p.cpu.render.textures[p.texture_at];
                let id = gl.gen_texture();
                let timer = StepTimer::start();
                let result = match t {
                    CpuTexture::Dxt { fmt, width, height, bytes } =>
                        gl.upload_dxt_level0(id, fmt.to_le_bytes(), *width, *height, bytes),
                    CpuTexture::Rgba { width, height, bytes } =>
                        gl.upload_rgba(id, *width, *height, bytes),
                };
                let elapsed = timer.elapsed();
                match t {
                    CpuTexture::Dxt { .. } => {
                        timings.gl_dxt += elapsed;
                        p.timings.gl_dxt += elapsed;
                    }
                    CpuTexture::Rgba { .. } => {
                        timings.gl_rgba += elapsed;
                        p.timings.gl_rgba += elapsed;
                    }
                }
                if let Err(e) = result {
                    gl.delete_texture(id); s.failed = true; log(&e); break;
                }
                p.textures.push(id); p.texture_at += 1; tex_left -= 1;
            }
            if s.failed { continue; }
            while chunk_left > 0 && p.chunk_at < p.cpu.render.chunks.len() {
                if upload_started.elapsed() >= UPLOAD_BUDGET {
                    timings.upload_total = upload_started.elapsed();
                    return timings;
                }
                let c = &p.cpu.render.chunks[p.chunk_at];
                let timer = StepTimer::start();
                let vbo = gl.gen_buffer();
                let ibo = gl.gen_buffer();
                gl.buffer_data(false, vbo, &c.vertices);
                gl.buffer_data(true, ibo, &c.indices);
                let elapsed = timer.elapsed();
                timings.gl_mesh += elapsed;
                p.timings.gl_mesh += elapsed;
                p.chunks.push(GpuChunk {
                    vbo, ibo, index_count: c.index_count, material: c.material,
                    aabb_min: c.aabb_min, aabb_max: c.aabb_max,
                    lod1_offset: c.lod1_offset, lod1_count: c.lod1_count, size_class: c.size_class,
                    flags: c.flags, far_group: c.far_group, group_center: c.group_center,
                    lod_state: std::cell::Cell::new(0),
                });
                p.chunk_at += 1; chunk_left -= 1;
            }
            if p.texture_at == p.cpu.render.textures.len()
                && p.chunk_at == p.cpu.render.chunks.len()
            {
                let p = s.partial.take().unwrap();
                s.estimated_bytes = p.cpu.retained_estimated_bytes;
                let name = s.key.unwrap().name(&self.world);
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
                s.ready = Some(Cell {
                    name, textures: p.textures, materials: p.cpu.render.materials,
                    chunks: p.chunks, world: Some(p.cpu.world), spawn: p.cpu.spawn,
                    doors: p.cpu.doors, actor_data: p.cpu.actor_data,
                    aabb: p.cpu.render.aabb,
                });
                log("exterior cell GPU-ready");
            }
        }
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

    /// Same update and upload budget as `update`, with fixed-size timings for
    /// the app's streaming-frame peak report.
    pub fn update_profiled(&mut self, gl: &mut dyn Gl, player: [f32; 3],
                           budget: StreamBudget, log: &mut dyn FnMut(&str)) -> StreamFrameTimings {
        let update_started = StepTimer::start();
        let mut timings = StreamFrameTimings::default();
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
        let upload = self.upload(gl, budget, log);
        timings.gl_rgba = upload.gl_rgba;
        timings.gl_dxt = upload.gl_dxt;
        timings.gl_mesh = upload.gl_mesh;
        timings.upload_total = upload.upload_total;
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

    pub fn cells(&self) -> impl Iterator<Item = &Cell> {
        self.slots.iter().filter(|s| s.retire_at.is_none())
            .filter_map(|s| s.ready.as_ref())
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
