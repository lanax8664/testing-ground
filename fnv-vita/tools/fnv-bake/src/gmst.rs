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

use ui::menu_eval::MenuEnvironment;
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


/// A PE section's RVA range and its corresponding on-disk byte range.
#[derive(Debug, Clone, Copy)]
struct PeSection {
    name: [u8; 8],
    virtual_size: u32,
    virtual_address: u32,
    raw_size: u32,
    raw_offset: u32,
}

#[derive(Debug)]
struct PeGameSettingCandidate {
    vtable: u32,
    value: u32,
    name: String,
}

fn pe_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let end = at.checked_add(2)?;
    let raw = bytes.get(at..end)?;
    Some(u16::from_le_bytes([raw[0], raw[1]]))
}

fn pe_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let end = at.checked_add(4)?;
    let raw = bytes.get(at..end)?;
    Some(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
}

fn pe_section_name_is(section: &PeSection, name: &[u8]) -> bool {
    let end = section.name.iter().position(|byte| *byte == 0).unwrap_or(8);
    &section.name[..end] == name
}

/// Parse the PE32 image base and section table, rejecting every truncated
/// header/range before a caller can index into the executable bytes.
fn pe_sections(exe: &[u8]) -> Result<(u32, Vec<PeSection>), String> {
    let pe_at = pe_u32(exe, 0x3c)
        .ok_or_else(|| "invalid PE: DOS header has no e_lfanew".to_owned())? as usize;
    let signature_end = pe_at.checked_add(4)
        .ok_or_else(|| "invalid PE: header offset overflow".to_owned())?;
    if exe.get(pe_at..signature_end) != Some(&b"PE\0\0"[..]) {
        return Err("invalid PE: missing PE signature".to_owned());
    }

    let coff_at = signature_end;
    let section_count_at = coff_at.checked_add(2)
        .ok_or_else(|| "invalid PE: COFF field offset overflow".to_owned())?;
    let section_count = pe_u16(exe, section_count_at)
        .ok_or_else(|| "invalid PE: truncated COFF header".to_owned())? as usize;
    let optional_size_at = coff_at.checked_add(16)
        .ok_or_else(|| "invalid PE: COFF field offset overflow".to_owned())?;
    let optional_size = pe_u16(exe, optional_size_at)
        .ok_or_else(|| "invalid PE: truncated COFF optional-header size".to_owned())? as usize;
    let optional_at = coff_at.checked_add(20)
        .ok_or_else(|| "invalid PE: optional-header offset overflow".to_owned())?;
    if pe_u16(exe, optional_at) != Some(0x010b) {
        return Err("unsupported PE: expected 32-bit PE32 optional header".to_owned());
    }
    if optional_size < 32 {
        return Err("invalid PE: PE32 optional header is shorter than ImageBase field".to_owned());
    }
    let optional_end = optional_at.checked_add(optional_size)
        .ok_or_else(|| "invalid PE: optional-header range overflow".to_owned())?;
    if exe.get(optional_at..optional_end).is_none() {
        return Err("invalid PE: truncated optional header".to_owned());
    }
    let image_base_at = optional_at.checked_add(28)
        .ok_or_else(|| "invalid PE: ImageBase offset overflow".to_owned())?;
    let image_base = pe_u32(exe, image_base_at)
        .ok_or_else(|| "invalid PE: missing ImageBase".to_owned())?;
    let section_table = optional_end;
    let table_len = section_count.checked_mul(40)
        .ok_or_else(|| "invalid PE: section-table size overflow".to_owned())?;
    let table_end = section_table.checked_add(table_len)
        .ok_or_else(|| "invalid PE: section-table range overflow".to_owned())?;
    if exe.get(section_table..table_end).is_none() {
        return Err("invalid PE: truncated section table".to_owned());
    }

    let mut sections = Vec::with_capacity(section_count);
    for index in 0..section_count {
        let at = section_table + index * 40;
        let mut name = [0u8; 8];
        name.copy_from_slice(&exe[at..at + 8]);
        sections.push(PeSection {
            name,
            virtual_size: pe_u32(exe, at + 8).ok_or_else(|| "invalid PE: truncated section".to_owned())?,
            virtual_address: pe_u32(exe, at + 12).ok_or_else(|| "invalid PE: truncated section".to_owned())?,
            raw_size: pe_u32(exe, at + 16).ok_or_else(|| "invalid PE: truncated section".to_owned())?,
            raw_offset: pe_u32(exe, at + 20).ok_or_else(|| "invalid PE: truncated section".to_owned())?,
        });
    }
    Ok((image_base, sections))
}

/// Map an absolute PE virtual address to a file offset and the end of that
/// section's raw bytes. Zero-filled virtual tails are deliberately unmappable.
fn pe_map_va(exe: &[u8], image_base: u32, sections: &[PeSection], va: u32) -> Option<(usize, usize)> {
    let rva = va.checked_sub(image_base)?;
    for section in sections {
        let Some(delta) = rva.checked_sub(section.virtual_address) else { continue; };
        let virtual_span = section.virtual_size.max(section.raw_size);
        if delta >= virtual_span || delta >= section.raw_size {
            continue;
        }
        let raw_start = usize::try_from(section.raw_offset).ok()?;
        let raw_size = usize::try_from(section.raw_size).ok()?;
        let raw_end = raw_start.checked_add(raw_size)?;
        if exe.get(raw_start..raw_end).is_none() {
            continue;
        }
        let offset = raw_start.checked_add(usize::try_from(delta).ok()?)?;
        return Some((offset, raw_end));
    }
    None
}

