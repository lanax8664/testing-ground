//!
//! The plugin format gives each GMST an `EDID` and a `DATA` subrecord. The
//! editor-ID prefix determines the value interpretation: `s` is a NUL-
//! terminated string, and `f` is an IEEE-754 `f32`. `i` values are signed
//! `i32`; per the project data convention, `b` values are kept as their
//! original `u32` bit pattern in `GmstValue::Bool`, and unrecognized prefixes
//! as raw `u32` values, so no source bits are discarded. fopdoc describes
//! non-`s`/`f` DATA generically as `int32`; the separate `b`/unknown-prefix
//! interpretation is intentionally conservative and preserves the raw bits.
//!
//! `GMS1` is deliberately simple to read without `esm` or heap allocation:
//!
//! ```text
//! Header (16 bytes):
//!   0..4    "GMS1"
//!   4..6    version, little-endian u16 (currently 1)
//!   6..8    entry size, little-endian u16 (currently 20)
//!   8..12   entry count, little-endian u32
//!   12..16  string-pool byte length, little-endian u32
//!
//! Entry (20 bytes each):
//!   0..4    name offset in the string pool, u32
//!   4..8    name byte length, u32
//!   8       value kind: 1=string, 2=f32, 3=i32, 4=bool-u32, 5=raw-u32
//!   9..12   reserved, must be zero
//!   12..16  value word A: string-pool offset for strings, raw bits otherwise
//!   16..20  value word B: string byte length for strings, zero otherwise
//!
//! The entry array immediately follows the header; the single UTF-8 string
//! pool follows the entry array. Both editor IDs and string values share that
//! pool. Entries are stable-sorted by ASCII-case-insensitive editor ID. The
//! view validates all ranges, UTF-8 strings, tags, reserved bytes, and ordering
//! before exposing zero-copy lookups. File sizes, entry counts, offsets and
//! lengths are limited to `u32::MAX` by this format.
//!
//! The FNV `DATA` string bytes are decoded by `esm::Subrecord::zstring`, which
//! applies the plugin format's Windows-1252 string decoding; GMS1 stores the
//! resulting Rust strings as UTF-8. No localized-string table is involved.
//!
//! Source: TES5Edit fopdoc, FalloutNV `GMST` record format:
//! <https://tes5edit.github.io/fopdoc/FalloutNV/Records/GMST.html>
//! `esm` API used here: nv-rs `crates/esm/src/{types,record,plugin}.rs`.

use crate::menu_eval::MenuEnvironment;
use std::cmp::Ordering;

const GMS1_MAGIC: &[u8; 4] = b"GMS1";
const GMS1_VERSION: u16 = 1;
const GMS1_HEADER_SIZE: usize = 16;
const GMS1_ENTRY_SIZE: usize = 20;

const KIND_STRING: u8 = 1;
const KIND_F32: u8 = 2;
const KIND_I32: u8 = 3;
const KIND_BOOL_U32: u8 = 4;
const KIND_RAW_U32: u8 = 5;

/// One GMST value, retaining the exact 32-bit payload for boolean/unknown
/// types. String values are decoded Windows-1252 text from the plugin.
#[derive(Debug, Clone, PartialEq)]
pub enum GmstValue {
    String(String),
    Float(f32),
    Int(i32),
    Bool(u32),
    Raw(u32),
}

/// A game setting keyed by its editor ID (for example `sAccept` or `fMove`).
#[derive(Debug, Clone, PartialEq)]
pub struct GmstEntry {
    pub name: String,
    pub value: GmstValue,
}

/// All GMST records from one plugin. The baker preserves source order here;
/// `encode_gms1` sorts the serialized copy for deterministic lookup.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GmstTable {
    pub entries: Vec<GmstEntry>,
}

/// Counts printed by the `gmst-bake` subcommand.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GmstCounts {
    pub strings: usize,
    pub floats: usize,
    pub ints: usize,
    pub bools: usize,
    pub raw: usize,
}

