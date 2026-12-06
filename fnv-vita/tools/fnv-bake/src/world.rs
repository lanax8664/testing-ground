//! Bake every exterior grid cell belonging to one ESM worldspace.
//!
//! `bake-world` delegates the actual geometry conversion to `bake::run_bake`.
//! Each worker therefore owns its Plugin, BSA archives, geometry accumulators,
//! and output files. After all cell packs finish, the shared ASIX store is
//! generated once for the selected world cells by `assetbake::run_asset_store`.
//!
//! Incremental manifests live in `<out>/.world-manifest/`. Their digest covers
//! the worldspace record, each selected grid CELL and its child records (plus
//! persistent-cell references in the baked rectangle), referenced base/LTEX/
//! TXST records, globally shared actor source records, the mod-overlay files,
//! the bake parameters, and `WORLD_BAKER_VERSION`. Bump that version whenever
//! the bake algorithm changes. Base-game BSA and loose Data-file contents are
//! not hashed; changing those files requires `FNV_FORCE=1`.

use crate::assetbake::{self, CellSpec};
use crate::bake;
use esm::{FormId, Plugin, RecordEntry};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::env;
use std::fs;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

const CELL_SIZE: f32 = 4096.0;
const GOODSPRINGS_X: i32 = -18;
const GOODSPRINGS_Y: i32 = 0;
const WORLD_BAKER_VERSION: u32 = 1;
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorldCell {
    pub grid_x: i32,
    pub grid_y: i32,
    pub form_id: FormId,
}

#[derive(Debug)]
struct WorldListing {
    world_id: FormId,
    world_entry_id: FormId,
    cells: Vec<WorldCell>,
    persistent_cell: Option<FormId>,
}

struct WorldRecordIndex<'a> {
    children_by_cell: HashMap<FormId, Vec<&'a RecordEntry>>,
    persistent_world_refs: Vec<&'a RecordEntry>,
}

#[derive(Default)]
struct Totals {
    baked: usize,
    skipped: usize,
    failed: usize,
    cell_bytes: u64,
    errors: Vec<String>,
}

/// Enumerate all grid CELL records belonging to `worldspace_edid`, sorted by
/// `(grid_x, grid_y)`. CELL records without XCLC are the world's persistent
/// cell and are intentionally not returned.
pub fn enumerate_world_cells(plugin: &Plugin, worldspace_edid: &str) -> Result<Vec<WorldCell>, String> {
    Ok(read_world_listing(plugin, worldspace_edid)?.cells)
}

fn read_world_listing(plugin: &Plugin, worldspace_edid: &str) -> Result<WorldListing, String> {
    let world_entry = plugin
        .find_by_editor_id(worldspace_edid, Some(esm::sig::WRLD))
        .map_err(|e| format!("find WRLD {worldspace_edid}: {e}"))?
        .ok_or_else(|| format!("worldspace {worldspace_edid} not found"))?;
    let world_id = world_entry.header.form_id;
    let mut cells = Vec::new();
    let mut seen_grids = BTreeSet::new();
    let mut persistent_cell = None;

    for entry in plugin.records().iter().filter(|entry| {
        entry.header.kind == esm::sig::CELL && entry.world == Some(world_id)
    }) {
        let record = plugin.record(entry)
            .map_err(|e| format!("CELL {} in {worldspace_edid}: {e}", entry.header.form_id))?;
        let Some(xclc) = record.get(esm::FourCC::new(b"XCLC")) else {
            if persistent_cell.is_none() {
                persistent_cell = Some(entry.header.form_id);
            }
            continue;
        };
        if xclc.data.len() < 8 {
            return Err(format!(
                "CELL {} has truncated XCLC ({} bytes; need at least 8)",
                entry.header.form_id,
                xclc.data.len()
            ));
        }
        let grid_x = i32::from_le_bytes(xclc.data[0..4].try_into().unwrap());
        let grid_y = i32::from_le_bytes(xclc.data[4..8].try_into().unwrap());
        if !seen_grids.insert((grid_x, grid_y)) {
            // c-184: the real ESM has such duplicates; never abort the world. c-369: keep the one load_exterior selects.
            if let Some(kept) = cells.iter_mut().find(|c: &&mut WorldCell| c.grid_x == grid_x && c.grid_y == grid_y) {
                let pick = crate::exterior::preferred_grid_cell(plugin, &[kept.form_id, entry.header.form_id]).unwrap_or(kept.form_id);
                eprintln!("warning: worldspace {worldspace_edid}: two CELLs at grid {grid_x},{grid_y} ({} and {}): using {pick}", kept.form_id, entry.header.form_id);
                kept.form_id = pick;
            }
            continue;
        }
        cells.push(WorldCell { grid_x, grid_y, form_id: entry.header.form_id });
    }

    if cells.is_empty() {
        return Err(format!("worldspace {worldspace_edid} has no exterior CELL records with XCLC"));
    }
    cells.sort_by_key(|cell| (cell.grid_x, cell.grid_y));
    Ok(WorldListing {
        world_id,
        world_entry_id: world_entry.header.form_id,
        cells,
        persistent_cell,
    })
}

