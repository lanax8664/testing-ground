//! VAST v1 shared asset store.
//!
//! This first-stage store consolidates texture payloads from already-baked
//! VPAK cell files. It intentionally does not alter VPAK or the legacy cell
//! bake path. Texture source hashes are inherited from VPAK TextureEntry;
//! dimension/format variants remain distinct because the legacy baker may
//! choose different texture sizes for different cells.
//!
//! The reader borrows payload bytes from the input file. Only directory
//! metadata and small lookup indexes are materialised. All fields are LE and
//! every payload begins at a 16-byte aligned file offset.

use std::fmt;

pub const ASSET_MAGIC: [u8; 4] = *b"VAST";
pub const ASSET_VERSION: u32 = 1;
pub const ASSET_HEADER_SIZE: usize = 48;
pub const ASSET_ENTRY_SIZE: usize = 64;
pub const ASSET_KIND_TEXTURE: [u8; 4] = *b"TEXR";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetError {
    Truncated,
    Magic,
    Version(u32),
    Header(&'static str),
    Bounds(&'static str),
    IdCollision(u64),
    TooLarge,
}

impl fmt::Display for AssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => write!(f, "truncated VAST data"),
            Self::Magic => write!(f, "bad VAST magic"),
            Self::Version(v) => write!(f, "unsupported VAST version {v}"),
            Self::Header(s) => write!(f, "invalid VAST header: {s}"),
            Self::Bounds(s) => write!(f, "VAST bounds: {s}"),
            Self::IdCollision(id) => write!(f, "asset ID collision: {id:016X}"),
            Self::TooLarge => write!(f, "asset store exceeds the v1 32-bit file limit"),
        }
    }
}
impl std::error::Error for AssetError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AssetEntry {
    pub kind: [u8; 4],
    /// Payload encoding (`DXT1`, `DXT3`, `DXT5`, `RGBA`, etc.).
    pub format: [u8; 4],
    pub width: u16,
    pub height: u16,
    pub mips: u16,
    pub flags: u16,
    /// Stable ID of this exact source/format/size/content variant.
    pub id: u64,
    /// Original VPAK TextureEntry.name_hash (FNV-1a of its source path).
    pub source_hash: u64,
    pub data_off: u64,
    pub data_len: u64,
    /// FNV-1a hash of the stored payload bytes.
    pub content_hash: u64,
}

#[derive(Debug)]
struct PendingAsset {
    kind: [u8; 4],
    format: [u8; 4],
    width: u16,
    height: u16,
    mips: u16,
    flags: u16,
    source_hash: u64,
    content_hash: u64,
    id: u64,
    data: Vec<u8>,
}

#[derive(Debug)]
pub struct AssetWriter {
    assets: Vec<PendingAsset>,
    by_id: std::collections::BTreeMap<u64, usize>,
}

impl AssetWriter {
    pub fn new() -> Self {
        Self {
            assets: Vec::new(),
            by_id: std::collections::BTreeMap::new(),
        }
    }

    /// Add an immutable asset. Re-adding the identical variant is a no-op and
    /// returns its stable ID; an actual hash collision is reported.
    pub fn add_asset(
        &mut self,
        source_hash: u64,
        kind: [u8; 4],
        format: [u8; 4],
        width: u16,
        height: u16,
        mips: u16,
        flags: u16,
        data: Vec<u8>,
    ) -> Result<u64, AssetError> {
        let content_hash = fnv1a_hash(&data);
        let id = asset_id(
            source_hash, kind, format, width, height, mips, flags, content_hash,
        );
        if let Some(&index) = self.by_id.get(&id) {
            let old = &self.assets[index];
            if old.source_hash == source_hash
                && old.kind == kind
                && old.format == format
                && old.width == width
                && old.height == height
                && old.mips == mips
                && old.flags == flags
                && old.content_hash == content_hash
                && old.data == data
            {
                return Ok(id);
            }
            return Err(AssetError::IdCollision(id));
        }
        let index = self.assets.len();
        self.assets.push(PendingAsset {
            kind,
            format,
            width,
            height,
            mips,
            flags,
            source_hash,
            content_hash,
            id,
            data,
        });
        self.by_id.insert(id, index);
        Ok(id)
    }

