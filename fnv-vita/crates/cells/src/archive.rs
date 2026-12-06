//! c-284: VCA1 cell archives: one file per worldspace instead of tens of thousands of loose
//! files (exFAT scans a folder per lookup; one open archive + an in-memory index avoids that).
//!
//! Layout (little endian):
//!   header  : b"VCA1", u32 count, u64 index_offset
//!   data    : entry payloads, back to back
//!   index   : count × { u64 name_hash, u64 offset, u32 stored_len, u32 raw_len, u32 flags, u32 name_len }
//!             sorted by name_hash, followed by the names (UTF-8, concatenated in index order)
//! flags bit 0 = LZ4 block (lz4_flex, no size prefix; raw_len is the decompressed size).
//! name_hash = FNV-1a 64 of the ASCII-lowercased file name (e.g. "wastelandnv_-17_0.vpak").
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub const MAGIC: &[u8; 4] = b"VCA1";
pub const EXTENSION: &str = "vca";
const FLAG_LZ4: u32 = 1;
const HEADER_LEN: u64 = 16;
const INDEX_ENTRY_LEN: usize = 32;

pub fn name_hash(name: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in name.bytes() {
        hash ^= u64::from(byte.to_ascii_lowercase());
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[derive(Clone, Copy)]
struct Entry { hash: u64, offset: u64, stored_len: u32, raw_len: u32, flags: u32 }

pub struct Archive {
    file: File,
    entries: Vec<Entry>,
    names: Vec<String>,
}

impl Archive {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let mut header = [0u8; HEADER_LEN as usize];
        file.read_exact(&mut header)?;
        if &header[0..4] != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a VCA1 archive"));
        }
        let count = u32::from_le_bytes(header[4..8].try_into().unwrap()) as usize;
        let index_offset = u64::from_le_bytes(header[8..16].try_into().unwrap());
        file.seek(SeekFrom::Start(index_offset))?;
        let mut tail = Vec::new();
        file.read_to_end(&mut tail)?;
        if tail.len() < count * INDEX_ENTRY_LEN {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "VCA1 index truncated"));
        }
        let mut entries = Vec::with_capacity(count);
        let mut name_lens = Vec::with_capacity(count);
        for record in tail[..count * INDEX_ENTRY_LEN].chunks_exact(INDEX_ENTRY_LEN) {
            let u64_at = |at: usize| u64::from_le_bytes(record[at..at + 8].try_into().unwrap());
            let u32_at = |at: usize| u32::from_le_bytes(record[at..at + 4].try_into().unwrap());
            entries.push(Entry { hash: u64_at(0), offset: u64_at(8), stored_len: u32_at(16), raw_len: u32_at(20), flags: u32_at(24) });
            name_lens.push(u32_at(28) as usize);
        }
        let mut names = Vec::with_capacity(count);
        let mut at = count * INDEX_ENTRY_LEN;
        for len in name_lens {
            let bytes = tail.get(at..at + len)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "VCA1 names truncated"))?;
            names.push(String::from_utf8_lossy(bytes).into_owned());
            at += len;
        }
        Ok(Self { file, entries, names })
    }

    fn find(&self, name: &str) -> Option<usize> {
        let hash = name_hash(name);
        let start = self.entries.partition_point(|entry| entry.hash < hash);
        (start..self.entries.len())
            .take_while(|&index| self.entries[index].hash == hash)
            .find(|&index| self.names[index].eq_ignore_ascii_case(name))
    }

    pub fn contains(&self, name: &str) -> bool { self.find(name).is_some() }

    pub fn names(&self) -> &[String] { &self.names }

    pub fn read(&mut self, name: &str) -> io::Result<Vec<u8>> {
        let index = self.find(name)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{name} not in archive")))?;
        let entry = self.entries[index];
        self.file.seek(SeekFrom::Start(entry.offset))?;
        let mut stored = vec![0u8; entry.stored_len as usize];
        self.file.read_exact(&mut stored)?;
        if entry.flags & FLAG_LZ4 == 0 { return Ok(stored); }
        lz4_flex::block::decompress(&stored, entry.raw_len as usize)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{name}: lz4: {error}")))
    }
}

