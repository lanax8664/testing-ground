//! The texture pack: every cooked texture (`textures/xx/<hash>.dds`) in a few big files,
//! `textures/textures.000`, `.001`, ... (up to 32 MiB each; a texture never straddles two)
//! with an index, `textures/textures.idx`, made by `nvv-texpak` after a cook.
//!
//! Why: opening a small file on the Vita's memory card is slow the first time its folder is
//! read. The Prospector Saloon's 99 textures (1.8 MiB) took most of a 9.2 s load, spread
//! over 80-odd folders (2026-11-29 log). The pack's parts are opened once and kept open;
//! a texture is a seek and a read.
//!
//! Index format (little endian): `NVTP`, version 1 (u32), entry count (u32), then the
//! entries sorted by key, each the key (u64: the name's 16 hex digits), part (u16), padding
//! (u16), offset in the part (u32), length (u32).
//!
//! Names are hashes of the source path, not of the content: a recooked texture keeps its
//! name, so the pack must be made again after every cook that writes textures, or the old
//! bytes are read. A name the pack lacks is read from its loose file.

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

/// Maximum idle `.000`.. part file handles kept open per [`Pack`] (avoids exhausting PS Vita FDs).
const MAX_OPEN_PARTS: usize = 6;

pub const INDEX: &str = "textures.idx";
pub const MAGIC: &[u8; 4] = b"NVTP";
pub const VERSION: u32 = 1;
/// The largest part: big files were cut off by the Vita's FTP (the voice pack, 2026-11-28).
pub const PART_BYTES: u64 = 32 << 20;
const ENTRY_BYTES: usize = 20;

pub fn part_name(part: u16) -> String {
    format!("textures.{part:03}")
}

/// A part of the pack whose files are `<stem>.000`, `<stem>.001`...
fn part_of(stem: &str, part: u16) -> String {
    format!("{stem}.{part:03}")
}

/// The key of any cooked file named by a hash (`0006c6bf3697a4d0.nvm`, `...nvk`): its 16 hex
/// digits, with any extension (each folder has its own pack, so extensions do not meet).
pub fn key_of_any(name: &str) -> Option<u64> {
    let hex = name.get(..16)?;
    if name.len() > 16 && !name[16..].starts_with('.') {
        return None;
    }
    u64::from_str_radix(hex, 16).ok()
}

/// The key of a cooked texture name (`4b34c6a9d087f701.dds`): its 16 hex digits.
pub fn key_of(name: &str) -> Option<u64> {
    let hex = name.get(..16)?;
    if name.len() > 16 && !name[16..].eq_ignore_ascii_case(".dds") {
        return None;
    }
    u64::from_str_radix(hex, 16).ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    pub key: u64,
    pub part: u16,
    pub offset: u32,
    pub len: u32,
}

/// An open pack: its index in memory and a bounded LRU pool of open part file handles.
pub struct Pack {
    dir: PathBuf,
    /// The parts' and index's name (`textures`, `models`...), and whether any extension is a key.
    stem: String,
    any_ext: bool,
    entries: Vec<Entry>,
    part_count: usize,
    pool: Mutex<VecDeque<(u16, File)>>,
}

impl Pack {
    /// The pack in `textures` (the cooked textures folder), if its index is there and sound.
    pub fn open(textures: &Path) -> Option<Pack> {
        Pack::open_stem(textures, "textures", false)
    }