    /// Add a texture extracted from a VPAK texture table.
    pub fn add_texture(
        &mut self,
        source_hash: u64,
        format: [u8; 4],
        width: u16,
        height: u16,
        mips: u16,
        data: Vec<u8>,
    ) -> Result<u64, AssetError> {
        self.add_asset(
            source_hash,
            ASSET_KIND_TEXTURE,
            format,
            width,
            height,
            mips,
            0,
            data,
        )
    }

    pub fn len(&self) -> usize {
        self.assets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.assets.is_empty()
    }

    /// Encode a deterministic VAST v1 file, sorted by stable asset ID.
    pub fn build(mut self) -> Result<Vec<u8>, AssetError> {
        self.assets.sort_by_key(|asset| asset.id);
        for pair in self.assets.windows(2) {
            if pair[0].id == pair[1].id {
                return Err(AssetError::IdCollision(pair[0].id));
            }
        }

        let count = u32::try_from(self.assets.len()).map_err(|_| AssetError::TooLarge)?;
        let dir_off = ASSET_HEADER_SIZE;
        let dir_len = self.assets.len()
            .checked_mul(ASSET_ENTRY_SIZE)
            .ok_or(AssetError::TooLarge)?;
        let data_off = align16(dir_off.checked_add(dir_len).ok_or(AssetError::TooLarge)?)?;

        let mut entries = Vec::with_capacity(self.assets.len());
        let mut cursor = data_off;
        for asset in &self.assets {
            cursor = align16(cursor)?;
            let data_len = asset.data.len();
            let end = cursor.checked_add(data_len).ok_or(AssetError::TooLarge)?;
            entries.push(AssetEntry {
                kind: asset.kind,
                format: asset.format,
                width: asset.width,
                height: asset.height,
                mips: asset.mips,
                flags: asset.flags,
                id: asset.id,
                source_hash: asset.source_hash,
                data_off: u64::try_from(cursor).map_err(|_| AssetError::TooLarge)?,
                data_len: u64::try_from(data_len).map_err(|_| AssetError::TooLarge)?,
                content_hash: asset.content_hash,
            });
            cursor = end;
        }
        let total_len = cursor;
        let total_u32 = u32::try_from(total_len).map_err(|_| AssetError::TooLarge)?;
        let data_off_u32 = u32::try_from(data_off).map_err(|_| AssetError::TooLarge)?;

        let mut out = vec![0u8; total_len];
        out[0..4].copy_from_slice(&ASSET_MAGIC);
        put_u32(&mut out, 4, ASSET_VERSION);
        put_u32(&mut out, 8, 0); // reserved flags
        put_u32(&mut out, 12, count);
        put_u32(&mut out, 16, ASSET_ENTRY_SIZE as u32);
        put_u32(&mut out, 20, dir_off as u32);
        put_u32(&mut out, 24, data_off_u32);
        put_u32(&mut out, 28, total_u32);

        for (index, entry) in entries.iter().enumerate() {
            let at = dir_off + index * ASSET_ENTRY_SIZE;
            out[at..at + 4].copy_from_slice(&entry.kind);
            out[at + 4..at + 8].copy_from_slice(&entry.format);
            put_u16(&mut out, at + 8, entry.width);
            put_u16(&mut out, at + 10, entry.height);
            put_u16(&mut out, at + 12, entry.mips);
            put_u16(&mut out, at + 14, entry.flags);
            put_u64(&mut out, at + 16, entry.id);
            put_u64(&mut out, at + 24, entry.source_hash);
            put_u64(&mut out, at + 32, entry.data_off);
            put_u64(&mut out, at + 40, entry.data_len);
            put_u64(&mut out, at + 48, entry.content_hash);
        }
        for (index, asset) in self.assets.iter().enumerate() {
            let start = entries[index].data_off as usize;
            let end = start + asset.data.len();
            out[start..end].copy_from_slice(&asset.data);
        }
        Ok(out)
    }
}

