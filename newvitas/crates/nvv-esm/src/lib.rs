//! Lean record store over a load order of TES4-family plugins (FalloutNV.esm and DLC).
//!
//! Built for 381 MiB of RAM: nothing of a plugin is kept in memory except a compact index.
//! - One sequential pass per plugin indexes every record outside the world groups, every
//!   cell, and every persistent reference. Temporary and visible-distant cell children
//!   (most references, LAND, NAVM: ~205 MiB of FalloutNV.esm's 235) are skipped by size and
//!   only located, per cell, as byte spans.
//! - Record data is read from the file when asked for, decompressed, and kept in an LRU
//!   cache with a byte budget.
//! - A cell's children are read from its spans when the cell is loaded, and dropped with it.
//!
//! FormIDs are load-order FormIDs: the top byte is the plugin's index in the load order. A later
//! plugin's record with the same FormID replaces the earlier one; a later plugin's children of a
//! cell are added to the cell's spans.

mod cache;
mod index_cache;
mod scan;
pub mod sky;
pub mod typed;

use bytes::Bytes;
use fnv_esm::raw::{Record, RecordHeader};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub use cache::CacheStats;

/// Where one record lives. 20 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Loc {
    pub form_id: u32,
    pub sig: [u8; 4],
    /// Offset of the record header in its plugin file.
    pub offset: u32,
    /// Stored payload size (compressed size for compressed records).
    pub data_size: u32,
    pub plugin: u8,
    pub kind: RecordKind,
    pub compressed: bool,
    /// Deleted by this (winning) plugin.
    pub deleted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RecordKind {
    /// Outside the world groups (forms, dialogue, quests, ...), and CELL/WRLD records.
    Form = 0,
    /// A reference in a cell's persistent children group.
    PersistentRef = 1,
}

/// A byte range of one plugin holding a cell's children group.
#[derive(Clone, Copy, Debug)]
pub struct Span {
    pub plugin: u8,
    pub offset: u32,
    pub size: u32,
}

#[derive(Clone, Debug)]
pub struct Cell {
    pub form_id: u32,
    /// Worldspace for exterior cells and a worldspace's persistent cell; 0 for interiors.
    pub world: u32,
    /// Grid position for exterior cells (from XCLC).
    pub grid: Option<(i32, i32)>,
    /// CELL DATA flags (bit 0: interior).
    pub data_flags: u8,
    /// The winning CELL record.
    pub record: Loc,
    /// Children groups (persistent + temporary + distant), one per plugin that has some.
    pub children: Vec<Span>,
}

pub struct Plugin {
    pub name: String,
    pub masters: Vec<String>,
    /// Load-order index of each master, then of the plugin itself (index = FormID top byte).
    pub remap: Vec<u8>,
    pub file_size: u64,
    file: Mutex<File>,
}

impl Plugin {
    pub fn load_index(&self) -> u8 {
        *self.remap.last().expect("remap always holds the plugin itself")
    }

    /// Plugin-local FormID to load-order FormID.
    pub fn remap_form(&self, id: u32) -> u32 {
        let top = (id >> 24) as usize;
        let lo = self.remap.get(top).copied().unwrap_or_else(|| self.load_index());
        (u32::from(lo) << 24) | (id & 0x00FF_FFFF)
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> io::Result<()> {
        let mut f = self.file.lock().unwrap();
        f.seek(SeekFrom::Start(offset))?;
        f.read_exact(buf)
    }
}

/// A record read from disk, with its payload decompressed.
pub struct RecordData {
    pub header: RecordHeader,
    pub payload: Vec<u8>,
    pub plugin: u8,
}

impl RecordData {
    /// Calls `f` for each subrecord (XXXX-extended sizes handled by fnv-esm).
    pub fn visit(&self, mut f: impl FnMut(&[u8; 4], &[u8])) -> io::Result<()> {
        fnv_esm::raw::visit_subrecords(&self.payload, |s, d| f(s, d))
            .map_err(|(at, msg)| io::Error::new(io::ErrorKind::InvalidData, format!("subrecord at {at}: {msg}")))
    }

    /// First subrecord with this signature.
    pub fn find(&self, sig: &[u8; 4]) -> Option<Vec<u8>> {
        let mut out = None;
        let _ = self.visit(|s, d| {
            if out.is_none() && s == sig {
                out = Some(d.to_vec());
            }
        });
        out
    }