impl GmstTable {
    pub fn counts(&self) -> GmstCounts {
        let mut counts = GmstCounts::default();
        for entry in &self.entries {
            match &entry.value {
                GmstValue::String(_) => counts.strings += 1,
                GmstValue::Float(_) => counts.floats += 1,
                GmstValue::Int(_) => counts.ints += 1,
                GmstValue::Bool(_) => counts.bools += 1,
                GmstValue::Raw(_) => counts.raw += 1,
            }
        }
        counts
    }
}

/// Read every GMST record from a plugin.
///
/// A malformed GMST is an error rather than being silently omitted: the
/// baked table must not look complete when a source record could not be read.
pub fn read_gmst(plugin: &esm::Plugin) -> Result<GmstTable, String> {
    let gmst_type = esm::FourCC::new(b"GMST");
    let mut table = GmstTable::default();

    for (record_index, entry) in plugin.records_of_type(gmst_type).enumerate() {
        let record = plugin
            .record(entry)
            .map_err(|error| format!("failed to decode GMST record #{record_index}: {error}"))?;
        let name = record
            .editor_id()
            .ok_or_else(|| format!("GMST record #{record_index} has no EDID subrecord"))?;
        if name.is_empty() {
            return Err(format!("GMST record #{record_index} has an empty EDID"));
        }
        let data = record
            .get(esm::sig::DATA)
            .ok_or_else(|| format!("GMST '{name}' has no DATA subrecord"))?;

        let prefix = name
            .as_bytes()
            .first()
            .copied()
            .unwrap_or_default()
            .to_ascii_lowercase();
        let value = match prefix {
            b's' => GmstValue::String(data.zstring()),
            b'f' => GmstValue::Float(f32::from_bits(read_data_u32(&name, &data.data)?)),
            b'i' => GmstValue::Int(read_data_u32(&name, &data.data)? as i32),
            b'b' => GmstValue::Bool(read_data_u32(&name, &data.data)?),
            _ => GmstValue::Raw(read_data_u32(&name, &data.data)?),
        };
        table.entries.push(GmstEntry { name, value });
    }

    Ok(table)
}

fn read_data_u32(name: &str, data: &[u8]) -> Result<u32, String> {
    let bytes: [u8; 4] = data
        .get(..4)
        .ok_or_else(|| format!("GMST '{name}' DATA is {} bytes; expected at least 4", data.len()))?
        .try_into()
        .map_err(|_| format!("GMST '{name}' DATA is not a 4-byte value"))?;
    Ok(u32::from_le_bytes(bytes))
}

/// Encode a `GmstTable` in the compact, versioned GMS1 format.
///
/// This API follows the requested infallible signature. Inputs too large for
/// the format (more than `u32::MAX` entries or pool bytes) panic with a clear
/// message rather than silently truncating offsets.
pub fn encode_gms1(table: &GmstTable) -> Vec<u8> {
    let entry_count = u32::try_from(table.entries.len())
        .expect("GMS1 entry count exceeds u32::MAX");
    let mut sorted: Vec<&GmstEntry> = table.entries.iter().collect();
    sorted.sort_by(|left, right| cmp_ascii_case_insensitive(&left.name, &right.name));

    let mut records = Vec::with_capacity(sorted.len().saturating_mul(GMS1_ENTRY_SIZE));
    let mut pool = Vec::new();

    for entry in sorted {
        let name_offset = pool.len();
        pool.extend_from_slice(entry.name.as_bytes());
        let name_offset = as_u32(name_offset, "editor ID offset");
        let name_len = as_u32(entry.name.len(), "editor ID length");

        let (kind, value_a, value_b) = match &entry.value {
            GmstValue::String(value) => {
                let offset = pool.len();
                pool.extend_from_slice(value.as_bytes());
                (
                    KIND_STRING,
                    as_u32(offset, "string value offset"),
                    as_u32(value.len(), "string value length"),
                )
            }
            GmstValue::Float(value) => (KIND_F32, value.to_bits(), 0),
            GmstValue::Int(value) => (KIND_I32, *value as u32, 0),
            GmstValue::Bool(value) => (KIND_BOOL_U32, *value, 0),
            GmstValue::Raw(value) => (KIND_RAW_U32, *value, 0),
        };

        push_u32(&mut records, name_offset);
        push_u32(&mut records, name_len);
        records.push(kind);
        records.extend_from_slice(&[0, 0, 0]);
        push_u32(&mut records, value_a);
        push_u32(&mut records, value_b);
    }

    let pool_len = as_u32(pool.len(), "string pool length");
    let mut output = Vec::with_capacity(
        GMS1_HEADER_SIZE
            .saturating_add(records.len())
            .saturating_add(pool.len()),
    );
    output.extend_from_slice(GMS1_MAGIC);
    push_u16(&mut output, GMS1_VERSION);
    push_u16(&mut output, GMS1_ENTRY_SIZE as u16);
    push_u32(&mut output, entry_count);
    push_u32(&mut output, pool_len);
    output.extend_from_slice(&records);
    output.extend_from_slice(&pool);
    output
}

