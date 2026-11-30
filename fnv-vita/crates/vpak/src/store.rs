//! Shared VPAK asset store (ASIX v1).
//!
//! Asset IDs are FNV-1a 32-bit hashes of the normalized, effective source key:
//! ASCII-lowercase path with '\\' separators. Callers must pass the swap-list
//! replacement path when a swap applies. A hash collision between different
//! normalized keys is an error; never probe for an order-dependent replacement
//! ID. On collision, use `collision_fallback_key` with the stable source hash
//! and apply that key consistently to every mesh/material/cell reference.
//! The reserved value `u32::MAX` is remapped to zero.
//!
//! Mesh blobs use the ordinary VPAK v2 64-byte header and section ordering,
//! with zero local textures/lights, followed by the same 16-byte MaterialEntry
//! records, 96-byte VPAK-v2 ChunkEntry records, 16-byte packed vertices, and u16
//! indices. Material texture fields contain global AssetIds (or u32::MAX for
//! none). Texture blobs begin with the existing 32-byte VPAK TextureEntry
//! layout and payload; `data_off` is relative to that blob.
//!
//! ASIX stores sorted (AssetId, shard, offset, length, kind, source_hash) rows.
//! Blobs begin at 16-byte-aligned offsets in shard files. The reader borrows the
//! index and caller-supplied shard slices; it performs no file I/O and no blob
//! copies. All formats are little-endian and use only the Rust standard library.
use crate::{ChunkEntry, MaterialEntry};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::Path;

pub const ASSET_STORE_VERSION: u32 = 1;
pub const ASSET_INDEX_MAGIC: [u8; 4] = *b"ASIX";
pub const MAX_SHARD_BYTES: u32 = 512 * 1024 * 1024;
pub const ASSET_INDEX_HEADER_SIZE: usize = 32;
pub const ASSET_INDEX_ENTRY_SIZE: usize = 32;
pub const MESH_BLOB_HEADER_SIZE: usize = 64;
pub const MESH_MATERIAL_STRIDE: usize = 16;
pub const MESH_CHUNK_STRIDE: usize = 96;
pub const MESH_VERTEX_STRIDE: usize = 16;
pub const TEXTURE_ENTRY_SIZE: usize = 32;

const KIND_MESH: u8 = 1;
const KIND_TEXTURE: u8 = 2;

/// Stable 32-bit identity for a converted source asset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AssetId(pub u32);

impl AssetId {
    /// Derive an ID from a normalized source key.
    pub fn from_key(key: &str) -> Result<Self, AssetError> {
        let normalized = normalize_asset_key(key)?;
        Ok(asset_id_for_normalized_key(&normalized))
    }
}

/// Asset category recorded in the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AssetKind {
    Mesh = KIND_MESH,
    Texture = KIND_TEXTURE,
}

impl AssetKind {
    fn from_byte(value: u8) -> Option<Self> {
        match value {
            KIND_MESH => Some(Self::Mesh),
            KIND_TEXTURE => Some(Self::Texture),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub enum AssetError {
    Magic,
    Version(u32),
    Bounds(&'static str),
    Alignment(&'static str),
    Index(&'static str),
    InvalidKey,
    IdCollision {
        id: AssetId,
        first_key: String,
        second_key: String,
    },
    DuplicateKeyConflict(String),
    WrongKind {
        id: AssetId,
        expected: AssetKind,
        actual: AssetKind,
    },
    NotFound(AssetId),
    BlobTooLarge,
    InvalidMesh(&'static str),
    InvalidTexture(&'static str),
    Io(String),
}

impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Magic => write!(f, "bad asset-index magic"),
            Self::Version(v) => write!(f, "unsupported asset-store version {v}"),
            Self::Bounds(s) => write!(f, "asset bounds: {s}"),
            Self::Alignment(s) => write!(f, "asset alignment: {s}"),
            Self::Index(s) => write!(f, "asset index: {s}"),
            Self::InvalidKey => write!(f, "invalid or empty asset key"),
            Self::IdCollision { id, first_key, second_key } => write!(
                f,
                "AssetId {:#010x} collision between '{}' and '{}'",
                id.0, first_key, second_key
            ),
            Self::DuplicateKeyConflict(key) => {
                write!(f, "asset key '{}' was added with conflicting data", key)
            }
            Self::WrongKind { id, expected, actual } => write!(
                f,
                "asset {:#010x} has kind {:?}, expected {:?}",
                id.0, actual, expected
            ),
            Self::NotFound(id) => write!(f, "asset {:#010x} not found", id.0),
            Self::BlobTooLarge => write!(f, "asset blob exceeds the 512 MiB shard limit"),
            Self::InvalidMesh(s) => write!(f, "invalid mesh blob: {s}"),
            Self::InvalidTexture(s) => write!(f, "invalid texture blob: {s}"),
            Self::Io(s) => write!(f, "asset-store I/O: {s}"),
        }
    }
}

impl std::error::Error for AssetError {}

impl From<std::io::Error> for AssetError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value.to_string())
    }
}

/// Normalize a path-like source key for deterministic ID generation.
///
/// This intentionally does not resolve `.`/`..`, strip prefixes, or apply a
/// swap list. The caller supplies the effective source path after swap
/// resolution; this function only standardizes separators and ASCII case.
pub fn normalize_asset_key(key: &str) -> Result<String, AssetError> {
    if key.is_empty() || key.as_bytes().contains(&0) {
        return Err(AssetError::InvalidKey);
    }
    let normalized = key.replace('/', "\\").to_ascii_lowercase();
    if normalized.trim().is_empty() {
        return Err(AssetError::InvalidKey);
    }
    Ok(normalized)
}

/// Deterministic collision escape key. Use only after the writer reports an
/// AssetId collision. The caller must use this returned key consistently for
/// all references to that source asset; if this also collides, append another
/// stable source identity (for example the owning plugin FormID) and retry.
pub fn collision_fallback_key(key: &str, stable_source_hash: u64) -> Result<String, AssetError> {
    let normalized = normalize_asset_key(key)?;
    Ok(format!("{normalized}#src-{stable_source_hash:016x}"))
}

fn asset_id_for_normalized_key(key: &str) -> AssetId {
    let mut hash = 0x811c_9dc5u32;
    for &byte in key.as_bytes() {
        hash ^= byte as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    // u32::MAX is reserved by MaterialEntry as "no texture".
    if hash == u32::MAX {
        hash = 0;
    }
    AssetId(hash)
}

/// FNV-1a 64-bit hash suitable for the source hash stored in the index.
/// Prefer hashing the original source bytes (NIF/DDS), not the converted blob.
pub fn source_hash64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Borrowed VPAK-compatible mesh sections. Material texture fields are global
/// AssetIds, not per-pack texture indices.
#[derive(Debug, Clone, Copy)]
pub struct MeshInput<'a> {
    pub materials: &'a [MaterialEntry],
    pub chunks: &'a [ChunkEntry],
    /// Packed 16-byte vertex records, in the existing VPAK vertex encoding.
    pub vertices: &'a [u8],
    /// Little-endian u16 indices, with the same per-chunk local-index convention as VPAK.
    pub indices: &'a [u8],
}

impl<'a> MeshInput<'a> {
    pub const fn new(
        materials: &'a [MaterialEntry],
        chunks: &'a [ChunkEntry],
        vertices: &'a [u8],
        indices: &'a [u8],
    ) -> Self {
        Self { materials, chunks, vertices, indices }
    }
}

/// Borrowed texture payload with the existing VPAK texture metadata.
#[derive(Debug, Clone, Copy)]
pub struct TextureInput<'a> {
    pub fourcc: [u8; 4],
    pub width: u16,
    pub height: u16,
    pub mips: u16,
    pub name_hash: u64,
    pub payload: &'a [u8],
}

impl<'a> TextureInput<'a> {
    pub const fn new(
        fourcc: [u8; 4],
        width: u16,
        height: u16,
        mips: u16,
        name_hash: u64,
        payload: &'a [u8],
    ) -> Self {
        Self { fourcc, width, height, mips, name_hash, payload }
    }
}

struct PendingAsset {
    key: String,
    kind: AssetKind,
    source_hash: u64,
    blob: Vec<u8>,
}

/// PC-side builder. A normalized key is inserted once; repeating it with the
/// same type, source hash, and bytes returns the original ID. A conflicting
/// redefinition is rejected so one bake cannot depend on insertion order.
pub struct AssetStoreWriter {
    by_id: BTreeMap<AssetId, PendingAsset>,
    by_key: BTreeMap<String, AssetId>,
}

impl AssetStoreWriter {
    pub fn new() -> Self {
        Self { by_id: BTreeMap::new(), by_key: BTreeMap::new() }
    }

