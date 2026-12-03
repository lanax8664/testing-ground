//! Zero-copy reader for the baked GMS1 string settings used by menu XML.
//!
//! This module intentionally contains no ESM dependency. The PC baker owns
//! ESM decoding and emits GMS1; the Vita reads the compact table and resolves
//! only the string settings requested by `&-sName;` XML entities.
//!
//! GMS1 layout (little-endian): 16-byte header, 20-byte sorted entries, then
//! one UTF-8 pool shared by editor IDs and string values.

use crate::menu_eval::MenuEnvironment;
use std::cmp::Ordering;

const HEADER_SIZE: usize = 16;
const ENTRY_SIZE: usize = 20;
const VERSION: u16 = 1;
const KIND_STRING: u8 = 1;
const KIND_F32: u8 = 2; // c-209: as written by tools/fnv-bake/src/gmst.rs
const KIND_I32: u8 = 3; // signed integer GameSettings (e.g. iActivatePickLength)
#[derive(Debug, Clone, Copy)]
pub struct GmstView<'a> {
    bytes: &'a [u8],
    pool_offset: usize,
    pool_len: usize,
    entry_count: usize,
}

#[derive(Debug, Clone, Copy)]
struct EntryView {
    name_offset: u32,
    name_len: u32,
    kind: u8,
    value_a: u32,
    value_b: u32,
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let raw: [u8; 2] = bytes
        .get(offset..offset.checked_add(2).ok_or_else(|| "GMS1 offset overflow".to_owned())?)
        .ok_or_else(|| format!("truncated GMS1 u16 at byte {offset}"))?
        .try_into()
        .map_err(|_| format!("invalid GMS1 u16 at byte {offset}"))?;
    Ok(u16::from_le_bytes(raw))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let end = offset.checked_add(4).ok_or_else(|| "GMS1 offset overflow".to_owned())?;
    let raw: [u8; 4] = bytes
        .get(offset..end)
        .ok_or_else(|| format!("truncated GMS1 u32 at byte {offset}"))?
        .try_into()
        .map_err(|_| format!("invalid GMS1 u32 at byte {offset}"))?;
    Ok(u32::from_le_bytes(raw))
}

fn pool_range(pool_len: usize, offset: u32, len: u32) -> Result<std::ops::Range<usize>, String> {
    let start = usize::try_from(offset).map_err(|_| "GMS1 pool offset does not fit usize".to_owned())?;
    let size = usize::try_from(len).map_err(|_| "GMS1 pool length does not fit usize".to_owned())?;
    let end = start.checked_add(size).ok_or_else(|| "GMS1 pool range overflow".to_owned())?;
    if end > pool_len {
        return Err(format!("GMS1 pool range {start}..{end} exceeds {pool_len} bytes"));
    }
    Ok(start..end)
}

fn compare_ascii_case_insensitive(left: &str, right: &str) -> Ordering {
    left.bytes()
        .map(|byte| byte.to_ascii_lowercase())
        .cmp(right.bytes().map(|byte| byte.to_ascii_lowercase()))
}