    /// The pack of folder `dir` whose index is `<stem>.idx` (`any_ext`: every hash-named file).
    pub fn open_stem(dir: &Path, stem: &str, any_ext: bool) -> Option<Pack> {
        let bytes = std::fs::read(dir.join(format!("{stem}.idx"))).ok()?;
        let entries = parse_index(&bytes)?;
        let part_count = entries.iter().map(|e| e.part as usize + 1).max().unwrap_or(0);
        Some(Pack {
            dir: dir.to_path_buf(),
            stem: stem.to_string(),
            any_ext,
            entries,
            part_count,
            pool: Mutex::new(VecDeque::with_capacity(MAX_OPEN_PARTS)),
        })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn parts(&self) -> usize {
        self.part_count
    }

    pub fn entry(&self, name: &str) -> Option<Entry> {
        let key = if self.any_ext { key_of_any(name)? } else { key_of(name)? };
        self.entries.binary_search_by_key(&key, |e| e.key).ok().map(|i| self.entries[i])
    }

    /// The texture's bytes, None when the pack lacks it or its part cannot be read.
    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        let e = self.entry(name)?;
        self.read_entry(e)
    }

    /// Reads the raw bytes of an index entry from its part file using a bounded handle pool.
    pub fn read_entry(&self, e: Entry) -> Option<Vec<u8>> {
        if (e.part as usize) >= self.part_count {
            return None;
        }
        let mut file = {
            let mut pool = self.pool.lock().unwrap_or_else(|p| p.into_inner());
            pool.iter()
                .rposition(|(p, _)| *p == e.part)
                .and_then(|idx| pool.remove(idx))
                .map(|(_, f)| f)
        };
        if file.is_none() {
            file = File::open(self.dir.join(part_of(&self.stem, e.part))).ok();
        }
        let mut file = file?;
        let mut b = vec![0u8; e.len as usize];
        let ok = file.seek(SeekFrom::Start(e.offset as u64)).is_ok() && file.read_exact(&mut b).is_ok();
        if !ok {
            return None;
        }
        let mut evicted: Vec<File> = Vec::new();
        {
            let mut pool = self.pool.lock().unwrap_or_else(|p| p.into_inner());
            pool.push_back((e.part, file));
            while pool.len() > MAX_OPEN_PARTS {
                if let Some((_, old)) = pool.pop_front() {
                    evicted.push(old);
                }
            }
        }
        drop(evicted);
        Some(b)
    }
}

fn parse_index(b: &[u8]) -> Option<Vec<Entry>> {
    if b.len() < 12 || &b[0..4] != MAGIC || u32::from_le_bytes(b[4..8].try_into().ok()?) != VERSION {
        return None;
    }
    let n = u32::from_le_bytes(b[8..12].try_into().ok()?) as usize;
    let body = b.get(12..12 + n * ENTRY_BYTES)?;
    let entries: Vec<Entry> = body
        .chunks_exact(ENTRY_BYTES)
        .map(|c| Entry {
            key: u64::from_le_bytes(c[0..8].try_into().unwrap()),
            part: u16::from_le_bytes(c[8..10].try_into().unwrap()),
            offset: u32::from_le_bytes(c[12..16].try_into().unwrap()),
            len: u32::from_le_bytes(c[16..20].try_into().unwrap()),
        })
        .collect();
    entries.windows(2).all(|w| w[0].key < w[1].key).then_some(entries)
}

static PACKS: OnceLock<Mutex<HashMap<PathBuf, Option<Arc<Pack>>>>> = OnceLock::new();

/// The pack of a cooked folder, opened once per process (None when it has none).
pub fn pack(cooked: &Path) -> Option<Arc<Pack>> {
    let all = PACKS.get_or_init(Default::default);
    let mut g = all.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(p) = g.get(cooked) {
        return p.clone();
    }
    let p = Pack::open(&cooked.join(crate::TEXTURE_DIR)).map(Arc::new);
    g.insert(cooked.to_path_buf(), p.clone());
    p
}

static FOLDER_PACKS: OnceLock<Mutex<HashMap<PathBuf, Option<Arc<Pack>>>>> = OnceLock::new();

