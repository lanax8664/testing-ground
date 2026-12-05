//! PLC1 per-cell asset placements.
//!
//! The file is little-endian and uses a fixed 20-byte header followed by
//! fixed 60-byte rows. Readers borrow the row bytes and decode fields on
//! access; parsing does not allocate or copy the row table.

use std::fmt;

pub const PLACEMENT_MAGIC: [u8; 4] = *b"PLC1";
pub const PLACEMENT_VERSION: u32 = 1;
pub const PLACEMENT_HEADER_SIZE: usize = 20;
pub const PLACEMENT_ROW_SIZE: usize = 60;

/// One placed mesh reference in a cell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacementEntry {
    pub asset_id: u32,
    /// Reserved for future placement metadata. Version 1 writers use zero.
    pub flags: u32,
    /// 3x4 row-major affine transform. Translation is the fourth value in
    /// each row; reference scale is folded into the 3x3 basis.
    pub transform: [f32; 12],
    /// FormID of the placed REFR record.
    pub form_id: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlacementError {
    Magic,
    Version(u32),
    Bounds(&'static str),
    TooManyEntries,
}

impl fmt::Display for PlacementError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Magic => write!(f, "bad PLC1 magic"),
            Self::Version(version) => write!(f, "unsupported PLC1 version {version}"),
            Self::Bounds(message) => write!(f, "PLC1 bounds: {message}"),
            Self::TooManyEntries => write!(f, "too many PLC1 placement rows"),
        }
    }
}

impl std::error::Error for PlacementError {}

/// PC-side PLC1 writer. `cell_name` is hashed with the VPAK crate's FNV-1a
/// 64-bit helper, using the exact cell label used for the sidecar filename.
pub struct PlacementWriter {
    cell_name_hash: u64,
    entries: Vec<PlacementEntry>,
}

impl PlacementWriter {
    pub fn new(cell_name: &str) -> Self {
        Self {
            cell_name_hash: crate::fnv1a_hash(cell_name),
            entries: Vec::new(),
        }
    }

    pub fn push(&mut self, entry: PlacementEntry) {
        self.entries.push(entry);
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Encode the header and all fixed-size rows into one byte vector.
    pub fn build(self) -> Result<Vec<u8>, PlacementError> {
        let count = u32::try_from(self.entries.len())
            .map_err(|_| PlacementError::TooManyEntries)?;
        let rows_len = self.entries.len()
            .checked_mul(PLACEMENT_ROW_SIZE)
            .ok_or(PlacementError::Bounds("row byte count overflow"))?;
        let total_len = PLACEMENT_HEADER_SIZE
            .checked_add(rows_len)
            .ok_or(PlacementError::Bounds("file length overflow"))?;

        let mut out = Vec::with_capacity(total_len);
        out.extend_from_slice(&PLACEMENT_MAGIC);
        out.extend_from_slice(&PLACEMENT_VERSION.to_le_bytes());
        out.extend_from_slice(&self.cell_name_hash.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());

        for entry in self.entries {
            out.extend_from_slice(&entry.asset_id.to_le_bytes());
            out.extend_from_slice(&entry.flags.to_le_bytes());
            for value in entry.transform {
                out.extend_from_slice(&value.to_bits().to_le_bytes());
            }
            out.extend_from_slice(&entry.form_id.to_le_bytes());
        }
        debug_assert_eq!(out.len(), total_len);
        Ok(out)
    }
}

/// Borrowed PLC1 table. The header is decoded once; rows remain in the
/// caller's input slice and are decoded only when accessed.
#[derive(Debug)]
pub struct PlacementFile<'a> {
    version: u32,
    cell_name_hash: u64,
    ref_count: usize,
    rows: &'a [u8],
}

impl<'a> PlacementFile<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, PlacementError> {
        if bytes.len() < PLACEMENT_HEADER_SIZE {
            return Err(PlacementError::Bounds("truncated header"));
        }
        if bytes.get(0..4) != Some(PLACEMENT_MAGIC.as_slice()) {
            return Err(PlacementError::Magic);
        }

        let version = read_u32(bytes, 4);
        if version != PLACEMENT_VERSION {
            return Err(PlacementError::Version(version));
        }
        let cell_name_hash = read_u64(bytes, 8);
        let ref_count = read_u32(bytes, 16) as usize;
        let rows_len = ref_count
            .checked_mul(PLACEMENT_ROW_SIZE)
            .ok_or(PlacementError::Bounds("row byte count overflow"))?;
        let expected_len = PLACEMENT_HEADER_SIZE
            .checked_add(rows_len)
            .ok_or(PlacementError::Bounds("file length overflow"))?;
        if bytes.len() != expected_len {
            return Err(PlacementError::Bounds("row count does not match file length"));
        }

        Ok(Self {
            version,
            cell_name_hash,
            ref_count,
            rows: &bytes[PLACEMENT_HEADER_SIZE..],
        })
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn cell_name_hash(&self) -> u64 {
        self.cell_name_hash
    }

    pub fn len(&self) -> usize {
        self.ref_count
    }

    pub fn is_empty(&self) -> bool {
        self.ref_count == 0
    }

    pub fn get(&self, index: usize) -> Option<PlacementRecord<'a>> {
        if index >= self.ref_count {
            return None;
        }
        let start = index.checked_mul(PLACEMENT_ROW_SIZE)?;
        let end = start.checked_add(PLACEMENT_ROW_SIZE)?;
        self.rows.get(start..end).map(|bytes| PlacementRecord { bytes })
    }

    pub fn iter(&self) -> PlacementIter<'a> {
        PlacementIter {
            rows: self.rows,
            next_index: 0,
            count: self.ref_count,
        }
    }
}