impl<'a> WorldRecordIndex<'a> {
    fn new(plugin: &'a Plugin, listing: &WorldListing) -> Self {
        let mut children_by_cell: HashMap<FormId, Vec<&RecordEntry>> = HashMap::new();
        let mut persistent_world_refs = Vec::new();
        for entry in plugin.records().iter().filter(|entry| entry.world == Some(listing.world_id)) {
            if let Some(cell_id) = entry.cell {
                children_by_cell.entry(cell_id).or_default().push(entry);
                if Some(cell_id) == listing.persistent_cell
                    && (entry.header.kind == esm::sig::REFR || entry.header.kind == esm::sig::ACHR)
                {
                    persistent_world_refs.push(entry);
                }
            }
        }
        Self { children_by_cell, persistent_world_refs }
    }
}

/// Bake all exterior cells in a worldspace. `worldspace_edid` defaults to
/// `WastelandNV` in the CLI caller. FNV_WORLD_LIMIT selects the N cells nearest
/// Goodsprings (-18,0); FNV_JOBS controls the worker count; FNV_FORCE=1 ignores
/// incremental manifests.
pub fn run_world(
    data: &Path,
    out: &Path,
    worldspace_edid: &str,
    texture_cap: u32,
    chunk_size: f32,
    euler: &str,
) -> Result<(), String> {
    validate_worldspace_name(worldspace_edid)?;
    if !(1..=16_384).contains(&texture_cap) {
        return Err(format!("texture cap must be in 1..=16384, got {texture_cap}"));
    }
    if !chunk_size.is_finite() || chunk_size <= 0.0 {
        return Err(format!("chunk size must be finite and positive, got {chunk_size}"));
    }
    let radius = env::var("FNV_EXT_R")
        .ok().map(|s| s.parse::<i32>().map_err(|_| format!("invalid FNV_EXT_R: {s}")))
        .transpose()?.unwrap_or(0);
    if radius < 0 { return Err("FNV_EXT_R must be >= 0".into()); }
    let force = env::var("FNV_FORCE").ok().as_deref() == Some("1");
    let jobs = parse_jobs()?;
    let world_limit = env::var("FNV_WORLD_LIMIT")
        .ok().map(|s| s.parse::<usize>().map_err(|_| format!("invalid FNV_WORLD_LIMIT: {s}")))
        .transpose()?;
    if world_limit == Some(0) { return Err("FNV_WORLD_LIMIT must be greater than zero".into()); }

    fs::create_dir_all(out).map_err(|e| format!("creating {}: {e}", out.display()))?;
    let started = Instant::now();
    let plugin_path = crate::esm_path(&data);
    let plugin = Plugin::open(&plugin_path)
        .map_err(|e| format!("opening {}: {e}", plugin_path.display()))?;
    let listing = read_world_listing(&plugin, worldspace_edid)?;
    let mut cells = listing.cells.clone();
    if let Some(limit) = world_limit {
        sort_nearest_to_goodsprings(&mut cells);
        cells.truncate(limit.min(cells.len()));
    }
    if cells.is_empty() { return Err("no world cells selected".into()); }

    let index = WorldRecordIndex::new(&plugin, &listing);
    let actor_input_hash = shared_actor_input_hash(&plugin);
    let mod_overlay_hash = mod_overlay_input_hash()?;
    let hashes: Vec<u64> = cells.iter().map(|cell| {
        cell_input_hash(
            &plugin, &listing, &index, cell, worldspace_edid, radius,
            texture_cap, chunk_size, euler, actor_input_hash, mod_overlay_hash,
        )
    }).collect();

    let manifest_dir = out.join(".world-manifest");
    fs::create_dir_all(&manifest_dir)
        .map_err(|e| format!("creating {}: {e}", manifest_dir.display()))?;
    let staging_root = out.join(".world-staging");
    fs::create_dir_all(&staging_root)
        .map_err(|e| format!("creating {}: {e}", staging_root.display()))?;

    let next = AtomicUsize::new(0);
    let finished = AtomicUsize::new(0);
    let totals = Mutex::new(Totals::default());
    // Each run_bake invocation writes to a private per-cell staging directory.
    // Serialize only the short move into the output tree; the expensive ESM,
    // archive, geometry, and mesh work remains parallel.
    let merge_lock = Mutex::new(HashMap::<PathBuf, usize>::new());
    let worker_count = jobs.min(cells.len()).max(1);
    eprintln!(
        "bake-world: world={} cells={} radius={} jobs={} force={} limit={:?}",
        worldspace_edid, cells.len(), radius, worker_count, force, world_limit
    );

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            let cells = &cells;
            let hashes = &hashes;
            let next = &next;
            let finished = &finished;
            let totals = &totals;
            let manifest_dir = &manifest_dir;
            let staging_root = &staging_root;
            let merge_lock = &merge_lock;
            scope.spawn(move || loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                if index >= cells.len() { break; }
                let cell = cells[index];
                let label = format!("{}_{}_{}", worldspace_edid, cell.grid_x, cell.grid_y);
                let manifest_path = manifest_dir.join(format!("{label}.manifest"));
                let expected_manifest = manifest_text(hashes[index]);
                let existing_bytes = cell_artifact_bytes(out, &label).ok().flatten();
                let up_to_date = !force
                    && existing_bytes.is_some()
                    && fs::read_to_string(&manifest_path).ok().as_deref() == Some(expected_manifest.as_str());

                let (status, byte_count, error) = if up_to_date {
                    ("skipped", existing_bytes.unwrap_or(0), None)
                } else {
                    // Invalidate the previous manifest before touching outputs:
                    // a failed forced/rebuild pass must never leave a stale
                    // manifest that would bless partially replaced files.
                    let invalidate = match fs::remove_file(&manifest_path) {
                        Ok(()) => Ok(()),
                        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
                        Err(error) => Err(format!("removing old manifest {}: {error}", manifest_path.display())),
                    };
                    if let Err(error) = invalidate {
                        ("failed", 0, Some(format!("{label}: {error}")))
                    } else {
                        let staging_dir = staging_root.join(&label);
                        let _ = fs::remove_dir_all(&staging_dir);
                        let center = [
                            cell.grid_x as f32 * CELL_SIZE + CELL_SIZE * 0.5,
                            cell.grid_y as f32 * CELL_SIZE + CELL_SIZE * 0.5,
                        ];
                        match bake::run_bake(
                            data, &staging_dir, &label, texture_cap, chunk_size, euler,
                            Some((worldspace_edid, center, radius)),
                        ) {
                            Ok(()) => match merge_staging(&staging_dir, out, merge_lock, index) {
                                Ok(()) => match cell_artifact_bytes(out, &label) {
                                    Ok(Some(bytes)) => match write_manifest(&manifest_path, &expected_manifest) {
                                        Ok(()) => ("baked", bytes, None),
                                        Err(e) => ("failed", 0, Some(format!("{label}: writing manifest: {e}"))),
                                    },
                                    Ok(None) => ("failed", 0, Some(format!("{label}: run_bake returned success but one or more cell outputs are missing"))),
                                    Err(e) => ("failed", 0, Some(format!("{label}: checking outputs: {e}"))),
                                },
                                Err(e) => ("failed", 0, Some(format!("{label}: merging staged outputs: {e}"))),
                            },
                            Err(e) => {
                                let _ = fs::remove_dir_all(&staging_dir);
                                ("failed", 0, Some(format!("{label}: {e}")))
                            }
                        }
                    }
                };

                let done = finished.fetch_add(1, Ordering::Relaxed) + 1;
                if let Ok(mut summary) = totals.lock() {
                    match status {
                        "baked" => summary.baked += 1,
                        "skipped" => summary.skipped += 1,
                        _ => summary.failed += 1,
                    }
                    summary.cell_bytes = summary.cell_bytes.saturating_add(byte_count);
                    if let Some(message) = error { summary.errors.push(message); }
                }
                eprintln!("bake-world [{done}/{}] {label}: {status} ({byte_count} bytes)", cells.len());
            });
        }
    });

    let (baked, skipped, failed, cell_bytes, errors) = {
        let summary = totals.lock().map_err(|_| "bake-world worker summary mutex poisoned".to_string())?;
        (summary.baked, summary.skipped, summary.failed, summary.cell_bytes, summary.errors.clone())
    };

    // Build the shared ASIX store once, after the cell writers have finished.
    let specs: Vec<CellSpec> = cells.iter().map(|cell| {
        CellSpec::exterior(cell.grid_x, cell.grid_y, worldspace_edid, radius, texture_cap)
    }).collect();
    let asset_stage = staging_root.join("asset-store-build");
    let _ = fs::remove_dir_all(&asset_stage);
    let asset_store_result = (|| -> Result<(), String> {
        assetbake::run_asset_store(data, &asset_stage, &specs)?;
        replace_directory(
            &asset_stage.join("assets"),
            &out.join("assets"),
            &staging_root.join("assets-previous"),
        )?;
        fs::remove_dir_all(&asset_stage)
            .map_err(|e| format!("removing {}: {e}", asset_stage.display()))?;
        Ok(())
    })();
    let shared_bytes = if asset_store_result.is_ok() {
        directory_bytes(&out.join("assets"))?
    } else { 0 };
    let total_bytes = world_output_bytes(out)?;
    eprintln!(
        "bake-world summary: world={} baked={} skipped={} failed={} cell_bytes={} shared_ASIX_bytes={} total_bytes={} elapsed_ms={}",
        worldspace_edid, baked, skipped, failed, cell_bytes, shared_bytes, total_bytes, started.elapsed().as_millis()
    );

    if let Err(error) = asset_store_result {
        return Err(format!("bake-world cell pass completed (baked={baked}, skipped={skipped}, failed={failed}) but shared asset-store failed: {error}"));
    }
    if failed != 0 {
        return Err(format!("bake-world failed for {failed} cell(s): {}", errors.join("; ")));
    }
    Ok(())
}

