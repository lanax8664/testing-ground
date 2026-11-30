//! Compact, allocation-free lookup view over the baker's `items.it1` master-item table.
//!
//! Format (little-endian):
//! - 16-byte header: `IT1\0`, u32 version (1), u32 entry count, u32 string-pool byte length.
//! - `count` fixed 32-byte entries, sorted by strictly increasing FormID:
//!   `form_id:u32, kind:u8, flags:u8, reserved:u16, value:i32, weight:f32,
//!   name_offset:u32, name_len:u32, icon_offset:u32, icon_len:u32`.
//! - One UTF-8 pool containing each entry's name bytes followed by its icon-path bytes.
//!
//! The view borrows the packed file directly. Parsing and lookups allocate no memory.

use crate::inventory::Inventory;
use core::str;

pub const ITEMS_MAGIC: &[u8; 4] = b"IT1\0";
pub const ITEMS_VERSION: u32 = 1;
pub const ITEMS_HEADER_BYTES: usize = 16;
pub const ITEMS_ENTRY_BYTES: usize = 32;
pub const MAX_ITEMS: usize = 32_768;

pub const ITEM_FLAG_QUEST: u8 = 1 << 0;
pub const ITEM_FLAG_PLAYABLE: u8 = 1 << 1;

/// Stable display/sort order. The numeric codes are part of the `IT1` format.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum ItemType {
    Alch = 1,
    Ammo = 2,
    Armo = 3,
    Book = 4,
    Ccrd = 5,
    Chip = 6,
    Imod = 7,
    Keym = 8,
    Misc = 9,
    Note = 10,
    Weap = 11,
}

impl ItemType {
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::Alch),
            2 => Some(Self::Ammo),
            3 => Some(Self::Armo),
            4 => Some(Self::Book),
            5 => Some(Self::Ccrd),
            6 => Some(Self::Chip),
            7 => Some(Self::Imod),
            8 => Some(Self::Keym),
            9 => Some(Self::Misc),
            10 => Some(Self::Note),
            11 => Some(Self::Weap),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Alch => "ALCH",
            Self::Ammo => "AMMO",
            Self::Armo => "ARMO",
            Self::Book => "BOOK",
            Self::Ccrd => "CCRD",
            Self::Chip => "CHIP",
            Self::Imod => "IMOD",
            Self::Keym => "KEYM",
            Self::Misc => "MISC",
            Self::Note => "NOTE",
            Self::Weap => "WEAP",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ItemInfo<'a> {
    pub form_id: u32,
    pub kind: ItemType,
    pub flags: u8,
    pub value: i32,
    pub weight: f32,
    pub name: &'a str,
    pub icon: &'a str,
}

impl ItemInfo<'_> {
    pub const fn is_quest_item(self) -> bool {
        self.flags & ITEM_FLAG_QUEST != 0
    }

    pub const fn is_playable(self) -> bool {
        self.flags & ITEM_FLAG_PLAYABLE != 0
    }
}

/// Borrowed item metadata table. No heap storage is needed after `parse`.
#[derive(Debug, Clone, Copy)]
pub struct ItemTable<'a> {
    entries: &'a [u8],
    strings: &'a [u8],
    count: usize,
}

impl<'a> ItemTable<'a> {
    pub fn parse(bytes: &'a [u8]) -> Result<Self, String> {
        if bytes.len() < ITEMS_HEADER_BYTES {
            return Err("items.it1: truncated header".to_owned());
        }
        if &bytes[0..4] != ITEMS_MAGIC {
            return Err("items.it1: bad magic".to_owned());
        }
        let version = read_u32(bytes, 4).ok_or_else(|| "items.it1: missing version".to_owned())?;
        if version != ITEMS_VERSION {
            return Err(format!("items.it1: unsupported version {version}"));
        }
        let count = read_u32(bytes, 8).ok_or_else(|| "items.it1: missing count".to_owned())? as usize;
        let string_len = read_u32(bytes, 12).ok_or_else(|| "items.it1: missing string length".to_owned())? as usize;
        if count > MAX_ITEMS {
            return Err(format!("items.it1: item count {count} exceeds capacity {MAX_ITEMS}"));
        }
        let entries_len = count.checked_mul(ITEMS_ENTRY_BYTES)
            .ok_or_else(|| "items.it1: entry-size overflow".to_owned())?;
        let strings_start = ITEMS_HEADER_BYTES.checked_add(entries_len)
            .ok_or_else(|| "items.it1: table-size overflow".to_owned())?;
        let expected_len = strings_start.checked_add(string_len)
            .ok_or_else(|| "items.it1: file-size overflow".to_owned())?;
        if expected_len != bytes.len() {
            return Err(format!("items.it1: length mismatch (expected {expected_len}, got {})", bytes.len()));
        }

        let table = Self {
            entries: &bytes[ITEMS_HEADER_BYTES..strings_start],
            strings: &bytes[strings_start..],
            count,
        };
        let mut previous = None;
        for index in 0..count {
            let item = table.item_at(index)
                .ok_or_else(|| format!("items.it1: invalid entry {index}"))?;
            if !item.weight.is_finite() {
                return Err(format!("items.it1: non-finite weight for {:08X}", item.form_id));
            }
            if previous.is_some_and(|id| id >= item.form_id) {
                return Err(format!("items.it1: entries are not strictly FormID-sorted at {:08X}", item.form_id));
            }
            previous = Some(item.form_id);
        }
        Ok(table)
    }