fn as_u32(value: usize, field: &str) -> u32 {
    u32::try_from(value).unwrap_or_else(|_| panic!("GMS1 {field} exceeds u32::MAX"))
}

fn push_u16(output: &mut Vec<u8>, value: u16) {
    output.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(output: &mut Vec<u8>, value: u32) {
    output.extend_from_slice(&value.to_le_bytes());
}

/// Borrowed GMS1 reader. Parsing validates the complete file once; lookups
/// then binary-search the sorted index and borrow string values from `bytes`.
#[derive(Debug, Clone, Copy)]
pub struct GmstView<'a> {
    bytes: &'a [u8],
    entries_offset: usize,
    pool_offset: usize,
    pool_len: usize,
    entry_count: usize,
}

#[derive(Debug, Clone, Copy)]
struct EntryView {
    kind: u8,
    value_a: u32,
    value_b: u32,
}

impl<'a> GmstView<'a> {
    /// Parse and validate a complete GMS1 blob without allocating.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, String> {
        if bytes.len() < GMS1_HEADER_SIZE {
            return Err(format!(
                "GMS1 header is truncated: {} bytes, expected {GMS1_HEADER_SIZE}",
                bytes.len()
            ));
        }
        if bytes.get(..4) != Some(&GMS1_MAGIC[..]) {
            return Err("invalid GMS1 magic".to_owned());
        }
        let version = read_u16(bytes, 4)?;
        if version != GMS1_VERSION {
            return Err(format!("unsupported GMS1 version {version}"));
        }
        let entry_size = read_u16(bytes, 6)? as usize;
        if entry_size != GMS1_ENTRY_SIZE {
            return Err(format!(
                "unsupported GMS1 entry size {entry_size}; expected {GMS1_ENTRY_SIZE}"
            ));
        }
        let entry_count = read_u32(bytes, 8)? as usize;
        let pool_len = read_u32(bytes, 12)? as usize;
        let entries_bytes = entry_count
            .checked_mul(GMS1_ENTRY_SIZE)
            .ok_or_else(|| "GMS1 entry array size overflows usize".to_owned())?;
        let pool_offset = GMS1_HEADER_SIZE
            .checked_add(entries_bytes)
            .ok_or_else(|| "GMS1 pool offset overflows usize".to_owned())?;
        let expected_len = pool_offset
            .checked_add(pool_len)
            .ok_or_else(|| "GMS1 total length overflows usize".to_owned())?;
        if expected_len != bytes.len() {
            return Err(format!(
                "GMS1 length mismatch: header describes {expected_len} bytes, file has {}",
                bytes.len()
            ));
        }

        let view = Self {
            bytes,
            entries_offset: GMS1_HEADER_SIZE,
            pool_offset,
            pool_len,
            entry_count,
        };
        let mut previous_name: Option<&str> = None;