fn sort_nearest_to_goodsprings(cells: &mut [WorldCell]) {
    cells.sort_by_key(|cell| {
        let dx = i64::from(cell.grid_x) - i64::from(GOODSPRINGS_X);
        let dy = i64::from(cell.grid_y) - i64::from(GOODSPRINGS_Y);
        (dx * dx + dy * dy, cell.grid_x, cell.grid_y)
    });
}

fn validate_worldspace_name(name: &str) -> Result<(), String> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(format!("invalid worldspace EDID for output naming: {name:?}"));
    }
    Ok(())
}

fn parse_jobs() -> Result<usize, String> {
    match env::var("FNV_JOBS") {
        Ok(value) => {
            let parsed = value.parse::<usize>().map_err(|_| format!("invalid FNV_JOBS: {value}"))?;
            if parsed == 0 { return Err("FNV_JOBS must be greater than zero".into()); }
            Ok(parsed)
        }
        Err(_) => Ok(std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)),
    }
}

fn manifest_text(hash: u64) -> String {
    format!("FNV-WORLD-MANIFEST {WORLD_BAKER_VERSION}\n{hash:016x}\n")
}

fn write_manifest(path: &Path, contents: &str) -> Result<(), String> {
    let mut temporary = PathBuf::from(path);
    temporary.set_extension("manifest.tmp");
    fs::write(&temporary, contents)
        .map_err(|e| format!("writing {}: {e}", temporary.display()))?;
    match fs::rename(&temporary, path) {
        Ok(()) => Ok(()),
        Err(first) => {
            // Windows does not replace an existing destination on rename.
            if path.exists() {
                fs::remove_file(path).map_err(|e| format!("removing old {}: {e}", path.display()))?;
                fs::rename(&temporary, path).map_err(|e| format!("renaming manifest {} after {first}: {e}", path.display()))
            } else {
                Err(format!("renaming manifest {}: {first}", path.display()))
            }
        }
    }
}