    /// Add a converted mesh. `key` must be the effective source NIF path after
    /// swap-list replacement, when a replacement applies.
    pub fn add_mesh(
        &mut self,
        key: &str,
        source_hash: u64,
        mesh: MeshInput<'_>,
    ) -> Result<AssetId, AssetError> {
        let key = normalize_asset_key(key)?;
        let id = asset_id_for_normalized_key(&key);
        let blob = encode_mesh_blob(mesh)?;
        self.insert_pending(id, key, AssetKind::Mesh, source_hash, blob)
    }

    /// Add a converted DDS/texture payload. `key` must be the effective source
    /// texture path after swap-list replacement, when a replacement applies.
    pub fn add_texture(
        &mut self,
        key: &str,
        source_hash: u64,
        texture: TextureInput<'_>,
    ) -> Result<AssetId, AssetError> {
        let key = normalize_asset_key(key)?;
        let id = asset_id_for_normalized_key(&key);
        let blob = encode_texture_blob(texture)?;
        self.insert_pending(id, key, AssetKind::Texture, source_hash, blob)
    }

    pub fn asset_count(&self) -> usize {
        self.by_id.len()
    }

    fn insert_pending(
        &mut self,
        id: AssetId,
        key: String,
        kind: AssetKind,
        source_hash: u64,
        blob: Vec<u8>,
    ) -> Result<AssetId, AssetError> {
        if id.0 == u32::MAX {
            return Err(AssetError::InvalidKey);
        }

        if let Some(existing_id) = self.by_key.get(&key).copied() {
            let existing = self.by_id.get(&existing_id).ok_or(AssetError::Index("writer key map"))?;
            if existing_id == id
                && existing.kind == kind
                && existing.source_hash == source_hash
                && existing.blob == blob
            {
                return Ok(existing_id);
            }
            return Err(AssetError::DuplicateKeyConflict(key));
        }

        if let Some(existing) = self.by_id.get(&id) {
            if existing.key != key {
                return Err(AssetError::IdCollision {
                    id,
                    first_key: existing.key.clone(),
                    second_key: key,
                });
            }
            return Err(AssetError::DuplicateKeyConflict(key));
        }

        self.by_key.insert(key.clone(), id);
        self.by_id.insert(id, PendingAsset { key, kind, source_hash, blob });
        Ok(id)
    }

    /// Build the complete index and shard byte arrays in memory. Assets are
    /// ordered by AssetId, making shard assignment deterministic across runs.
    pub fn build(self) -> Result<AssetStoreFiles, AssetError> {
        let mut shards: Vec<Vec<u8>> = Vec::new();
        let mut current = Vec::new();
        let mut entries = Vec::with_capacity(self.by_id.len());

        for (id, asset) in self.by_id {
            if asset.blob.is_empty() || asset.blob.len() > MAX_SHARD_BYTES as usize {
                return Err(AssetError::BlobTooLarge);
            }
            let aligned = align16(current.len()).ok_or(AssetError::Bounds("shard alignment overflow"))?;
            let end = aligned.checked_add(asset.blob.len()).ok_or(AssetError::Bounds("shard length overflow"))?;
            if end > MAX_SHARD_BYTES as usize && !current.is_empty() {
                shards.push(current);
                current = Vec::new();
            }

            let offset = align16(current.len()).ok_or(AssetError::Bounds("shard alignment overflow"))?;
            let end = offset.checked_add(asset.blob.len()).ok_or(AssetError::Bounds("shard length overflow"))?;
            if end > MAX_SHARD_BYTES as usize {
                return Err(AssetError::BlobTooLarge);
            }
            current.resize(offset, 0);
            current.extend_from_slice(&asset.blob);
            let shard = u32::try_from(shards.len()).map_err(|_| AssetError::Bounds("too many shards"))?;
            entries.push(AssetIndexEntry {
                id,
                shard,
                offset: u32::try_from(offset).map_err(|_| AssetError::Bounds("asset offset"))?,
                length: u32::try_from(asset.blob.len()).map_err(|_| AssetError::BlobTooLarge)?,
                kind: asset.kind,
                source_hash: asset.source_hash,
            });
        }

        if !current.is_empty() {
            shards.push(current);
        }
        if shards.len() > u32::MAX as usize {
            return Err(AssetError::Bounds("too many shards"));
        }
        let index = encode_asset_index(&entries, shards.len() as u32)?;
        Ok(AssetStoreFiles { index, shards })
    }