        for index in 0..entry_count {
            let start = view.entry_start(index);
            let name_offset = read_u32(bytes, start)?;
            let name_len = read_u32(bytes, start + 4)?;
            let kind = *bytes
                .get(start + 8)
                .ok_or_else(|| "GMS1 entry kind is truncated".to_owned())?;
            let reserved = bytes
                .get(start + 9..start + 12)
                .ok_or_else(|| format!("GMS1 entry {index} reserved bytes are truncated"))?;
            if reserved[0] != 0 || reserved[1] != 0 || reserved[2] != 0 {
                return Err(format!("GMS1 entry {index} has nonzero reserved bytes"));
            }
            let value_a = read_u32(bytes, start + 12)?;
            let value_b = read_u32(bytes, start + 16)?;
            if !matches!(kind, KIND_STRING | KIND_F32 | KIND_I32 | KIND_BOOL_U32 | KIND_RAW_U32) {
                return Err(format!("GMS1 entry {index} has unknown value kind {kind}"));
            }

            let name_bytes = view.pool_slice(name_offset, name_len)?;
            if name_bytes.is_empty() {
                return Err(format!("GMS1 entry {index} has an empty editor ID"));
            }
            let name = std::str::from_utf8(name_bytes)
                .map_err(|_| format!("GMS1 entry {index} editor ID is not UTF-8"))?;
            let expected_kind = match name.as_bytes()[0].to_ascii_lowercase() {
                b's' => KIND_STRING,
                b'f' => KIND_F32,
                b'i' => KIND_I32,
                b'b' => KIND_BOOL_U32,
                _ => KIND_RAW_U32,
            };
            if kind != expected_kind {
                return Err(format!(
                    "GMS1 entry {index} kind {kind} does not match editor ID prefix in '{name}'"
                ));
            }
            if let Some(previous) = previous_name {
                if cmp_ascii_case_insensitive(previous, name) == Ordering::Greater {
                    return Err(format!("GMS1 entries are not sorted at entry {index}"));
                }
            }
            previous_name = Some(name);

            if kind == KIND_STRING {
                let value_bytes = view.pool_slice(value_a, value_b)?;
                std::str::from_utf8(value_bytes)
                    .map_err(|_| format!("GMS1 entry {index} string value is not UTF-8"))?;
            } else if value_b != 0 {
                return Err(format!("GMS1 numeric entry {index} has a nonzero second value word"));
            }
        }