fn merge_staging(
    staging: &Path,
    out: &Path,
    merge_lock: &Mutex<HashMap<PathBuf, usize>>,
    cell_priority: usize,
) -> Result<(), String> {
    let mut files = Vec::new();
    collect_staged_files(staging, staging, &mut files)?;
    files.sort_by(|a, b| a.1.cmp(&b.1));
    let mut shared_owners = merge_lock.lock().map_err(|_| "output merge mutex poisoned".to_string())?;
    for (source, relative) in files {
        // run_bake emits NPC dialogue tables and voice PCM files in addition
        // to cell-specific assets. Their basenames can recur across cells;
        // choose the lowest selected-cell priority independent of worker
        // completion order, so parallel execution cannot change the result.
        let shared_sidecar = relative.extension().and_then(|ext| ext.to_str()) == Some("dialogue")
            || relative.components().next().map(|part| part.as_os_str() == std::ffi::OsStr::new("voice")).unwrap_or(false);
        if shared_sidecar && shared_owners.get(&relative).is_some_and(|owner| *owner <= cell_priority) {
            fs::remove_file(&source).map_err(|e| format!("removing duplicate staged sidecar {}: {e}", source.display()))?;
            continue;
        }
        let target = out.join(&relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("creating {}: {e}", parent.display()))?;
        }
        if target.exists() {
            fs::remove_file(&target).map_err(|e| format!("removing old {}: {e}", target.display()))?;
        }
        fs::rename(&source, &target).map_err(|e| format!("moving {} to {}: {e}", source.display(), target.display()))?;
        if shared_sidecar { shared_owners.insert(relative, cell_priority); }
    }
    drop(shared_owners);
    fs::remove_dir_all(staging).map_err(|e| format!("removing {}: {e}", staging.display()))?;
    Ok(())
}