impl Default for AssetWriter {
    fn default() -> Self {
        Self::new()
    }
}

/// Validated reader; directory metadata is owned, payload slices borrow bytes.
pub struct AssetStore<'a> {
    bytes: &'a [u8],
    entries: Vec<AssetEntry>,
    source_order: Vec<(u64, usize)>,
}

impl<'a> AssetStore<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, AssetError> {
        if bytes.len() < ASSET_HEADER_SIZE {
            return Err(AssetError::Truncated);
        }
        if bytes.get(0..4) != Some(&ASSET_MAGIC[..]) {
            return Err(AssetError::Magic);
        }
        let version = read_u32(bytes, 4).ok_or(AssetError::Truncated)?;
        if version != ASSET_VERSION {
            return Err(AssetError::Version(version));
        }
        let flags = read_u32(bytes, 8).ok_or(AssetError::Truncated)?;
        let count = read_u32(bytes, 12).ok_or(AssetError::Truncated)? as usize;
        let stride = read_u32(bytes, 16).ok_or(AssetError::Truncated)? as usize;
        let dir_off = read_u32(bytes, 20).ok_or(AssetError::Truncated)? as usize;
        let data_off = read_u32(bytes, 24).ok_or(AssetError::Truncated)? as usize;
        let total_len = read_u32(bytes, 28).ok_or(AssetError::Truncated)? as usize;
        if flags != 0 || bytes[32..48].iter().any(|&byte| byte != 0) {
            return Err(AssetError::Header("reserved header fields are nonzero"));
        }
        if stride != ASSET_ENTRY_SIZE || dir_off != ASSET_HEADER_SIZE {
            return Err(AssetError::Header("directory layout"));
        }
        if total_len != bytes.len() {
            return Err(AssetError::Bounds("total length does not match file"));
        }
        let dir_end = dir_off
            .checked_add(count.checked_mul(stride).ok_or(AssetError::Bounds("directory overflow"))?)
            .ok_or(AssetError::Bounds("directory overflow"))?;
        let expected_data = align16(dir_end).map_err(|_| AssetError::Bounds("data offset overflow"))?;
        if data_off != expected_data || data_off > total_len || dir_end > bytes.len() {
            return Err(AssetError::Header("section offsets"));
        }

        let mut entries = Vec::with_capacity(count);
        let mut previous_id = 0u64;
        let mut previous_data_end = data_off;
        for index in 0..count {
            let at = dir_off + index * stride;
            let kind: [u8; 4] = bytes[at..at + 4].try_into().map_err(|_| AssetError::Truncated)?;
            let format: [u8; 4] = bytes[at + 4..at + 8].try_into().map_err(|_| AssetError::Truncated)?;
            let width = read_u16(bytes, at + 8).ok_or(AssetError::Truncated)?;
            let height = read_u16(bytes, at + 10).ok_or(AssetError::Truncated)?;
            let mips = read_u16(bytes, at + 12).ok_or(AssetError::Truncated)?;
            let entry_flags = read_u16(bytes, at + 14).ok_or(AssetError::Truncated)?;
            let id = read_u64(bytes, at + 16).ok_or(AssetError::Truncated)?;
            let source_hash = read_u64(bytes, at + 24).ok_or(AssetError::Truncated)?;
            let payload_off = usize::try_from(read_u64(bytes, at + 32).ok_or(AssetError::Truncated)?)
                .map_err(|_| AssetError::Bounds("payload offset"))?;
            let payload_len = usize::try_from(read_u64(bytes, at + 40).ok_or(AssetError::Truncated)?)
                .map_err(|_| AssetError::Bounds("payload length"))?;
            let content_hash = read_u64(bytes, at + 48).ok_or(AssetError::Truncated)?;
            if bytes[at + 56..at + 64].iter().any(|&byte| byte != 0) {
                return Err(AssetError::Header("reserved directory fields are nonzero"));
            }
            if id == 0 || (index != 0 && id <= previous_id) {
                return Err(AssetError::Header("asset directory is not strictly sorted by ID"));
            }
            if id != asset_id(source_hash, kind, format, width, height, mips, entry_flags, content_hash) {
                return Err(AssetError::Header("asset ID does not match its metadata"));
            }
            if payload_off % 16 != 0 || payload_off < previous_data_end {
                return Err(AssetError::Header("payload alignment/order"));
            }
            let payload_end = payload_off.checked_add(payload_len).ok_or(AssetError::Bounds("payload overflow"))?;
            if payload_end > total_len {
                return Err(AssetError::Bounds("asset payload"));
            }
            entries.push(AssetEntry {
                kind,
                format,
                width,
                height,
                mips,
                flags: entry_flags,
                id,
                source_hash,
                data_off: payload_off as u64,
                data_len: payload_len as u64,
                content_hash,
            });
            previous_id = id;
            previous_data_end = payload_end;
        }
        if previous_data_end != total_len {
            return Err(AssetError::Header("trailing or unindexed payload data"));
        }
        let mut source_order: Vec<(u64, usize)> = entries.iter().enumerate()
            .map(|(index, entry)| (entry.source_hash, index)).collect();
        source_order.sort_unstable_by_key(|item| item.0);
        Ok(Self { bytes, entries, source_order })
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[AssetEntry] {
        &self.entries
    }

    pub fn entry(&self, index: usize) -> Option<AssetEntry> {
        self.entries.get(index).copied()
    }

    pub fn data(&self, index: usize) -> Option<&'a [u8]> {
        let entry = self.entries.get(index)?;
        let start = usize::try_from(entry.data_off).ok()?;
        let len = usize::try_from(entry.data_len).ok()?;
        self.bytes.get(start..start.checked_add(len)?)
    }

    pub fn find_id(&self, id: u64) -> Option<usize> {
        self.entries.binary_search_by_key(&id, |entry| entry.id).ok()
    }

    /// Return the first directory index for a source-name hash. Multiple
    /// indices may exist when the legacy per-cell baker made size variants.
    pub fn find_source_hash(&self, source_hash: u64) -> Option<usize> {
        self.source_order.binary_search_by_key(&source_hash, |item| item.0)
            .ok().map(|position| self.source_order[position].1)
    }
}