    pub const fn len(&self) -> usize {
        self.count
    }

    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Binary-search by base FormID. Returned strings borrow the original file buffer.
    pub fn get(&self, form_id: u32) -> Option<ItemInfo<'a>> {
        let mut low = 0usize;
        let mut high = self.count;
        while low < high {
            let mid = low + (high - low) / 2;
            let item = self.item_at(mid)?;
            match item.form_id.cmp(&form_id) {
                core::cmp::Ordering::Less => low = mid + 1,
                core::cmp::Ordering::Greater => high = mid,
                core::cmp::Ordering::Equal => return Some(item),
            }
        }
        None
    }

    /// Sum metadata weights for the current inventory, falling back to the slot's
    /// cached unit weight for any FormID absent from this master-only table.
    pub fn total_weight(&self, inventory: &Inventory) -> f32 {
        let mut total = 0.0f32;
        let count = inventory.slot_count.min(inventory.slots.len());
        for slot in &inventory.slots[..count] {
            if slot.count <= 0 {
                continue;
            }
            let weight = self.get(slot.item_id).map_or(slot.unit_weight, |item| item.weight);
            if weight.is_finite() {
                total += weight * slot.count as f32;
            }
        }
        total
    }

    fn item_at(&self, index: usize) -> Option<ItemInfo<'a>> {
        let start = index.checked_mul(ITEMS_ENTRY_BYTES)?;
        let entry = self.entries.get(start..start.checked_add(ITEMS_ENTRY_BYTES)?)?;
        let form_id = read_u32(entry, 0)?;
        let kind = ItemType::from_code(*entry.get(4)?)?;
        let flags = *entry.get(5)?;
        let value = read_i32(entry, 8)?;
        let weight = read_f32(entry, 12)?;
        let name = pool_string(self.strings, read_u32(entry, 16)?, read_u32(entry, 20)?)?;
        let icon = pool_string(self.strings, read_u32(entry, 24)?, read_u32(entry, 28)?)?;
        Some(ItemInfo { form_id, kind, flags, value, weight, name, icon })
    }
}