/// One borrowed 60-byte PLC1 row.
#[derive(Debug, Clone, Copy)]
pub struct PlacementRecord<'a> {
    bytes: &'a [u8],
}

impl PlacementRecord<'_> {
    pub fn asset_id(&self) -> u32 {
        read_u32(self.bytes, 0)
    }

    pub fn flags(&self) -> u32 {
        read_u32(self.bytes, 4)
    }

    pub fn transform(&self) -> [f32; 12] {
        let mut transform = [0.0f32; 12];
        for (index, value) in transform.iter_mut().enumerate() {
            *value = f32::from_bits(read_u32(self.bytes, 8 + index * 4));
        }
        transform
    }

    pub fn form_id(&self) -> u32 {
        read_u32(self.bytes, 56)
    }
}

/// Allocation-free iterator over borrowed PLC1 rows.
pub struct PlacementIter<'a> {
    rows: &'a [u8],
    next_index: usize,
    count: usize,
}

impl<'a> Iterator for PlacementIter<'a> {
    type Item = PlacementRecord<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next_index >= self.count {
            return None;
        }
        let start = self.next_index.checked_mul(PLACEMENT_ROW_SIZE)?;
        let end = start.checked_add(PLACEMENT_ROW_SIZE)?;
        let bytes = self.rows.get(start..end)?;
        self.next_index += 1;
        Some(PlacementRecord { bytes })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.count.saturating_sub(self.next_index);
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for PlacementIter<'_> {}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn read_u64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
        bytes[offset + 4],
        bytes[offset + 5],
        bytes[offset + 6],
        bytes[offset + 7],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hand_built_empty_file() -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"PLC1");
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes
    }

    #[test]
    fn reads_hand_built_rows_without_repacking_them() {
        let transform = [
            1.0, 0.0, 0.0, 1024.0,
            0.0, 2.0, 0.0, -2048.0,
            0.0, 0.0, 3.0, 64.0,
        ];
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"PLC1");
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&0xAABB_CCDD_EEFF_0011u64.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&0x1234_5678u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        for value in transform as [f32; 12] {
            bytes.extend_from_slice(&value.to_bits().to_le_bytes());
        }
        bytes.extend_from_slice(&0x00AB_CDEFu32.to_le_bytes());

        let file = PlacementFile::parse(&bytes).unwrap();
        assert_eq!(file.version(), 1);
        assert_eq!(file.cell_name_hash(), 0xAABB_CCDD_EEFF_0011);
        assert_eq!(file.len(), 1);
        let row = file.get(0).unwrap();
        assert_eq!(row.asset_id(), 0x1234_5678);
        assert_eq!(row.flags(), 0);
        assert_eq!(row.transform(), transform);
        assert_eq!(row.form_id(), 0x00AB_CDEF);
        assert!(file.get(1).is_none());
        assert_eq!(file.iter().count(), 1);
    }

    #[test]
    fn writer_round_trips_multiple_placements_and_cell_name_hash() {
        let first = PlacementEntry {
            asset_id: 0x1234,
            flags: 0,
            transform: [1.0, 0.0, 0.0, 10.0, 0.0, 1.0, 0.0, 20.0, 0.0, 0.0, 1.0, 30.0],
            form_id: 0x0100_0001,
        };
        let second = PlacementEntry {
            asset_id: 0x5678,
            flags: 0x10,
            transform: [0.0, -1.0, 0.0, -10.0, 1.0, 0.0, 0.0, -20.0, 0.0, 0.0, 1.0, 5.0],
            form_id: 0x0100_0002,
        };
        let mut writer = PlacementWriter::new("GSDocMitchellHouse");
        writer.push(first);
        writer.push(second);
        assert_eq!(writer.len(), 2);

        let bytes = writer.build().unwrap();
        assert_eq!(bytes.len(), PLACEMENT_HEADER_SIZE + 2 * PLACEMENT_ROW_SIZE);
        let file = PlacementFile::parse(&bytes).unwrap();
        assert_eq!(file.cell_name_hash(), crate::fnv1a_hash("GSDocMitchellHouse"));
        assert_eq!(file.iter().map(|row| row.form_id()).collect::<Vec<_>>(), vec![first.form_id, second.form_id]);
        assert_eq!(file.get(0).unwrap().transform(), first.transform);
        assert_eq!(file.get(1).unwrap().asset_id(), second.asset_id);
        assert_eq!(file.get(1).unwrap().flags(), second.flags);
    }

    #[test]
    fn accepts_empty_table_and_rejects_bad_header_or_length() {
        let empty = hand_built_empty_file();
        let parsed = PlacementFile::parse(&empty).unwrap();
        assert!(parsed.is_empty());
        assert_eq!(parsed.cell_name_hash(), 0x1122_3344_5566_7788);

        let mut bad_magic = empty.clone();
        bad_magic[0] = b'X';
        assert_eq!(PlacementFile::parse(&bad_magic).unwrap_err(), PlacementError::Magic);

        let mut bad_version = empty.clone();
        bad_version[4..8].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(PlacementFile::parse(&bad_version).unwrap_err(), PlacementError::Version(2));

        let mut bad_count = empty.clone();
        bad_count[16..20].copy_from_slice(&1u32.to_le_bytes());
        assert!(matches!(PlacementFile::parse(&bad_count), Err(PlacementError::Bounds(_))));

        let mut trailing = empty;
        trailing.push(0);
        assert!(matches!(PlacementFile::parse(&trailing), Err(PlacementError::Bounds(_))));
    }
}