/// Write an archive from (name, bytes) pairs. Each payload is LZ4-compressed when that saves
/// at least 10 %, otherwise stored raw (already-dense data such as DXT textures).
pub fn write_archive(path: &Path, files: &mut dyn Iterator<Item = (String, Vec<u8>)>) -> io::Result<(usize, u64, u64)> {
    let mut out = io::BufWriter::new(File::create(path)?);
    out.write_all(&[0u8; HEADER_LEN as usize])?;
    let mut offset = HEADER_LEN;
    let mut index: Vec<(Entry, String)> = Vec::new();
    let (mut raw_total, mut stored_total) = (0u64, 0u64);
    for (name, raw) in files {
        let packed = lz4_flex::block::compress(&raw);
        let (flags, stored) = if packed.len() * 10 <= raw.len() * 9 { (FLAG_LZ4, packed) } else { (0, raw.clone()) };
        out.write_all(&stored)?;
        let entry = Entry { hash: name_hash(&name), offset, stored_len: stored.len() as u32, raw_len: raw.len() as u32, flags };
        offset += stored.len() as u64;
        raw_total += raw.len() as u64;
        stored_total += stored.len() as u64;
        index.push((entry, name));
    }
    index.sort_by_key(|(entry, name)| (entry.hash, name.to_ascii_lowercase()));
    for (entry, name) in &index {
        for value in [entry.hash, entry.offset] { out.write_all(&value.to_le_bytes())?; }
        for value in [entry.stored_len, entry.raw_len, entry.flags, name.len() as u32] { out.write_all(&value.to_le_bytes())?; }
    }
    for (_, name) in &index { out.write_all(name.as_bytes())?; }
    let mut file = out.into_inner().map_err(|error| error.into_error())?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(MAGIC)?;
    file.write_all(&(index.len() as u32).to_le_bytes())?;
    file.write_all(&offset.to_le_bytes())?;
    Ok((index.len(), raw_total, stored_total))
}

/// Open archives, keyed by their file path; opened once, kept open (a missing file is cached as None).
static OPEN: Mutex<Vec<(PathBuf, Option<Archive>)>> = Mutex::new(Vec::new());
/// c-303: part lists (`<World>.vcx`) per virtual folder; None = the world is not split.
static PARTS: Mutex<Vec<(PathBuf, Option<Vec<String>>)>> = Mutex::new(Vec::new());

/// c-303: cells per part side. A world is split into `<World>.<bx>_<by>.vca` parts of
/// PART_CELLS x PART_CELLS cells so a re-bake only re-sends the parts whose cells changed.
pub const PART_CELLS: i32 = 8;
pub const PART_LIST_EXTENSION: &str = "vcx";

/// The part id of a cell file name `<World>_<gx>_<gy>.<ext>` (e.g. "-3_0"), None for other names.
pub fn part_of(name: &str) -> Option<String> {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let mut parts = stem.rsplitn(3, '_');
    let gy: i32 = parts.next()?.parse().ok()?;
    let gx: i32 = parts.next()?.parse().ok()?;
    parts.next().filter(|world| !world.is_empty())?;
    Some(format!("{}_{}", gx.div_euclid(PART_CELLS), gy.div_euclid(PART_CELLS)))
}

/// c-304: interior cells and dialogue tables are packed inside their folder as `cells.<part>.vca` +
/// `cells.vcx`; all files of one cell share a part (hash of the name before the first dot).
pub const INTERIOR_PARTS: u64 = 64;
pub const INTERIOR_BASE: &str = "cells";

/// The interior part id (`i00`..`i63`) of a non-grid file name, None for grid cell names.
pub fn interior_part_of(name: &str) -> Option<String> {
    if part_of(name).is_some() { return None; }
    let stem = name.split('.').next().filter(|stem| !stem.is_empty())?;
    Some(format!("i{:02}", name_hash(stem) % INTERIOR_PARTS))
}

static INTERIOR_PARTS_LIST: Mutex<Vec<(PathBuf, Option<Vec<String>>)>> = Mutex::new(Vec::new());

fn interior_parts_of(folder: &Path) -> Option<Vec<String>> {
    let mut cache = INTERIOR_PARTS_LIST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, list)) = cache.iter().find(|(key, _)| key == folder) { return list.clone(); }
    let list = std::fs::read_to_string(folder.join(format!("{INTERIOR_BASE}.{PART_LIST_EXTENSION}"))).ok()
        .map(|text| text.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect::<Vec<_>>());
    cache.push((folder.to_path_buf(), list.clone()));
    list
}

/// `<dir>/<World>.<part>.vca` for the virtual folder `<dir>/<World>`.
pub fn part_path(folder: &Path, part: &str) -> Option<PathBuf> {
    let name = folder.file_name()?.to_str()?;
    Some(folder.with_file_name(format!("{name}.{part}.{EXTENSION}")))
}

fn part_list_path(folder: &Path) -> Option<PathBuf> {
    let name = folder.file_name()?.to_str()?;
    Some(folder.with_file_name(format!("{name}.{PART_LIST_EXTENSION}")))
}

/// The folder's part ids (read once from `<World>.vcx`), or None when the world is not split.
fn parts_of(folder: &Path) -> Option<Vec<String>> {
    let mut parts = PARTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, list)) = parts.iter().find(|(key, _)| key == folder) { return list.clone(); }
    let list = part_list_path(folder)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|text| text.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect::<Vec<_>>());
    parts.push((folder.to_path_buf(), list.clone()));
    list
}