/// A file of a packed actor folder (`actors/models`, `anims`, `parts`): from the folder's pack,
/// else its loose file.
pub fn read_actor_file(cooked: &Path, sub: &str, name: &str) -> Option<Vec<u8>> {
    if let Some(b) = prefetched(sub, name) {
        return Some(b);
    }
    let dir = cooked.join(crate::actors::ACTOR_DIR).join(sub);
    let pack = {
        let all = FOLDER_PACKS.get_or_init(Default::default);
        let mut g = all.lock().unwrap_or_else(|p| p.into_inner());
        let packs = cooked.join(PACK_DIR);
        g.entry(dir.clone()).or_insert_with(|| Pack::open_stem(&packs, sub, true).map(Arc::new)).clone()
    };
    pack.and_then(|p| p.read(name)).or_else(|| std::fs::read(dir.join(name)).ok())
}

/// Files read ahead on a worker (`prefetch`), by folder (`models`, `anims`, `parts`,
/// `textures`) and name: a reader on the main thread then finds them in memory instead of
/// waiting on the card (a weapon's change held the frame 2.9 s, device 2026-12-01).
static PREFETCHED: OnceLock<Mutex<HashMap<(String, String), Arc<Vec<u8>>>>> = OnceLock::new();
static PREFETCH_GEN: AtomicU64 = AtomicU64::new(0);

fn prefetched(sub: &str, name: &str) -> Option<Vec<u8>> {
    let all = PREFETCHED.get_or_init(Default::default);
    let g = all.lock().unwrap_or_else(|p| p.into_inner());
    g.get(&(sub.to_string(), name.to_string())).map(|b| b.as_ref().clone())
}

/// A texture read ahead, if it was.
pub fn prefetched_texture(name: &str) -> Option<Vec<u8>> {
    prefetched(crate::TEXTURE_DIR, name)
}

/// Starts a new prefetch generation, clearing any stale prefetched bytes from previous requests.
pub fn begin_prefetch() -> u64 {
    let all = PREFETCHED.get_or_init(Default::default);
    let mut g = all.lock().unwrap_or_else(|p| p.into_inner());
    g.clear();
    PREFETCH_GEN.fetch_add(1, Ordering::AcqRel) + 1
}

/// Current prefetch generation (used by workers to stop early if superseded).
pub fn prefetch_generation() -> u64 {
    PREFETCH_GEN.load(Ordering::Acquire)
}

/// Reads `name` of `sub` (an actor folder, or `textures`) into memory for generation `gen`.
/// Ignores stale writes if a newer generation has already started or been cleared.
pub fn prefetch_gen(cooked: &Path, sub: &str, name: &str, gen: u64) -> bool {
    if PREFETCH_GEN.load(Ordering::Acquire) != gen {
        return false;
    }
    let key = (sub.to_string(), name.to_string());
    if PREFETCHED.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner()).contains_key(&key) {
        return true;
    }
    let bytes = if sub == crate::TEXTURE_DIR { crate::read_texture(cooked, name) } else { read_actor_file(cooked, sub, name) };
    let Some(b) = bytes else { return false };
    let mut g = PREFETCHED.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner());
    if PREFETCH_GEN.load(Ordering::Acquire) != gen {
        return false;
    }
    g.insert(key, Arc::new(b));
    true
}

/// Reads `name` of `sub` (an actor folder, or `textures`) into memory for a later read on
/// another thread. True when it is there now.
pub fn prefetch(cooked: &Path, sub: &str, name: &str) -> bool {
    prefetch_gen(cooked, sub, name, PREFETCH_GEN.load(Ordering::Acquire))
}

/// Drops what was read ahead (once its reader is done with it) and invalidates any in-flight workers.
pub fn clear_prefetched() {
    let mut g = PREFETCHED.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner());
    PREFETCH_GEN.fetch_add(1, Ordering::AcqRel);
    g.clear();
}

/// Where the actor folders' packs are kept (`cooked/packs`).
pub const PACK_DIR: &str = "packs";

/// The actor folders that are packed.
pub const ACTOR_FOLDERS: [&str; 3] = ["models", "anims", "parts"];

