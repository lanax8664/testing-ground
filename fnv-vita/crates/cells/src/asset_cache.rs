//! Runtime reader and byte-budgeted LRU for the shared ASIX asset store.
//!
//! `assets.idx` is parsed once with `vpak::store::AssetStore`. The cache keeps
//! its sorted `AssetRef` rows and open shard handles; shard payloads are read
//! only on a cache miss. Cache hits clone an `Arc` and update a numeric LRU
//! stamp, without allocating.
use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::sync::Arc;

use vpak::store::{
    shard_filename, AssetId, AssetKind, AssetRef, AssetStore, ASSET_INDEX_ENTRY_SIZE,
    ASSET_INDEX_HEADER_SIZE,
};

#[cfg(target_os = "vita")]
mod shard_io {
    use std::ffi::CString;
    use std::io::{self, Error, ErrorKind};
    use std::os::raw::{c_char, c_int, c_void};
    use std::path::Path;

    const SCE_O_RDONLY: c_int = 0x0001;
    const SCE_SEEK_SET: c_int = 0;
    const SCE_SEEK_END: c_int = 2;

    #[link(name = "SceIofilemgr_stub")]
    extern "C" {
        fn sceIoOpen(file: *const c_char, flags: c_int, mode: u32) -> c_int;
        fn sceIoClose(fd: c_int) -> c_int;
        fn sceIoRead(fd: c_int, buf: *mut c_void, nbyte: u32) -> c_int;
        fn sceIoLseek(fd: c_int, offset: i64, whence: c_int) -> i64;
    }

    fn vita_error(operation: &str, code: i64) -> io::Error {
        let kind = if (code & 0xffff_ffff) == 0x8001_0002 {
            ErrorKind::NotFound
        } else {
            ErrorKind::Other
        };
        Error::new(kind, format!("{operation} failed ({code:#x})"))
    }

    pub(super) struct ShardFile {
        fd: c_int,
    }

    impl ShardFile {
        pub(super) fn open(path: &Path) -> io::Result<Self> {
            let path_text = path.to_str().ok_or_else(|| {
                Error::new(ErrorKind::InvalidInput, "Vita shard path is not valid UTF-8")
            })?;
            let c_path = CString::new(path_text).map_err(|_| {
                Error::new(ErrorKind::InvalidInput, "Vita shard path contains NUL")
            })?;
            let fd = unsafe { sceIoOpen(c_path.as_ptr(), SCE_O_RDONLY, 0) };
            if fd < 0 {
                return Err(vita_error("sceIoOpen", fd as i64));
            }
            Ok(Self { fd })
        }

        pub(super) fn len(&mut self) -> io::Result<u64> {
            let end = unsafe { sceIoLseek(self.fd, 0, SCE_SEEK_END) };
            if end < 0 {
                return Err(vita_error("sceIoLseek(SEEK_END)", end));
            }
            u64::try_from(end)
                .map_err(|_| Error::new(ErrorKind::InvalidData, "negative shard length"))
        }

        /// Seek to the blob offset and issue one sized Sce I/O read.
        pub(super) fn read_at(&mut self, offset: u64, output: &mut [u8]) -> io::Result<()> {
            if output.is_empty() {
                return Ok(());
            }
            let offset_i64 = i64::try_from(offset)
                .map_err(|_| Error::new(ErrorKind::InvalidInput, "shard offset exceeds i64"))?;
            let position = unsafe { sceIoLseek(self.fd, offset_i64, SCE_SEEK_SET) };
            if position < 0 {
                return Err(vita_error("sceIoLseek(SEEK_SET)", position));
            }
            if position != offset_i64 {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "shard seek returned an unexpected position",
                ));
            }
            if output.len() > i32::MAX as usize {
                return Err(Error::new(ErrorKind::InvalidInput, "asset exceeds one-read limit"));
            }
            let requested = u32::try_from(output.len())
                .map_err(|_| Error::new(ErrorKind::InvalidInput, "asset exceeds SceSize"))?;
            let read = unsafe {
                sceIoRead(
                    self.fd,
                    output.as_mut_ptr() as *mut c_void,
                    requested,
                )
            };
            if read < 0 {
                return Err(vita_error("sceIoRead", read as i64));
            }
            if read as usize != output.len() {
                return Err(Error::new(
                    ErrorKind::UnexpectedEof,
                    format!("short Vita shard read: got {read} of {} bytes", output.len()),
                ));
            }
            Ok(())
        }
    }

    impl Drop for ShardFile {
        fn drop(&mut self) {
            let _ = unsafe { sceIoClose(self.fd) };
        }
    }
}