/// c-309: at most this many archives hold an open file (the Vita ran out of file handles:
/// sceIoOpen 0x80010018 EMFILE on a pick sidecar → nothing outdoors was targetable). Least recently
/// used first out; a missing archive (None) is remembered without a handle.
pub const MAX_OPEN_ARCHIVES: usize = 8;

fn with_archive_at<T>(path: &Path, action: impl FnOnce(&mut Archive) -> T) -> Option<T> {
    let mut open = OPEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let slot = match open.iter().position(|(key, _)| key == path) {
        Some(index) => {
            let entry = open.remove(index);
            open.push(entry);
            open.len() - 1
        }
        None => {
            let handles = open.iter().filter(|(_, archive)| archive.is_some()).count();
            if handles >= MAX_OPEN_ARCHIVES {
                if let Some(oldest) = open.iter().position(|(_, archive)| archive.is_some()) { open.remove(oldest); }
            }
            open.push((path.to_path_buf(), Archive::open(path).ok()));
            open.len() - 1
        }
    };
    open[slot].1.as_mut().map(action)
}

/// c-303: the split part holding `name`, when the folder's world is split and the part exists.
fn with_part<T>(folder: &Path, name: &str, action: impl FnOnce(&mut Archive) -> T) -> Option<T> {
    if let Some(part) = interior_part_of(name) {
        if !interior_parts_of(folder)?.iter().any(|id| *id == part) { return None; }
        return with_archive_at(&folder.join(format!("{INTERIOR_BASE}.{part}.{EXTENSION}")), action);
    }
    let part = part_of(name)?;
    if !parts_of(folder)?.iter().any(|id| *id == part) { return None; }
    with_archive_at(&part_path(folder, &part)?, action)
}

/// `<dir>/<World>.vca` for the virtual folder `<dir>/<World>`.
fn archive_path(folder: &Path) -> Option<PathBuf> {
    let name = folder.file_name()?.to_str()?;
    Some(folder.with_file_name(format!("{name}.{EXTENSION}")))
}

fn with_archive<T>(folder: &Path, action: impl FnOnce(&mut Archive) -> T) -> Option<T> {
    with_archive_at(&archive_path(folder)?, action)
}

/// Read `path`: from the folder's archive when one exists and holds the file, else from disk.
pub fn read(path: &Path, read_loose: impl FnOnce(&Path) -> io::Result<Vec<u8>>) -> io::Result<Vec<u8>> {
    if let (Some(folder), Some(name)) = (path.parent(), path.file_name().and_then(|name| name.to_str())) {
        if let Some(Some(result)) = with_part(folder, name, |archive| archive.contains(name).then(|| archive.read(name))) { return result; }
        if let Some(result) = with_archive(folder, |archive| archive.contains(name).then(|| archive.read(name))) {
            if let Some(result) = result { return result; }
        }
    }
    read_loose(path)
}

/// Whether `path` exists, in an archive or on disk (disk check only when there is no archive).
pub fn exists(path: &Path) -> bool {
    if let (Some(folder), Some(name)) = (path.parent(), path.file_name().and_then(|name| name.to_str())) {
        if with_part(folder, name, |archive| archive.contains(name)) == Some(true) { return true; }
        if let Some(found) = with_archive(folder, |archive| archive.contains(name)) {
            if found { return true; }
        }
    }
    path.exists()
}

/// File names in the folder's archive and its parts (empty when there is none).
pub fn list(folder: &Path) -> Vec<String> {
    let mut names = with_archive(folder, |archive| archive.names().to_vec()).unwrap_or_default();
    for part in parts_of(folder).unwrap_or_default() {
        if let Some(path) = part_path(folder, &part) {
            if let Some(more) = with_archive_at(&path, |archive| archive.names().to_vec()) { names.extend(more); }
        }
    }
    for part in interior_parts_of(folder).unwrap_or_default() {
        let path = folder.join(format!("{INTERIOR_BASE}.{part}.{EXTENSION}"));
        if let Some(more) = with_archive_at(&path, |archive| archive.names().to_vec()) { names.extend(more); }
    }
    names
}