impl<'a> GmstView<'a> {
    /// Validate a complete GMS1 table without allocating or retaining pointers.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, String> { Self::parse_inner(bytes, false) }
    /// c-222: header/size checks only, for bytes that already passed `parse` (the HUD re-parsed and re-validated
    /// every entry on each re-evaluation: ~19 ms per frame on the Vita while turning).
    pub fn parse_prevalidated(bytes: &'a [u8]) -> Result<Self, String> { Self::parse_inner(bytes, true) }
    fn parse_inner(bytes: &'a [u8], skip_entry_checks: bool) -> Result<Self, String> {
        if bytes.len() < HEADER_SIZE {
            return Err(format!("GMS1 header is truncated: {} bytes", bytes.len()));
        }
        if bytes.get(..4) != Some(&b"GMS1"[..]) {
            return Err("invalid GMS1 magic".to_owned());
        }
        let version = read_u16(bytes, 4)?;
        let entry_size = read_u16(bytes, 6)?;
        if version != VERSION {
            return Err(format!("unsupported GMS1 version {version}"));
        }
        if usize::from(entry_size) != ENTRY_SIZE {
            return Err(format!("unsupported GMS1 entry size {entry_size}"));
        }

        let entry_count = usize::try_from(read_u32(bytes, 8)?)
            .map_err(|_| "GMS1 entry count does not fit usize".to_owned())?;
        let pool_len = usize::try_from(read_u32(bytes, 12)?)
            .map_err(|_| "GMS1 pool length does not fit usize".to_owned())?;
        let entries_len = entry_count
            .checked_mul(ENTRY_SIZE)
            .ok_or_else(|| "GMS1 entry table size overflow".to_owned())?;
        let pool_offset = HEADER_SIZE
            .checked_add(entries_len)
            .ok_or_else(|| "GMS1 pool offset overflow".to_owned())?;
        let expected_len = pool_offset
            .checked_add(pool_len)
            .ok_or_else(|| "GMS1 file size overflow".to_owned())?;
        if expected_len != bytes.len() {
            return Err(format!(
                "GMS1 size mismatch: header describes {expected_len} bytes, file has {}",
                bytes.len()
            ));
        }

        let view = Self { bytes, pool_offset, pool_len, entry_count };
        if skip_entry_checks { return Ok(view); }
        let mut previous_name: Option<&str> = None;
        for index in 0..entry_count {
            let entry = view.entry(index)?;
            if entry.kind == 0 || !(1..=5).contains(&entry.kind) {
                return Err(format!("GMS1 entry {index} has unknown value kind {}", entry.kind));
            }
            let name = view.pool_string(entry.name_offset, entry.name_len)?;
            if name.is_empty() {
                return Err(format!("GMS1 entry {index} has an empty editor ID"));
            }
            if let Some(previous) = previous_name {
                if compare_ascii_case_insensitive(previous, name) == Ordering::Greater {
                    return Err(format!("GMS1 entries are not sorted at entry {index}"));
                }
            }
            previous_name = Some(name);
            let reserved = &bytes[HEADER_SIZE + index * ENTRY_SIZE + 9..HEADER_SIZE + index * ENTRY_SIZE + 12];
            if reserved != [0, 0, 0] {
                return Err(format!("GMS1 entry {index} has nonzero reserved bytes"));
            }
            if entry.kind == KIND_STRING {
                view.pool_string(entry.value_a, entry.value_b)?;
            } else if entry.value_b != 0 {
                return Err(format!("GMS1 numeric entry {index} has a nonzero second value word"));
            }
        }
        Ok(view)
    }

    fn entry(&self, index: usize) -> Result<EntryView, String> {
        if index >= self.entry_count {
            return Err(format!("GMS1 entry index {index} is out of range"));
        }
        let row = HEADER_SIZE + index * ENTRY_SIZE;
        Ok(EntryView {
            name_offset: read_u32(self.bytes, row)?,
            name_len: read_u32(self.bytes, row + 4)?,
            kind: self.bytes[row + 8],
            value_a: read_u32(self.bytes, row + 12)?,
            value_b: read_u32(self.bytes, row + 16)?,
        })
    }

    fn pool_slice(&self, offset: u32, len: u32) -> Result<&'a [u8], String> {
        let range = pool_range(self.pool_len, offset, len)?;
        let start = self.pool_offset.checked_add(range.start)
            .ok_or_else(|| "GMS1 absolute pool offset overflow".to_owned())?;
        let end = self.pool_offset.checked_add(range.end)
            .ok_or_else(|| "GMS1 absolute pool end overflow".to_owned())?;
        self.bytes.get(start..end).ok_or_else(|| "GMS1 pool range is outside the file".to_owned())
    }

    fn pool_string(&self, offset: u32, len: u32) -> Result<&'a str, String> {
        std::str::from_utf8(self.pool_slice(offset, len)?)
            .map_err(|_| "GMS1 string pool contains invalid UTF-8".to_owned())
    }

    fn find(&self, name: &str) -> Option<EntryView> {
        let mut low = 0usize;
        let mut high = self.entry_count;
        while low < high {
            let middle = low + (high - low) / 2;
            let entry = self.entry(middle).ok()?;
            let candidate = self.pool_string(entry.name_offset, entry.name_len).ok()?;
            match compare_ascii_case_insensitive(candidate, name) {
                Ordering::Less => low = middle + 1,
                Ordering::Greater => high = middle,
                Ordering::Equal => return Some(entry),
            }
        }
        None
    }

    /// Look up an `s`-prefixed GameSetting and borrow its UTF-8 value.
    pub fn get_string(&self, name: &str) -> Option<&'a str> {
        let entry = self.find(name)?;
        if entry.kind != KIND_STRING {
            return None;
        }
        self.pool_string(entry.value_a, entry.value_b).ok()
    }

    /// c-209: `f`-prefixed GameSetting as f32 (the QPK carries only part of the float GMSTs).
    pub fn get_f32(&self, name: &str) -> Option<f32> {
        let entry = self.find(name)?;
        if entry.kind != KIND_F32 { return None; }
        Some(f32::from_bits(entry.value_a))
    }

    /// Look up an `i`-prefixed GameSetting as a signed i32.
    pub fn get_i32(&self, name: &str) -> Option<i32> {
        let entry = self.find(name)?;
        if entry.kind != KIND_I32 { return None; }
        Some(entry.value_a as i32)
    }

    pub fn len(&self) -> usize { self.entry_count }
    pub fn is_empty(&self) -> bool { self.entry_count == 0 }
}