fn collect_staged_files(root: &Path, directory: &Path, files: &mut Vec<(PathBuf, PathBuf)>) -> Result<(), String> {
    for entry in fs::read_dir(directory).map_err(|e| format!("listing {}: {e}", directory.display()))? {
        let entry = entry.map_err(|e| format!("reading {} entry: {e}", directory.display()))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| format!("checking {}: {e}", path.display()))?;
        if kind.is_dir() {
            collect_staged_files(root, &path, files)?;
        } else if kind.is_file() {
            let relative = path.strip_prefix(root)
                .map_err(|e| format!("making staged path relative for {}: {e}", path.display()))?
                .to_path_buf();
            files.push((path, relative));
        }
    }
    Ok(())
}

fn replace_directory(source: &Path, target: &Path, backup: &Path) -> Result<(), String> {
    let had_target = target.exists();
    if backup.exists() {
        fs::remove_dir_all(backup).map_err(|e| format!("removing {}: {e}", backup.display()))?;
    }
    if had_target {
        fs::rename(target, backup)
            .map_err(|e| format!("moving old {} to {}: {e}", target.display(), backup.display()))?;
    }
    if let Err(error) = fs::rename(source, target) {
        if had_target {
            let _ = fs::rename(backup, target);
        }
        return Err(format!("installing {} as {}: {error}", source.display(), target.display()));
    }
    if had_target {
        fs::remove_dir_all(backup).map_err(|e| format!("removing old {}: {e}", backup.display()))?;
    }
    Ok(())
}

fn cell_artifact_bytes(out: &Path, label: &str) -> Result<Option<u64>, String> {
    let suffixes = [".vpak", ".glb", "_report.txt", ".vcol", ".spawn", ".doors"];
    let mut total = 0u64;
    for suffix in suffixes {
        let path = out.join(format!("{label}{suffix}"));
        match fs::metadata(&path) {
            Ok(metadata) => total = total.saturating_add(metadata.len()),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("reading metadata for {}: {error}", path.display())),
        }
    }
    Ok(Some(total))
}

fn directory_bytes(path: &Path) -> Result<u64, String> {
    let entries = match fs::read_dir(path) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(format!("listing {}: {error}", path.display())),
    };
    let mut total = 0u64;
    for entry in entries {
        let entry = entry.map_err(|e| format!("reading {} entry: {e}", path.display()))?;
        let metadata = entry.metadata().map_err(|e| format!("reading {} metadata: {e}", entry.path().display()))?;
        if metadata.is_dir() {
            total = total.saturating_add(directory_bytes(&entry.path())?);
        } else {
            total = total.saturating_add(metadata.len());
        }
    }
    Ok(total)
}

fn world_output_bytes(out: &Path) -> Result<u64, String> {
    let entries = fs::read_dir(out).map_err(|e| format!("listing {}: {e}", out.display()))?;
    let mut total = 0u64;
    for entry in entries {
        let entry = entry.map_err(|e| format!("reading {} entry: {e}", out.display()))?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == ".world-manifest" || name == ".world-staging" { continue; }
        let path = entry.path();
        let metadata = entry.metadata().map_err(|e| format!("reading {} metadata: {e}", path.display()))?;
        if metadata.is_dir() {
            total = total.saturating_add(directory_bytes(&path)?);
        } else {
            total = total.saturating_add(metadata.len());
        }
    }
    Ok(total)
}

fn mod_overlay_input_hash() -> Result<u64, String> {
    // ArchiveSet opens BSA files and indexes loose files beneath this root.
    // Hash their paths and contents once per bake-world invocation so edits to
    // FNV_MODS do not silently reuse a stale per-cell manifest.
    let root = PathBuf::from(env::var("FNV_MODS").unwrap_or_else(|_| {
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../../mods-test").to_owned()
    }));
    let mut hash = FNV_OFFSET;
    hash_bytes(&mut hash, b"fnv-vita-mod-overlay-input-v1");
    hash_bytes(&mut hash, root.to_string_lossy().as_bytes());
    if !root.exists() {
        hash_bytes(&mut hash, b"<missing-mod-overlay>");
        return Ok(hash);
    }
    let mut files = Vec::new();
    collect_overlay_files(&root, &root, &mut files)?;
    files.sort_by(|a: &(String, PathBuf), b: &(String, PathBuf)| a.0.cmp(&b.0));
    let mut buffer = [0u8; 64 * 1024];
    for (relative, path) in files {
        hash_bytes(&mut hash, relative.as_bytes());
        let metadata = fs::metadata(&path)
            .map_err(|e| format!("reading mod overlay metadata {}: {e}", path.display()))?;
        hash_u64(&mut hash, metadata.len());
        let mut file = fs::File::open(&path)
            .map_err(|e| format!("opening mod overlay file {}: {e}", path.display()))?;
        loop {
            let count = file.read(&mut buffer)
                .map_err(|e| format!("reading mod overlay file {}: {e}", path.display()))?;
            if count == 0 { break; }
            hash_raw_bytes(&mut hash, &buffer[..count]);
        }
    }
    Ok(hash)
}