/// What `nvv-texpak` made.
#[derive(Debug, Default)]
pub struct Made {
    pub textures: usize,
    pub bytes: u64,
    pub parts: usize,
    /// Parts written (the others were already the same and were left untouched, so a copy
    /// that skips unchanged files skips them).
    pub written: usize,
    /// Packed loose hash files removed after the pack index was written.
    pub cleaned: usize,
}

fn evict_cached_pack(dir: &Path) {
    if let Some(all) = PACKS.get() {
        all.lock().unwrap_or_else(|p| p.into_inner()).remove(dir);
    }
    if let Some(all) = FOLDER_PACKS.get() {
        all.lock().unwrap_or_else(|p| p.into_inner()).remove(dir);
    }
}

/// Packs the loose textures under `cooked/textures` into parts and an index beside them,
/// merging any entries already in `textures.idx` (loose files override matching keys).
/// Keeps loose files; call [`write_clean`] with `clean_loose = true` to remove packed copies.
pub fn write(cooked: &Path) -> io::Result<Made> {
    write_clean(cooked, false)
}

/// As [`write`], removing the packed loose `textures/xx/<hash>.dds` files (and empty shard
/// folders) once `textures.idx` is verified on disk when `clean_loose` is true.
pub fn write_clean(cooked: &Path, clean_loose: bool) -> io::Result<Made> {
    evict_cached_pack(cooked);
    let tex = cooked.join(crate::TEXTURE_DIR);
    let mut files: Vec<(u64, PathBuf, u64)> = Vec::new();
    let mut shards: Vec<PathBuf> = Vec::new();
    if tex.is_dir() {
        for shard in std::fs::read_dir(&tex)?.flatten() {
            if !shard.path().is_dir() {
                continue;
            }
            shards.push(shard.path());
            for f in std::fs::read_dir(shard.path())?.flatten() {
                let name = f.file_name().to_string_lossy().to_string();
                if let Some(k) = key_of(&name) {
                    files.push((k, f.path(), f.metadata()?.len()));
                }
            }
        }
    }
    let made = write_files(&tex, "textures", false, files, clean_loose)?;
    if clean_loose {
        for shard in shards {
            // `remove_dir` succeeds only when the shard folder is empty.
            let _ = std::fs::remove_dir(&shard);
        }
    }
    evict_cached_pack(cooked);
    Ok(made)
}

/// Packs the hash-named files of one flat folder (`actors/models`: 9,777 files; opening one
/// on the Vita's card took up to 3 s, the folder searched name by name, 2026-11-30 log) into
/// `<stem>.000`... and `<stem>.idx` in `out`, a folder of their own (opened among thousands of
/// files, a part would take as long as one of them). Keeps loose files; see [`write_folder_clean`].
pub fn write_folder(dir: &Path, out: &Path, stem: &str) -> io::Result<Made> {
    write_folder_clean(dir, out, stem, false)
}

/// As [`write_folder`], merging with any existing `<stem>.idx` in `out` and removing packed
/// loose hash-named files in `dir` when `clean_loose` is true (non-hash files are untouched).
pub fn write_folder_clean(dir: &Path, out: &Path, stem: &str, clean_loose: bool) -> io::Result<Made> {
    evict_cached_pack(dir);
    let mut files: Vec<(u64, PathBuf, u64)> = Vec::new();
    if dir.is_dir() {
        for f in std::fs::read_dir(dir)?.flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            if name.starts_with(&format!("{stem}.")) {
                continue;
            }
            if let Some(k) = key_of_any(&name) {
                files.push((k, f.path(), f.metadata()?.len()));
            }
        }
    }
    std::fs::create_dir_all(out)?;
    let made = write_files(out, stem, true, files, clean_loose)?;
    evict_cached_pack(dir);
    Ok(made)
}

enum Source {
    Loose(PathBuf, u64),
    Packed(Entry),
}