/// Whether the virtual folder `<dir>/<World>` has an archive file.
pub fn has_archive(folder: &Path) -> bool {
    parts_of(folder).is_some() || with_archive(folder, |_| ()).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_raw_and_lz4() {
        let dir = std::env::temp_dir().join(format!("vca_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("World.vca");
        let compressible = vec![7u8; 5000];
        let dense: Vec<u8> = (0..3000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
        let files = vec![("World_0_0.vpak".to_owned(), compressible.clone()), ("World_0_1.vcol".to_owned(), dense.clone())];
        let (count, _, stored) = write_archive(&path, &mut files.into_iter()).unwrap();
        assert_eq!(count, 2);
        assert!(stored < 5000 + 3000);
        let mut archive = Archive::open(&path).unwrap();
        assert_eq!(archive.read("World_0_0.vpak").unwrap(), compressible);
        assert_eq!(archive.read("world_0_1.VCOL").unwrap(), dense);
        assert!(archive.read("World_9_9.vpak").is_err());
        let folder = dir.join("World");
        assert!(exists(&folder.join("World_0_1.vcol")));
        assert_eq!(read(&folder.join("World_0_0.vpak"), |_| Err(io::ErrorKind::NotFound.into())).unwrap(), compressible);
        assert_eq!(list(&folder).len(), 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[cfg(test)]
mod real_data_tests {
    /// c-284: every file of a real packed worldspace reads back byte-identical to the loose bake.
    #[test]
    fn real_archive_matches_loose_files() {
        let packed = std::path::Path::new("/mnt/internal-dsk/fo-nv-vita-data/vca/FreesideFortWorld.vca");
        let loose = std::path::Path::new("../../../logs/bake");
        if !packed.exists() || !loose.is_dir() { eprintln!("skip: no packed archive"); return; }
        let mut archive = super::Archive::open(packed).unwrap();
        let names = archive.names().to_vec();
        assert!(names.len() > 100);
        for name in &names {
            assert_eq!(archive.read(name).unwrap(), std::fs::read(loose.join(name)).unwrap(), "{name}");
        }
        let folder = packed.with_extension("");
        assert_eq!(crate::cell_dir("/mnt/internal-dsk/fo-nv-vita-data/vca", "FreesideFortWorld_0_0"), folder);
    }
}

#[cfg(test)]
mod split_tests {
    use super::*;

    #[test]
    fn part_ids_follow_the_cell_grid() {
        assert_eq!(part_of("WastelandNV_-17_0.vpak").as_deref(), Some("-3_0"));
        assert_eq!(part_of("WastelandNV_7_8.vcol").as_deref(), Some("0_1"));
        assert_eq!(part_of("Freeside_World_-1_-9.pick").as_deref(), Some("-1_-2"));
        assert_eq!(part_of("quests.qpk"), None);
        assert_eq!(part_of("GSDocMitchellHouse.vpak"), None);
    }

    #[test]
    fn split_world_reads_through_its_parts() {
        let dir = std::env::temp_dir().join(format!("vca_split_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let folder = dir.join("Split");
        let a = vec![1u8; 4000];
        let b = vec![2u8; 3000];
        write_archive(&part_path(&folder, "-1_0").unwrap(), &mut vec![("Split_-3_2.vpak".to_owned(), a.clone())].into_iter()).unwrap();
        write_archive(&part_path(&folder, "1_1").unwrap(), &mut vec![("Split_9_8.vpak".to_owned(), b.clone())].into_iter()).unwrap();
        std::fs::write(dir.join("Split.vcx"), "-1_0\n1_1\n").unwrap();
        assert!(has_archive(&folder));
        assert_eq!(read(&folder.join("Split_-3_2.vpak"), |_| Err(io::ErrorKind::NotFound.into())).unwrap(), a);
        assert_eq!(read(&folder.join("Split_9_8.vpak"), |_| Err(io::ErrorKind::NotFound.into())).unwrap(), b);
        assert!(!exists(&folder.join("Split_0_0.vpak")));
        let mut names = list(&folder);
        names.sort();
        assert_eq!(names, vec!["Split_-3_2.vpak".to_owned(), "Split_9_8.vpak".to_owned()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod interior_tests {
    use super::*;

    #[test]
    fn interior_files_of_one_cell_share_a_part() {
        assert_eq!(interior_part_of("GSDocMitchellHouse.vpak"), interior_part_of("GSDocMitchellHouse.vcol"));
        assert!(interior_part_of("GSDocMitchellHouse.vpak").unwrap().starts_with('i'));
        assert_eq!(interior_part_of("WastelandNV_-17_0.vpak"), None);
    }

    #[test]
    fn interior_parts_read_inside_their_folder() {
        let folder = std::env::temp_dir().join(format!("vca_int_{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let part = interior_part_of("Room.vpak").unwrap();
        let data = vec![5u8; 2000];
        write_archive(&folder.join(format!("cells.{part}.vca")), &mut vec![("Room.vpak".to_owned(), data.clone())].into_iter()).unwrap();
        std::fs::write(folder.join("cells.vcx"), format!("{part}\n")).unwrap();
        assert_eq!(read(&folder.join("Room.vpak"), |_| Err(io::ErrorKind::NotFound.into())).unwrap(), data);
        assert_eq!(read(&folder.join("global.bin"), |_| Ok(vec![9])).unwrap(), vec![9]); // not packed → loose
        assert!(list(&folder).contains(&"Room.vpak".to_owned()));
        let _ = std::fs::remove_dir_all(&folder);
    }
}