        Ok(view)
    }

    /// Look up an `s`-prefixed setting, returning its UTF-8 string in-place.
    pub fn get_string(&self, name: &str) -> Option<&'a str> {
        let entry = self.find(name)?;
        if entry.kind != KIND_STRING {
            return None;
        }
        let bytes = self.pool_slice(entry.value_a, entry.value_b).ok()?;
        std::str::from_utf8(bytes).ok()
    }

    /// Look up an `f`-prefixed setting.
    pub fn get_f32(&self, name: &str) -> Option<f32> {
        let entry = self.find(name)?;
        (entry.kind == KIND_F32).then(|| f32::from_bits(entry.value_a))
    }

    /// Look up an `i`-prefixed setting.
    pub fn get_i32(&self, name: &str) -> Option<i32> {
        let entry = self.find(name)?;
        (entry.kind == KIND_I32).then_some(entry.value_a as i32)
    }

    /// Look up a `b`-prefixed setting as a boolean (`zero` is false).
    pub fn get_bool(&self, name: &str) -> Option<bool> {
        self.get_bool_raw(name).map(|value| value != 0)
    }

    /// Look up the exact stored `u32` for a `b`-prefixed setting.
    pub fn get_bool_raw(&self, name: &str) -> Option<u32> {
        let entry = self.find(name)?;
        (entry.kind == KIND_BOOL_U32).then_some(entry.value_a)
    }

    /// Look up an unclassified-prefix setting without discarding its raw bits.
    pub fn get_raw_u32(&self, name: &str) -> Option<u32> {
        let entry = self.find(name)?;
        (entry.kind == KIND_RAW_U32).then_some(entry.value_a)
    }

    /// Number of serialized settings.
    pub fn len(&self) -> usize {
        self.entry_count
    }

    pub fn is_empty(&self) -> bool {
        self.entry_count == 0
    }

    fn entry_start(&self, index: usize) -> usize {
        self.entries_offset + index * GMS1_ENTRY_SIZE
    }

    fn pool_slice(&self, offset: u32, len: u32) -> Result<&'a [u8], String> {
        let offset = offset as usize;
        let len = len as usize;
        let end = offset
            .checked_add(len)
            .ok_or_else(|| "GMS1 string-pool range overflows usize".to_owned())?;
        if end > self.pool_len {
            return Err(format!(
                "GMS1 string-pool range {offset}..{end} exceeds {} bytes",
                self.pool_len
            ));
        }
        let start = self.pool_offset + offset;
        let source: &'a [u8] = self.bytes;
        Ok(&source[start..start + len])
    }

    fn find(&self, name: &str) -> Option<EntryView> {
        // Lower-bound search returns the first entry if duplicate IDs occur.
        let mut low = 0usize;
        let mut high = self.entry_count;
        while low < high {
            let middle = low + (high - low) / 2;
            let start = self.entry_start(middle);
            let name_offset = read_u32(self.bytes, start).ok()?;
            let name_len = read_u32(self.bytes, start + 4).ok()?;
            let candidate_bytes = self.pool_slice(name_offset, name_len).ok()?;
            let candidate = std::str::from_utf8(candidate_bytes).ok()?;
            if cmp_ascii_case_insensitive(candidate, name) == Ordering::Less {
                low = middle + 1;
            } else {
                high = middle;
            }
        }
        if low >= self.entry_count {
            return None;
        }
        let start = self.entry_start(low);
        let name_offset = read_u32(self.bytes, start).ok()?;
        let name_len = read_u32(self.bytes, start + 4).ok()?;
        let candidate = std::str::from_utf8(self.pool_slice(name_offset, name_len).ok()?).ok()?;
        if cmp_ascii_case_insensitive(candidate, name) != Ordering::Equal {
            return None;
        }
        let kind = *self.bytes.get(start + 8)?;
        Some(EntryView {
            kind,
            value_a: read_u32(self.bytes, start + 12).ok()?,
            value_b: read_u32(self.bytes, start + 16).ok()?,
        })
    }
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let raw: [u8; 2] = bytes
        .get(offset..offset + 2)
        .ok_or_else(|| format!("truncated GMS1 u16 at byte {offset}"))?
        .try_into()
        .map_err(|_| format!("invalid GMS1 u16 at byte {offset}"))?;
    Ok(u16::from_le_bytes(raw))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let raw: [u8; 4] = bytes
        .get(offset..offset + 4)
        .ok_or_else(|| format!("truncated GMS1 u32 at byte {offset}"))?
        .try_into()
        .map_err(|_| format!("invalid GMS1 u32 at byte {offset}"))?;
    Ok(u32::from_le_bytes(raw))
}

fn cmp_ascii_case_insensitive(left: &str, right: &str) -> Ordering {
    left.bytes()
        .map(|byte| byte.to_ascii_lowercase())
        .cmp(right.bytes().map(|byte| byte.to_ascii_lowercase()))
}

/// MenuEnvironment adapter for the baked GMST string settings.
///
/// `MenuEnvironment::resolve_game_string` receives the entity body including
/// its leading dash (for example `-sAccept`); this adapter strips exactly that
/// marker and performs a case-insensitive lookup of `sAccept`.
pub struct GmstMenuEnvironment<'a> {
    pub gmst: GmstView<'a>,
}