fn write_files(out: &Path, stem: &str, any_ext: bool, mut loose_files: Vec<(u64, PathBuf, u64)>, clean_loose: bool) -> io::Result<Made> {
    let out = out.to_path_buf();
    loose_files.sort_by_key(|f| f.0);
    loose_files.dedup_by_key(|f| f.0);
    let old_pack = Pack::open_stem(&out, stem, any_ext);
    let old_parts = old_pack.as_ref().map_or(0, |p| p.parts());
    let loose_keys: HashMap<u64, (PathBuf, u64)> = loose_files.iter().map(|(k, p, l)| (*k, (p.clone(), *l))).collect();
    let mut items: Vec<(u64, Source)> = loose_files.iter().map(|(k, p, l)| (*k, Source::Loose(p.clone(), *l))).collect();
    if let Some(old) = &old_pack {
        for &e in &old.entries {
            if !loose_keys.contains_key(&e.key) {
                items.push((e.key, Source::Packed(e)));
            }
        }
    }
    items.sort_by_key(|(k, _)| *k);

    let mut made = Made { textures: items.len(), ..Made::default() };
    let mut idx: Vec<u8> = Vec::with_capacity(12 + items.len() * ENTRY_BYTES);
    idx.extend_from_slice(MAGIC);
    idx.extend_from_slice(&VERSION.to_le_bytes());
    idx.extend_from_slice(&(items.len() as u32).to_le_bytes());

    let mut part: u16 = 0;
    let mut buf: Vec<u8> = Vec::with_capacity(PART_BYTES as usize);
    let mut staged: Vec<(u16, PathBuf)> = Vec::new();
    for (key, src) in &items {
        let len = match src {
            Source::Loose(_, l) => *l,
            Source::Packed(e) => e.len as u64,
        };
        if !buf.is_empty() && buf.len() as u64 + len > PART_BYTES {
            if let Some(p) = stage_part(&out, stem, part, &buf)? {
                staged.push((part, p));
                made.written += 1;
            }
            part += 1;
            buf.clear();
        }
        let bytes = match src {
            Source::Loose(path, expected) => {
                let b = std::fs::read(path)?;
                if b.len() as u64 != *expected {
                    return Err(io::Error::new(io::ErrorKind::Other, format!("{} changed while packing", path.display())));
                }
                b
            }
            Source::Packed(e) => old_pack
                .as_ref()
                .and_then(|p| p.read_entry(*e))
                .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, format!("cannot read entry {:016x} from existing {stem} pack", e.key)))?,
        };
        idx.extend_from_slice(&key.to_le_bytes());
        idx.extend_from_slice(&part.to_le_bytes());
        idx.extend_from_slice(&0u16.to_le_bytes());
        idx.extend_from_slice(&(buf.len() as u32).to_le_bytes());
        idx.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        buf.extend_from_slice(&bytes);
        made.bytes += len;
    }
    if !buf.is_empty() {
        if let Some(p) = stage_part(&out, stem, part, &buf)? {
            staged.push((part, p));
            made.written += 1;
        }
        made.parts = part as usize + 1;
    }
    // Close all open handles to old part files before renaming staged `.new` files on Windows.
    drop(old_pack);
    for (p, tmp) in staged {
        let dst = out.join(part_of(stem, p));
        if dst.exists() {
            let _ = std::fs::remove_file(&dst);
        }
        std::fs::rename(&tmp, &dst)?;
    }
    for stale in made.parts..old_parts {
        let _ = std::fs::remove_file(out.join(part_of(stem, stale as u16)));
    }
    // The index last, renamed into place whole.
    let tmp = out.join(format!("{stem}.idx.tmp"));
    std::fs::File::create(&tmp)?.write_all(&idx)?;
    let idx_dst = out.join(format!("{stem}.idx"));
    if idx_dst.exists() {
        let _ = std::fs::remove_file(&idx_dst);
    }
    std::fs::rename(&tmp, &idx_dst)?;

    if clean_loose && !loose_files.is_empty() {
        let verified = Pack::open_stem(&out, stem, any_ext).is_some_and(|p| p.len() == items.len());
        if verified {
            for (_, path, _) in &loose_files {
                if std::fs::remove_file(path).is_ok() {
                    made.cleaned += 1;
                }
            }
        }
    }
    Ok(made)
}