    /// Write `assets.idx` and `assets_000.bin`, `assets_001.bin`, ... into a
    /// directory. Stale higher-numbered shard files are left untouched but are
    /// not referenced by the newly written index.
    pub fn write_to_dir(self, directory: impl AsRef<Path>) -> Result<(), AssetError> {
        let files = self.build()?;
        let directory = directory.as_ref();
        fs::create_dir_all(directory)?;
        for (index, bytes) in files.shards.iter().enumerate() {
            let path = directory.join(shard_filename(index as u32));
            let mut file = fs::File::create(path)?;
            file.write_all(bytes)?;
        }
        let mut index_file = fs::File::create(directory.join("assets.idx"))?;
        index_file.write_all(&files.index)?;
        Ok(())
    }
}

impl Default for AssetStoreWriter {
    fn default() -> Self {
        Self::new()
    }
}

/// Output of `AssetStoreWriter::build`; shard zero corresponds to
/// `assets_000.bin`.
#[derive(Debug, Clone)]
pub struct AssetStoreFiles {
    pub index: Vec<u8>,
    pub shards: Vec<Vec<u8>>,
}

impl AssetStoreFiles {
    pub fn write_to_dir(&self, directory: impl AsRef<Path>) -> Result<(), AssetError> {
        let directory = directory.as_ref();
        fs::create_dir_all(directory)?;
        for (index, bytes) in self.shards.iter().enumerate() {
            let path = directory.join(shard_filename(index as u32));
            let mut file = fs::File::create(path)?;
            file.write_all(bytes)?;
        }
        let mut file = fs::File::create(directory.join("assets.idx"))?;
        file.write_all(&self.index)?;
        Ok(())
    }
}

pub fn shard_filename(index: u32) -> String {
    format!("assets_{index:03}.bin")
}

#[derive(Debug, Clone, Copy)]
struct AssetIndexEntry {
    id: AssetId,
    shard: u32,
    offset: u32,
    length: u32,
    kind: AssetKind,
    source_hash: u64,
}

fn encode_asset_index(entries: &[AssetIndexEntry], shard_count: u32) -> Result<Vec<u8>, AssetError> {
    let entries_len = entries.len().checked_mul(ASSET_INDEX_ENTRY_SIZE)
        .ok_or(AssetError::Bounds("index entry count overflow"))?;
    let total_len = ASSET_INDEX_HEADER_SIZE.checked_add(entries_len)
        .ok_or(AssetError::Bounds("index length overflow"))?;
    let total_u32 = u32::try_from(total_len).map_err(|_| AssetError::Bounds("index too large"))?;
    let count = u32::try_from(entries.len()).map_err(|_| AssetError::Bounds("too many assets"))?;

    let mut out = vec![0u8; ASSET_INDEX_HEADER_SIZE];
    out[0..4].copy_from_slice(&ASSET_INDEX_MAGIC);
    put_u32(&mut out, 4, ASSET_STORE_VERSION);
    put_u32(&mut out, 8, count);
    put_u32(&mut out, 12, shard_count);
    put_u32(&mut out, 16, ASSET_INDEX_ENTRY_SIZE as u32);
    put_u32(&mut out, 20, ASSET_INDEX_HEADER_SIZE as u32);
    put_u32(&mut out, 24, total_u32);
    put_u32(&mut out, 28, MAX_SHARD_BYTES);

    let mut previous = None;
    for entry in entries {
        if previous.map_or(false, |id: AssetId| id >= entry.id) {
            return Err(AssetError::Index("writer entries are not strictly sorted"));
        }
        previous = Some(entry.id);
        let at = out.len();
        out.resize(at + ASSET_INDEX_ENTRY_SIZE, 0);
        put_u32(&mut out, at, entry.id.0);
        put_u32(&mut out, at + 4, entry.shard);
        put_u32(&mut out, at + 8, entry.offset);
        put_u32(&mut out, at + 12, entry.length);
        out[at + 16] = entry.kind as u8;
        put_u64(&mut out, at + 20, entry.source_hash);
    }
    Ok(out)
}

/// Zero-copy view over `assets.idx`. Shard contents are supplied by the caller
/// to `mesh()`/`texture()`; no paths or file handles are stored here.
pub struct AssetStore<'a> {
    index: &'a [u8],
    count: usize,
    shard_count: usize,
}

impl<'a> AssetStore<'a> {
    pub fn parse(index: &'a [u8]) -> Result<Self, AssetError> {
        if index.len() < ASSET_INDEX_HEADER_SIZE {
            return Err(AssetError::Bounds("truncated index header"));
        }
        if index.get(0..4) != Some(&ASSET_INDEX_MAGIC[..]) {
            return Err(AssetError::Magic);
        }
        let version = read_u32(index, 4).ok_or(AssetError::Bounds("index version"))?;
        if version != ASSET_STORE_VERSION {
            return Err(AssetError::Version(version));
        }
        let count = read_u32(index, 8).ok_or(AssetError::Bounds("index count"))? as usize;
        let shard_count = read_u32(index, 12).ok_or(AssetError::Bounds("shard count"))? as usize;
        let stride = read_u32(index, 16).ok_or(AssetError::Bounds("entry stride"))? as usize;
        let entries_off = read_u32(index, 20).ok_or(AssetError::Bounds("entries offset"))? as usize;
        let total_len = read_u32(index, 24).ok_or(AssetError::Bounds("index total length"))? as usize;
        let shard_limit = read_u32(index, 28).ok_or(AssetError::Bounds("shard limit"))?;
        if stride != ASSET_INDEX_ENTRY_SIZE || entries_off != ASSET_INDEX_HEADER_SIZE {
            return Err(AssetError::Index("unsupported index table layout"));
        }
        if shard_limit != MAX_SHARD_BYTES {
            return Err(AssetError::Index("unexpected shard-size limit"));
        }
        if total_len != index.len() {
            return Err(AssetError::Bounds("index total length mismatch"));
        }
        if (count == 0) != (shard_count == 0) || shard_count > count {
            return Err(AssetError::Index("inconsistent asset/shard counts"));
        }
        let expected_len = count.checked_mul(ASSET_INDEX_ENTRY_SIZE)
            .and_then(|n| ASSET_INDEX_HEADER_SIZE.checked_add(n))
            .ok_or(AssetError::Bounds("index entry table overflow"))?;
        if expected_len != index.len() {
            return Err(AssetError::Bounds("index entry table length mismatch"));
        }

        let mut previous_id = None;
        for i in 0..count {
            let at = ASSET_INDEX_HEADER_SIZE + i * ASSET_INDEX_ENTRY_SIZE;
            let id = read_u32(index, at).ok_or(AssetError::Bounds("index asset id"))?;
            let shard = read_u32(index, at + 4).ok_or(AssetError::Bounds("index shard"))?;
            let offset = read_u32(index, at + 8).ok_or(AssetError::Bounds("index offset"))?;
            let length = read_u32(index, at + 12).ok_or(AssetError::Bounds("index length"))?;
            let kind = *index.get(at + 16).ok_or(AssetError::Bounds("index kind"))?;
            if id == u32::MAX || previous_id.map_or(false, |previous| id <= previous) {
                return Err(AssetError::Index("AssetIds are not strictly sorted"));
            }
            if shard as usize >= shard_count || length == 0 {
                return Err(AssetError::Index("invalid shard or zero-length asset"));
            }
            if offset & 15 != 0 {
                return Err(AssetError::Alignment("asset blob offset is not 16-byte aligned"));
            }
            let end = offset.checked_add(length).ok_or(AssetError::Bounds("asset range overflow"))?;
            if end > MAX_SHARD_BYTES {
                return Err(AssetError::Bounds("asset range exceeds shard limit"));
            }
            if AssetKind::from_byte(kind).is_none() {
                return Err(AssetError::Index("unknown asset kind"));
            }
            if index.get(at + 17..at + 20) != Some(&[0, 0, 0][..])
                || index.get(at + 28..at + 32) != Some(&[0, 0, 0, 0][..])
            {
                return Err(AssetError::Index("nonzero reserved index bytes"));
            }
            previous_id = Some(id);
        }

        Ok(Self { index, count, shard_count })
    }