/// Adapter for menu entities such as `&-sAccept;`.
#[derive(Debug, Clone, Copy)]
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

    fn push_u16(bytes: &mut Vec<u8>, value: u16) { bytes.extend_from_slice(&value.to_le_bytes()); }
    fn push_u32(bytes: &mut Vec<u8>, value: u32) { bytes.extend_from_slice(&value.to_le_bytes()); }

    fn synthetic_gms1() -> Vec<u8> {
        let mut pool = Vec::new();
        let mut rows: Vec<(u32, u32, u8, u32, u32)> = Vec::new();
        let mut add = |name: &str, kind: u8, value: &str| {
            let name_offset = pool.len() as u32;
            pool.extend_from_slice(name.as_bytes());
            let name_len = name.len() as u32;
            let (value_a, value_b) = if kind == KIND_STRING {
                let offset = pool.len() as u32;
                pool.extend_from_slice(value.as_bytes());
                (offset, value.len() as u32)
            } else {
                (42, 0)
            };
            rows.push((name_offset, name_len, kind, value_a, value_b));
        };
        // Entry order mirrors the baker's case-insensitive editor-ID ordering;
        // the non-string row confirms it is skipped by string lookup.
        add("iTest", 3, "");
        add("sAccept", KIND_STRING, "Accept label");
        add("sAction", KIND_STRING, "Action label");

        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"GMS1");
        push_u16(&mut bytes, VERSION);
        push_u16(&mut bytes, ENTRY_SIZE as u16);
        push_u32(&mut bytes, rows.len() as u32);
        push_u32(&mut bytes, pool.len() as u32);
        for (name_offset, name_len, kind, value_a, value_b) in rows {
            push_u32(&mut bytes, name_offset);
            push_u32(&mut bytes, name_len);
            bytes.push(kind);
            bytes.extend_from_slice(&[0, 0, 0]);
            push_u32(&mut bytes, value_a);
            push_u32(&mut bytes, value_b);
        }
        bytes.extend_from_slice(&pool);
        bytes
    }

    #[test]
    fn parses_full_table_and_resolves_game_string_entities_case_insensitively() {
        let bytes = synthetic_gms1();
        let view = GmstView::parse(&bytes).unwrap();
        assert_eq!(view.len(), 3);
        assert!(!view.is_empty());
        assert_eq!(view.get_string("saccept"), Some("Accept label"));
        assert_eq!(view.get_string("SACTION"), Some("Action label"));
        assert_eq!(view.get_string("iTest"), None);
        assert_eq!(view.get_i32("iTest"), Some(42));
        let env = GmstMenuEnvironment { gmst: view };
        assert_eq!(env.resolve_game_string("-sAccept").as_deref(), Some("Accept label"));
        assert_eq!(env.resolve_game_string("-SACTION").as_deref(), Some("Action label"));
        assert_eq!(env.resolve_game_string("sAccept"), None);
    }

    #[test]
    fn rejects_truncation_wrong_sizes_unsorted_entries_and_reserved_bytes() {
        let good = synthetic_gms1();
        assert!(GmstView::parse(&good[..good.len() - 1]).is_err());

        let mut wrong_entry_size = good.clone();
        wrong_entry_size[6..8].copy_from_slice(&19u16.to_le_bytes());
        assert!(GmstView::parse(&wrong_entry_size).is_err());

        let mut wrong_reserved = good.clone();
        wrong_reserved[16 + 9] = 1;
        assert!(GmstView::parse(&wrong_reserved).is_err());

        let mut unsorted = good;
        let first = 16;
        let second = 16 + ENTRY_SIZE;
        for offset in [0usize, 4, 12, 16] {
            for byte in 0..4 {
                unsorted.swap(first + offset + byte, second + offset + byte);
            }
        }
        unsorted.swap(first + 8, second + 8);
        unsorted[first + 9..first + 12].copy_from_slice(&[0, 0, 0]);
        unsorted[second + 9..second + 12].copy_from_slice(&[0, 0, 0]);
        assert!(GmstView::parse(&unsorted).is_err());
    }
}