fn collect_overlay_files(
    root: &Path,
    directory: &Path,
    files: &mut Vec<(String, PathBuf)>,
) -> Result<(), String> {
    for entry in fs::read_dir(directory)
        .map_err(|e| format!("listing mod overlay {}: {e}", directory.display()))?
    {
        let entry = entry.map_err(|e| format!("reading mod overlay entry in {}: {e}", directory.display()))?;
        let path = entry.path();
        let kind = entry.file_type()
            .map_err(|e| format!("checking mod overlay path {}: {e}", path.display()))?;
        if kind.is_dir() {
            collect_overlay_files(root, &path, files)?;
        } else if kind.is_file() {
            let relative = path.strip_prefix(root)
                .map_err(|e| format!("making mod overlay path relative: {e}"))?
                .to_string_lossy().replace('\\', "/");
            files.push((relative, path));
        }
    }
    Ok(())
}

fn shared_actor_input_hash(plugin: &Plugin) -> u64 {
    // ACHR records are selected by world-space position rather than only by
    // CELL ownership. Hash all actor placements and all record kinds consumed
    // by resolve_npc/get_race_parts/get_head_part_parts/get_outfit_parts.
    let relevant_kinds = [
        esm::sig::ACHR,
        esm::FourCC::new(b"NPC_"),
        // Dialogue and voice sidecars also depend on these shared records.
        esm::FourCC::new(b"DIAL"),
        esm::FourCC::new(b"INFO"),
        esm::FourCC::new(b"QUST"),
        esm::FourCC::new(b"RACE"),
        esm::FourCC::new(b"HAIR"),
        esm::FourCC::new(b"EYES"),
        esm::FourCC::new(b"HDPT"),
        esm::sig::ARMO,
    ];
    let mut hash = FNV_OFFSET;
    hash_bytes(&mut hash, b"fnv-vita-shared-actor-input-v1");
    let mut seen = HashSet::new();
    for entry in plugin.records() {
        if relevant_kinds.iter().any(|kind| entry.header.kind == *kind) {
            hash_entry(plugin, entry, &mut hash, &mut seen);
        }
    }
    hash
}

fn cell_input_hash(
    plugin: &Plugin,
    listing: &WorldListing,
    index: &WorldRecordIndex<'_>,
    target: &WorldCell,
    worldspace_edid: &str,
    radius: i32,
    texture_cap: u32,
    chunk_size: f32,
    euler: &str,
    shared_actor_input_hash: u64,
    mod_overlay_hash: u64,
) -> u64 {
    let mut hash = FNV_OFFSET;
    hash_bytes(&mut hash, b"fnv-vita-world-cell-input-v1");
    hash_u32(&mut hash, WORLD_BAKER_VERSION);
    hash_bytes(&mut hash, worldspace_edid.to_ascii_lowercase().as_bytes());
    hash_i32(&mut hash, target.grid_x);
    hash_i32(&mut hash, target.grid_y);
    hash_i32(&mut hash, radius);
    hash_u32(&mut hash, texture_cap);
    hash_u32(&mut hash, chunk_size.to_bits());
    hash_bytes(&mut hash, euler.as_bytes());
    hash_bytes(&mut hash, &shared_actor_input_hash.to_le_bytes());
    hash_bytes(&mut hash, &mod_overlay_hash.to_le_bytes());
    for variable in [
        "FNV_LOD", "FNV_BSX_SKIP", "FNV_EFFECTS", "FNV_CRUSH", "FNV_HUNT",
        "FNV_ACTORS", "FNV_SKIP_SKINNED", "FNV_MIN_CAP", "FNV_TEX_DIST", "FNV_SWAPS", "FNV_MODS",
    ] {
        hash_bytes(&mut hash, variable.as_bytes());
        hash_bytes(&mut hash, env::var(variable).unwrap_or_default().as_bytes());
    }
    let swaps_path = env::var("FNV_SWAPS")
        .unwrap_or_else(|_| concat!(env!("CARGO_MANIFEST_DIR"), "/swaps.txt").to_owned());
    if swaps_path != "off" {
        hash_bytes(&mut hash, swaps_path.as_bytes());
        match fs::read(&swaps_path) {
            Ok(bytes) => hash_bytes(&mut hash, &bytes),
            Err(_) => hash_bytes(&mut hash, b"<swaps-file-unreadable-or-missing>"),
        }
    }

    let mut seen = HashSet::new();
    if let Some(world_entry) = plugin.get(listing.world_entry_id) {
        hash_entry(plugin, world_entry, &mut hash, &mut seen);
    }

    for cell in &listing.cells {
        let dx = (i64::from(cell.grid_x) - i64::from(target.grid_x)).abs();
        let dy = (i64::from(cell.grid_y) - i64::from(target.grid_y)).abs();
        if dx > i64::from(radius) || dy > i64::from(radius) { continue; }
        if let Some(cell_entry) = plugin.get(cell.form_id) {
            hash_entry(plugin, cell_entry, &mut hash, &mut seen);
        }
        if let Some(children) = index.children_by_cell.get(&cell.form_id) {
            for entry in children {
                hash_entry(plugin, entry, &mut hash, &mut seen);
                hash_record_dependencies(plugin, entry, &mut hash, &mut seen);
            }
        }
    }

    if let Some(persistent_cell) = listing.persistent_cell {
        if let Some(entry) = plugin.get(persistent_cell) {
            hash_entry(plugin, entry, &mut hash, &mut seen);
        }
        // Match exterior::load_exterior's persistent-reference selection:
        // the lower edge is the target cell's origin, while radius extends
        // the upper edge across neighbouring cells.
        let min_x = target.grid_x as f32 * CELL_SIZE;
        let min_y = target.grid_y as f32 * CELL_SIZE;
        let max_x = (target.grid_x as f32 + radius as f32 + 1.0) * CELL_SIZE;
        let max_y = (target.grid_y as f32 + radius as f32 + 1.0) * CELL_SIZE;
        for entry in &index.persistent_world_refs {
            let Some((x, y)) = reference_xy(plugin, entry) else { continue };
            if x >= min_x && x < max_x && y >= min_y && y < max_y {
                hash_entry(plugin, entry, &mut hash, &mut seen);
                hash_record_dependencies(plugin, entry, &mut hash, &mut seen);
            }
        }
    }
    hash
}