    pub const fn asset_count(&self) -> usize {
        self.count
    }

    pub const fn shard_count(&self) -> usize {
        self.shard_count
    }

    /// Binary-search the sorted index. Returned data is metadata only; the
    /// corresponding shard must be supplied to `mesh()` or `texture()`.
    pub fn get(&self, id: AssetId) -> Option<AssetRef> {
        let mut low = 0usize;
        let mut high = self.count;
        while low < high {
            let mid = low + (high - low) / 2;
            let at = ASSET_INDEX_HEADER_SIZE + mid * ASSET_INDEX_ENTRY_SIZE;
            let found = read_u32(self.index, at)?;
            if found < id.0 {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        if low >= self.count {
            return None;
        }
        let at = ASSET_INDEX_HEADER_SIZE + low * ASSET_INDEX_ENTRY_SIZE;
        if read_u32(self.index, at)? != id.0 {
            return None;
        }
        Some(AssetRef {
            id,
            shard: read_u32(self.index, at + 4)?,
            offset: read_u32(self.index, at + 8)?,
            length: read_u32(self.index, at + 12)?,
            kind: AssetKind::from_byte(*self.index.get(at + 16)?)?,
            source_hash: read_u64(self.index, at + 20)?,
        })
    }

    /// Resolve a mesh using the caller-loaded shard list. `shards[n]` is the
    /// byte slice for `assets_NNN.bin`; the returned sections borrow from it.
    pub fn mesh<'b>(
        &self,
        id: AssetId,
        shards: &'b [&'b [u8]],
    ) -> Result<MeshView<'b>, AssetError> {
        let entry = self.get(id).ok_or(AssetError::NotFound(id))?;
        if entry.kind != AssetKind::Mesh {
            return Err(AssetError::WrongKind { id, expected: AssetKind::Mesh, actual: entry.kind });
        }
        let blob = asset_blob(entry, shards)?;
        MeshView::parse(blob)
    }

    /// Resolve a texture using the caller-loaded shard list. The payload is a
    /// borrowed slice into the selected shard.
    pub fn texture<'b>(
        &self,
        id: AssetId,
        shards: &'b [&'b [u8]],
    ) -> Result<TextureView<'b>, AssetError> {
        let entry = self.get(id).ok_or(AssetError::NotFound(id))?;
        if entry.kind != AssetKind::Texture {
            return Err(AssetError::WrongKind { id, expected: AssetKind::Texture, actual: entry.kind });
        }
        let blob = asset_blob(entry, shards)?;
        TextureView::parse(blob)
    }
}

/// One sorted index row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssetRef {
    pub id: AssetId,
    pub shard: u32,
    pub offset: u32,
    pub length: u32,
    pub kind: AssetKind,
    pub source_hash: u64,
}

fn asset_blob<'a>(entry: AssetRef, shards: &'a [&'a [u8]]) -> Result<&'a [u8], AssetError> {
    let shard: &'a [u8] = *shards.get(entry.shard as usize)
        .ok_or(AssetError::Bounds("caller did not provide referenced shard"))?;
    let start = entry.offset as usize;
    let end = start.checked_add(entry.length as usize).ok_or(AssetError::Bounds("asset range overflow"))?;
    shard.get(start..end).ok_or(AssetError::Bounds("asset range exceeds provided shard bytes"))
}

/// Zero-copy parsed mesh blob. `materials`, `chunks`, `vertices`, and
/// `indices` are byte slices directly into the caller's shard buffer.
#[derive(Debug, Clone, Copy)]
pub struct MeshView<'a> {
    pub material_count: usize,
    pub chunk_count: usize,
    pub materials: &'a [u8],
    pub chunks: &'a [u8],
    pub vertices: &'a [u8],
    pub indices: &'a [u8],
}