fn pe_c_string<'a>(exe: &'a [u8], image_base: u32, sections: &[PeSection], va: u32) -> Option<&'a [u8]> {
    let (offset, raw_end) = pe_map_va(exe, image_base, sections, va)?;
    let bytes = exe.get(offset..raw_end)?;
    let nul = bytes.iter().position(|byte| *byte == 0)?;
    Some(&bytes[..nul])
}

/// Match `^[sfiub][A-Z][A-Za-z0-9_]{2,}$` without allocating or using regex.
fn is_game_setting_name(bytes: &[u8]) -> bool {
    if bytes.len() < 4 || !matches!(bytes[0], b's' | b'f' | b'i' | b'u' | b'b')
        || !bytes[1].is_ascii_uppercase()
    {
        return false;
    }
    bytes[2..].iter().all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
}

/// Read the static GameSetting table from an unencrypted Fallout3.exe PE32
/// image. The winning vtable is the one referenced by the most aligned
/// 12-byte `.data` records whose name pointers resolve to valid setting IDs.
/// Other `.data` tables (INI settings, etc.) are ignored by that majority rule.
pub fn read_exe_defaults(exe: &[u8]) -> Result<GmstTable, String> {
    let (image_base, sections) = pe_sections(exe)?;
    let data_section = sections.iter().find(|section| pe_section_name_is(section, b".data"));
    let Some(data_section) = data_section else {
        return Err("no GameSetting table found".to_owned());
    };
    let data_start = usize::try_from(data_section.raw_offset)
        .map_err(|_| "invalid PE: .data raw offset exceeds usize".to_owned())?;
    let data_size = usize::try_from(data_section.raw_size)
        .map_err(|_| "invalid PE: .data raw size exceeds usize".to_owned())?;
    let data_end = data_start.checked_add(data_size)
        .ok_or_else(|| "invalid PE: .data range overflow".to_owned())?;
    let data = exe.get(data_start..data_end)
        .ok_or_else(|| "invalid PE: .data raw bytes are truncated".to_owned())?;
    if data.len() < 12 {
        return Err("no GameSetting table found".to_owned());
    }

    let mut candidates = Vec::<PeGameSettingCandidate>::new();
    let mut vtable_counts = Vec::<(u32, usize)>::new();
    for at in (0..=data.len() - 12).step_by(4) {
        let vtable = u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
        let value = u32::from_le_bytes([data[at + 4], data[at + 5], data[at + 6], data[at + 7]]);
        let name_ptr = u32::from_le_bytes([data[at + 8], data[at + 9], data[at + 10], data[at + 11]]);
        let Some(name_bytes) = pe_c_string(exe, image_base, &sections, name_ptr) else {
            continue;
        };
        if !is_game_setting_name(name_bytes) {
            continue;
        }
        let Ok(name) = std::str::from_utf8(name_bytes) else {
            continue;
        };
        candidates.push(PeGameSettingCandidate { vtable, value, name: name.to_owned() });
        if let Some((_, count)) = vtable_counts.iter_mut().find(|(candidate, _)| *candidate == vtable) {
            *count += 1;
        } else {
            vtable_counts.push((vtable, 1));
        }
    }

    let mut winning_vtable = None;
    let mut winning_count = 0usize;
    for (vtable, count) in vtable_counts {
        if count > winning_count {
            winning_vtable = Some(vtable);
            winning_count = count;
        }
    }
    let Some(winning_vtable) = winning_vtable else {
        return Err("no GameSetting table found".to_owned());
    };

    let mut table = GmstTable::default();
    for candidate in candidates.into_iter().filter(|entry| entry.vtable == winning_vtable) {
        let value = match candidate.name.as_bytes()[0] {
            b's' => {
                let bytes = if candidate.value == 0 {
                    &[][..]
                } else {
                    pe_c_string(exe, image_base, &sections, candidate.value).ok_or_else(|| {
                        format!("GameSetting '{}' has an unmappable or unterminated string value", candidate.name)
                    })?
                };
                GmstValue::String(String::from_utf8_lossy(bytes).into_owned())
            }
            b'f' => GmstValue::Float(f32::from_bits(candidate.value)),
            b'i' => GmstValue::Int(candidate.value as i32),
            b'b' => GmstValue::Bool(candidate.value),
            b'u' => GmstValue::Raw(candidate.value),
            _ => continue,
        };
        table.entries.push(GmstEntry { name: candidate.name, value });
    }
    if table.entries.is_empty() {
        return Err("no GameSetting table found".to_owned());
    }
    Ok(table)
}
const FNV_CPP_INIT_BEGIN: u32 = 0x00fd_f4a4;
const FNV_CPP_INIT_END: u32 = 0x0101_13c0;
const FNV_SETTING_CONSTRUCTOR: u32 = 0x0040_c150;
const FNV_SETTING_INIT_PREFIX_LEN: usize = 20;

#[derive(Debug, Clone, Copy)]
struct FnvSettingInit {
    this: u32,
    name: u32,
    default: u32,
}