/// Stages a part into `<stem>.<part:03>.new` unless the existing part already has identical bytes.
fn stage_part(out: &Path, stem: &str, part: u16, bytes: &[u8]) -> io::Result<Option<PathBuf>> {
    let path = out.join(part_of(stem, part));
    if std::fs::metadata(&path).is_ok_and(|m| m.len() == bytes.len() as u64) && std::fs::read(&path)? == bytes {
        return Ok(None);
    }
    let tmp = out.join(format!("{}.new", part_of(stem, part)));
    std::fs::write(&tmp, bytes)?;
    Ok(Some(tmp))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_packs_and_reads_back() {
        let dir = std::env::temp_dir().join(format!("nvv_folderpak_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let models = dir.join("actors").join("models");
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(models.join("0006c6bf3697a4d0.nvm"), b"first").unwrap();
        std::fs::write(models.join("ffffffffffffff01.nvm"), b"second one").unwrap();
        std::fs::write(models.join("face_custom_1"), b"not packed").unwrap();
        let packs = dir.join(PACK_DIR);
        let made = write_folder(&models, &packs, "models").unwrap();
        assert_eq!((made.textures, made.parts), (2, 1));
        // Packing again skips the parts that are the same.
        assert_eq!(write_folder(&models, &packs, "models").unwrap().written, 0);
        // Read from the pack even with the loose file gone; a name it lacks from its file.
        std::fs::remove_file(models.join("0006c6bf3697a4d0.nvm")).unwrap();
        assert_eq!(read_actor_file(&dir, "models", "0006c6bf3697a4d0.nvm").as_deref(), Some(&b"first"[..]));
        assert_eq!(read_actor_file(&dir, "models", "ffffffffffffff01.nvm").as_deref(), Some(&b"second one"[..]));
        assert_eq!(read_actor_file(&dir, "models", "face_custom_1").as_deref(), Some(&b"not packed"[..]));
        assert!(read_actor_file(&dir, "models", "0000000000000001.nvm").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn packs_and_reads_back() {
        let dir = std::env::temp_dir().join(format!("nvv_texpak_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let names = ["4b34c6a9d087f701.dds", "00000000000000aa.dds", "ffffffffffffff01.dds"];
        for (i, n) in names.iter().enumerate() {
            let p = crate::texture_path(&dir, n);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, vec![i as u8 + 1; 100 + i * 37]).unwrap();
        }
        let made = write(&dir).unwrap();
        assert_eq!((made.textures, made.parts, made.written), (3, 1, 1));
        // Unchanged: the part is left as it was.
        assert_eq!(write(&dir).unwrap().written, 0);
        let pack = Pack::open(&dir.join(crate::TEXTURE_DIR)).unwrap();
        for (i, n) in names.iter().enumerate() {
            assert_eq!(pack.read(n).unwrap(), vec![i as u8 + 1; 100 + i * 37]);
        }
        assert!(pack.read("0123456789abcdef.dds").is_none());
        assert!(pack.read("notahash.dds").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn keys() {
        assert_eq!(key_of("4b34c6a9d087f701.dds"), Some(0x4b34c6a9d087f701));
        assert_eq!(key_of("4b34c6a9d087f701"), Some(0x4b34c6a9d087f701));
        assert_eq!(key_of("4b34c6a9d087f701.png"), None);
        assert_eq!(key_of("short.dds"), None);
    }

    #[test]
    fn clean_and_incremental_merge_preserves_packed_entries() {
        let dir = std::env::temp_dir().join(format!("nvv_texpak_merge_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = "0000000000000001.dds";
        let b = "0000000000000002.dds";
        let c = "0000000000000003.dds";
        for (name, data) in [(a, b"alpha".as_slice()), (b, b"bravo".as_slice())] {
            let p = crate::texture_path(&dir, name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, data).unwrap();
        }
        let m1 = write_clean(&dir, true).unwrap();
        assert_eq!((m1.textures, m1.cleaned), (2, 2));
        assert!(!crate::texture_path(&dir, a).exists());
        assert!(!crate::texture_path(&dir, b).exists());

        // Incremental recook: update `b` and add `c`, while `a` exists only in the pack.
        for (name, data) in [(b, b"BRAVO_V2".as_slice()), (c, b"charlie".as_slice())] {
            let p = crate::texture_path(&dir, name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, data).unwrap();
        }
        let m2 = write_clean(&dir, true).unwrap();
        assert_eq!((m2.textures, m2.cleaned), (3, 2));
        assert!(!crate::texture_path(&dir, b).exists());
        assert!(!crate::texture_path(&dir, c).exists());
        let pack = Pack::open(&dir.join(crate::TEXTURE_DIR)).unwrap();
        assert_eq!(pack.read(a).as_deref(), Some(&b"alpha"[..]));
        assert_eq!(pack.read(b).as_deref(), Some(&b"BRAVO_V2"[..]));
        assert_eq!(pack.read(c).as_deref(), Some(&b"charlie"[..]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn multipart_pack_caps_open_handles_and_reads_concurrently() {
        let dir = std::env::temp_dir().join(format!("nvv_texpak_pool_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let tex_dir = dir.join(crate::TEXTURE_DIR);
        std::fs::create_dir_all(&tex_dir).unwrap();

        let num_parts: u16 = (MAX_OPEN_PARTS as u16) + 5;
        let mut idx: Vec<u8> = Vec::new();
        idx.extend_from_slice(MAGIC);
        idx.extend_from_slice(&VERSION.to_le_bytes());
        idx.extend_from_slice(&(num_parts as u32).to_le_bytes());

        let mut expected: Vec<(String, Vec<u8>)> = Vec::new();
        for p in 0..num_parts {
            let payload = vec![(p as u8).wrapping_mul(17).wrapping_add(3); 32 + p as usize];
            std::fs::write(tex_dir.join(part_name(p)), &payload).unwrap();
            let key = 0x1000_0000_0000_0001u64 + p as u64;
            idx.extend_from_slice(&key.to_le_bytes());
            idx.extend_from_slice(&p.to_le_bytes());
            idx.extend_from_slice(&0u16.to_le_bytes());
            idx.extend_from_slice(&0u32.to_le_bytes());
            idx.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            expected.push((format!("{key:016x}.dds"), payload));
        }
        std::fs::write(tex_dir.join(INDEX), &idx).unwrap();

        let pack = Arc::new(Pack::open(&tex_dir).unwrap());
        assert_eq!(pack.parts(), num_parts as usize);
        std::thread::scope(|s| {
            for _ in 0..4 {
                let pack = pack.clone();
                let exp = &expected;
                s.spawn(move || {
                    for (name, payload) in exp {
                        assert_eq!(pack.read(name).as_deref(), Some(payload.as_slice()));
                    }
                });
            }
        });
        assert!(pack.pool.lock().unwrap().len() <= MAX_OPEN_PARTS);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_prefetch_generation_does_not_overwrite_newer_generation() {
        let dir = std::env::temp_dir().join(format!("nvv_prefetch_gen_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let models = dir.join("actors").join("models");
        std::fs::create_dir_all(&models).unwrap();
        std::fs::write(models.join("stale_model.nvm"), b"old").unwrap();

        let old_gen = begin_prefetch();
        let new_gen = begin_prefetch();
        assert_ne!(old_gen, new_gen);
        assert!(!prefetch_gen(&dir, "models", "stale_model.nvm", old_gen));
        assert!(prefetched("models", "stale_model.nvm").is_none());
        clear_prefetched();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