impl<'a> MeshView<'a> {
    pub fn parse(blob: &'a [u8]) -> Result<Self, AssetError> {
        // Mesh blobs deliberately use the ordinary VPAK v2 64-byte header
        // and section ordering, with zero local textures and zero lights.
        if blob.len() < MESH_BLOB_HEADER_SIZE {
            return Err(AssetError::Bounds("mesh header"));
        }
        if blob.get(0..4) != Some(&b"VPAK"[..]) {
            return Err(AssetError::Magic);
        }
        let version = read_u32(blob, 4).ok_or(AssetError::Bounds("mesh version"))?;
        if version != 2 {
            return Err(AssetError::Version(version));
        }
        let flags = read_u32(blob, 8).ok_or(AssetError::Bounds("mesh flags"))?;
        let texture_count = read_u32(blob, 12).ok_or(AssetError::Bounds("mesh texture count"))?;
        let material_count = read_u32(blob, 16).ok_or(AssetError::Bounds("mesh material count"))? as usize;
        let chunk_count = read_u32(blob, 20).ok_or(AssetError::Bounds("mesh chunk count"))? as usize;
        let light_count = read_u32(blob, 24).ok_or(AssetError::Bounds("mesh light count"))?;
        let textures_off = read_u32(blob, 28).ok_or(AssetError::Bounds("mesh texture offset"))? as usize;
        let materials_off = read_u32(blob, 32).ok_or(AssetError::Bounds("mesh material offset"))? as usize;
        let chunks_off = read_u32(blob, 36).ok_or(AssetError::Bounds("mesh chunk offset"))? as usize;
        let lights_off = read_u32(blob, 40).ok_or(AssetError::Bounds("mesh light offset"))? as usize;
        let vertices_off = read_u32(blob, 44).ok_or(AssetError::Bounds("mesh vertex offset"))? as usize;
        let vertices_len = read_u32(blob, 48).ok_or(AssetError::Bounds("mesh vertex length"))? as usize;
        let indices_off = read_u32(blob, 52).ok_or(AssetError::Bounds("mesh index offset"))? as usize;
        let indices_len = read_u32(blob, 56).ok_or(AssetError::Bounds("mesh index length"))? as usize;
        let total_len = read_u32(blob, 60).ok_or(AssetError::Bounds("mesh total length"))? as usize;

        if flags != 0 || texture_count != 0 || light_count != 0 {
            return Err(AssetError::InvalidMesh("mesh VPAK must have zero textures/lights and flags"));
        }
        if total_len != blob.len() || textures_off != MESH_BLOB_HEADER_SIZE || materials_off != MESH_BLOB_HEADER_SIZE {
            return Err(AssetError::Bounds("mesh VPAK header offsets/length"));
        }
        let materials_len = material_count.checked_mul(MESH_MATERIAL_STRIDE)
            .ok_or(AssetError::Bounds("mesh material table overflow"))?;
        let expected_chunks = align16(materials_off.checked_add(materials_len)
            .ok_or(AssetError::Bounds("mesh material end overflow"))?)
            .ok_or(AssetError::Bounds("mesh chunk alignment overflow"))?;
        if chunks_off != expected_chunks {
            return Err(AssetError::InvalidMesh("unexpected VPAK chunk offset"));
        }
        let chunks_len = chunk_count.checked_mul(MESH_CHUNK_STRIDE)
            .ok_or(AssetError::Bounds("mesh chunk table overflow"))?;
        let expected_lights = align16(chunks_off.checked_add(chunks_len)
            .ok_or(AssetError::Bounds("mesh chunk end overflow"))?)
            .ok_or(AssetError::Bounds("mesh light alignment overflow"))?;
        if lights_off != expected_lights || vertices_off != lights_off {
            return Err(AssetError::InvalidMesh("unexpected VPAK light/vertex offset"));
        }
        if vertices_len % MESH_VERTEX_STRIDE != 0 {
            return Err(AssetError::InvalidMesh("vertex length is not a multiple of 16"));
        }
        let expected_indices = align16(vertices_off.checked_add(vertices_len)
            .ok_or(AssetError::Bounds("mesh vertex end overflow"))?)
            .ok_or(AssetError::Bounds("mesh index alignment overflow"))?;
        if indices_off != expected_indices || indices_len % 2 != 0 {
            return Err(AssetError::InvalidMesh("invalid VPAK index section"));
        }
        let expected_total = indices_off.checked_add(indices_len)
            .ok_or(AssetError::Bounds("mesh end overflow"))?;
        if expected_total != blob.len() {
            return Err(AssetError::Bounds("mesh sections exceed blob"));
        }

        let materials = blob.get(materials_off..materials_off + materials_len)
            .ok_or(AssetError::Bounds("mesh material slice"))?;
        let chunks = blob.get(chunks_off..chunks_off + chunks_len)
            .ok_or(AssetError::Bounds("mesh chunk slice"))?;
        let vertices = blob.get(vertices_off..vertices_off + vertices_len)
            .ok_or(AssetError::Bounds("mesh vertex slice"))?;
        let indices = blob.get(indices_off..indices_off + indices_len)
            .ok_or(AssetError::Bounds("mesh index slice"))?;

        validate_mesh_sections(materials, material_count, chunks, chunk_count, vertices, indices)?;
        Ok(Self { material_count, chunk_count, materials, chunks, vertices, indices })
    }

    pub fn material_at(&self, index: usize) -> Option<MaterialEntry> {
        if index >= self.material_count { return None; }
        let at = index.checked_mul(MESH_MATERIAL_STRIDE)?;
        Some(MaterialEntry {
            diffuse_tex: read_u32(self.materials, at)?,
            glow_tex: read_u32(self.materials, at + 4)?,
            flags: read_u16(self.materials, at + 8)?,
            alpha_ref: *self.materials.get(at + 10)?,
        })
    }

    pub fn chunk_at(&self, index: usize) -> Option<ChunkEntry> {
        if index >= self.chunk_count { return None; }
        decode_chunk(self.chunks, index)
    }

    pub fn vertex_count(&self) -> usize {
        self.vertices.len() / MESH_VERTEX_STRIDE
    }

    pub fn index_count(&self) -> usize {
        self.indices.len() / 2
    }
}

/// Parsed texture metadata and borrowed payload.
#[derive(Debug, Clone, Copy)]
pub struct TextureView<'a> {
    pub fourcc: [u8; 4],
    pub width: u16,
    pub height: u16,
    pub mips: u16,
    pub name_hash: u64,
    pub payload: &'a [u8],
}

impl<'a> TextureView<'a> {
    pub fn parse(blob: &'a [u8]) -> Result<Self, AssetError> {
        if blob.len() < TEXTURE_ENTRY_SIZE {
            return Err(AssetError::Bounds("texture entry"));
        }
        let fourcc = [blob[0], blob[1], blob[2], blob[3]];
        let width = read_u16(blob, 4).ok_or(AssetError::Bounds("texture width"))?;
        let height = read_u16(blob, 6).ok_or(AssetError::Bounds("texture height"))?;
        let mips = read_u16(blob, 8).ok_or(AssetError::Bounds("texture mip count"))?;
        if read_u16(blob, 10) != Some(0) {
            return Err(AssetError::InvalidTexture("nonzero reserved field"));
        }
        let data_off = read_u32(blob, 12).ok_or(AssetError::Bounds("texture data offset"))? as usize;
        let data_len = read_u32(blob, 16).ok_or(AssetError::Bounds("texture data length"))? as usize;
        let name_hash = read_u64(blob, 20).ok_or(AssetError::Bounds("texture name hash"))?;
        let end = data_off.checked_add(data_len).ok_or(AssetError::Bounds("texture payload overflow"))?;
        if data_off != TEXTURE_ENTRY_SIZE || end != blob.len() {
            return Err(AssetError::InvalidTexture("payload range does not match blob"));
        }
        let payload = blob.get(data_off..end).ok_or(AssetError::Bounds("texture payload"))?;
        Ok(Self { fourcc, width, height, mips, name_hash, payload })
    }
}