    /// EDID as text (Windows-1252 bytes read as Latin-1), when present.
    pub fn edid(&self) -> Option<String> {
        self.find(b"EDID").map(|d| d.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect())
    }
}

/// A cell ready for the renderer and the simulation.
pub struct SceneCell {
    pub cell: u32,
    pub grid: Option<(i32, i32)>,
    pub info: typed::CellInfo,
    pub land: Option<typed::Land>,
    pub placements: Vec<typed::Placement>,
    pub bytes_read: u64,
}

impl SceneCell {
    pub fn heap_bytes(&self) -> usize {
        self.land.as_ref().map_or(0, |l| l.heap_bytes()) + self.placements.capacity() * std::mem::size_of::<typed::Placement>()
    }
}

/// The contents of one cell, read from its children spans. Dropped when the cell unloads.
pub struct CellContents {
    pub cell: u32,
    pub records: Vec<RecordData>,
    pub bytes_read: u64,
}

pub struct Store {
    pub plugins: Vec<Plugin>,
    /// Sorted by form_id, one entry per FormID (the last plugin's).
    records: Vec<Loc>,
    pub cells: Vec<Cell>,
    cell_by_id: HashMap<u32, u32>,
    exterior: HashMap<(u32, i32, i32), u32>,
    cache: Mutex<cache::Lru>,
    pub scan_stats: scan::ScanStats,
}

impl Store {
    /// Indexes `plugins` (load order) from `data_dir`. `cache_budget` caps the bytes of
    /// decompressed record payloads kept between reads.
    pub fn open(data_dir: impl AsRef<Path>, plugins: &[&str], cache_budget: usize) -> io::Result<Store> {
        Store::open_with_chunk(data_dir, plugins, cache_budget, scan::DEFAULT_READ_CHUNK)
    }