fn pool_string(pool: &[u8], offset: u32, len: u32) -> Option<&str> {
    let start = offset as usize;
    let end = start.checked_add(len as usize)?;
    str::from_utf8(pool.get(start..end)?).ok()
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let b = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_i32(bytes: &[u8], offset: usize) -> Option<i32> {
    let b = bytes.get(offset..offset.checked_add(4)?)?;
    Some(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_f32(bytes: &[u8], offset: usize) -> Option<f32> {
    let b = bytes.get(offset..offset.checked_add(4)?)?;
    Some(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        let rows: [(u32, ItemType, u8, i32, f32, &str, &str); 11] = [
            (0x0100_0001, ItemType::Alch, ITEM_FLAG_PLAYABLE, 6, 0.1, "Stimpak", "icons\\stimpak.dds"),
            (0x0100_0002, ItemType::Ammo, ITEM_FLAG_PLAYABLE, 2, 0.02, "9mm Round", "icons\\9mm.dds"),
            (0x0100_0003, ItemType::Armo, ITEM_FLAG_PLAYABLE, 50, 15.0, "Leather Armor", "icons\\armor.dds"),
            (0x0100_0004, ItemType::Book, ITEM_FLAG_QUEST, 100, 1.0, "Skill Book", "icons\\book.dds"),
            (0x0100_0005, ItemType::Ccrd, ITEM_FLAG_PLAYABLE, 5, 0.0, "Caravan Card", "icons\\card.dds"),
            (0x0100_0006, ItemType::Chip, ITEM_FLAG_PLAYABLE, 0, 0.0, "Casino Chip", "icons\\chip.dds"),
            (0x0100_0007, ItemType::Imod, ITEM_FLAG_PLAYABLE, 20, 0.1, "Weapon Mod", "icons\\mod.dds"),
            (0x0100_0008, ItemType::Keym, ITEM_FLAG_PLAYABLE, 0, 0.0, "Key", "icons\\key.dds"),
            (0x0100_0009, ItemType::Misc, ITEM_FLAG_PLAYABLE, 3, 0.2, "Scrap", "icons\\scrap.dds"),
            (0x0100_000A, ItemType::Note, ITEM_FLAG_PLAYABLE, 0, 0.0, "Note", ""),
            (0x0100_000B, ItemType::Weap, ITEM_FLAG_PLAYABLE, 50, 3.5, "9mm Pistol", "icons\\pistol.dds"),
        ];
        let mut strings = Vec::new();
        let mut entries = Vec::new();
        for (form_id, kind, flags, value, weight, name, icon) in rows {
            let name_offset = strings.len() as u32;
            strings.extend_from_slice(name.as_bytes());
            let name_len = name.len() as u32;
            let icon_offset = strings.len() as u32;
            strings.extend_from_slice(icon.as_bytes());
            let icon_len = icon.len() as u32;
            let mut entry = [0u8; ITEMS_ENTRY_BYTES];
            entry[0..4].copy_from_slice(&form_id.to_le_bytes());
            entry[4] = kind as u8;
            entry[5] = flags;
            entry[8..12].copy_from_slice(&value.to_le_bytes());
            entry[12..16].copy_from_slice(&weight.to_le_bytes());
            entry[16..20].copy_from_slice(&name_offset.to_le_bytes());
            entry[20..24].copy_from_slice(&name_len.to_le_bytes());
            entry[24..28].copy_from_slice(&icon_offset.to_le_bytes());
            entry[28..32].copy_from_slice(&icon_len.to_le_bytes());
            entries.extend_from_slice(&entry);
        }
        let mut out = Vec::new();
        out.extend_from_slice(ITEMS_MAGIC);
        out.extend_from_slice(&ITEMS_VERSION.to_le_bytes());
        out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        out.extend_from_slice(&(strings.len() as u32).to_le_bytes());
        out.extend_from_slice(&entries);
        out.extend_from_slice(&strings);
        out
    }

    #[test]
    fn parses_every_item_kind_and_borrowed_strings() {
        let bytes = fixture();
        let table = ItemTable::parse(&bytes).unwrap();
        assert_eq!(table.len(), 11);
        let expected = ["ALCH", "AMMO", "ARMO", "BOOK", "CCRD", "CHIP", "IMOD", "KEYM", "MISC", "NOTE", "WEAP"];
        for (index, label) in expected.iter().enumerate() {
            let item = table.get(0x0100_0001 + index as u32).unwrap();
            assert_eq!(item.kind.label(), *label);
            assert!(!item.name.is_empty());
            if item.kind == ItemType::Note {
                assert!(item.icon.is_empty());
            } else {
                assert!(item.icon.starts_with("icons\\"));
            }
        }
        assert!(table.get(0xDEAD_BEEF).is_none());
        assert!(table.get(0x0100_0004).unwrap().is_quest_item());
    }

    #[test]
    fn inventory_total_uses_master_weights_and_handles_missing_forms() {
        let bytes = fixture();
        let table = ItemTable::parse(&bytes).unwrap();
        let mut inventory = Inventory::new();
        assert!(inventory.add_item(0x0100_000B, 2, 99.0, 1));
        assert!(inventory.add_item(0x0100_0001, 3, 99.0, 1));
        assert!(inventory.add_item(0xDEAD_BEEF, 1, 2.0, 1));
        assert!((table.total_weight(&inventory) - 9.3).abs() < 0.001);
    }

    #[test]
    fn rejects_truncated_and_unsorted_files() {
        let bytes = fixture();
        assert!(ItemTable::parse(&bytes[..bytes.len() - 1]).is_err());
        let mut unsorted = bytes;
        let a = ITEMS_HEADER_BYTES;
        let b = a + ITEMS_ENTRY_BYTES;
        for i in 0..ITEMS_ENTRY_BYTES {
            unsorted.swap(a + i, b + i);
        }
        assert!(ItemTable::parse(&unsorted).is_err());
    }
}