fn encode_mesh_blob(mesh: MeshInput<'_>) -> Result<Vec<u8>, AssetError> {
    if mesh.vertices.len() % MESH_VERTEX_STRIDE != 0 {
        return Err(AssetError::InvalidMesh("vertex byte length is not a multiple of 16"));
    }
    if mesh.indices.len() % 2 != 0 {
        return Err(AssetError::InvalidMesh("index byte length is not a multiple of 2"));
    }
    let materials_len = mesh.materials.len().checked_mul(MESH_MATERIAL_STRIDE)
        .ok_or(AssetError::Bounds("material table overflow"))?;
    let chunks_len = mesh.chunks.len().checked_mul(MESH_CHUNK_STRIDE)
        .ok_or(AssetError::Bounds("chunk table overflow"))?;
    let materials_off = MESH_BLOB_HEADER_SIZE;
    let chunks_off = align16(materials_off.checked_add(materials_len)
        .ok_or(AssetError::Bounds("material table end overflow"))?)
        .ok_or(AssetError::Bounds("chunk offset overflow"))?;
    let lights_off = align16(chunks_off.checked_add(chunks_len)
        .ok_or(AssetError::Bounds("chunk table end overflow"))?)
        .ok_or(AssetError::Bounds("empty light section offset overflow"))?;
    let vertices_off = lights_off;
    let indices_off = align16(vertices_off.checked_add(mesh.vertices.len())
        .ok_or(AssetError::Bounds("vertex data end overflow"))?)
        .ok_or(AssetError::Bounds("index offset overflow"))?;
    let total_len = indices_off.checked_add(mesh.indices.len())
        .ok_or(AssetError::Bounds("mesh total size overflow"))?;
    let total_u32 = u32::try_from(total_len).map_err(|_| AssetError::BlobTooLarge)?;
    validate_mesh_values(mesh)?;

    // Standard VPAK v2 header/section ordering: zero local textures and lights.
    // Material diffuse/glow values are global AssetIds rather than local indices.
    let mut out = vec![0u8; MESH_BLOB_HEADER_SIZE];
    out[0..4].copy_from_slice(b"VPAK");
    put_u32(&mut out, 4, 2);
    put_u32(&mut out, 8, 0); // flags
    put_u32(&mut out, 12, 0); // no pack-local texture table
    put_u32(&mut out, 16, u32::try_from(mesh.materials.len()).map_err(|_| AssetError::Bounds("material count"))?);
    put_u32(&mut out, 20, u32::try_from(mesh.chunks.len()).map_err(|_| AssetError::Bounds("chunk count"))?);
    put_u32(&mut out, 24, 0); // no light table
    put_u32(&mut out, 28, MESH_BLOB_HEADER_SIZE as u32); // texture table offset
    put_u32(&mut out, 32, materials_off as u32);
    put_u32(&mut out, 36, u32::try_from(chunks_off).map_err(|_| AssetError::Bounds("chunks offset"))?);
    put_u32(&mut out, 40, u32::try_from(lights_off).map_err(|_| AssetError::Bounds("lights offset"))?);
    put_u32(&mut out, 44, u32::try_from(vertices_off).map_err(|_| AssetError::Bounds("vertices offset"))?);
    put_u32(&mut out, 48, u32::try_from(mesh.vertices.len()).map_err(|_| AssetError::Bounds("vertices length"))?);
    put_u32(&mut out, 52, u32::try_from(indices_off).map_err(|_| AssetError::Bounds("indices offset"))?);
    put_u32(&mut out, 56, u32::try_from(mesh.indices.len()).map_err(|_| AssetError::Bounds("indices length"))?);
    put_u32(&mut out, 60, total_u32);

    for material in mesh.materials {
        let at = out.len();
        out.resize(at + MESH_MATERIAL_STRIDE, 0);
        put_u32(&mut out, at, material.diffuse_tex);
        put_u32(&mut out, at + 4, material.glow_tex);
        put_u16(&mut out, at + 8, material.flags);
        out[at + 10] = material.alpha_ref;
    }
    out.resize(chunks_off, 0);
    for chunk in mesh.chunks {
        encode_chunk(&mut out, chunk);
    }
    out.resize(vertices_off, 0);
    out.extend_from_slice(mesh.vertices);
    out.resize(indices_off, 0);
    out.extend_from_slice(mesh.indices);
    if out.len() != total_len {
        return Err(AssetError::Bounds("internal mesh encoder length mismatch"));
    }
    Ok(out)
}

fn encode_texture_blob(texture: TextureInput<'_>) -> Result<Vec<u8>, AssetError> {
    let total = TEXTURE_ENTRY_SIZE.checked_add(texture.payload.len())
        .ok_or(AssetError::Bounds("texture blob size overflow"))?;
    let data_len = u32::try_from(texture.payload.len())
        .map_err(|_| AssetError::BlobTooLarge)?;
    let mut out = vec![0u8; TEXTURE_ENTRY_SIZE];
    out[0..4].copy_from_slice(&texture.fourcc);
    put_u16(&mut out, 4, texture.width);
    put_u16(&mut out, 6, texture.height);
    put_u16(&mut out, 8, texture.mips);
    put_u32(&mut out, 12, TEXTURE_ENTRY_SIZE as u32);
    put_u32(&mut out, 16, data_len);
    put_u64(&mut out, 20, texture.name_hash);
    out.extend_from_slice(texture.payload);
    if out.len() != total {
        return Err(AssetError::Bounds("internal texture encoder length mismatch"));
    }
    Ok(out)
}

fn validate_mesh_values(mesh: MeshInput<'_>) -> Result<(), AssetError> {
    let vertex_count = mesh.vertices.len() / MESH_VERTEX_STRIDE;
    let index_count = mesh.indices.len() / 2;
    for (i, chunk) in mesh.chunks.iter().enumerate() {
        if chunk.material as usize >= mesh.materials.len() {
            return Err(AssetError::InvalidMesh("chunk material index out of range"));
        }
        let index_end = (chunk.first_index as usize).checked_add(chunk.index_count as usize)
            .ok_or(AssetError::InvalidMesh("chunk index range overflow"))?;
        let vertex_end = (chunk.first_vertex as usize).checked_add(chunk.vertex_count as usize)
            .ok_or(AssetError::InvalidMesh("chunk vertex range overflow"))?;
        let lod_end = (chunk.lod1_first_index as usize).checked_add(chunk.lod1_index_count as usize)
            .ok_or(AssetError::InvalidMesh("chunk LOD1 range overflow"))?;
        if index_end > index_count || lod_end > index_count || vertex_end > vertex_count {
            return Err(AssetError::InvalidMesh("chunk range exceeds mesh buffers"));
        }
        for j in chunk.first_index as usize..index_end {
            let value = read_u16(mesh.indices, j * 2)
                .ok_or(AssetError::InvalidMesh("truncated chunk index"))?;
            if value as u32 >= chunk.vertex_count {
                return Err(AssetError::InvalidMesh("chunk index exceeds local vertex count"));
            }
        }
        let _ = i;
    }
    Ok(())
}