    /// As [`Store::open`], with the read size of the indexing pass.
    pub fn open_with_chunk(data_dir: impl AsRef<Path>, plugins: &[&str], cache_budget: usize, chunk: usize) -> io::Result<Store> {
        let dir: PathBuf = data_dir.as_ref().to_path_buf();
        let names: Vec<String> = plugins.iter().map(|s| s.to_string()).collect();
        if names.len() > 255 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "more than 255 plugins"));
        }
        let mut b = scan::Builder::default();
        let mut opened = Vec::with_capacity(names.len());
        for (index, name) in names.iter().enumerate() {
            let plugin = scan::scan_plugin(&dir.join(name), name, index as u8, &names, chunk, &mut b)?;
            opened.push(plugin);
        }
        Ok(b.finish(opened, cache_budget))
    }

    /// Loads the index saved at `index_path` when it still matches the plugins on disk;
    /// otherwise scans and saves it there. The bool is true when the saved index was used.
    pub fn open_cached(
        data_dir: impl AsRef<Path>,
        plugins: &[&str],
        cache_budget: usize,
        index_path: impl AsRef<Path>,
    ) -> io::Result<(Store, bool)> {
        let dir = data_dir.as_ref();
        let path = index_path.as_ref();
        match index_cache::load(dir, plugins, path, cache_budget) {
            Ok(Some(store)) => return Ok((store, true)),
            Ok(None) => {}
            Err(_) => {} // damaged or older format: rebuilt below
        }
        let store = Store::open(dir, plugins, cache_budget)?;
        index_cache::save(&store, dir, path)?;
        Ok((store, false))
    }

    pub(crate) fn from_parts(
        plugins: Vec<Plugin>,
        records: Vec<Loc>,
        mut cells: Vec<Cell>,
        cache_budget: usize,
        scan_stats: scan::ScanStats,
    ) -> Store {
        let mut records = records;
        records.shrink_to_fit();
        let mut cell_by_id = HashMap::with_capacity(cells.len());
        let mut exterior = HashMap::new();
        for (i, c) in cells.iter_mut().enumerate() {
            c.children.shrink_to_fit();
            cell_by_id.insert(c.form_id, i as u32);
            if let Some((x, y)) = c.grid {
                exterior.insert((c.world, x, y), i as u32);
            }
        }
        Store { plugins, records, cells, cell_by_id, exterior, cache: Mutex::new(cache::Lru::new(cache_budget)), scan_stats }
    }

    /// The winning location of a load-order FormID.
    pub fn locate(&self, form_id: u32) -> Option<Loc> {
        self.records.binary_search_by_key(&form_id, |l| l.form_id).ok().map(|i| self.records[i])
    }

    pub fn record_count(&self) -> usize {
        self.records.len()
    }

    /// Every indexed record of one type (by signature), e.g. `b"NPC_"`.
    pub fn of_type<'a>(&'a self, sig: &'a [u8; 4]) -> impl Iterator<Item = Loc> + 'a {
        self.records.iter().filter(move |l| &l.sig == sig).copied()
    }

    /// Reads and decompresses one record (no cache).
    pub fn read(&self, loc: &Loc) -> io::Result<RecordData> {
        let plugin = &self.plugins[loc.plugin as usize];
        let mut buf = vec![0u8; fnv_esm::raw::RECORD_HEADER_SIZE + loc.data_size as usize];
        plugin.read_at(u64::from(loc.offset), &mut buf)?;
        decode_record(&buf, loc.offset, loc.plugin)
    }

    /// Payload of a FormID through the LRU cache.
    pub fn get(&self, form_id: u32) -> io::Result<Option<Arc<RecordData>>> {
        if let Some(hit) = self.cache.lock().unwrap().get(form_id) {
            return Ok(Some(hit));
        }
        let Some(loc) = self.locate(form_id) else { return Ok(None) };
        let data = Arc::new(self.read(&loc)?);
        self.cache.lock().unwrap().insert(form_id, data.clone());
        Ok(Some(data))
    }

    pub fn cache_stats(&self) -> CacheStats {
        self.cache.lock().unwrap().stats()
    }

    pub fn cell(&self, form_id: u32) -> Option<&Cell> {
        self.cell_by_id.get(&form_id).map(|&i| &self.cells[i as usize])
    }

    /// A worldspace's persistent cells (one per plugin that has one is merged into one cell
    /// record; usually exactly one): the cells of `world` without a grid position.
    pub fn persistent_cells(&self, world: u32) -> impl Iterator<Item = &Cell> {
        self.cells.iter().filter(move |c| c.world == world && c.grid.is_none())
    }

    pub fn exterior_cell(&self, world: u32, x: i32, y: i32) -> Option<&Cell> {
        self.exterior.get(&(world, x, y)).map(|&i| &self.cells[i as usize])
    }

    /// Reads every record in a cell's children groups (all plugins), decompressed.
    pub fn load_cell(&self, cell: &Cell) -> io::Result<CellContents> {
        let mut records = Vec::new();
        let mut bytes_read = 0u64;
        for span in &cell.children {
            let plugin = &self.plugins[span.plugin as usize];
            let mut buf = vec![0u8; span.size as usize];
            plugin.read_at(u64::from(span.offset), &mut buf)?;
            bytes_read += u64::from(span.size);
            scan::visit_group_records(&buf, span.offset, &mut |rec_bytes, offset| {
                let mut data = decode_record(rec_bytes, offset, span.plugin)?;
                data.header.form_id = plugin.remap_form(data.header.form_id);
                records.push(data);
                Ok(())
            })?;
        }
        Ok(CellContents { cell: cell.form_id, records, bytes_read })
    }

    /// Maps FormIDs found inside a record of `plugin` to load-order FormIDs.
    pub fn remapper(&self, plugin: u8) -> impl Fn(u32) -> u32 + '_ {
        let p = &self.plugins[plugin as usize];
        move |id| if id == 0 { 0 } else { p.remap_form(id) }
    }

    /// The model path of a base object (through the record cache), e.g. `meshes\...\x.nif`.
    pub fn model_of(&self, base: u32) -> io::Result<Option<String>> {
        Ok(self.get(base)?.and_then(|r| typed::model_path(&r)))
    }

    /// A cell decoded for drawing: its lighting/water, landscape and placed references
    /// (later plugins' versions of a reference replace earlier ones; deleted ones are dropped).
    pub fn load_scene_cell(&self, cell: &Cell) -> io::Result<SceneCell> {
        let contents = self.load_cell(cell)?;
        let info = typed::cell_info(&self.read(&cell.record)?);
        let mut land = None;
        let mut placements: Vec<typed::Placement> = Vec::new();
        let mut by_id: HashMap<u32, usize> = HashMap::new();
        for rec in &contents.records {
            let remap = self.remapper(rec.plugin);
            if &rec.header.sig == b"LAND" {
                land = typed::land(rec, &remap); // spans are in load order: the last LAND wins
            } else if let Some(p) = typed::placement(rec, &remap) {
                match by_id.get(&p.form_id) {
                    Some(&i) => placements[i] = p,
                    None => {
                        by_id.insert(p.form_id, placements.len());
                        placements.push(p);
                    }
                }
            }
        }
        placements.retain(|p| !p.deleted());
        placements.shrink_to_fit();
        Ok(SceneCell { cell: cell.form_id, grid: cell.grid, info, land, placements, bytes_read: contents.bytes_read })
    }

    /// Bytes held by the index itself (excluding the cache and plugin names).
    pub fn index_bytes(&self) -> usize {
        let cells: usize = self.cells.iter().map(|c| std::mem::size_of::<Cell>() + c.children.capacity() * std::mem::size_of::<Span>()).sum();
        let maps = (self.cell_by_id.capacity() * (4 + 4 + 8)) + (self.exterior.capacity() * (12 + 4 + 8));
        self.records.capacity() * std::mem::size_of::<Loc>() + cells + maps
    }
}

fn decode_record(buf: &[u8], offset: u32, plugin: u8) -> io::Result<RecordData> {
    let header = scan::parse_record_header(buf)?;
    let raw = Bytes::copy_from_slice(&buf[fnv_esm::raw::RECORD_HEADER_SIZE..]);
    let record = Record { header: header.clone(), raw, offset: u64::from(offset) };
    let payload = record
        .payload()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("record {:08X}: {e}", header.form_id)))?
        .into_owned();
    Ok(RecordData { header, payload, plugin })
}