fn pe_va_in_section(image_base: u32, section: &PeSection, va: u32) -> bool {
    let Some(rva) = va.checked_sub(image_base) else {
        return false;
    };
    let Some(delta) = rva.checked_sub(section.virtual_address) else {
        return false;
    };
    delta < section.virtual_size.max(section.raw_size)
}

/// Recognize the `Setting` initializer prefix represented by nv-rs as an
/// `object` row with constructor 0040C150 and two `Word` arguments:
/// PUSH default; PUSH name; MOV ECX,this; CALL 0040C150.
/// Returns arguments in constructor order, not x86 push order.
fn read_fnv_setting_init(
    exe: &[u8],
    image_base: u32,
    sections: &[PeSection],
    text: &PeSection,
    entry: u32,
) -> Option<FnvSettingInit> {
    if !pe_va_in_section(image_base, text, entry) {
        return None;
    }
    let (offset, raw_end) = pe_map_va(exe, image_base, sections, entry)?;
    let prefix_end = offset.checked_add(FNV_SETTING_INIT_PREFIX_LEN)?;
    if prefix_end > raw_end {
        return None;
    }
    let code = exe.get(offset..prefix_end)?;
    if code[0] != 0x68 || code[5] != 0x68 || code[10] != 0xb9 || code[15] != 0xe8 {
        return None;
    }

    let default = pe_u32(code, 1)?;
    let name = pe_u32(code, 6)?;
    let this = pe_u32(code, 11)?;
    let displacement = i32::from_le_bytes(code[16..20].try_into().ok()?);
    let call_next = entry.checked_add(FNV_SETTING_INIT_PREFIX_LEN as u32)?;
    let target = i64::from(call_next) + i64::from(displacement);
    if target != i64::from(FNV_SETTING_CONSTRUCTOR) {
        return None;
    }
    Some(FnvSettingInit { this, name, default })
}

fn parse_fnv_setting_i32(text: &str) -> Option<i32> {
    if let Ok(value) = text.trim().parse::<i32>() {
        return Some(value);
    }
    let value = text.trim().parse::<f64>().ok()?;
    if !value.is_finite()
        || value.fract() != 0.0
        || value < i32::MIN as f64
        || value > i32::MAX as f64
    {
        return None;
    }
    Some(value as i32)
}

/// Read FNV's constructor-created GameSettings from the C++ `_initterm`
/// pointer table. This is separate from `read_exe_defaults`, which reads the
/// older Fallout 3 `.data` table. Only string/float/int `Setting`s are emitted.
pub fn read_fnv_static_defaults(exe: &[u8]) -> Result<GmstTable, String> {
    let (image_base, sections) = pe_sections(exe)?;
    if image_base != 0x0040_0000 {
        return Err(format!(
            "unsupported FNV executable image base {image_base:08X}; expected 00400000"
        ));
    }
    let text = sections
        .iter()
        .find(|section| pe_section_name_is(section, b".text"))
        .ok_or_else(|| "FNV executable has no .text section".to_owned())?;
    let rdata = sections
        .iter()
        .find(|section| pe_section_name_is(section, b".rdata"))
        .ok_or_else(|| "FNV executable has no .rdata section".to_owned())?;
    let data = sections
        .iter()
        .find(|section| pe_section_name_is(section, b".data"))
        .ok_or_else(|| "FNV executable has no .data section".to_owned())?;

    let table_len = usize::try_from(FNV_CPP_INIT_END - FNV_CPP_INIT_BEGIN)
        .map_err(|_| "invalid FNV initializer table length".to_owned())?;
    let (table_offset, rdata_raw_end) = pe_map_va(exe, image_base, &sections, FNV_CPP_INIT_BEGIN)
        .ok_or_else(|| "FNV C++ initializer table is not mapped in .rdata".to_owned())?;
    let table_end = table_offset
        .checked_add(table_len)
        .ok_or_else(|| "FNV C++ initializer table range overflow".to_owned())?;
    if !pe_va_in_section(image_base, rdata, FNV_CPP_INIT_BEGIN)
        || !pe_va_in_section(image_base, rdata, FNV_CPP_INIT_END - 1)
        || table_end > rdata_raw_end
        || exe.get(table_offset..table_end).is_none()
    {
        return Err("FNV C++ initializer table is truncated or outside .rdata".to_owned());
    }

    let mut table = GmstTable::default();
    for slot in (table_offset..table_end).step_by(4) {
        let Some(entry) = pe_u32(exe, slot) else {
            return Err("truncated FNV C++ initializer pointer".to_owned());
        };
        if entry == 0 {
            continue;
        }
        let Some(init) = read_fnv_setting_init(exe, image_base, &sections, text, entry) else {
            continue;
        };
        if !pe_va_in_section(image_base, data, init.this)
            || !pe_va_in_section(image_base, rdata, init.name)
            || (init.default != 0 && !pe_va_in_section(image_base, rdata, init.default))
        {
            continue;
        }
        let Some(name_bytes) = pe_c_string(exe, image_base, &sections, init.name) else {
            continue;
        };
        if !is_game_setting_name(name_bytes) || !matches!(name_bytes[0], b's' | b'f' | b'i') {
            continue;
        }
        let name = std::str::from_utf8(name_bytes)
            .map_err(|_| format!("FNV Setting initializer {entry:08X} has a non-UTF-8 name"))?
            .to_owned();
        if table.entries.iter().any(|existing| existing.name.eq_ignore_ascii_case(&name)) {
            continue;
        }

        let default_bytes: &[u8] = if init.default == 0 {
            &[]
        } else {
            pe_c_string(exe, image_base, &sections, init.default).ok_or_else(|| {
                format!("FNV Setting '{name}' has an unmappable or unterminated default string")
            })?
        };
        let value = match name_bytes[0] {
            b's' => GmstValue::String(String::from_utf8_lossy(default_bytes).into_owned()),
            b'f' => {
                let text = std::str::from_utf8(default_bytes)
                    .map_err(|_| format!("FNV float Setting '{name}' has a non-UTF-8 default"))?;
                let value = text.trim().parse::<f32>().map_err(|error| {
                    format!("FNV float Setting '{name}' has invalid default '{text}': {error}")
                })?;
                GmstValue::Float(value)
            }
            b'i' => {
                let text = std::str::from_utf8(default_bytes)
                    .map_err(|_| format!("FNV int Setting '{name}' has a non-UTF-8 default"))?;
                let value = parse_fnv_setting_i32(text).ok_or_else(|| {
                    format!("FNV int Setting '{name}' has invalid default '{text}'")
                })?;
                GmstValue::Int(value)
            }
            _ => continue,
        };
        table.entries.push(GmstEntry { name, value });
    }

    if table.entries.is_empty() {
        return Err(format!(
            "no FNV Setting initializers found in {FNV_CPP_INIT_BEGIN:08X}..{FNV_CPP_INIT_END:08X}"
        ));
    }
    Ok(table)
}
fn decode_tsv_escapes(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('\\') => out.push('\\'),
            Some(other) => { out.push('\\'); out.push(other); }
            None => out.push('\\'),
        }
    }
    out
}

