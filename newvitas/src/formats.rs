//! First use of NVForever's format crates on the Vita: open every .bsa found in the game-data
//! folder on the memory card (in parallel, on the pinned workers), count files, decode one
//! file per archive, and report time and heap cost. Nothing is kept afterwards.

use crate::config::{self, MIB};
use crate::sys;
use rayon::prelude::*;
use std::path::PathBuf;

/// Load order of the Ultimate Edition; plugins missing on the card are left out.
pub const LOAD_ORDER: [&str; 10] = [
    "FalloutNV.esm",
    "DeadMoney.esm",
    "HonestHearts.esm",
    "OldWorldBlues.esm",
    "LonesomeRoad.esm",
    "GunRunnersArsenal.esm",
    "ClassicPack.esm",
    "MercenaryPack.esm",
    "TribalPack.esm",
    "CaravanPack.esm",
];
/// WastelandNV and Goodsprings' grid cell (from the PC probe).
const WASTELAND_NV: u32 = 0x000D_A726;
const GOODSPRINGS: (i32, i32) = (-18, 0);

/// The lean ESM store on the Vita: index (scan or saved file), then the 5x5 cells around
/// Goodsprings, as the first streaming test. The store is dropped afterwards.
pub fn check_esm() {
    let dir = PathBuf::from(config::GAME_DATA_DIR);
    let plugins: Vec<&str> = LOAD_ORDER.iter().copied().filter(|p| dir.join(p).exists()).collect();
    if plugins.first() != Some(&"FalloutNV.esm") {
        crate::warn!("ESM: FalloutNV.esm not in {}; skipping the record store test", config::GAME_DATA_DIR);
        return;
    }
    let heap_before = unsafe { sys::mallinfo() }.uordblks;
    let t = crate::now_us();
    let (store, cached) = match nvv_esm::Store::open_cached(&dir, &plugins, config::RECORD_CACHE, config::ESM_INDEX_FILE) {
        Ok(s) => s,
        Err(e) => {
            crate::error!("ESM: store failed to open: {e}");
            return;
        }
    };
    let open_ms = (crate::now_us() - t) as f32 / 1000.0;
    let heap_after = unsafe { sys::mallinfo() }.uordblks;
    let s = &store.scan_stats;
    let how = if cached {
        "saved index loaded".to_string()
    } else {
        format!("scanned {:.1} MiB in {} reads and saved the index", s.bytes_read as f32 / MIB as f32, s.reads)
    };
    let tag_io = !cached && open_ms > 5000.0;
    let msg = format!(
        "ESM: {} plugins in {open_ms:.0} ms ({how}) | {} records, {} cells | index {:.2} MiB, heap +{:.2} MiB",
        plugins.len(),
        store.record_count(),
        store.cells.len(),
        store.index_bytes() as f32 / MIB as f32,
        heap_after.saturating_sub(heap_before) as f32 / MIB as f32
    );
    if tag_io {
        crate::perf!(BandwidthBound, "{msg} (memory-card read of the first scan)");
    } else {
        crate::info!("{msg}");
    }

    // Goodsprings 5x5 decoded for drawing: references, land, and every base object's model.
    let t = crate::now_us();
    let (mut cells, mut placements, mut with_land, mut bytes, mut decoded) = (0, 0, 0, 0u64, 0usize);
    let mut models = std::collections::HashMap::<u32, Option<String>>::new();
    for dy in -2..=2 {
        for dx in -2..=2 {
            let Some(cell) = store.exterior_cell(WASTELAND_NV, GOODSPRINGS.0 + dx, GOODSPRINGS.1 + dy) else { continue };
            match store.load_scene_cell(cell) {
                Ok(c) => {
                    cells += 1;
                    placements += c.placements.len();
                    with_land += usize::from(c.land.is_some());
                    bytes += c.bytes_read;
                    decoded += c.heap_bytes();
                    for p in &c.placements {
                        models.entry(p.base).or_insert_with(|| store.model_of(p.base).ok().flatten());
                    }
                }
                Err(e) => crate::error!("ESM: cell {:08X} failed to load: {e}", cell.form_id),
            }
        }
    }
    let unique_models: std::collections::HashSet<&String> = models.values().flatten().collect();
    let ms = (crate::now_us() - t) as f32 / 1000.0;
    let msg = format!(
        "ESM: Goodsprings 5x5: {cells} cells ({with_land} with land), {placements} references, {} bases, {} models | {:.2} MiB read, {:.2} MiB decoded, {ms:.0} ms",
        models.len(),
        unique_models.len(),
        bytes as f32 / MIB as f32,
        decoded as f32 / MIB as f32
    );
    // Streaming one 5x5 block must fit well inside a few frames' worth of a worker's time.
    if ms > 4.0 * config::FRAME_BUDGET_MS {
        crate::perf!(CpuBound, "{msg} (over 4 frames: cell decoding must move to the workers)");
    } else {
        crate::info!("{msg}");
    }
    let c = store.cache_stats();
    crate::info!("ESM: record cache {} entries, {:.2}/{:.0} MiB", c.entries, c.bytes as f32 / MIB as f32, c.budget as f32 / MIB as f32);
}

pub fn check_archives() {
    let dir = PathBuf::from(config::GAME_DATA_DIR);
    let Ok(read) = std::fs::read_dir(&dir) else {
        crate::warn!("Formats: {} not found. Copy your game's Data files there to test the archives.", config::GAME_DATA_DIR);
        return;
    };
    let mut paths: Vec<PathBuf> =
        read.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bsa"))).collect();
    paths.sort();
    if paths.is_empty() {
        crate::warn!("Formats: no .bsa files in {}", config::GAME_DATA_DIR);
        return;
    }

    let heap_before = unsafe { sys::mallinfo() }.uordblks;
    let t0 = crate::now_us();
    let results: Vec<String> = paths
        .par_iter()
        .map(|path| {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let t = crate::now_us();
            let mut archive = match fnv_bsa::Archive::open(path) {
                Ok(a) => a,
                Err(e) => return format!("{name}: open failed: {e}"),
            };
            let open_ms = (crate::now_us() - t) as f32 / 1000.0;
            let files = archive.header.file_count;
            // Decode the first file as a smoke test of inflate and the stored layout.
            let first = archive.entries().next().map(|e| (e.path(), e.record.clone()));
            let decoded = match first {
                Some((p, rec)) => {
                    let t = crate::now_us();
                    match archive.extract(&rec) {
                        Ok(bytes) => format!("{p} -> {} bytes in {:.1} ms", bytes.len(), (crate::now_us() - t) as f32 / 1000.0),
                        Err(e) => format!("{p} -> decode failed: {e}"),
                    }
                }
                None => "empty".to_string(),
            };
            format!("{name}: {files} files, tables read in {open_ms:.1} ms on core {}; {decoded}", crate::cpu::current_core())
        })
        .collect();
    let total_ms = (crate::now_us() - t0) as f32 / 1000.0;
    let heap_after = unsafe { sys::mallinfo() }.uordblks;

    for r in &results {
        crate::info!("Formats: {r}");
    }
    crate::info!(
        "Formats: {} archives in {:.0} ms; their tables took {:.1} MiB of heap while open",
        paths.len(),
        total_ms,
        heap_after.saturating_sub(heap_before) as f32 / MIB as f32
    );
}
