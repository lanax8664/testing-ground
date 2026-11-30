//! Enumerate and bake every exterior CELL in one WRLD.
//!
//! The worker calls deliberately go through the existing `run_bake` path so
//! that exterior loading, output naming, and all current sidecars stay shared.

use esm::{FourCC, Plugin};
use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Instant;

const CELL_SIZE: f32 = 4096.0;
const HALF_CELL: f32 = CELL_SIZE * 0.5;
const FNV64_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV64_PRIME: u64 = 0x0000_0100_0000_01b3;
// Bump this when the world-bake output semantics change.
const BAKER_VERSION: &[u8] = b"fnv-bake-world-v1";

#[derive(Debug, Clone)]
struct WorldCell {
    grid_x: i32,
    grid_y: i32,
    raw_record_hash: u64,
}

#[derive(Debug)]
struct WorkerResult {
    name: String,
    status: WorkerStatus,
    bytes: u64,
    error: Option<String>,
}

#[derive(Debug, Clone, Copy)]
enum WorkerStatus {
    Baked,
    Skipped,
    Failed,
}

fn fourcc(bytes: &[u8; 4]) -> FourCC {
    FourCC::new(bytes)
}

/// Returns exterior grid cells associated with the requested WRLD.
///
/// CELL records without a valid XCLC are excluded; the existing exterior
/// loader treats the no-XCLC CELL as the world's persistent cell, not a grid
/// cell. The raw record hash includes the 24-byte record header and the
/// on-disk payload, including its compressed representation when applicable.
fn enumerate_world_cells(plugin: &Plugin, worldspace: &str) -> Result<Vec<WorldCell>, String> {
    let world = plugin
        .find_by_editor_id(worldspace, Some(esm::sig::WRLD))
        .map_err(|error| format!("finding WRLD {worldspace}: {error}"))?
        .ok_or_else(|| format!("worldspace {worldspace} not found"))?;
    let world_id = world.header.form_id;
    let xclc_kind = fourcc(b"XCLC");
    let mut cells = Vec::new();
    let mut seen = BTreeSet::new();

    for entry in plugin
        .records_of_type(esm::sig::CELL)
        .filter(|entry| entry.world == Some(world_id))
    {
        let record = match plugin.record(entry) {
            Ok(record) => record,
            Err(_) => continue,
        };
        let Some(xclc) = record.get(xclc_kind) else {
            continue;
        };
        if xclc.data.len() < 8 {
            continue;
        }
        let grid_x = i32::from_le_bytes(
            xclc.data[0..4]
                .try_into()
                .map_err(|_| "invalid XCLC grid X".to_string())?,
        );
        let grid_y = i32::from_le_bytes(
            xclc.data[4..8]
                .try_into()
                .map_err(|_| "invalid XCLC grid Y".to_string())?,
        );
        if !seen.insert((grid_x, grid_y)) {
            return Err(format!(
                "duplicate exterior grid cell {grid_x},{grid_y} in {worldspace}"
            ));
        }
        cells.push(WorldCell {
            grid_x,
            grid_y,
            raw_record_hash: fnv1a64(plugin.record_bytes(entry)),
        });
    }

    cells.sort_by_key(|cell| (cell.grid_x, cell.grid_y));
    Ok(cells)
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash = FNV64_OFFSET;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(FNV64_PRIME);
    }
    hash
}

fn hash_field(hash: &mut u64, bytes: &[u8]) {
    for byte in (bytes.len() as u64).to_le_bytes().iter().chain(bytes.iter()) {
        *hash ^= u64::from(*byte);
        *hash = hash.wrapping_mul(FNV64_PRIME);
    }
}

fn manifest_contents(
    cell: &WorldCell,
    worldspace: &str,
    cap: u32,
    chunk_size: f32,
    euler: &str,
    radius: i32,
) -> String {
    let mut hash = FNV64_OFFSET;
    hash_field(&mut hash, BAKER_VERSION);
    hash_field(&mut hash, &cell.raw_record_hash.to_le_bytes());
    hash_field(&mut hash, worldspace.as_bytes());
    hash_field(&mut hash, &cell.grid_x.to_le_bytes());
    hash_field(&mut hash, &cell.grid_y.to_le_bytes());
    hash_field(&mut hash, &cap.to_le_bytes());
    hash_field(&mut hash, &chunk_size.to_bits().to_le_bytes());
    hash_field(&mut hash, euler.as_bytes());
    hash_field(&mut hash, &radius.to_le_bytes());
    format!("FNV-WORLD-MANIFEST-1\n{hash:016x}\n")
}