fn parse_tsv_u32(value: &str, line_number: usize, field: &str) -> Result<u32, String> {
    let value = value.trim();
    if let Some(hex) = value.strip_prefix("0x").or_else(|| value.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16)
            .map_err(|error| format!("GMST TSV line {line_number}: invalid {field} '{value}': {error}"))
    } else {
        value.parse::<u32>()
            .map_err(|error| format!("GMST TSV line {line_number}: invalid {field} '{value}': {error}"))
    }
}

/// Read a tab-separated defaults overlay. Each non-comment line is
/// `name<TAB>type<TAB>default<TAB>source`; source is retained by the input
/// format for provenance but is not part of the runtime GMS1 entry.
/// String defaults support `\\t`, `\\n`, `\\r` and `\\\\` escapes.
pub fn read_defaults_tsv(text: &str) -> Result<GmstTable, String> {
    let mut table = GmstTable::default();
    for (zero_line, raw_line) in text.lines().enumerate() {
        let line_number = zero_line + 1;
        let line = raw_line.trim_end_matches('\r');
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let columns: Vec<&str> = line.split('\t').collect();
        if columns.len() != 4 {
            return Err(format!("GMST TSV line {line_number}: expected four tab-separated columns"));
        }
        let name = columns[0].trim();
        let kind = columns[1].trim().to_ascii_lowercase();
        let default = columns[2];
        if !is_game_setting_name(name.as_bytes()) {
            return Err(format!("GMST TSV line {line_number}: invalid GameSetting name '{name}'"));
        }
        let (prefix, value) = match kind.as_str() {
            "s" | "string" => (b's', GmstValue::String(decode_tsv_escapes(default))),
            "f" | "float" | "f32" => {
                let parsed = default.trim().parse::<f32>().map_err(|error| {
                    format!("GMST TSV line {line_number}: invalid f32 default '{}': {error}", default.trim())
                })?;
                (b'f', GmstValue::Float(parsed))
            }
            "i" | "int" | "i32" => {
                // c-178: the GECK wiki table writes integer settings as "60.000000"; accept a whole-number float too
                let text = default.trim();
                let parsed = match text.parse::<i32>() {
                    Ok(v) => v,
                    Err(error) => match text.parse::<f64>() {
                        Ok(f) if f.fract() == 0.0 && f >= i32::MIN as f64 && f <= i32::MAX as f64 => f as i32,
                        _ => return Err(format!("GMST TSV line {line_number}: invalid i32 default '{text}': {error}")),
                    },
                };
                (b'i', GmstValue::Int(parsed))
            }
            "b" | "bool" => {
                let parsed = match default.trim().to_ascii_lowercase().as_str() {
                    "true" => 1,
                    "false" => 0,
                    other => parse_tsv_u32(other, line_number, "bool/u32 default")?,
                };
                (b'b', GmstValue::Bool(parsed))
            }
            "u" | "uint" | "u32" | "raw" => {
                let parsed = parse_tsv_u32(default, line_number, "u32 default")?;
                (b'u', GmstValue::Raw(parsed))
            }
            _ => return Err(format!("GMST TSV line {line_number}: unsupported type '{}'", columns[1].trim())),
        };
        if name.as_bytes()[0] != prefix {
            return Err(format!("GMST TSV line {line_number}: type '{}' does not match name '{name}'", columns[1].trim()));
        }
        table.entries.push(GmstEntry { name: name.to_owned(), value });
    }
    Ok(table)
}
/// Remove a TOML comment without treating a `#` inside a basic string as a comment.
fn strip_toml_comment(line: &str) -> &str {
    let mut quoted = false;
    let mut escaped = false;
    for (index, ch) in line.char_indices() {
        if quoted {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                quoted = false;
            }
        } else if ch == '"' {
            quoted = true;
        } else if ch == '#' {
            return &line[..index];
        }
    }
    line
}