impl MenuEnvironment for GmstMenuEnvironment<'_> {
    fn resolve_game_string(&self, entity: &str) -> Option<String> {
        let name = entity.strip_prefix('-')?;
        self.gmst.get_string(name).map(str::to_owned)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_table() -> GmstTable {
        GmstTable {
            entries: vec![
                GmstEntry {
                    name: "sAccept".to_owned(),
                    value: GmstValue::String("Accept".to_owned()),
                },
                GmstEntry {
                    name: "fMove".to_owned(),
                    value: GmstValue::Float(3.25),
                },
                GmstEntry {
                    name: "iCount".to_owned(),
                    value: GmstValue::Int(-12345),
                },
                GmstEntry {
                    name: "bEnabled".to_owned(),
                    value: GmstValue::Bool(1),
                },
                GmstEntry {
                    name: "xOpaque".to_owned(),
                    value: GmstValue::Raw(0xDEAD_BEEF),
                },
            ],
        }
    }

    #[test]
    fn encode_parse_round_trip_preserves_every_value_kind() {
        let table = fixture_table();
        let bytes = encode_gms1(&table);
        let view = GmstView::parse(&bytes).unwrap();

        assert_eq!(view.len(), 5);
        assert_eq!(view.get_string("sAccept"), Some("Accept"));
        assert_eq!(view.get_f32("fMove"), Some(3.25));
        assert_eq!(view.get_i32("iCount"), Some(-12345));
        assert_eq!(view.get_bool("bEnabled"), Some(true));
        assert_eq!(view.get_bool_raw("bEnabled"), Some(1));
        assert_eq!(view.get_raw_u32("xOpaque"), Some(0xDEAD_BEEF));
    }

    #[test]
    fn lookup_is_ascii_case_insensitive() {
        let bytes = encode_gms1(&fixture_table());
        let view = GmstView::parse(&bytes).unwrap();

        assert_eq!(view.get_string("SACCEPT"), Some("Accept"));
        assert_eq!(view.get_f32("FMOVE"), Some(3.25));
        assert_eq!(view.get_i32("icOUNT"), Some(-12345));
    }

    #[test]
    fn missing_names_and_wrong_type_accessors_return_none() {
        let bytes = encode_gms1(&fixture_table());
        let view = GmstView::parse(&bytes).unwrap();

        assert_eq!(view.get_string("sMissing"), None);
        assert_eq!(view.get_f32("sAccept"), None);
        assert_eq!(view.get_i32("fMove"), None);
        assert_eq!(view.get_bool("xOpaque"), None);
    }

    #[test]
    fn truncated_gms1_file_is_rejected() {
        let bytes = encode_gms1(&fixture_table());
        assert!(GmstView::parse(&bytes[..bytes.len() - 1]).is_err());
        assert!(GmstView::parse(&bytes[..GMS1_HEADER_SIZE - 1]).is_err());
    }

    #[test]
    fn game_string_entity_resolves_after_removing_the_leading_marker() {
        let bytes = encode_gms1(&fixture_table());
        let environment = GmstMenuEnvironment {
            gmst: GmstView::parse(&bytes).unwrap(),
        };

        assert_eq!(environment.resolve_game_string("-sAccept"), Some("Accept".to_owned()));
        assert_eq!(environment.resolve_game_string("sAccept"), None);
        assert_eq!(environment.resolve_game_string("-sMissing"), None);
    }

    #[test]
    fn empty_table_has_a_valid_header_and_no_entries() {
        let bytes = encode_gms1(&GmstTable::default());
        let view = GmstView::parse(&bytes).unwrap();
        assert!(view.is_empty());
    }

    #[test]
    fn parses_a_hand_built_empty_gms1_blob() {
        let bytes = [
            b'G', b'M', b'S', b'1', // magic
            1, 0, // version
            20, 0, // entry size
            0, 0, 0, 0, // entry count
            0, 0, 0, 0, // pool length
        ];
        let view = GmstView::parse(&bytes).unwrap();
        assert_eq!(view.len(), 0);
    }
}