#[cfg(not(target_os = "vita"))]
mod shard_io {
    use std::fs::File;
    use std::io::{self, Read, Seek, SeekFrom};
    use std::path::Path;

    pub(super) struct ShardFile {
        file: File,
    }

    impl ShardFile {
        pub(super) fn open(path: &Path) -> io::Result<Self> {
            Ok(Self { file: File::open(path)? })
        }

        pub(super) fn len(&mut self) -> io::Result<u64> {
            Ok(self.file.metadata()?.len())
        }

        pub(super) fn read_at(&mut self, offset: u64, output: &mut [u8]) -> io::Result<()> {
            self.file.seek(SeekFrom::Start(offset))?;
            self.file.read_exact(output)
        }
    }
}

use shard_io::ShardFile;

/// Snapshot of the cache's counters and currently cached payload bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AssetCacheStats {
    pub hits: u64,
    pub misses: u64,
    /// Bytes owned by cache entries; outstanding `Arc`s held by callers are
    /// not included after an entry has been evicted.
    pub bytes_resident: usize,
}

struct CachedBlob {
    bytes: Arc<[u8]>,
    last_used: u64,
}

/// Runtime access to mesh and texture blobs in an ASIX v1 shared asset store.
pub struct AssetCache {
    entries: Vec<AssetRef>,
    shards: Vec<ShardFile>,
    budget_bytes: usize,
    cached: HashMap<AssetId, CachedBlob>,
    clock: u64,
    stats: AssetCacheStats,
}