fn parse_toml_hex_escape(
    chars: &mut std::str::Chars<'_>,
    digits: usize,
    line_number: usize,
    name: &str,
) -> Result<char, String> {
    let mut value = 0u32;
    for _ in 0..digits {
        let digit = chars.next().and_then(|ch| ch.to_digit(16)).ok_or_else(|| {
            format!("GMST TOML line {line_number} ({name}): invalid Unicode escape")
        })?;
        value = (value << 4) | digit;
    }
    char::from_u32(value).ok_or_else(|| {
        format!("GMST TOML line {line_number} ({name}): invalid Unicode scalar value")
    })
}

fn parse_toml_basic_string(text: &str, line_number: usize, name: &str) -> Result<String, String> {
    let mut chars = text.chars();
    if chars.next() != Some('"') {
        return Err(format!("GMST TOML line {line_number} ({name}): expected a quoted string"));
    }
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                if chars.any(|tail| !tail.is_whitespace()) {
                    return Err(format!("GMST TOML line {line_number} ({name}): trailing text after string"));
                }
                return Ok(out);
            }
            '\\' => {
                let escaped = chars.next().ok_or_else(|| {
                    format!("GMST TOML line {line_number} ({name}): incomplete string escape")
                })?;
                match escaped {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    'u' => out.push(parse_toml_hex_escape(&mut chars, 4, line_number, name)?),
                    'U' => out.push(parse_toml_hex_escape(&mut chars, 8, line_number, name)?),
                    _ => return Err(format!(
                        "GMST TOML line {line_number} ({name}): unsupported string escape \\{escaped}"
                    )),
                }
            }
            control if control.is_control() => {
                return Err(format!("GMST TOML line {line_number} ({name}): control character in string"));
            }
            other => out.push(other),
        }
    }
    Err(format!("GMST TOML line {line_number} ({name}): unterminated string"))
}

/// Read the flat `name = value` TOML subset used by `data/gmst_defaults.toml`.
/// The GameSetting prefix is authoritative for the value kind: `s`, `f`, `i`,
/// or `b`. Strings use TOML basic-string quoting and escapes; tables/arrays are
/// deliberately rejected because GMST defaults are scalar values.
pub fn read_defaults_toml(text: &str) -> Result<GmstTable, String> {
    let mut table = GmstTable::default();
    for (zero_line, raw_line) in text.lines().enumerate() {
        let line_number = zero_line + 1;
        let line = strip_toml_comment(raw_line.trim_end_matches('\r')).trim();
        if line.is_empty() {
            continue;
        }
        let (raw_name, raw_value) = line.split_once('=').ok_or_else(|| {
            format!("GMST TOML line {line_number}: expected `name = value`")
        })?;
        let name = raw_name.trim();
        if !is_game_setting_name(name.as_bytes()) {
            return Err(format!("GMST TOML line {line_number}: invalid GameSetting name '{name}'"));
        }
        if table.entries.iter().any(|entry: &GmstEntry| entry.name.eq_ignore_ascii_case(name)) {
            return Err(format!("GMST TOML line {line_number}: duplicate GameSetting '{name}'"));
        }
        let value_text = raw_value.trim();
        let value = match name.as_bytes()[0] {
            b's' => GmstValue::String(parse_toml_basic_string(value_text, line_number, name)?),
            b'f' => {
                let parsed = value_text.parse::<f32>().map_err(|error| {
                    format!("GMST TOML line {line_number} ({name}): invalid f32 '{value_text}': {error}")
                })?;
                if !parsed.is_finite() {
                    return Err(format!("GMST TOML line {line_number} ({name}): f32 must be finite"));
                }
                GmstValue::Float(parsed)
            }
            b'i' => GmstValue::Int(value_text.parse::<i32>().map_err(|error| {
                format!("GMST TOML line {line_number} ({name}): invalid i32 '{value_text}': {error}")
            })?),
            b'b' => GmstValue::Bool(match value_text {
                "true" => 1,
                "false" => 0,
                _ => return Err(format!("GMST TOML line {line_number} ({name}): expected true or false")),
            }),
            _ => return Err(format!("GMST TOML line {line_number}: unsupported GameSetting prefix in '{name}'")),
        };
        table.entries.push(GmstEntry { name: name.to_owned(), value });
    }
    Ok(table)
}

/// Merge ordered sources. A later layer replaces an earlier entry with the
/// same ASCII-case-insensitive editor ID; new entries append in layer order.
pub fn merge(layers: &[GmstTable]) -> GmstTable {
    let mut merged = GmstTable::default();
    for layer in layers {
        for incoming in &layer.entries {
            if let Some(existing) = merged.entries.iter_mut()
                .find(|entry| entry.name.eq_ignore_ascii_case(&incoming.name))
            {
                *existing = incoming.clone();
            } else {
                merged.entries.push(incoming.clone());
            }
        }
    }
    merged
}

#[cfg(test)]
mod defaults_tests {
    use super::*;