fn hash_record_dependencies(
    plugin: &Plugin,
    entry: &RecordEntry,
    hash: &mut u64,
    seen: &mut HashSet<FormId>,
) {
    let Ok(record) = plugin.record(entry) else { return };
    if entry.header.kind == esm::sig::REFR || entry.header.kind == esm::sig::ACHR {
        if let Some(name) = record.get(esm::sig::NAME) {
            if name.data.len() >= 4 {
                let id = FormId(u32::from_le_bytes(name.data[0..4].try_into().unwrap()));
                if let Some(base) = plugin.get(id) { hash_entry(plugin, base, hash, seen); }
            }
        }
    }
    if entry.header.kind == esm::FourCC::new(b"LAND") {
        for btxt in record.get_all(esm::FourCC::new(b"BTXT")) {
            if btxt.data.len() < 4 { continue; }
            let ltex_id = FormId(u32::from_le_bytes(btxt.data[0..4].try_into().unwrap()));
            let Some(ltex_entry) = plugin.get(ltex_id) else { continue };
            hash_entry(plugin, ltex_entry, hash, seen);
            let Ok(ltex) = plugin.record(ltex_entry) else { continue };
            let Some(tnam) = ltex.get(esm::FourCC::new(b"TNAM")) else { continue };
            if tnam.data.len() < 4 { continue; }
            let txst_id = FormId(u32::from_le_bytes(tnam.data[0..4].try_into().unwrap()));
            if let Some(txst_entry) = plugin.get(txst_id) { hash_entry(plugin, txst_entry, hash, seen); }
        }
    }
}

fn reference_xy(plugin: &Plugin, entry: &RecordEntry) -> Option<(f32, f32)> {
    let record = plugin.record(entry).ok()?;
    let data = record.get(esm::sig::DATA)?;
    if data.data.len() < 8 { return None; }
    let x = f32::from_le_bytes(data.data[0..4].try_into().ok()?);
    let y = f32::from_le_bytes(data.data[4..8].try_into().ok()?);
    if x.is_finite() && y.is_finite() { Some((x, y)) } else { None }
}

fn hash_entry(plugin: &Plugin, entry: &RecordEntry, hash: &mut u64, seen: &mut HashSet<FormId>) {
    if !seen.insert(entry.header.form_id) { return; }
    // Record placement is indexed separately from record bytes by the ESM
    // reader; include it so moving a record between cells/topics invalidates
    // affected outputs even when its own subrecords are unchanged.
    hash_u32(hash, entry.world.map_or(0, |id| id.0));
    hash_u32(hash, entry.cell.map_or(0, |id| id.0));
    hash_u32(hash, entry.topic.map_or(0, |id| id.0));
    // Hash the record exactly as stored, including the record header and
    // original (possibly compressed) subrecord stream.
    hash_bytes(hash, plugin.record_bytes(entry));
}

fn hash_bytes(hash: &mut u64, bytes: &[u8]) {
    hash_u64(hash, bytes.len() as u64);
    hash_raw_bytes(hash, bytes);
}