fn validate_mesh_sections(
    materials: &[u8],
    material_count: usize,
    chunks: &[u8],
    chunk_count: usize,
    vertices: &[u8],
    indices: &[u8],
) -> Result<(), AssetError> {
    if materials.len() != material_count * MESH_MATERIAL_STRIDE
        || chunks.len() != chunk_count * MESH_CHUNK_STRIDE
        || vertices.len() % MESH_VERTEX_STRIDE != 0
        || indices.len() % 2 != 0
    {
        return Err(AssetError::InvalidMesh("section lengths disagree with counts"));
    }
    let vertex_count = vertices.len() / MESH_VERTEX_STRIDE;
    let index_count = indices.len() / 2;
    for i in 0..chunk_count {
        let chunk = decode_chunk(chunks, i).ok_or(AssetError::InvalidMesh("truncated chunk row"))?;
        if chunk.material as usize >= material_count {
            return Err(AssetError::InvalidMesh("chunk material index out of range"));
        }
        let index_end = (chunk.first_index as usize).checked_add(chunk.index_count as usize)
            .ok_or(AssetError::InvalidMesh("chunk index range overflow"))?;
        let vertex_end = (chunk.first_vertex as usize).checked_add(chunk.vertex_count as usize)
            .ok_or(AssetError::InvalidMesh("chunk vertex range overflow"))?;
        let lod_end = (chunk.lod1_first_index as usize).checked_add(chunk.lod1_index_count as usize)
            .ok_or(AssetError::InvalidMesh("chunk LOD1 range overflow"))?;
        if index_end > index_count || lod_end > index_count || vertex_end > vertex_count {
            return Err(AssetError::InvalidMesh("chunk range exceeds mesh buffers"));
        }
        for j in chunk.first_index as usize..index_end {
            let value = read_u16(indices, j * 2).ok_or(AssetError::InvalidMesh("truncated index"))?;
            if value as u32 >= chunk.vertex_count {
                return Err(AssetError::InvalidMesh("index exceeds chunk-local vertex count"));
            }
        }
    }
    Ok(())
}

fn encode_chunk(out: &mut Vec<u8>, chunk: &ChunkEntry) {
    let at = out.len();
    out.resize(at + MESH_CHUNK_STRIDE, 0);
    put_u32(out, at, chunk.material);
    put_u32(out, at + 4, chunk.first_index);
    put_u32(out, at + 8, chunk.index_count);
    put_u32(out, at + 12, chunk.first_vertex);
    put_u32(out, at + 16, chunk.vertex_count);
    put_f32(out, at + 20, chunk.aabb_min[0]);
    put_f32(out, at + 24, chunk.aabb_min[1]);
    put_f32(out, at + 28, chunk.aabb_min[2]);
    put_f32(out, at + 32, chunk.aabb_max[0]);
    put_f32(out, at + 36, chunk.aabb_max[1]);
    put_f32(out, at + 40, chunk.aabb_max[2]);
    put_f32(out, at + 44, chunk.quant_origin[0]);
    put_f32(out, at + 48, chunk.quant_origin[1]);
    put_f32(out, at + 52, chunk.quant_origin[2]);
    put_f32(out, at + 56, chunk.quant_scale);
    put_u32(out, at + 60, chunk.lod1_first_index);
    put_u32(out, at + 64, chunk.lod1_index_count);
    out[at + 68] = chunk.size_class;
    out[at + 69] = chunk.flags;
    put_u16(out, at + 70, chunk.far_group);
    put_f32(out, at + 72, chunk.group_center[0]);
    put_f32(out, at + 76, chunk.group_center[1]);
    put_f32(out, at + 80, chunk.group_center[2]);
}

fn decode_chunk(bytes: &[u8], index: usize) -> Option<ChunkEntry> {
    let at = index.checked_mul(MESH_CHUNK_STRIDE)?;
    Some(ChunkEntry {
        material: read_u32(bytes, at)?,
        first_index: read_u32(bytes, at + 4)?,
        index_count: read_u32(bytes, at + 8)?,
        first_vertex: read_u32(bytes, at + 12)?,
        vertex_count: read_u32(bytes, at + 16)?,
        aabb_min: [read_f32(bytes, at + 20)?, read_f32(bytes, at + 24)?, read_f32(bytes, at + 28)?],
        aabb_max: [read_f32(bytes, at + 32)?, read_f32(bytes, at + 36)?, read_f32(bytes, at + 40)?],
        quant_origin: [read_f32(bytes, at + 44)?, read_f32(bytes, at + 48)?, read_f32(bytes, at + 52)?],
        quant_scale: read_f32(bytes, at + 56)?,
        lod1_first_index: read_u32(bytes, at + 60)?,
        lod1_index_count: read_u32(bytes, at + 64)?,
        size_class: *bytes.get(at + 68)?,
        flags: *bytes.get(at + 69)?,
        far_group: read_u16(bytes, at + 70)?,
        group_center: [read_f32(bytes, at + 72)?, read_f32(bytes, at + 76)?, read_f32(bytes, at + 80)?],
    })
}