fn output_name(worldspace: &str, cell: &WorldCell) -> String {
    format!("{worldspace}_{}_{}", cell.grid_x, cell.grid_y)
}

fn output_bytes(out: &Path, name: &str) -> u64 {
    // These are the per-cell files written by the current run_bake path.
    [".vpak", ".glb", ".vcol", ".spawn", ".doors", "_report.txt"]
        .iter()
        .fold(0u64, |total, suffix| {
            let path = out.join(format!("{name}{suffix}"));
            total.saturating_add(fs::metadata(path).map_or(0, |metadata| metadata.len()))
        })
}

fn parse_optional_usize(name: &str) -> Result<Option<usize>, String> {
    match env::var(name) {
        Ok(value) => value
            .parse::<usize>()
            .map(Some)
            .map_err(|_| format!("{name} must be a non-negative integer, got '{value}'")),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(format!("reading {name}: {error}")),
    }
}

fn bake_one(
    data: &Path,
    out: &Path,
    worldspace: &str,
    cell: &WorldCell,
    cap: u32,
    chunk_size: f32,
    euler: &str,
    radius: i32,
    force: bool,
) -> WorkerResult {
    let name = output_name(worldspace, cell);
    let pack_path = out.join(format!("{name}.vpak"));
    let manifest_path = out.join(format!("{name}.world-manifest"));
    let manifest = manifest_contents(cell, worldspace, cap, chunk_size, euler, radius);

    let is_current = !force
        && pack_path.is_file()
        && fs::read_to_string(&manifest_path)
            .map(|contents| contents == manifest)
            .unwrap_or(false);
    if is_current {
        return WorkerResult {
            name: name.clone(),
            status: WorkerStatus::Skipped,
            bytes: output_bytes(out, &name),
            error: None,
        };
    }

    let center = [
        cell.grid_x as f32 * CELL_SIZE + HALF_CELL,
        cell.grid_y as f32 * CELL_SIZE + HALF_CELL,
    ];
    match crate::bake::run_bake(
        data,
        out,
        &name,
        cap,
        chunk_size,
        euler,
        Some((worldspace, center, radius)),
    ) {
        Ok(()) => match fs::write(&manifest_path, manifest) {
            Ok(()) => WorkerResult {
                name: name.clone(),
                status: WorkerStatus::Baked,
                bytes: output_bytes(out, &name),
                error: None,
            },
            Err(error) => WorkerResult {
                name: name.clone(),
                status: WorkerStatus::Failed,
                bytes: output_bytes(out, &name),
                error: Some(format!("writing {}: {error}", manifest_path.display())),
            },
        },
        Err(error) => WorkerResult {
            name: name.clone(),
            status: WorkerStatus::Failed,
            bytes: output_bytes(out, &name),
            error: Some(error),
        },
    }
}