fn hash_raw_bytes(hash: &mut u64, bytes: &[u8]) {
    for byte in bytes {
        *hash ^= u64::from(*byte);
        *hash = hash.wrapping_mul(FNV_PRIME);
    }
}
fn hash_u32(hash: &mut u64, value: u32) { hash_bytes(hash, &value.to_le_bytes()); }
fn hash_i32(hash: &mut u64, value: i32) { hash_bytes(hash, &value.to_le_bytes()); }
fn hash_u64(hash: &mut u64, value: u64) { *hash ^= value; *hash = hash.wrapping_mul(FNV_PRIME); }

#[cfg(test)]
mod tests {
    use super::*;

    fn subrecord(tag: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(tag);
        out.extend_from_slice(&(bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(bytes);
        out
    }

    fn record(tag: &[u8; 4], form_id: u32, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(tag);
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&form_id.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&44u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    fn group(label: &[u8; 4], group_type: i32, children: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"GRUP");
        out.extend_from_slice(&((24 + children.len()) as u32).to_le_bytes());
        out.extend_from_slice(label);
        out.extend_from_slice(&group_type.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(children);
        out
    }

    fn cell_record(form_id: u32, name: &str, x: i32, y: i32) -> Vec<u8> {
        let mut name_bytes = name.as_bytes().to_vec();
        name_bytes.push(0);
        let mut data = subrecord(b"EDID", &name_bytes);
        let mut xclc = Vec::new();
        xclc.extend_from_slice(&x.to_le_bytes());
        xclc.extend_from_slice(&y.to_le_bytes());
        xclc.extend_from_slice(&0u32.to_le_bytes()); // XCLC flags
        data.extend_from_slice(&subrecord(b"XCLC", &xclc));
        record(b"CELL", form_id, &data)
    }

    fn persistent_cell_record(form_id: u32, name: &str) -> Vec<u8> {
        let mut edid = name.as_bytes().to_vec();
        edid.push(0);
        record(b"CELL", form_id, &subrecord(b"EDID", &edid))
    }

    fn world_children(world_id: u32, grid_cells: &[(u32, &str, i32, i32)]) -> Vec<u8> {
        let mut inner = persistent_cell_record(world_id + 0x1000, "PersistentCell");
        for (form_id, name, x, y) in grid_cells {
            let mut label = [0u8; 4];
            label[..2].copy_from_slice(&(*y as i16).to_le_bytes());
            label[2..].copy_from_slice(&(*x as i16).to_le_bytes());
            let cell = cell_record(*form_id, name, *x, *y);
            let sub_block = group(&label, 5, &cell);
            inner.extend_from_slice(&group(&label, 4, &sub_block));
        }
        group(&world_id.to_le_bytes(), 1, &inner)
    }

    fn fixture_plugin() -> Plugin {
        let tes4 = record(b"TES4", 0, &[]);
        let mut world_edid = b"WastelandNV\0".to_vec();
        let mut world_data = subrecord(b"EDID", &world_edid);
        let mut top_children = record(b"WRLD", 0x0000_0001, &world_data);
        top_children.extend_from_slice(&world_children(0x0000_0001, &[
            (0x0000_0101, "CellWest", -18, 0),
            (0x0000_0102, "CellEast", -17, 0),
            (0x0000_0103, "CellNorth", -18, 1),
        ]));
        world_edid = b"OtherWorld\0".to_vec();
        world_data = subrecord(b"EDID", &world_edid);
        top_children.extend_from_slice(&record(b"WRLD", 0x0000_0002, &world_data));
        top_children.extend_from_slice(&world_children(0x0000_0002, &[
            (0x0000_0201, "OtherCell", -18, 0),
        ]));
        let top = group(b"WRLD", 0, &top_children);
        let mut bytes = tes4;
        bytes.extend_from_slice(&top);
        Plugin::from_bytes(bytes).unwrap()
    }

    #[test]
    fn enumerates_only_grid_cells_under_the_requested_worldspace() {
        let plugin = fixture_plugin();
        let cells = enumerate_world_cells(&plugin, "wastelandnv").unwrap();
        let grids: Vec<(i32, i32)> = cells.iter().map(|cell| (cell.grid_x, cell.grid_y)).collect();
        assert_eq!(grids, vec![(-18, 0), (-18, 1), (-17, 0)]);
        assert_eq!(cells[0].form_id, FormId(0x0000_0101));
    }

    #[test]
    fn nearest_limit_uses_squared_distance_from_goodsprings() {
        let mut cells = vec![
            WorldCell { grid_x: -16, grid_y: 0, form_id: FormId(3) },
            WorldCell { grid_x: -18, grid_y: 2, form_id: FormId(2) },
            WorldCell { grid_x: -19, grid_y: 0, form_id: FormId(1) },
        ];
        sort_nearest_to_goodsprings(&mut cells);
        assert_eq!(cells[0].form_id, FormId(1));
        assert_eq!(cells[1].form_id, FormId(2));
    }
}