fn align16(value: usize) -> Option<usize> {
    value.checked_add(15).map(|v| v & !15)
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}
fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}
fn read_u64(bytes: &[u8], at: usize) -> Option<u64> {
    let b = bytes.get(at..at.checked_add(8)?)?;
    Some(u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
}
fn read_f32(bytes: &[u8], at: usize) -> Option<f32> {
    Some(f32::from_bits(read_u32(bytes, at)?))
}
fn put_u16(bytes: &mut [u8], at: usize, value: u16) {
    bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
}
fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn put_u64(bytes: &mut [u8], at: usize, value: u64) {
    bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
}
fn put_f32(bytes: &mut [u8], at: usize, value: f32) {
    put_u32(bytes, at, value.to_bits());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CLASS_NONE, CHUNK_XL_NEAR, FAR_NONE};

    fn sample_chunk() -> ChunkEntry {
        ChunkEntry {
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
        }
    }

    fn sample_indices() -> Vec<u8> {
        [0u16, 1, 2].iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    #[test]
    fn mesh_and_texture_round_trip_through_index_and_shard() {
        let mut writer = AssetStoreWriter::new();
        let texture_data = [1u8, 2, 3, 4, 5, 6];
        let texture_id = writer.add_texture(
            "Textures\\Test\\Asset.DDS",
            source_hash64(b"source-dds"),
            TextureInput::new(*b"DXT1", 4, 4, 1, 0x1122_3344, &texture_data),
        ).unwrap();

        let materials = [MaterialEntry {
            diffuse_tex: texture_id.0,
            glow_tex: u32::MAX,
            flags: 1,
            alpha_ref: 128,
        }];
        let vertices = vec![0u8; 3 * MESH_VERTEX_STRIDE];
        let indices = sample_indices();
        let chunks = [sample_chunk()];
        let mesh_id = writer.add_mesh(
            "Meshes\\Actors\\Test.NIF",
            source_hash64(b"source-nif"),
            MeshInput::new(&materials, &chunks, &vertices, &indices),
        ).unwrap();

        let files = writer.build().unwrap();
        let store = AssetStore::parse(&files.index).unwrap();
        assert_eq!(store.asset_count(), 2);
        assert_eq!(store.shard_count(), 1);
        let shard_refs: Vec<&[u8]> = files.shards.iter().map(|s| s.as_slice()).collect();

        let tex_ref = store.get(texture_id).unwrap();
        assert_eq!(tex_ref.kind, AssetKind::Texture);
        assert_eq!(tex_ref.source_hash, source_hash64(b"source-dds"));
        let texture = store.texture(texture_id, &shard_refs).unwrap();
        assert_eq!(&texture.fourcc, b"DXT1");
        assert_eq!((texture.width, texture.height, texture.mips), (4, 4, 1));
        assert_eq!(texture.payload, &texture_data);

        let mesh = store.mesh(mesh_id, &shard_refs).unwrap();
        assert_eq!(mesh.material_count, 1);
        assert_eq!(mesh.chunk_count, 1);
        assert_eq!(mesh.vertex_count(), 3);
        assert_eq!(mesh.index_count(), 3);
        let material = mesh.material_at(0).unwrap();
        assert_eq!(material.diffuse_tex, texture_id.0);
        assert_eq!(material.glow_tex, u32::MAX);
        assert_eq!(material.flags, 1);
        assert_eq!(material.alpha_ref, 128);
        let chunk = mesh.chunk_at(0).unwrap();
        assert_eq!((chunk.first_index, chunk.index_count, chunk.vertex_count), (0, 3, 3));
        assert_eq!(chunk.flags, CHUNK_XL_NEAR);
    }

    #[test]
    fn normalized_duplicate_key_is_stored_once_for_multiple_cells() {
        let mut writer = AssetStoreWriter::new();
        let payload = [9u8, 8, 7];
        let source_hash = source_hash64(b"one source texture");
        let first = writer.add_texture(
            "Textures/Foo.dds",
            source_hash,
            TextureInput::new(*b"DXT1", 1, 1, 1, 77, &payload),
        ).unwrap();
        let second = writer.add_texture(
            "textures\\foo.DDS",
            source_hash,
            TextureInput::new(*b"DXT1", 1, 1, 1, 77, &payload),
        ).unwrap();
        assert_eq!(first, second);
        assert_eq!(writer.asset_count(), 1);
        let files = writer.build().unwrap();
        let store = AssetStore::parse(&files.index).unwrap();
        assert_eq!(store.asset_count(), 1);
    }

    #[test]
    fn different_keys_with_same_id_are_rejected() {
        let mut writer = AssetStoreWriter::new();
        let id = AssetId(0x1234_5678);
        writer.insert_pending(id, "meshes\\a.nif".into(), AssetKind::Mesh, 1, vec![1]).unwrap();
        let error = writer.insert_pending(id, "meshes\\b.nif".into(), AssetKind::Mesh, 2, vec![2]).unwrap_err();
        assert!(matches!(error, AssetError::IdCollision { id: found, .. } if found == id));
    }

    #[test]
    fn stable_ids_use_normalized_path_separators_and_case() {
        assert_eq!(AssetId::from_key("Meshes/Foo.NIF").unwrap(), AssetId::from_key("meshes\\foo.nif").unwrap());
        assert_eq!(normalize_asset_key("Meshes/Foo.NIF").unwrap(), "meshes\\foo.nif");
    }

    #[test]
    fn truncated_index_is_rejected() {
        assert!(matches!(AssetStore::parse(b"ASIX"), Err(AssetError::Bounds(_))));
    }

    #[test]
    fn index_rejects_out_of_range_shard_offsets() {
        let mut writer = AssetStoreWriter::new();
        let payload = [1u8];
        writer.add_texture(
            "textures\\one.dds",
            1,
            TextureInput::new(*b"DXT1", 1, 1, 1, 0, &payload),
        ).unwrap();
        let mut files = writer.build().unwrap();
        // First index row begins at 32; offset is its u32 field at +8.
        put_u32(&mut files.index, ASSET_INDEX_HEADER_SIZE + 8, MAX_SHARD_BYTES);
        assert!(matches!(AssetStore::parse(&files.index), Err(AssetError::Alignment(_)) | Err(AssetError::Bounds(_))));
    }

    #[test]
    fn wrong_index_magic_and_version_are_rejected() {
        let mut writer = AssetStoreWriter::new();
        writer.add_texture(
            "textures\\one.dds",
            1,
            TextureInput::new(*b"DXT1", 1, 1, 1, 0, &[1]),
        ).unwrap();
        let files = writer.build().unwrap();

        let mut bad_magic = files.index.clone();
        bad_magic[0] = b'X';
        assert!(matches!(AssetStore::parse(&bad_magic), Err(AssetError::Magic)));

        let mut bad_version = files.index.clone();
        put_u32(&mut bad_version, 4, ASSET_STORE_VERSION + 1);
        assert!(matches!(AssetStore::parse(&bad_version), Err(AssetError::Version(_))));
    }

    #[test]
    fn wrong_kind_and_short_caller_shard_are_reported() {
        let mut writer = AssetStoreWriter::new();
        let id = writer.add_texture(
            "textures\\one.dds",
            1,
            TextureInput::new(*b"DXT1", 1, 1, 1, 0, &[1, 2, 3]),
        ).unwrap();
        let files = writer.build().unwrap();
        let store = AssetStore::parse(&files.index).unwrap();
        let no_shards: Vec<&[u8]> = Vec::new();
        assert!(matches!(store.mesh(id, &no_shards), Err(AssetError::WrongKind { .. })));
        assert!(matches!(store.texture(id, &no_shards), Err(AssetError::Bounds(_))));
    }
}