    fn put_u16(bytes: &mut [u8], at: usize, value: u16) {
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn c_string(bytes: &mut [u8], at: usize, value: &str) {
        bytes[at..at + value.len()].copy_from_slice(value.as_bytes());
        bytes[at + value.len()] = 0;
    }
    fn section(bytes: &mut [u8], at: usize, name: &[u8; 8], va: u32, raw: u32) {
        bytes[at..at + 8].copy_from_slice(name);
        put_u32(bytes, at + 8, 0x100);
        put_u32(bytes, at + 12, va);
        put_u32(bytes, at + 16, 0x100);
        put_u32(bytes, at + 20, raw);
    }

    fn synthetic_pe() -> Vec<u8> {
        let mut exe = vec![0u8; 0x500];
        put_u32(&mut exe, 0x3c, 0x80); // e_lfanew
        exe[0x80..0x84].copy_from_slice(b"PE\0\0");
        put_u16(&mut exe, 0x86, 2); // NumberOfSections
        put_u16(&mut exe, 0x94, 0x00e0); // SizeOfOptionalHeader
        let optional = 0x98;
        put_u16(&mut exe, optional, 0x010b); // PE32
        put_u32(&mut exe, optional + 28, 0x0040_0000); // ImageBase
        let sections = optional + 0x00e0;
        section(&mut exe, sections, b".data\0\0\0", 0x1000, 0x200);
        section(&mut exe, sections + 40, b".rdata\0\0", 0x2000, 0x300);

        // Three records from the dominant GameSetting vtable and one decoy.
        // The name pointers and string value pointer are absolute VAs.
        let dominant = 0x0040_3000;
        let decoy = 0x0040_3010;
        let records = [
            (dominant, 0x0040_2010, 0x0040_2000),
            (dominant, 72, 0x0040_2020),
            (dominant, 5.0f32.to_bits(), 0x0040_2040),
            (decoy, 1, 0x0040_2070),
        ];
        for (index, (vtable, value, name)) in records.into_iter().enumerate() {
            let at = 0x200 + index * 12;
            put_u32(&mut exe, at, vtable);
            put_u32(&mut exe, at + 4, value);
            put_u32(&mut exe, at + 8, name);
        }
        c_string(&mut exe, 0x300, "sAccept");
        c_string(&mut exe, 0x310, "Accept");
        c_string(&mut exe, 0x320, "iHoursToRespawnCell");
        c_string(&mut exe, 0x340, "fActorStrengthEncumbranceMult");
        c_string(&mut exe, 0x370, "bDecoy");
        exe
    }

    #[test]
    fn pe_reader_selects_the_largest_vtable_and_decodes_each_value_kind() {
        let exe = synthetic_pe();
        let table = read_exe_defaults(&exe).unwrap();
        assert_eq!(table.entries.len(), 3);
        assert_eq!(table.entries[0], GmstEntry {
            name: "sAccept".to_owned(), value: GmstValue::String("Accept".to_owned()),
        });
        assert_eq!(table.entries[1], GmstEntry {
            name: "iHoursToRespawnCell".to_owned(), value: GmstValue::Int(72),
        });
        assert_eq!(table.entries[2], GmstEntry {
            name: "fActorStrengthEncumbranceMult".to_owned(), value: GmstValue::Float(5.0),
        });
    }

    #[test]
    fn pe_reader_rejects_junk_and_encrypted_or_unrecognized_images_cleanly() {
        assert!(read_exe_defaults(&[]).is_err());
        let mut pe = synthetic_pe();
        // Remove all candidate name strings while retaining a valid PE layout.
        pe[0x300..0x400].fill(0);
        assert_eq!(read_exe_defaults(&pe).unwrap_err(), "no GameSetting table found");
    }

    #[test]
    fn tsv_reader_handles_comments_types_and_string_escapes() {
        let text = concat!(
            "# defaults from a text overlay\n",
            "\n",
            "sGreeting\tstring\tHello\\tworld\\nnext\towner-note\n",
            "fSpeed\tf32\t1.25\towner-note\n",
            "iCount\tint\t-12\towner-note\n",
            "bEnabled\tbool\ttrue\towner-note\n",
            "uMask\tuint\t0xFFFFFFFF\towner-note\n",
        );
        let table = read_defaults_tsv(text).unwrap();
        assert_eq!(table.entries.len(), 5);
        assert_eq!(table.entries[0].value, GmstValue::String("Hello\tworld\nnext".to_owned()));
        assert_eq!(table.entries[1].value, GmstValue::Float(1.25));
        assert_eq!(table.entries[2].value, GmstValue::Int(-12));
        assert_eq!(table.entries[3].value, GmstValue::Bool(1));
        assert_eq!(table.entries[4].value, GmstValue::Raw(u32::MAX));
    }
    #[test]
    fn toml_reader_uses_prefix_types_and_preserves_hash_inside_basic_strings() {
        let table = read_defaults_toml(concat!(
            "# header comment\n",
            "sGreeting = \"Hi # there\" # trailing comment\n",
            "fSpeed = 1.25\n",
            "iCount = -12\n",
            "bEnabled = true\n",
        )).unwrap();
        assert_eq!(table.entries.len(), 4);
        assert_eq!(table.entries[0].value, GmstValue::String("Hi # there".to_owned()));
        assert_eq!(table.entries[1].value, GmstValue::Float(1.25));
        assert_eq!(table.entries[2].value, GmstValue::Int(-12));
        assert_eq!(table.entries[3].value, GmstValue::Bool(1));
    }
    #[test]
    fn shipped_default_table_matches_the_checked_in_production_inventory() {
        let table = read_defaults_toml(include_str!("../data/gmst_defaults.toml")).unwrap();
        let counts = table.counts();
        assert_eq!(table.entries.len(), 64);
        assert_eq!(counts.strings, 24);
        assert_eq!(counts.floats, 39);
        assert_eq!(counts.ints, 1);
        let has = |name: &str| table.entries.iter().any(|entry| entry.name == name);
        assert!(has("sContinue"));
        assert!(has("sInventoryDamageResistance"));
        assert!(has("sPCMenuHintX"));
        assert!(has("fAVDActionPointsBase"));
        assert!(has("fAVDSkillSurvivalBase"));
        assert!(has("fMaxArmorRating"));
        assert!(has("iActivatePickLength"));
        assert!(!has("fNoticeTextTimePerCharacter"));
        assert!(!has("iCapsLimit"));
    }
    #[test]
    fn esm_layer_overrides_documented_toml_defaults() {
        let defaults = read_defaults_toml(include_str!("../data/gmst_defaults.toml")).unwrap();
        let esm = GmstTable { entries: vec![
            GmstEntry { name: "sContinue".to_owned(), value: GmstValue::String("Continue (ESM)".to_owned()) },
            GmstEntry { name: "fAVDActionPointsBase".to_owned(), value: GmstValue::Float(71.0) },
        ] };
        let merged = merge(&[defaults, esm]);
        let continue_value = merged.entries.iter()
            .find(|entry| entry.name.eq_ignore_ascii_case("sContinue")).unwrap();
        let action_points = merged.entries.iter()
            .find(|entry| entry.name.eq_ignore_ascii_case("fAVDActionPointsBase")).unwrap();
        assert_eq!(continue_value.value, GmstValue::String("Continue (ESM)".to_owned()));
        assert_eq!(action_points.value, GmstValue::Float(71.0));
    }
    #[test]
    fn previous_sources_build_menu_gmst_without_optional_fnv_exe_layer() {
        // FO3 executable defaults are the first pre-existing layer.
        let fo3 = GmstTable {
            entries: vec![
                GmstEntry {
                    name: "sAccept".to_owned(),
                    value: GmstValue::String("Accept".to_owned()),
                },
            ],
        };
        // The FNV defaults list is the second pre-existing layer.
        let fnv_list = read_defaults_tsv(concat!(
            "sTargetTypeTake\tstring\tTake\tFNV defaults list\n",
            "sTargetTypeTalk\tstring\tTalk\tFNV defaults list\n",
            "sTargetTypeOpen\tstring\tOpen\tFNV defaults list\n",
        ))
        .unwrap();
        // ESM values remain the final override layer.
        let esm = GmstTable {
            entries: vec![GmstEntry {
                name: "sTargetTypeTake".to_owned(),
                value: GmstValue::String("Take (ESM override)".to_owned()),
            }],
        };

        // Deliberately omit the optional FalloutNV.exe initializer layer.
        let merged = merge(&[fo3, fnv_list, esm]);
        for required in ["sTargetTypeTake", "sTargetTypeTalk", "sTargetTypeOpen"] {
            assert!(merged.entries.iter().any(|entry| {
                entry.name.eq_ignore_ascii_case(required)
                    && matches!(&entry.value, GmstValue::String(_))
            }), "missing {required}");
        }
        assert!(merged.entries.iter().any(|entry| entry.name == "sAccept"));
        let take = merged.entries.iter()
            .find(|entry| entry.name.eq_ignore_ascii_case("sTargetTypeTake"))
            .unwrap();
        assert_eq!(take.value, GmstValue::String("Take (ESM override)".to_owned()));
    }

    #[test]
    fn merge_uses_later_layers_and_case_insensitive_names() {
        let first = GmstTable { entries: vec![
            GmstEntry { name: "sAccept".to_owned(), value: GmstValue::String("Default".to_owned()) },
            GmstEntry { name: "fSpeed".to_owned(), value: GmstValue::Float(1.0) },
        ] };
        let second = GmstTable { entries: vec![
            GmstEntry { name: "SACCEPT".to_owned(), value: GmstValue::String("Overlay".to_owned()) },
        ] };
        let esm = GmstTable { entries: vec![
            GmstEntry { name: "sAccept".to_owned(), value: GmstValue::String("ESM".to_owned()) },
            GmstEntry { name: "iCount".to_owned(), value: GmstValue::Int(4) },
        ] };
        let merged = merge(&[first, second, esm]);
        assert_eq!(merged.entries.len(), 3);
        assert_eq!(merged.entries[0].value, GmstValue::String("ESM".to_owned()));
        assert_eq!(merged.entries[1].value, GmstValue::Float(1.0));
        assert_eq!(merged.entries[2].value, GmstValue::Int(4));
    }

    fn section_sized(
        bytes: &mut [u8],
        at: usize,
        name: &[u8; 8],
        va: u32,
        virtual_size: u32,
        raw_size: u32,
        raw_offset: u32,
    ) {
        bytes[at..at + 8].copy_from_slice(name);
        put_u32(bytes, at + 8, virtual_size);
        put_u32(bytes, at + 12, va);
        put_u32(bytes, at + 16, raw_size);
        put_u32(bytes, at + 20, raw_offset);
    }

    fn fnv_rdata_offset(va: u32) -> usize {
        0x1400 + (va - 0x00fd_0000) as usize
    }

    fn write_fnv_setting_init(
        exe: &mut [u8],
        file_offset: usize,
        entry_va: u32,
        this: u32,
        name: u32,
        default: u32,
        target: u32,
    ) {
        exe[file_offset] = 0x68; // PUSH default (last cdecl argument first)
        put_u32(exe, file_offset + 1, default);
        exe[file_offset + 5] = 0x68; // PUSH name
        put_u32(exe, file_offset + 6, name);
        exe[file_offset + 10] = 0xb9; // MOV ECX,this
        put_u32(exe, file_offset + 11, this);
        exe[file_offset + 15] = 0xe8; // CALL rel32
        let next = entry_va + FNV_SETTING_INIT_PREFIX_LEN as u32;
        let displacement = (i64::from(target) - i64::from(next)) as i32;
        exe[file_offset + 16..file_offset + 20]
            .copy_from_slice(&displacement.to_le_bytes());
    }

    fn synthetic_fnv_init_pe() -> Vec<u8> {
        let mut exe = vec![0u8; 0x72400];
        put_u32(&mut exe, 0x3c, 0x80);
        exe[0x80..0x84].copy_from_slice(b"PE\0\0");
        put_u16(&mut exe, 0x86, 3);
        put_u16(&mut exe, 0x94, 0x00e0);
        let optional = 0x98;
        put_u16(&mut exe, optional, 0x010b);
        put_u32(&mut exe, optional + 28, 0x0040_0000);
        let sections = optional + 0x00e0;
        section_sized(&mut exe, sections, b".text\0\0\0", 0x0000_1000, 0x1000, 0x1000, 0x400);
        section_sized(&mut exe, sections + 40, b".rdata\0\0", 0x00bd_0000, 0x70000, 0x70000, 0x1400);
        section_sized(&mut exe, sections + 80, b".data\0\0\0", 0x00dd_0000, 0x1000, 0x1000, 0x71400);

        let name_s = 0x0103_0000;
        let value_s = 0x0103_0020;
        let name_f = 0x0103_0040;
        let value_f = 0x0103_0060;
        let name_i = 0x0103_0080;
        let value_i = 0x0103_00a0;
        c_string(&mut exe, fnv_rdata_offset(name_s), "sInventoryWeight");
        c_string(&mut exe, fnv_rdata_offset(value_s), "Wg");
        c_string(&mut exe, fnv_rdata_offset(name_f), "fInventoryScale");
        c_string(&mut exe, fnv_rdata_offset(value_f), "1.25");
        c_string(&mut exe, fnv_rdata_offset(name_i), "iMenuCount");
        c_string(&mut exe, fnv_rdata_offset(value_i), "-12.000000");

        let entries = [0x0040_1000, 0x0040_1040, 0x0040_1080, 0x0040_10c0];
        let table_at = fnv_rdata_offset(FNV_CPP_INIT_BEGIN);
        for (index, entry) in entries.into_iter().enumerate() {
            put_u32(&mut exe, table_at + index * 4, entry);
        }
        write_fnv_setting_init(&mut exe, 0x400, 0x0040_1000, 0x011d_0000, name_s, value_s, FNV_SETTING_CONSTRUCTOR);
        write_fnv_setting_init(&mut exe, 0x440, 0x0040_1040, 0x011d_0004, name_f, value_f, FNV_SETTING_CONSTRUCTOR);
        write_fnv_setting_init(&mut exe, 0x480, 0x0040_1080, 0x011d_0008, name_i, value_i, FNV_SETTING_CONSTRUCTOR);
        // A structurally similar initializer calling another constructor is ignored.
        write_fnv_setting_init(&mut exe, 0x4c0, 0x0040_10c0, 0x011d_000c, name_s, value_s, 0x0040_1234);
        exe
    }

    #[test]
    fn fnv_reader_scans_static_initializers_and_decodes_string_float_int() {
        let exe = synthetic_fnv_init_pe();
        let table = read_fnv_static_defaults(&exe).unwrap();
        assert_eq!(table.entries.len(), 3);
        assert_eq!(table.counts().strings, 1);
        assert_eq!(table.counts().floats, 1);
        assert_eq!(table.counts().ints, 1);
        assert!(table.entries.iter().any(|entry| entry.name == "sInventoryWeight"
            && entry.value == GmstValue::String("Wg".to_owned())));
        assert!(table.entries.iter().any(|entry| entry.name == "fInventoryScale"
            && entry.value == GmstValue::Float(1.25)));
        assert!(table.entries.iter().any(|entry| entry.name == "iMenuCount"
            && entry.value == GmstValue::Int(-12)));
    }

    #[test]
    fn fnv_reader_rejects_unrecognized_initializer_table() {
        let mut exe = synthetic_fnv_init_pe();
        let table_at = fnv_rdata_offset(FNV_CPP_INIT_BEGIN);
        exe[table_at..table_at + 16].fill(0);
        assert!(read_fnv_static_defaults(&exe)
            .unwrap_err()
            .contains("no FNV Setting initializers found"));
    }
}