fn asset_id(
    source_hash: u64,
    kind: [u8; 4],
    format: [u8; 4],
    width: u16,
    height: u16,
    mips: u16,
    flags: u16,
    content_hash: u64,
) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    hash = fnv1a_extend(hash, &source_hash.to_le_bytes());
    hash = fnv1a_extend(hash, &kind);
    hash = fnv1a_extend(hash, &format);
    hash = fnv1a_extend(hash, &width.to_le_bytes());
    hash = fnv1a_extend(hash, &height.to_le_bytes());
    hash = fnv1a_extend(hash, &mips.to_le_bytes());
    hash = fnv1a_extend(hash, &flags.to_le_bytes());
    hash = fnv1a_extend(hash, &content_hash.to_le_bytes());
    if hash == 0 { 1 } else { hash }
}

pub fn fnv1a_hash(bytes: &[u8]) -> u64 {
    fnv1a_extend(0xcbf29ce484222325, bytes)
}

fn fnv1a_extend(mut hash: u64, bytes: &[u8]) -> u64 {
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn align16(value: usize) -> Result<usize, AssetError> {
    value.checked_add(15).map(|value| value & !15).ok_or(AssetError::TooLarge)
}
fn read_u16(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(data.get(at..at.checked_add(2)?)?.try_into().ok()?))
}
fn read_u32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
fn read_u64(data: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(data.get(at..at.checked_add(8)?)?.try_into().ok()?))
}
fn put_u16(data: &mut [u8], at: usize, value: u16) {
    data[at..at + 2].copy_from_slice(&value.to_le_bytes());
}
fn put_u32(data: &mut [u8], at: usize, value: u32) {
    data[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn put_u64(data: &mut [u8], at: usize, value: u64) {
    data[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writer_reader_round_trip_and_exact_variant_dedup() {
        let mut writer = AssetWriter::new();
        let id = writer.add_texture(0x1234, *b"DXT1", 4, 4, 1, vec![1, 2, 3, 4]).unwrap();
        assert_eq!(writer.add_texture(0x1234, *b"DXT1", 4, 4, 1, vec![1, 2, 3, 4]).unwrap(), id);
        let other = writer.add_texture(0x1234, *b"DXT1", 8, 8, 1, vec![1, 2, 3, 4]).unwrap();
        assert_ne!(id, other);
        let bytes = writer.build().unwrap();
        let store = AssetStore::parse(&bytes).unwrap();
        assert_eq!(store.len(), 2);
        let i = store.find_id(id).unwrap();
        assert_eq!(store.entry(i).unwrap().source_hash, 0x1234);
        assert_eq!(store.data(i), Some(&[1, 2, 3, 4][..]));
        assert!(store.find_source_hash(0x1234).is_some());
    }

    #[test]
    fn parses_hand_built_vast_bytes_without_game_data() {
        let payload = [1u8, 2, 3, 4];
        let mut bytes = vec![0u8; 116];
        bytes[0..4].copy_from_slice(b"VAST");
        put_u32(&mut bytes, 4, ASSET_VERSION);
        put_u32(&mut bytes, 12, 1);
        put_u32(&mut bytes, 16, ASSET_ENTRY_SIZE as u32);
        put_u32(&mut bytes, 20, ASSET_HEADER_SIZE as u32);
        put_u32(&mut bytes, 24, 112);
        let total_len = bytes.len() as u32;
        put_u32(&mut bytes, 28, total_len);

        let source_hash = 0x1122334455667788;
        let kind = ASSET_KIND_TEXTURE;
        let format = *b"DXT1";
        let width = 2;
        let height = 2;
        let mips = 1;
        let id = asset_id(source_hash, kind, format, width, height, mips, 0, fnv1a_hash(&payload));
        let entry = ASSET_HEADER_SIZE;
        bytes[entry..entry + 4].copy_from_slice(&kind);
        bytes[entry + 4..entry + 8].copy_from_slice(&format);
        put_u16(&mut bytes, entry + 8, width);
        put_u16(&mut bytes, entry + 10, height);
        put_u16(&mut bytes, entry + 12, mips);
        put_u64(&mut bytes, entry + 16, id);
        put_u64(&mut bytes, entry + 24, source_hash);
        put_u64(&mut bytes, entry + 32, 112);
        put_u64(&mut bytes, entry + 40, payload.len() as u64);
        put_u64(&mut bytes, entry + 48, fnv1a_hash(&payload));
        bytes[112..116].copy_from_slice(&payload);

        let store = AssetStore::parse(&bytes).unwrap();
        assert_eq!(store.find_id(id), Some(0));
        assert_eq!(store.data(0), Some(&payload[..]));
    }

    #[test]
    fn rejects_bad_payload_offset() {
        let mut writer = AssetWriter::new();
        writer.add_texture(7, *b"DXT1", 1, 1, 1, vec![1, 2]).unwrap();
        let mut bytes = writer.build().unwrap();
        put_u64(&mut bytes, ASSET_HEADER_SIZE + 32, u64::MAX);
        assert!(AssetStore::parse(&bytes).is_err());
    }

    #[test]
    fn empty_store_round_trips() {
        let bytes = AssetWriter::new().build().unwrap();
        let store = AssetStore::parse(&bytes).unwrap();
        assert!(store.is_empty());
    }
}