impl AssetCache {
    /// Open `<dir>/assets.idx` and all referenced `assets_NNN.bin` shards.
    /// The index is read and validated once; shard files remain open until the
    /// cache is dropped.
    pub fn open(dir: &str, budget_bytes: usize) -> io::Result<Self> {
        let root = Path::new(dir);
        let index_path = root.join("assets.idx");
        let index_bytes = crate::read_file(&index_path)?;
        let store = AssetStore::parse(&index_bytes).map_err(|error| {
            io::Error::new(ErrorKind::InvalidData, format!("invalid ASIX index: {error}"))
        })?;

        let asset_count = store.asset_count();
        let shard_count = store.shard_count();
        let mut entries = Vec::new();
        entries.try_reserve_exact(asset_count).map_err(|error| {
            io::Error::new(ErrorKind::Other, format!("allocate ASIX entries: {error}"))
        })?;

        // AssetStore exposes binary-search lookup rather than an iterator. The
        // validated index rows are sorted, so resolve each ID through that
        // reader once while constructing our owned metadata table.
        for row in 0..asset_count {
            let at = ASSET_INDEX_HEADER_SIZE
                .checked_add(row.checked_mul(ASSET_INDEX_ENTRY_SIZE).ok_or_else(|| {
                    io::Error::new(ErrorKind::InvalidData, "ASIX row offset overflow")
                })?)
                .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "ASIX row offset overflow"))?;
            let id_bytes = index_bytes.get(at..at + 4).ok_or_else(|| {
                io::Error::new(ErrorKind::InvalidData, "ASIX asset ID is truncated")
            })?;
            let id = AssetId(u32::from_le_bytes([
                id_bytes[0], id_bytes[1], id_bytes[2], id_bytes[3],
            ]));
            let reference = store.get(id).ok_or_else(|| {
                io::Error::new(ErrorKind::InvalidData, "ASIX reader could not resolve an index row")
            })?;
            entries.push(reference);
        }

        // Validate the actual shard lengths as well as the index's format-level
        // 512 MiB range limits. This catches a truncated/missing shard at open.
        let mut required_lengths = vec![0u64; shard_count];
        for entry in &entries {
            let shard_end = u64::from(entry.offset) + u64::from(entry.length);
            let required = required_lengths.get_mut(entry.shard as usize).ok_or_else(|| {
                io::Error::new(ErrorKind::InvalidData, "ASIX references an absent shard")
            })?;
            *required = (*required).max(shard_end);
        }

        let mut shards = Vec::new();
        shards.try_reserve_exact(shard_count).map_err(|error| {
            io::Error::new(ErrorKind::Other, format!("allocate shard handles: {error}"))
        })?;
        for (index, required_length) in required_lengths.iter().copied().enumerate() {
            let shard_index = u32::try_from(index)
                .map_err(|_| io::Error::new(ErrorKind::InvalidData, "too many ASIX shards"))?;
            let path = root.join(shard_filename(shard_index));
            let mut shard = ShardFile::open(&path)?;
            let actual_length = shard.len()?;
            if actual_length < required_length {
                return Err(io::Error::new(
                    ErrorKind::UnexpectedEof,
                    format!(
                        "{} is truncated: needs {required_length} bytes, has {actual_length}",
                        path.display()
                    ),
                ));
            }
            shards.push(shard);
        }

        Ok(Self {
            entries,
            shards,
            budget_bytes,
            cached: HashMap::new(),
            clock: 0,
            stats: AssetCacheStats::default(),
        })
    }

    /// Return the complete VPAK mesh blob, or `None` when the ID is absent or
    /// identifies a texture rather than a mesh.
    pub fn mesh(&mut self, id: AssetId) -> io::Result<Option<Arc<[u8]>>> {
        self.read_blob(id, AssetKind::Mesh)
    }

    /// Return the complete texture blob (32-byte texture header + payload), or
    /// `None` when the ID is absent or identifies a mesh rather than a texture.
    pub fn texture(&mut self, id: AssetId) -> io::Result<Option<Arc<[u8]>>> {
        self.read_blob(id, AssetKind::Texture)
    }

    /// Copy of hit/miss counters and cache-owned resident bytes.
    pub fn stats(&self) -> AssetCacheStats {
        self.stats
    }

    fn read_blob(&mut self, id: AssetId, expected_kind: AssetKind) -> io::Result<Option<Arc<[u8]>>> {
        let reference = match self.entries.binary_search_by_key(&id, |entry| entry.id) {
            Ok(index) => self.entries[index],
            Err(_) => {
                self.stats.misses = self.stats.misses.saturating_add(1);
                return Ok(None);
            }
        };
        if reference.kind != expected_kind {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!(
                    "AssetId {:#010x} has kind {:?}, requested {:?}",
                    id.0, reference.kind, expected_kind
                ),
            ));
        }

        self.clock = self.clock.saturating_add(1);
        let stamp = self.clock;
        if let Some(cached) = self.cached.get_mut(&id) {
            cached.last_used = stamp;
            self.stats.hits = self.stats.hits.saturating_add(1);
            return Ok(Some(Arc::clone(&cached.bytes)));
        }

        self.stats.misses = self.stats.misses.saturating_add(1);
        let length = reference.length as usize;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length).map_err(|error| {
            io::Error::new(ErrorKind::Other, format!("allocate asset blob: {error}"))
        })?;
        bytes.resize(length, 0);
        let shard = self.shards.get_mut(reference.shard as usize).ok_or_else(|| {
            io::Error::new(ErrorKind::InvalidData, "ASIX asset references an unopened shard")
        })?;
        shard.read_at(u64::from(reference.offset), &mut bytes)?;

        let bytes: Arc<[u8]> = Arc::from(bytes);
        self.cache_blob(id, Arc::clone(&bytes), stamp);
        Ok(Some(bytes))
    }

    fn cache_blob(&mut self, id: AssetId, bytes: Arc<[u8]>, stamp: u64) {
        let size = bytes.len();
        if size > self.budget_bytes {
            return;
        }

        while self.stats.bytes_resident > self.budget_bytes - size {
            let oldest = self
                .cached
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(oldest_id, _)| *oldest_id);
            let Some(oldest_id) = oldest else { break };
            if let Some(removed) = self.cached.remove(&oldest_id) {
                self.stats.bytes_resident = self.stats.bytes_resident.saturating_sub(removed.bytes.len());
            }
        }

        self.stats.bytes_resident += size;
        self.cached.insert(id, CachedBlob { bytes, last_used: stamp });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use vpak::store::{source_hash64, AssetStoreWriter, MeshInput, TextureInput, MESH_VERTEX_STRIDE};
    use vpak::{ChunkEntry, MaterialEntry, CLASS_NONE, CHUNK_XL_NEAR, FAR_NONE};

    static NEXT_DIR: AtomicUsize = AtomicUsize::new(0);

    struct TestDirectory(PathBuf);

    impl TestDirectory {
        fn new() -> Self {
            let serial = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "cells_asset_cache_{}_{}",
                std::process::id(),
                serial
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn build_store(directory: &Path) -> (AssetId, AssetId) {
        let mut writer = AssetStoreWriter::new();
        let texture_data = [1u8, 2, 3, 4, 5, 6];
        let texture_id = writer
            .add_texture(
                "Textures\\Test\\Asset.DDS",
                source_hash64(b"source-dds"),
                TextureInput::new(*b"DXT1", 4, 4, 1, 0x1122_3344, &texture_data),
            )
            .unwrap();

        let materials = [MaterialEntry {
            diffuse_tex: texture_id.0,
            glow_tex: u32::MAX,
            flags: 1,
            alpha_ref: 128,
        }];
        let chunks = [ChunkEntry {
            material: 0,
            first_index: 0,
            index_count: 3,
            first_vertex: 0,
            vertex_count: 3,
            aabb_min: [0.0, 0.0, 0.0],
            aabb_max: [1.0, 1.0, 1.0],
            quant_origin: [0.0, 0.0, 0.0],
            quant_scale: 1.0,
            lod1_first_index: 0,
            lod1_index_count: 3,
            size_class: CLASS_NONE,
            flags: CHUNK_XL_NEAR,
            far_group: FAR_NONE,
            group_center: [0.5, 0.5, 0.5],
        }];
        let vertices = vec![0u8; 3 * MESH_VERTEX_STRIDE];
        let indices: Vec<u8> = [0u16, 1, 2]
            .iter()
            .flat_map(|index| index.to_le_bytes())
            .collect();
        let mesh_id = writer
            .add_mesh(
                "Meshes\\Actors\\Test.NIF",
                source_hash64(b"source-nif"),
                MeshInput::new(&materials, &chunks, &vertices, &indices),
            )
            .unwrap();

        writer.build().unwrap().write_to_dir(directory).unwrap();
        (mesh_id, texture_id)
    }

    #[test]
    fn reads_mesh_and_texture_and_evicts_least_recently_used_blob() {
        let directory = TestDirectory::new();
        let (mesh_id, texture_id) = build_store(directory.path());
        let path = directory.path().to_str().unwrap();
        // The mesh blob is 230 bytes for this fixture; the texture blob is 38.
        // A 230-byte budget forces the mesh out when the texture is read.
        let mut cache = AssetCache::open(path, 230).unwrap();

        let mesh = cache.mesh(mesh_id).unwrap().unwrap();
        assert_eq!(&mesh[..4], b"VPAK");
        assert_eq!(cache.stats().bytes_resident, mesh.len());

        let texture = cache.texture(texture_id).unwrap().unwrap();
        assert_eq!(&texture[..4], b"DXT1");
        assert_eq!(cache.stats().bytes_resident, texture.len());

        let texture_again = cache.texture(texture_id).unwrap().unwrap();
        assert!(Arc::ptr_eq(&texture, &texture_again));
        assert_eq!(cache.stats().hits, 1);

        let mesh_again = cache.mesh(mesh_id).unwrap().unwrap();
        assert_eq!(&mesh_again[..4], b"VPAK");
        assert_eq!(cache.stats().misses, 3);
        assert_eq!(cache.stats().bytes_resident, mesh_again.len());
        // Eviction drops only the cache's reference; caller-owned Arcs survive.
        assert_eq!(&mesh[..4], b"VPAK");
        assert_eq!(&texture[..4], b"DXT1");
    }

    #[test]
    fn absent_ids_return_none_and_wrong_kinds_are_errors() {
        let directory = TestDirectory::new();
        let (mesh_id, texture_id) = build_store(directory.path());
        let mut cache = AssetCache::open(directory.path().to_str().unwrap(), 1024).unwrap();

        assert!(cache.mesh(AssetId(0x1234_5678)).unwrap().is_none());
        assert_eq!(cache.texture(mesh_id).unwrap_err().kind(), ErrorKind::InvalidData);
        assert_eq!(cache.mesh(texture_id).unwrap_err().kind(), ErrorKind::InvalidData);
        assert_eq!(cache.stats().misses, 1);
        assert_eq!(cache.stats().hits, 0);
        assert_eq!(cache.stats().bytes_resident, 0);
    }
}
