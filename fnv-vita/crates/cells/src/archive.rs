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

/// Open archives, keyed by their virtual folder `<dir>/<World>`; opened once, kept open.
static OPEN: Mutex<Vec<(PathBuf, Option<Archive>)>> = Mutex::new(Vec::new());

/// `<dir>/<World>.vca` for the virtual folder `<dir>/<World>`.
fn archive_path(folder: &Path) -> Option<PathBuf> {
    let name = folder.file_name()?.to_str()?;
    Some(folder.with_file_name(format!("{name}.{EXTENSION}")))
}

fn with_archive<T>(folder: &Path, action: impl FnOnce(&mut Archive) -> T) -> Option<T> {
    let mut open = OPEN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let slot = match open.iter().position(|(key, _)| key == folder) {
        Some(index) => index,
        None => {
            let archive = archive_path(folder).and_then(|path| Archive::open(&path).ok());
            open.push((folder.to_path_buf(), archive));
            open.len() - 1
        }
    };
    open[slot].1.as_mut().map(action)
}

/// Read `path`: from the folder's archive when one exists and holds the file, else from disk.
pub fn read(path: &Path, read_loose: impl FnOnce(&Path) -> io::Result<Vec<u8>>) -> io::Result<Vec<u8>> {
    if let (Some(folder), Some(name)) = (path.parent(), path.file_name().and_then(|name| name.to_str())) {
        if let Some(result) = with_archive(folder, |archive| archive.contains(name).then(|| archive.read(name))) {
            if let Some(result) = result { return result; }
        }
    }
    read_loose(path)
}

/// Whether `path` exists, in an archive or on disk (disk check only when there is no archive).
pub fn exists(path: &Path) -> bool {
    if let (Some(folder), Some(name)) = (path.parent(), path.file_name().and_then(|name| name.to_str())) {
        if let Some(found) = with_archive(folder, |archive| archive.contains(name)) {
            if found { return true; }
        }
    }
    path.exists()
}

/// File names in the folder's archive (empty when there is none).
pub fn list(folder: &Path) -> Vec<String> {
    with_archive(folder, |archive| archive.names().to_vec()).unwrap_or_default()
}

/// Whether the virtual folder `<dir>/<World>` has an archive file.
pub fn has_archive(folder: &Path) -> bool {
    with_archive(folder, |_| ()).is_some()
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
        let packed = std::path::Path::new("/mnt/internal-dsk/PSV-gamedata/vca/FreesideFortWorld.vca");
        let loose = std::path::Path::new("../../../logs/bake");
        if !packed.exists() || !loose.is_dir() { eprintln!("skip: no packed archive"); return; }
        let mut archive = super::Archive::open(packed).unwrap();
        let names = archive.names().to_vec();
        assert!(names.len() > 100);
        for name in &names {
            assert_eq!(archive.read(name).unwrap(), std::fs::read(loose.join(name)).unwrap(), "{name}");
        }
        let folder = packed.with_extension("");
        assert_eq!(crate::cell_dir("/mnt/internal-dsk/PSV-gamedata/vca", "FreesideFortWorld_0_0"), folder);
    }
}