/// Bake every exterior cell in `worldspace` using the existing exterior path.
///
/// `FNV_JOBS` controls the worker count (CPU count by default),
/// `FNV_WORLD_LIMIT` keeps only the nearest N cells to Goodsprings (-18,0),
/// `FNV_FORCE=1` disables incremental skips, and `FNV_EXT_R` is passed through
/// to the existing exterior loader (default 0, as in bake-ext).
pub fn run_bake_world(
    data: &Path,
    out: &Path,
    worldspace: &str,
    cap: u32,
    chunk_size: f32,
    euler: &str,
) -> Result<(), String> {
    if worldspace.is_empty()
        || worldspace == "."
        || worldspace == ".."
        || worldspace.contains('/')
        || worldspace.contains('\\')
    {
        return Err(format!("invalid worldspace EditorID '{worldspace}'"));
    }

    let radius = env::var("FNV_EXT_R")
        .ok()
        .and_then(|value| value.parse::<i32>().ok())
        .unwrap_or(0);
    if radius < 0 {
        return Err("FNV_EXT_R must be >= 0".into());
    }

    let default_jobs = thread::available_parallelism()
        .map(|count| count.get())
        .unwrap_or(1);
    let jobs = match env::var("FNV_JOBS") {
        Ok(value) => value
            .parse::<usize>()
            .map_err(|_| format!("FNV_JOBS must be a positive integer, got '{value}'"))?,
        Err(env::VarError::NotPresent) => default_jobs,
        Err(error) => return Err(format!("reading FNV_JOBS: {error}")),
    };
    if jobs == 0 {
        return Err("FNV_JOBS must be >= 1".into());
    }
    let world_limit = parse_optional_usize("FNV_WORLD_LIMIT")?;
    let force = env::var("FNV_FORCE").ok().as_deref() == Some("1");

    let plugin_path = data.join("FalloutNV.esm");
    let plugin = Plugin::open(&plugin_path)
        .map_err(|error| format!("opening {}: {error}", plugin_path.display()))?;
    let mut cells = enumerate_world_cells(&plugin, worldspace)?;
    if cells.is_empty() {
        return Err(format!("worldspace {worldspace} has no exterior CELL records with XCLC"));
    }

    // Stable nearest-first order makes FNV_WORLD_LIMIT deterministic.
    cells.sort_by_key(|cell| {
        let dx = i128::from(cell.grid_x) - i128::from(-18i32);
        let dy = i128::from(cell.grid_y);
        (dx * dx + dy * dy, cell.grid_x, cell.grid_y)
    });
    if let Some(limit) = world_limit {
        cells.truncate(limit);
    }

    fs::create_dir_all(out).map_err(|error| {
        format!("creating output directory {}: {error}", out.display())
    })?;

    let total = cells.len();
    let worker_count = jobs.min(total);
    let next = AtomicUsize::new(0);
    let started = Instant::now();
    let (sender, receiver) = mpsc::channel::<WorkerResult>();
    let mut baked = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;
    let mut total_bytes = 0u64;

    if worker_count > 0 {
        thread::scope(|scope| {
            for _ in 0..worker_count {
                let sender = sender.clone();
                let cells_ref = &cells;
                let next_ref = &next;
                scope.spawn(move || loop {
                    let index = next_ref.fetch_add(1, Ordering::Relaxed);
                    let Some(cell) = cells_ref.get(index) else {
                        break;
                    };
                    let result = bake_one(
                        data,
                        out,
                        worldspace,
                        cell,
                        cap,
                        chunk_size,
                        euler,
                        radius,
                        force,
                    );
                    if sender.send(result).is_err() {
                        break;
                    }
                });
            }
            drop(sender);
            let mut completed = 0usize;
            while let Ok(result) = receiver.recv() {
                completed += 1;
                total_bytes = total_bytes.saturating_add(result.bytes);
                match result.status {
                    WorkerStatus::Baked => {
                        baked += 1;
                        println!("[{completed}/{total}] baked  {} ({} bytes)", result.name, result.bytes);
                    }
                    WorkerStatus::Skipped => {
                        skipped += 1;
                        println!("[{completed}/{total}] skipped {} ({} bytes)", result.name, result.bytes);
                    }
                    WorkerStatus::Failed => {
                        failed += 1;
                        println!("[{completed}/{total}] FAILED  {}: {}", result.name, result.error.as_deref().unwrap_or("unknown error"));
                    }
                }
            }
        });
    }

    println!(
        "bake-world {worldspace}: cells={} baked={} skipped={} failed={} bytes={} jobs={} elapsed={:?}",
        total,
        baked,
        skipped,
        failed,
        total_bytes,
        worker_count,
        started.elapsed()
    );

    if failed > 0 {
        Err(format!("bake-world: {failed} of {total} cell(s) failed"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn subrecord(kind: &[u8; 4], data: &[u8], out: &mut Vec<u8>) {
        out.extend_from_slice(kind);
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
    }

    fn record(kind: &[u8; 4], form_id: u32, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(24 + data.len());
        out.extend_from_slice(kind);
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&form_id.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&44u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    fn group(label: [u8; 4], group_type: i32, children: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(24 + children.len());
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((24 + children.len()) as u32).to_le_bytes());
        out.extend_from_slice(&label);
        out.extend_from_slice(&group_type.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(children);
        out
    }

    fn world_record(form_id: u32, editor_id: &str, full_name: &str) -> Vec<u8> {
        let mut data = Vec::new();
        subrecord(b"EDID", format!("{editor_id}\0").as_bytes(), &mut data);
        subrecord(b"FULL", format!("{full_name}\0").as_bytes(), &mut data);
        record(b"WRLD", form_id, &data)
    }

    fn cell_record(
        form_id: u32,
        editor_id: &str,
        full_name: &str,
        grid: Option<(i32, i32)>,
    ) -> Vec<u8> {
        let mut data = Vec::new();
        subrecord(b"EDID", format!("{editor_id}\0").as_bytes(), &mut data);
        subrecord(b"FULL", format!("{full_name}\0").as_bytes(), &mut data);
        if let Some((x, y)) = grid {
            let mut xclc = Vec::new();
            xclc.extend_from_slice(&x.to_le_bytes());
            xclc.extend_from_slice(&y.to_le_bytes());
            xclc.extend_from_slice(&0u32.to_le_bytes());
            subrecord(b"XCLC", &xclc, &mut data);
        }
        record(b"CELL", form_id, &data)
    }

    fn world_children(world_id: u32, cells: &[u8]) -> Vec<u8> {
        let sub_block = group([0, 0, 0, 0], 5, cells);
        let block = group([0, 0, 0, 0], 4, &sub_block);
        group(world_id.to_le_bytes(), 1, &block)
    }

    fn fixture_plugin_bytes() -> Vec<u8> {
        let mut tes4_data = Vec::new();
        let mut hedr = Vec::new();
        hedr.extend_from_slice(&1.34f32.to_le_bytes());
        hedr.extend_from_slice(&4i32.to_le_bytes());
        hedr.extend_from_slice(&0x800u32.to_le_bytes());
        subrecord(b"HEDR", &hedr, &mut tes4_data);
        subrecord(b"CNAM", b"fnv-bake-world test\0", &mut tes4_data);
        subrecord(b"SNAM", b"fixture with optional names\0", &mut tes4_data);

        let mut wrld_records = Vec::new();
        wrld_records.extend_from_slice(&world_record(0x0001_0001, "WastelandNV", "Mojave Wasteland"));
        wrld_records.extend_from_slice(&world_record(0x0002_0001, "OtherWorld", "Other World"));
        let wrld_group = group(*b"WRLD", 0, &wrld_records);

        let mut target_cells = Vec::new();
        target_cells.extend_from_slice(&cell_record(0x0001_0101, "CellMinus18Zero", "Goodsprings", Some((-18, 0))));
        target_cells.extend_from_slice(&cell_record(0x0001_0102, "CellMinus17Zero", "Goodsprings North", Some((-17, 0))));
        // The CELL without XCLC is the WRLD persistent cell, not an exterior grid cell.
        target_cells.extend_from_slice(&cell_record(0x0001_0103, "WastelandPersistent", "Persistent Cell", None));
        let target_children = world_children(0x0001_0001, &target_cells);

        let mut other_cells = Vec::new();
        other_cells.extend_from_slice(&cell_record(0x0002_0101, "OtherCell", "Other World Cell", Some((-18, 0))));
        let other_children = world_children(0x0002_0001, &other_cells);

        let mut bytes = record(b"TES4", 0, &tes4_data);
        bytes.extend_from_slice(&wrld_group);
        bytes.extend_from_slice(&target_children);
        bytes.extend_from_slice(&other_children);
        bytes
    }

    fn open_fixture() -> Plugin {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock before UNIX epoch")
            .as_nanos();
        let path: PathBuf = env::temp_dir().join(format!(
            "fnv-bake-world-{}-{nonce}.esm",
            std::process::id()
        ));
        fs::write(&path, fixture_plugin_bytes()).expect("write hand-built ESM fixture");
        let plugin = Plugin::open(&path).expect("parse hand-built ESM fixture");
        fs::remove_file(&path).expect("remove hand-built ESM fixture");
        plugin
    }

    #[test]
    fn enumerates_only_target_world_exterior_cells_and_skips_persistent_cell() {
        let plugin = open_fixture();
        let cells = enumerate_world_cells(&plugin, "WastelandNV").unwrap();
        let coordinates: Vec<(i32, i32)> = cells
            .iter()
            .map(|cell| (cell.grid_x, cell.grid_y))
            .collect();
        assert_eq!(coordinates, vec![(-18, 0), (-17, 0)]);
        assert!(cells.iter().all(|cell| cell.raw_record_hash != 0));
    }

    #[test]
    fn unknown_worldspace_is_an_error() {
        let plugin = open_fixture();
        assert!(enumerate_world_cells(&plugin, "MissingWorld").is_err());
    }
}
