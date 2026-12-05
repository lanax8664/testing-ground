use crate::inventory::Inventory;
use crate::host::{GameReferenceState, Vec3};
use crate::items::ItemTable;
pub const CONTAINER_ITEM_UNRESOLVED: u8 = 0x01;
pub const MAX_CONTAINER_TAKES: usize = 4096;
pub const MAX_CONTAINER_ROLLS: usize = 4096;
pub const MAX_CONTAINER_ROLL_ITEMS: usize = 8192;
const SIDE_MAGIC: &[u8; 4] = b"CNT1";
const SIDE_VERSION: u32 = 2;
const MAX_CONTAINERS: usize = 65_536;
const MAX_ITEMS_PER_CONTAINER: usize = 65_535;
const MAX_LEVELED_LISTS: usize = 65_535;
const MAX_LEVELED_ENTRIES: usize = 65_535;
const MAX_STRING_BYTES: usize = 16_384;
const MAX_LEVELED_DEPTH: usize = 32;
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerItem {
    pub item_id: u32,
    pub count: i32,
    pub unit_weight: f32,
    pub unit_value: i32,
    pub kind_code: u8,
    /// Bit 0 means the baker retained this row but could not safely resolve it.
    pub flags: u8,
    pub name: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerRecord {
    pub ref_form_id: u32,
    pub base_form_id: u32,
    pub pos: [f32; 3],
    pub lock_level: u8,
    pub respawns: bool,
    pub name: String,
    pub items: Vec<ContainerItem>,
    /// Runtime-only world-ledger state. It is not written to the sidecar.
    pub disabled: bool,
}
impl ContainerRecord {
    /// Build a transient ContainerMenu view over a dead placed actor's live inventory.
    /// `position` is the current ACT1 actor transform rather than its baked spawn position.
    /// Item rows remain resolved even when the optional master-item table has no entry:
    /// the actor inventory already owns the FormID, count, weight, and value.
    pub fn from_actor_inventory(
        reference: &GameReferenceState,
        name: &str,
        position: [f32; 3],
        item_table: Option<&ItemTable<'_>>,
    ) -> Result<Self, String> {
        if !reference.dead {
            return Err("corpse container requires a dead reference".to_owned());
        }
        if reference.form_id == 0 || reference.base_form_id == 0 {
            return Err("corpse reference has a zero FormID".to_owned());
        }
        let pos = position;
        if !pos.iter().all(|value| value.is_finite()) {
            return Err("corpse position is not finite".to_owned());
        }
        let inventory = &reference.inventory;
        if inventory.slot_count > inventory.slots.len()
            || inventory.picked_count > inventory.picked_refs.len()
        {
            return Err("corpse inventory count exceeds its fixed capacity".to_owned());
        }
        let mut items = Vec::with_capacity(inventory.slot_count);
        for slot in &inventory.slots[..inventory.slot_count] {
            if slot.item_id == 0 || slot.count <= 0 || !slot.unit_weight.is_finite() {
                return Err("corpse inventory contains an invalid item stack".to_owned());
            }
            let metadata = item_table.and_then(|table| table.get(slot.item_id));
            items.push(ContainerItem {
                item_id: slot.item_id,
                count: slot.count,
                unit_weight: slot.unit_weight,
                unit_value: slot.unit_value,
                kind_code: metadata.map_or(0, |item| item.kind as u8),
                flags: 0,
                name: metadata.map_or_else(String::new, |item| item.name.to_owned()),
            });
        }
        Ok(Self {
            ref_form_id: reference.form_id,
            base_form_id: reference.base_form_id,
            pos,
            lock_level: 0,
            respawns: false,
            name: name.to_owned(),
            items,
            disabled: false,
        })
    }

    /// Replace the dead actor's inventory with the remaining corpse rows.
    /// Construct a temporary Inventory first so invalid rows or slot exhaustion
    /// cannot partially erase the actor's current inventory. The picked-reference
    /// ledger belongs to the reference inventory and is retained unchanged.
    pub fn write_back_actor_inventory(
        &self,
        reference: &mut GameReferenceState,
    ) -> Result<(), String> {
        if !reference.dead || reference.form_id != self.ref_form_id
            || reference.base_form_id != self.base_form_id
        {
            return Err("corpse write-back reference is not the matching dead actor".to_owned());
        }
        if !self.pos.iter().all(|value| value.is_finite()) {
            return Err("corpse position is not finite".to_owned());
        }
        let picked_count = reference.inventory.picked_count;
        if picked_count > reference.inventory.picked_refs.len() {
            return Err("corpse picked-reference count exceeds its fixed capacity".to_owned());
        }
        let mut rebuilt = Inventory::new();
        rebuilt.picked_refs[..picked_count]
            .copy_from_slice(&reference.inventory.picked_refs[..picked_count]);
        rebuilt.picked_count = picked_count;
        for item in &self.items {
            if item.item_id == 0 || item.count < 0 || !item.unit_weight.is_finite() {
                return Err("corpse container contains an invalid item row".to_owned());
            }
            if item.count == 0 {
                continue;
            }
            if rebuilt.count_of(item.item_id).checked_add(item.count).is_none()
                || !rebuilt.add_item(item.item_id, item.count, item.unit_weight, item.unit_value)
            {
                return Err("remaining corpse inventory exceeds actor inventory capacity".to_owned());
            }
        }
        reference.inventory = rebuilt;
        reference.position = Vec3::new(self.pos[0], self.pos[1], self.pos[2]);
        Ok(())
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerLeveledEntry {
    pub level: u16,
    pub count: u16,
    pub item: ContainerItem,
    /// Present when `item.item_id` is another LVLI FormID.
    pub nested_list: Option<u16>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct ContainerLeveledList {
    pub form_id: u32,
    pub chance_none: u8,
    pub flags: u8,
    pub global_form_id: u32,
    pub entries: Vec<ContainerLeveledEntry>,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContainerTable {
    pub containers: Vec<ContainerRecord>,
    pub leveled_lists: Vec<ContainerLeveledList>,
}
impl ContainerTable {
    /// CNT1 v2: the v1 container rows, followed by a compact LVLI table.
    /// v1 files remain readable. Strings are UTF-8 with a u32 byte length;
    /// all numbers are little-endian and reserved fields are zero.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        if self.containers.len() > MAX_CONTAINERS {
            return Err("CNT1 has too many containers".to_owned());
        }
        if self.leveled_lists.len() > MAX_LEVELED_LISTS {
            return Err("CNT1 has too many leveled lists".to_owned());
        }
        let mut body = Vec::new();
        put_u32(&mut body, self.containers.len() as u32);
        for container in &self.containers {
            if container.ref_form_id == 0 || container.base_form_id == 0 {
                return Err("CNT1 container has a zero FormID".to_owned());
            }
            if container.items.len() > MAX_ITEMS_PER_CONTAINER {
                return Err("CNT1 container has too many CNTO rows".to_owned());
            }
            if !container.pos.iter().all(|v| v.is_finite()) {
                return Err("CNT1 container position is not finite".to_owned());
            }
            put_u32(&mut body, container.ref_form_id);
            put_u32(&mut body, container.base_form_id);
            for value in container.pos { put_f32(&mut body, value); }
            body.push(container.lock_level);
            body.push(container.respawns as u8);
            put_u16(&mut body, 0);
            put_string(&mut body, &container.name)?;
            put_u32(&mut body, container.items.len() as u32);
            for item in &container.items {
                if item.item_id == 0 || item.count < 0 || !item.unit_weight.is_finite() {
                    return Err("CNT1 item has invalid ID, count, or weight".to_owned());
                }
                put_u32(&mut body, item.item_id);
                put_i32(&mut body, item.count);
                put_f32(&mut body, item.unit_weight);
                put_i32(&mut body, item.unit_value);
                body.push(item.kind_code);
                body.push(item.flags);
                put_u16(&mut body, 0);
                put_string(&mut body, &item.name)?;
            }
        }
        put_u32(&mut body, self.leveled_lists.len() as u32);
        for list in &self.leveled_lists {
            if list.form_id == 0 || list.entries.len() > MAX_LEVELED_ENTRIES {
                return Err("CNT1 leveled-list header is invalid".to_owned());
            }
            put_u32(&mut body, list.form_id);
            body.push(list.chance_none);
            body.push(list.flags);
            put_u16(&mut body, 0);
            put_u32(&mut body, list.global_form_id);
            put_u32(&mut body, list.entries.len() as u32);
            for entry in &list.entries {
                if entry.item.item_id == 0 || !entry.item.unit_weight.is_finite()
                    || entry.nested_list.is_some_and(|index| usize::from(index) >= self.leveled_lists.len())
                {
                    return Err("CNT1 leveled-list entry is invalid".to_owned());
                }
                put_u16(&mut body, entry.level);
                put_u16(&mut body, entry.count);
                put_u32(&mut body, entry.item.item_id);
                put_u16(&mut body, entry.nested_list.unwrap_or(u16::MAX));
                put_u16(&mut body, 0);
                put_f32(&mut body, entry.item.unit_weight);
                put_i32(&mut body, entry.item.unit_value);
                body.push(entry.item.kind_code);
                body.push(entry.item.flags);
                put_u16(&mut body, 0);
                put_string(&mut body, &entry.item.name)?;
            }
        }
        let body_len = u32::try_from(body.len()).map_err(|_| "CNT1 body exceeds u32".to_owned())?;
        let mut output = Vec::with_capacity(12 + body.len());
        output.extend_from_slice(SIDE_MAGIC);
        put_u32(&mut output, SIDE_VERSION);
        put_u32(&mut output, body_len);
        output.extend_from_slice(&body);
        Ok(output)
    }
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 12 || bytes.get(..4) != Some(&SIDE_MAGIC[..]) {
            return Err("CNT1 header is missing or truncated".to_owned());
        }
        let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        if version != 1 && version != SIDE_VERSION {
            return Err(format!("unsupported CNT1 version {version}"));
        }
        let body_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        if bytes.len() != 12usize.checked_add(body_len).ok_or_else(|| "CNT1 length overflow".to_owned())? {
            return Err("CNT1 body length does not match file length".to_owned());
        }
        let mut reader = Reader { bytes: &bytes[12..], offset: 0 };
        let count = reader.count(MAX_CONTAINERS)?;
        let mut containers = Vec::with_capacity(count);
        for _ in 0..count {
            let ref_form_id = reader.u32()?;
            let base_form_id = reader.u32()?;
            let pos = [reader.f32()?, reader.f32()?, reader.f32()?];
            let lock_level = reader.u8()?;
            let respawns = match reader.u8()? { 0 => false, 1 => true, _ => return Err("CNT1 respawn flag is invalid".to_owned()) };
            if reader.u16()? != 0 || ref_form_id == 0 || base_form_id == 0 || !pos.iter().all(|v| v.is_finite()) {
                return Err("CNT1 container row is invalid".to_owned());
            }
            let name = reader.string()?;
            let item_count = reader.count(MAX_ITEMS_PER_CONTAINER)?;
            let mut items = Vec::with_capacity(item_count);
            for _ in 0..item_count {
                let item_id = reader.u32()?;
                let count = reader.i32()?;
                let unit_weight = reader.f32()?;
                let unit_value = reader.i32()?;
                let kind_code = reader.u8()?;
                let flags = reader.u8()?;
                if reader.u16()? != 0 || item_id == 0 || count < 0 || !unit_weight.is_finite() {
                    return Err("CNT1 item row is invalid".to_owned());
                }
                let item_name = reader.string()?;
                items.push(ContainerItem { item_id, count, unit_weight, unit_value, kind_code, flags, name: item_name });
            }
            containers.push(ContainerRecord {
                ref_form_id, base_form_id, pos, lock_level, respawns, name, items, disabled: false,
            });
        }
        let mut leveled_lists = Vec::new();
        if version >= 2 {
            let list_count = reader.count(MAX_LEVELED_LISTS)?;
            leveled_lists.reserve(list_count);
            for _ in 0..list_count {
                let form_id = reader.u32()?;
                let chance_none = reader.u8()?;
                let flags = reader.u8()?;
                if reader.u16()? != 0 || form_id == 0 {
                    return Err("CNT1 leveled-list header is invalid".to_owned());
                }
                let global_form_id = reader.u32()?;
                let entry_count = reader.count(MAX_LEVELED_ENTRIES)?;
                let mut entries = Vec::with_capacity(entry_count);
                for _ in 0..entry_count {
                    let level = reader.u16()?;
                    let count = reader.u16()?;
                    let item_id = reader.u32()?;
                    let nested = reader.u16()?;
                    if reader.u16()? != 0 || item_id == 0 {
                        return Err("CNT1 leveled-list entry header is invalid".to_owned());
                    }
                    let unit_weight = reader.f32()?;
                    let unit_value = reader.i32()?;
                    let kind_code = reader.u8()?;
                    let item_flags = reader.u8()?;
                    if reader.u16()? != 0 || !unit_weight.is_finite() {
                        return Err("CNT1 leveled-list item fields are invalid".to_owned());
                    }
                    let name = reader.string()?;
                    entries.push(ContainerLeveledEntry {
                        level,
                        count,
                        item: ContainerItem { item_id, count: i32::from(count), unit_weight, unit_value, kind_code, flags: item_flags, name },
                        nested_list: (nested != u16::MAX).then_some(nested),
                    });
                }
                leveled_lists.push(ContainerLeveledList { form_id, chance_none, flags, global_form_id, entries });
            }
            for list in &leveled_lists {
                if list.entries.iter().any(|entry| entry.nested_list.is_some_and(|index| usize::from(index) >= leveled_lists.len())) {
                    return Err("CNT1 nested leveled-list index is out of range".to_owned());
                }
            }
        }
        if reader.offset != reader.bytes.len() {
            return Err("CNT1 has trailing bytes".to_owned());
        }
        Ok(Self { containers, leveled_lists })
    }
    fn list_index(&self, form_id: u32) -> Option<usize> {
        self.leveled_lists.iter().position(|list| list.form_id == form_id)
    }
    /// Roll one leveled list at the requested player level. The caller owns the
    /// random stream; level 0 is treated as level 1 by the original engine.
    pub fn roll<F>(&self, list_index: usize, level: u16, rng: &mut F) -> Vec<(u32, i32)>
    where F: FnMut() -> u32 {
        self.roll_with_globals(list_index, level, rng, &|_| 0.0)
    }
    pub fn roll_with_globals<F, G>(&self, list_index: usize, level: u16, rng: &mut F, global_value: &G) -> Vec<(u32, i32)>
    where F: FnMut() -> u32, G: Fn(u32) -> f64 {
        self.roll_counted_with_globals(list_index, level.max(1), 1, rng, global_value)
            .into_iter().map(|(id, count)| (id, i32::from(count))).collect()
    }
    fn roll_counted_with_globals<F, G>(&self, list_index: usize, level: u16, count: u16, rng: &mut F, global_value: &G) -> Vec<(u32, u16)>
    where F: FnMut() -> u32, G: Fn(u32) -> f64 {
        let mut output = Vec::new();
        if count != 0 {
            self.roll_list_into(list_index, level.max(1), count, rng, global_value, 0, &mut output);
        }
        output
    }
    fn roll_list_into<F, G>(&self, list_index: usize, level: u16, count: u16, rng: &mut F, global_value: &G, depth: usize, output: &mut Vec<(u32, u16)>)
    where F: FnMut() -> u32, G: Fn(u32) -> f64 {
        if count == 0 || depth >= MAX_LEVELED_DEPTH { return; }
        let Some(list) = self.leveled_lists.get(list_index) else { return; };
        let highest = list.entries.iter().map(|entry| entry.level).max().unwrap_or(0);
        let pick_level = if list.flags & 0x01 != 0 { level.min(highest) } else { level };
        if list.flags & 0x02 != 0 {
            for _ in 0..count {
                if let Some(entry) = self.pick_one(list, pick_level, rng, global_value) {
                    self.add_rolled_entry(entry, 1, level, rng, global_value, depth, output);
                }
            }
        } else if list.flags & 0x04 != 0 {
            // In 00487f70, a failed use-all chance check adds nothing; the
            // one-pick path is the separate case where bit 2 is clear.
            let chance_none = effective_chance_none(list, global_value);
            if rng() % 100 >= u32::from(chance_none) {
                for entry in &list.entries {
                    self.add_rolled_entry(entry, count, level, rng, global_value, depth, output);
                }
            }
        } else {
            if let Some(entry) = self.pick_one(list, pick_level, rng, global_value) {
                self.add_rolled_entry(entry, count, level, rng, global_value, depth, output);
            }
        }
    }
    fn pick_one<'a, F, G>(&'a self, list: &'a ContainerLeveledList, level: u16, rng: &mut F, global_value: &G) -> Option<&'a ContainerLeveledEntry>
    where F: FnMut() -> u32, G: Fn(u32) -> f64 {
        let chance_none = effective_chance_none(list, global_value);
        if chance_none != 0 && rng() % 100 < u32::from(chance_none) { return None; }
        let eligible: Vec<&ContainerLeveledEntry> = list.entries.iter().filter(|entry| entry.level <= level).collect();
        if eligible.is_empty() { return None; }
        // nv-rs's GetMaxLevelDifference implementation returns zero here:
        // bit 0 therefore admits every entry through the pick level.
        let candidates: Vec<&ContainerLeveledEntry> = if list.flags & 0x01 != 0 {
            eligible
        } else {
            let best_level = eligible.iter().map(|entry| entry.level).max()?;
            eligible.into_iter().filter(|entry| entry.level == best_level).collect()
        };
        if candidates.is_empty() { return None; }
        let selected = (rng() as usize) % candidates.len();
        candidates.get(selected).copied()
    }
    fn add_rolled_entry<F, G>(&self, entry: &ContainerLeveledEntry, multiplier: u16, level: u16, rng: &mut F, global_value: &G, depth: usize, output: &mut Vec<(u32, u16)>)
    where F: FnMut() -> u32, G: Fn(u32) -> f64 {
        if entry.count == 0 || multiplier == 0 { return; }
        if let Some(nested) = entry.nested_list {
            // The child is rolled with its own LVLO count; the parent list's
            // count multiplies the completed child container afterwards.
            let mut nested_rows = Vec::new();
            self.roll_list_into(usize::from(nested), level, entry.count, rng, global_value, depth + 1, &mut nested_rows);
            for (item_id, count) in nested_rows {
                merge_rolled(output, item_id, count.wrapping_mul(multiplier));
            }
        } else if entry.item.flags & CONTAINER_ITEM_UNRESOLVED == 0 {
            merge_rolled(output, entry.item.item_id, entry.count.wrapping_mul(multiplier));
        }
    }
    /// Materialize a container's LVLI rows once. The complete result is copied
    /// into `roll_state`; an empty result is also recorded and will not reroll.
    pub fn roll_container_with_globals<F, G>(&mut self, container_index: usize, level: u16, rng: &mut F, roll_state: &mut ContainerRollState, global_value: &G) -> bool
    where F: FnMut() -> u32, G: Fn(u32) -> f64 {
        let Some(container) = self.containers.get(container_index) else { return false; };
        let ref_form_id = container.ref_form_id;
        if roll_state.items_for(ref_form_id).is_some() { return true; }
        let templates = container.items.clone();
        let mut expanded = Vec::new();
        let mut had_leveled_list = false;
        for item in &templates {
            if let Some(list_index) = self.list_index(item.item_id) {
                had_leveled_list = true;
                let rolled = self.roll_counted_with_globals(list_index, level.max(1), item.count as u16, rng, global_value);
                for (item_id, count) in rolled {
                    if let Some(mut row) = find_item_template(&templates, &self.leveled_lists, item_id)
                        .filter(|row| row.flags & CONTAINER_ITEM_UNRESOLVED == 0).cloned()
                    {
                        row.count = i32::from(count);
                        push_merged_item(&mut expanded, row);
                    }
                }
            } else {
                push_merged_item(&mut expanded, item.clone());
            }
        }
        if !had_leveled_list { return true; }
        // Items that the original container cannot add (unknown form kinds or
        // unresolved rows) do not survive a materialized LVLI roll.
        expanded.retain(|item| item.flags & CONTAINER_ITEM_UNRESOLVED == 0);
        let saved_rows: Vec<(u32, i32)> = expanded.iter().map(|item| (item.item_id, item.count)).collect();
        if !roll_state.set_roll(ref_form_id, &saved_rows) { return false; }
        self.containers[container_index].items = expanded;
        true
    }
    /// Rebuild rolled stacks from a save before applying the per-CNTO take table.
    pub fn apply_saved_rolls(&mut self, state: &ContainerRollState) {
        for index in 0..self.containers.len() {
            let ref_form_id = self.containers[index].ref_form_id;
            let Some(saved) = state.items_for(ref_form_id) else { continue; };
            let templates = self.containers[index].items.clone();
            let mut rebuilt = Vec::with_capacity(saved.len());
            for row in saved {
                if let Some(mut item) = find_item_template(&templates, &self.leveled_lists, row.item_id)
                    .filter(|item| item.flags & CONTAINER_ITEM_UNRESOLVED == 0).cloned()
                {
                    item.count = row.count;
                    rebuilt.push(item);
                }
            }
            self.containers[index].items = rebuilt;
        }
    }
    pub fn apply_saved_takes(&mut self, state: &ContainerTakeState) {
        for container in &mut self.containers {
            for (index, item) in container.items.iter_mut().enumerate() {
                if let Ok(index) = u16::try_from(index) {
                    item.count = state.remaining_count(container.ref_form_id, index, item.count);
                }
            }
        }
    }
}
fn effective_chance_none<G>(list: &ContainerLeveledList, global_value: &G) -> u8
where G: Fn(u32) -> f64 {
    if list.global_form_id == 0 { return list.chance_none; }
    let value = global_value(list.global_form_id);
    // FISTP returns INT_MIN for NaN/out-of-range input; the engine uses its low byte.
    if !value.is_finite() || value <= -2_147_483_649.0 || value >= 2_147_483_648.0 { 0 }
    else { (value.trunc() as i32) as u8 }
}
fn merge_rolled(output: &mut Vec<(u32, u16)>, item_id: u32, count: u16) {
    if item_id == 0 || count == 0 { return; }
    if let Some((_, existing)) = output.iter_mut().find(|row| row.0 == item_id) {
        *existing = existing.wrapping_add(count);
    } else {
        output.push((item_id, count));
    }
}
fn find_item_template<'a>(items: &'a [ContainerItem], lists: &'a [ContainerLeveledList], item_id: u32) -> Option<&'a ContainerItem> {
    if lists.iter().any(|list| list.form_id == item_id) { return None; }
    items.iter().find(|item| item.item_id == item_id && !lists.iter().any(|list| list.form_id == item.item_id))
        .or_else(|| lists.iter().flat_map(|list| list.entries.iter())
            .find(|entry| entry.item.item_id == item_id && entry.nested_list.is_none())
            .map(|entry| &entry.item))
}
fn push_merged_item(rows: &mut Vec<ContainerItem>, item: ContainerItem) {
    if let Some(existing) = rows.iter_mut().find(|row| row.item_id == item.item_id) {
        existing.count = (existing.count as u16).wrapping_add(item.count as u16) as i32;
    } else {
        rows.push(item);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContainerTakeEntry {
    pub container_ref_id: u32,
    pub item_index: u16,
    pub remaining_count: i32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerTakeState {
    entries: [ContainerTakeEntry; MAX_CONTAINER_TAKES],
    len: usize,
}
impl Default for ContainerTakeState {
    fn default() -> Self { Self::new() }
}
impl ContainerTakeState {
    pub const fn new() -> Self {
        Self { entries: [ContainerTakeEntry { container_ref_id: 0, item_index: 0, remaining_count: 0 }; MAX_CONTAINER_TAKES], len: 0 }
    }
    pub fn entries(&self) -> &[ContainerTakeEntry] { &self.entries[..self.len] }
    pub fn remaining_count(&self, container_ref_id: u32, item_index: u16, initial_count: i32) -> i32 {
        self.entries().iter().find(|row| row.container_ref_id == container_ref_id && row.item_index == item_index)
            .map_or(initial_count, |row| row.remaining_count)
    }
    pub fn can_set_remaining_count(&self, container_ref_id: u32, item_index: u16) -> bool {
        self.entries().iter().any(|row| row.container_ref_id == container_ref_id && row.item_index == item_index)
            || self.len < MAX_CONTAINER_TAKES
    }
    pub fn set_remaining_count(&mut self, container_ref_id: u32, item_index: u16, remaining_count: i32) -> bool {
        if container_ref_id == 0 || remaining_count < 0 { return false; }
        if let Some(row) = self.entries[..self.len].iter_mut()
            .find(|row| row.container_ref_id == container_ref_id && row.item_index == item_index)
        {
            row.remaining_count = remaining_count;
            return true;
        }
        if self.len >= MAX_CONTAINER_TAKES { return false; }
        self.entries[self.len] = ContainerTakeEntry { container_ref_id, item_index, remaining_count };
        self.len += 1;
        true
    }
    /// Keep take rows for containers accepted by `keep`; return the number removed.
    /// The fixed-capacity array is compacted in place and does not allocate.
    pub fn retain_containers<F>(&mut self, mut keep: F) -> usize
    where F: FnMut(u32) -> bool {
        let old_len = self.len;
        let mut write = 0usize;
        for read in 0..old_len {
            let entry = self.entries[read];
            if keep(entry.container_ref_id) {
                self.entries[write] = entry;
                write += 1;
            }
        }
        self.len = write;
        old_len - write
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContainerRollRecord {
    pub container_ref_id: u32,
    pub item_start: u32,
    pub item_count: u16,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContainerRollItem {
    pub item_id: u32,
    pub count: i32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContainerRollState {
    records: [ContainerRollRecord; MAX_CONTAINER_ROLLS],
    items: [ContainerRollItem; MAX_CONTAINER_ROLL_ITEMS],
    record_len: usize,
    item_len: usize,
}
impl Default for ContainerRollState {
    fn default() -> Self { Self::new() }
}
impl ContainerRollState {
    pub const fn new() -> Self {
        Self {
            records: [ContainerRollRecord { container_ref_id: 0, item_start: 0, item_count: 0 }; MAX_CONTAINER_ROLLS],
            items: [ContainerRollItem { item_id: 0, count: 0 }; MAX_CONTAINER_ROLL_ITEMS],
            record_len: 0,
            item_len: 0,
        }
    }
    pub fn entries(&self) -> &[ContainerRollRecord] { &self.records[..self.record_len] }
    pub fn items(&self, record: &ContainerRollRecord) -> &[ContainerRollItem] {
        let start = record.item_start as usize;
        let end = start.saturating_add(usize::from(record.item_count));
        self.items.get(start..end).unwrap_or(&[])
    }
    pub fn items_for(&self, container_ref_id: u32) -> Option<&[ContainerRollItem]> {
        self.entries().iter().find(|row| row.container_ref_id == container_ref_id).map(|row| self.items(row))
    }
    pub fn set_roll(&mut self, container_ref_id: u32, rows: &[(u32, i32)]) -> bool {
        if container_ref_id == 0 || rows.len() > u16::MAX as usize || self.record_len >= MAX_CONTAINER_ROLLS
            || self.entries().iter().any(|row| row.container_ref_id == container_ref_id)
            || self.item_len.checked_add(rows.len()).map_or(true, |end| end > MAX_CONTAINER_ROLL_ITEMS)
            || rows.iter().any(|(item_id, count)| *item_id == 0 || *count <= 0)
        {
            return false;
        }
        let start = self.item_len;
        for (offset, (item_id, count)) in rows.iter().enumerate() {
            self.items[start + offset] = ContainerRollItem { item_id: *item_id, count: *count };
        }
        self.item_len += rows.len();
        self.records[self.record_len] = ContainerRollRecord {
            container_ref_id,
            item_start: start as u32,
            item_count: rows.len() as u16,
        };
        self.record_len += 1;
        true
    }
    /// Keep saved rolls for containers accepted by `keep`.
    /// Returns `(removed_records, removed_item_rows)`; compaction is in-place.
    pub fn retain_containers<F>(&mut self, mut keep: F) -> (usize, usize)
    where F: FnMut(u32) -> bool {
        let old_record_len = self.record_len;
        let old_item_len = self.item_len;
        let mut write_record = 0usize;
        let mut write_item = 0usize;
        for read_record in 0..old_record_len {
            let record = self.records[read_record];
            let start = record.item_start as usize;
            let count = usize::from(record.item_count);
            let Some(end) = start.checked_add(count) else { continue; };
            if end > old_item_len || !keep(record.container_ref_id) {
                continue;
            }
            for offset in 0..count {
                let item = self.items[start + offset];
                self.items[write_item + offset] = item;
            }
            self.records[write_record] = ContainerRollRecord {
                container_ref_id: record.container_ref_id,
                item_start: write_item as u32,
                item_count: record.item_count,
            };
            write_item += count;
            write_record += 1;
        }
        self.record_len = write_record;
        self.item_len = write_item;
        (old_record_len - write_record, old_item_len - write_item)
    }
}

/// FNV XLOC uses level 0 for an unlocked reference. Lockpicking is a later task.
pub const fn can_open(lock_level: u8) -> bool { lock_level == 0 }
/// Take one unit from one materialized CNTO row. Any item still marked
/// unresolved is rejected rather than entering the player inventory.
pub fn take_one(
    state: &mut ContainerTakeState,
    container: &mut ContainerRecord,
    item_index: usize,
    inventory: &mut Inventory,
) -> bool {
    let Ok(saved_index) = u16::try_from(item_index) else { return false; };
    let Some(item) = container.items.get_mut(item_index) else { return false; };
    if item.flags & CONTAINER_ITEM_UNRESOLVED != 0 || item.item_id == 0 || item.count <= 0
        || !state.can_set_remaining_count(container.ref_form_id, saved_index)
    {
        return false;
    }
    if !inventory.add_item(item.item_id, 1, item.unit_weight, item.unit_value) { return false; }
    item.count -= 1;
    state.set_remaining_count(container.ref_form_id, saved_index, item.count)
}
/// Take every resolvable stack that fits in the 64-slot player inventory.
/// The return value is the number of item units moved, not the number of rows.
pub fn take_all(
    state: &mut ContainerTakeState,
    container: &mut ContainerRecord,
    inventory: &mut Inventory,
) -> usize {
    let mut moved = 0usize;
    for item_index in 0..container.items.len() {
        let Ok(saved_index) = u16::try_from(item_index) else { continue; };
        let item = &mut container.items[item_index];
        let count = item.count;
        if item.flags & CONTAINER_ITEM_UNRESOLVED != 0 || item.item_id == 0 || count <= 0
            || !state.can_set_remaining_count(container.ref_form_id, saved_index)
        {
            continue;
        }
        if inventory.add_item(item.item_id, count, item.unit_weight, item.unit_value) {
            item.count = 0;
            if state.set_remaining_count(container.ref_form_id, saved_index, 0) {
                moved = moved.saturating_add(count as usize);
            } else {
                let _ = inventory.remove_item(item.item_id, count);
                item.count = count;
            }
        }
    }
    moved
}
/// Take one unit from a transient actor-backed container. Unlike static CNT1
/// containers, the caller persists the new count by writing it back to the
/// actor's GameReferenceState inventory; no ContainerTakeState row is needed.
pub fn take_one_untracked(
    container: &mut ContainerRecord,
    item_index: usize,
    inventory: &mut Inventory,
) -> bool {
    let Some(item) = container.items.get_mut(item_index) else { return false; };
    if item.flags & CONTAINER_ITEM_UNRESOLVED != 0 || item.item_id == 0
        || item.count <= 0 || !item.unit_weight.is_finite()
    {
        return false;
    }
    if !inventory.add_item(item.item_id, 1, item.unit_weight, item.unit_value) {
        return false;
    }
    item.count -= 1;
    true
}
/// Take every resolvable stack that fits. The actor reference inventory is the
/// durable source of truth after `ContainerRecord::write_back_actor_inventory`.
pub fn take_all_untracked(container: &mut ContainerRecord, inventory: &mut Inventory) -> usize {
    let mut moved = 0usize;
    for item in &mut container.items {
        let count = item.count;
        if item.flags & CONTAINER_ITEM_UNRESOLVED != 0 || item.item_id == 0
            || count <= 0 || !item.unit_weight.is_finite()
        {
            continue;
        }
        if inventory.add_item(item.item_id, count, item.unit_weight, item.unit_value) {
            item.count = 0;
            moved = moved.saturating_add(count as usize);
        }
    }
    moved
}
fn put_u16(out: &mut Vec<u8>, value: u16) { out.extend_from_slice(&value.to_le_bytes()); }
fn put_u32(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_le_bytes()); }
fn put_i32(out: &mut Vec<u8>, value: i32) { out.extend_from_slice(&value.to_le_bytes()); }
fn put_f32(out: &mut Vec<u8>, value: f32) { out.extend_from_slice(&value.to_le_bytes()); }
fn put_string(out: &mut Vec<u8>, value: &str) -> Result<(), String> {
    if value.len() > MAX_STRING_BYTES { return Err("CNT1 string exceeds limit".to_owned()); }
    let len = u32::try_from(value.len()).map_err(|_| "CNT1 string exceeds u32".to_owned())?;
    put_u32(out, len);
    out.extend_from_slice(value.as_bytes());
    Ok(())
}
struct Reader<'a> { bytes: &'a [u8], offset: usize }
impl<'a> Reader<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        let end = self.offset.checked_add(count).ok_or_else(|| "CNT1 offset overflow".to_owned())?;
        let value = self.bytes.get(self.offset..end).ok_or_else(|| "CNT1 is truncated".to_owned())?;
        self.offset = end;
        Ok(value)
    }
    fn u8(&mut self) -> Result<u8, String> { Ok(self.take(1)?[0]) }
    fn u16(&mut self) -> Result<u16, String> { let b = self.take(2)?; Ok(u16::from_le_bytes([b[0], b[1]])) }
    fn u32(&mut self) -> Result<u32, String> { let b = self.take(4)?; Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]])) }
    fn i32(&mut self) -> Result<i32, String> { Ok(self.u32()? as i32) }
    fn f32(&mut self) -> Result<f32, String> { Ok(f32::from_bits(self.u32()?)) }
    fn count(&mut self, maximum: usize) -> Result<usize, String> {
        let count = self.u32()? as usize;
        if count > maximum { return Err("CNT1 count exceeds limit".to_owned()); }
        Ok(count)
    }
    fn string(&mut self) -> Result<String, String> {
        let len = self.count(MAX_STRING_BYTES)?;
        let bytes = self.take(len)?;
        core::str::from_utf8(bytes).map(str::to_owned).map_err(|_| "CNT1 string is not UTF-8".to_owned())
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn item(item_id: u32, name: &str, count: i32) -> ContainerItem {
        ContainerItem { item_id, count, unit_weight: 0.5, unit_value: 10, kind_code: 9, flags: 0, name: name.to_owned() }
    }
    fn list(form_id: u32, flags: u8, chance_none: u8, entries: Vec<ContainerLeveledEntry>) -> ContainerLeveledList {
        ContainerLeveledList { form_id, chance_none, flags, global_form_id: 0, entries }
    }
    fn entry(level: u16, count: u16, item_id: u32, nested_list: Option<u16>) -> ContainerLeveledEntry {
        ContainerLeveledEntry { level, count, item: item(item_id, "leaf", i32::from(count)), nested_list }
    }
    fn old_v1_fixture() -> Vec<u8> {
        let mut body = Vec::new();
        put_u32(&mut body, 1);
        put_u32(&mut body, 0x1001);
        put_u32(&mut body, 0x2001);
        for value in [1.0f32, 2.0, 3.0] { put_f32(&mut body, value); }
        body.push(0); body.push(1); put_u16(&mut body, 0);
        put_u32(&mut body, 0); // empty name
        put_u32(&mut body, 0); // no contents
        let mut bytes = b"CNT1".to_vec();
        put_u32(&mut bytes, 1);
        put_u32(&mut bytes, body.len() as u32);
        bytes.extend_from_slice(&body);
        bytes
    }
    #[test]
    fn old_v1_sidecar_still_loads_and_v2_round_trips_optional_sections() {
        let old = ContainerTable::parse(&old_v1_fixture()).unwrap();
        assert_eq!(old.containers.len(), 1);
        assert!(old.containers[0].name.is_empty());
        assert!(old.containers[0].items.is_empty());
        let current = ContainerTable {
            containers: old.containers.clone(),
            leveled_lists: vec![
                list(0x5001, 0x05, 0, vec![entry(1, 2, 0x3001, None), entry(5, 1, 0x3002, None)]),
                list(0x5002, 0x00, 100, Vec::new()),
            ],
        };
        let bytes = current.encode().unwrap();
        assert_eq!(u32::from_le_bytes(bytes[4..8].try_into().unwrap()), 2);
        assert_eq!(ContainerTable::parse(&bytes).unwrap(), current);
    }
    #[test]
    fn hand_built_lvli_sidecar_bytes_roll_all_list_modes() {
        let source = ContainerTable {
            containers: Vec::new(),
            leveled_lists: vec![
                list(0x5001, 0x00, 0, vec![entry(1, 1, 0x3001, None)]),
                list(0x5002, 0x00, 100, vec![entry(1, 1, 0x3002, None)]),
                list(0x5003, 0x04, 0, vec![entry(1, 2, 0x3003, None), entry(1, 1, 0x3004, None)]),
                list(0x5004, 0x02, 0, vec![entry(1, 1, 0x3005, None), entry(1, 1, 0x3006, None)]),
                list(0x5005, 0x00, 0, vec![entry(1, 2, 0x5004, Some(3))]),
            ],
        };
        let bytes = source.encode().unwrap();
        let table = ContainerTable::parse(&bytes).unwrap();
        let mut rng = || 99;
        assert_eq!(table.roll(0, 0, &mut rng), vec![(0x3001, 1)]);
        assert!(table.roll(1, 1, &mut rng).is_empty());
        assert_eq!(table.roll(2, 1, &mut rng), vec![(0x3003, 2), (0x3004, 1)]);
        let nested = table.roll(4, 1, &mut rng);
        assert_eq!(nested.iter().map(|row| row.1).sum::<i32>(), 2);
        let mut a_state = 0x1234_5678u32;
        let mut b_state = 0x1234_5678u32;
        let mut a_rng = || { a_state ^= a_state << 13; a_state ^= a_state >> 17; a_state ^= a_state << 5; a_state };
        let mut b_rng = || { b_state ^= b_state << 13; b_state ^= b_state >> 17; b_state ^= b_state << 5; b_state };
        assert_eq!(table.roll(3, 1, &mut a_rng), table.roll(3, 1, &mut b_rng));
    }
    #[test]
    fn chance_none_zero_picks_and_one_hundred_returns_none() {
        let table = ContainerTable {
            containers: Vec::new(),
            leveled_lists: vec![
                list(0x5001, 0, 0, vec![entry(1, 1, 0x3001, None)]),
                list(0x5002, 0, 100, vec![entry(1, 1, 0x3002, None)]),
            ],
        };
        let mut rng = || 0;
        assert_eq!(table.roll(0, 1, &mut rng), vec![(0x3001, 1)]);
        assert!(table.roll(1, 1, &mut rng).is_empty());
    }
    #[test]
    fn use_all_adds_every_entry_and_nested_lists_multiply_counts() {
        let table = ContainerTable {
            containers: Vec::new(),
            leveled_lists: vec![
                list(0x5001, 0x04, 0, vec![entry(1, 2, 0x3001, None), entry(20, 1, 0x3002, None)]),
                list(0x5002, 0, 0, vec![entry(1, 3, 0x3003, None)]),
                list(0x5003, 0, 0, vec![entry(1, 2, 0x5002, Some(1))]),
            ],
        };
        let mut rng = || 99;
        let all = table.roll(0, 1, &mut rng);
        assert_eq!(all, vec![(0x3001, 2), (0x3002, 1)]);
        let nested = table.roll(2, 1, &mut rng);
        assert_eq!(nested, vec![(0x3003, 6)]);
    }
    #[test]
    fn use_all_chance_failure_adds_nothing() {
        let table = ContainerTable {
            containers: Vec::new(),
            leveled_lists: vec![list(
                0x5001,
                0x04,
                50,
                vec![entry(1, 2, 0x3001, None), entry(1, 1, 0x3002, None)],
            )],
        };
        let mut draws = 0;
        let mut rng = || { draws += 1; 0 };
        assert!(table.roll(0, 1, &mut rng).is_empty());
        assert_eq!(draws, 1);
    }
    #[test]
    fn calculate_from_all_levels_uses_all_eligible_entries() {
        let table = ContainerTable {
            containers: Vec::new(),
            leveled_lists: vec![
                list(0x5001, 0x01, 0, vec![entry(1, 1, 0x3001, None), entry(2, 1, 0x3002, None), entry(3, 1, 0x3003, None)]),
                list(0x5002, 0x00, 0, vec![entry(1, 1, 0x3001, None), entry(2, 1, 0x3002, None), entry(3, 1, 0x3003, None)]),
            ],
        };
        let mut all_rng = || 0;
        let mut highest_rng = || 0;
        assert_eq!(table.roll(0, 3, &mut all_rng), vec![(0x3001, 1)]);
        assert_eq!(table.roll(1, 3, &mut highest_rng), vec![(0x3003, 1)]);
    }
    #[test]
    fn level_zero_is_one_and_global_chance_none_truncates_to_low_byte() {
        let table = ContainerTable {
            containers: Vec::new(),
            leveled_lists: vec![ContainerLeveledList {
                form_id: 0x5001, chance_none: 100, flags: 0, global_form_id: 0x9001,
                entries: vec![entry(1, 1, 0x3001, None)],
            }],
        };
        let mut rng = || 99;
        assert_eq!(table.roll_with_globals(0, 0, &mut rng, &|id| if id == 0x9001 { 0.9 } else { 0.0 }), vec![(0x3001, 1)]);
        let mut rng = || 0;
        assert!(table.roll_with_globals(0, 0, &mut rng, &|_| 100.0).is_empty());
    }
    #[test]
    fn mult_calc_picks_once_per_count_and_fixed_rng_is_repeatable() {
        let table = ContainerTable {
            containers: Vec::new(),
            leveled_lists: vec![list(0x5001, 0x02, 0, vec![entry(1, 1, 0x3001, None), entry(1, 1, 0x3002, None)])],
        };
        let mut a_state = 0x1234_5678u32;
        let mut b_state = 0x1234_5678u32;
        let mut a_rng = || { a_state ^= a_state << 13; a_state ^= a_state >> 17; a_state ^= a_state << 5; a_state };
        let mut b_rng = || { b_state ^= b_state << 13; b_state ^= b_state >> 17; b_state ^= b_state << 5; b_state };
        let a = table.roll_counted_with_globals(0, 1, 7, &mut a_rng, &|_| 0.0);
        let b = table.roll_counted_with_globals(0, 1, 7, &mut b_rng, &|_| 0.0);
        assert_eq!(a, b);
        assert_eq!(a.iter().map(|row| u32::from(row.1)).sum::<u32>(), 7);
    }
    #[test]
    fn container_roll_is_stored_even_when_empty_and_restored_before_takes() {
        let original = ContainerRecord {
            ref_form_id: 0x1001, base_form_id: 0x2001, pos: [0.0; 3], lock_level: 0,
            respawns: false, name: "Desk".to_owned(), disabled: false,
            items: vec![ContainerItem { item_id: 0x5001, count: 1, unit_weight: 0.0, unit_value: 0, kind_code: 0,
                flags: CONTAINER_ITEM_UNRESOLVED, name: "LVLI".to_owned() }],
        };
        let table = ContainerTable {
            containers: vec![original],
            leveled_lists: vec![list(0x5001, 0, 100, vec![entry(1, 1, 0x3001, None)])],
        };
        let mut live = table.clone();
        let mut state = ContainerRollState::new();
        let mut rng = || 0;
        assert!(live.roll_container_with_globals(0, 1, &mut rng, &mut state, &|_| 0.0));
        assert!(live.containers[0].items.is_empty());
        assert_eq!(state.items_for(0x1001), Some(&[][..]));
        let mut after_load = table;
        after_load.apply_saved_rolls(&state);
        assert!(after_load.containers[0].items.is_empty());
    }
    #[test]
    fn opened_container_keeps_the_same_rolled_stacks_and_does_not_reroll() {
        let source = ContainerTable {
            containers: vec![ContainerRecord {
                ref_form_id: 0x1002, base_form_id: 0x2002, pos: [0.0; 3], lock_level: 0,
                respawns: false, name: "Cabinet".to_owned(), disabled: false,
                items: vec![ContainerItem { item_id: 0x5002, count: 1, unit_weight: 0.0, unit_value: 0, kind_code: 0,
                    flags: CONTAINER_ITEM_UNRESOLVED, name: "LVLI".to_owned() }],
            }],
            leveled_lists: vec![list(0x5002, 0, 0, vec![entry(1, 3, 0x3002, None)])],
        };
        let bytes = source.encode().unwrap();
        let mut live = ContainerTable::parse(&bytes).unwrap();
        let mut saved = ContainerRollState::new();
        let draws = std::cell::Cell::new(0u32);
        let mut rng = || { draws.set(draws.get() + 1); 7 };
        assert!(live.roll_container_with_globals(0, 1, &mut rng, &mut saved, &|_| 0.0));
        let first = live.containers[0].items.clone();
        assert_eq!(first.len(), 1);
        assert_eq!((first[0].item_id, first[0].count), (0x3002, 3));
        let draws_after_first = draws.get();
        assert!(live.roll_container_with_globals(0, 1, &mut rng, &mut saved, &|_| 0.0));
        assert_eq!(draws.get(), draws_after_first);
        assert_eq!(live.containers[0].items, first);

        let mut after_load = ContainerTable::parse(&bytes).unwrap();
        after_load.apply_saved_rolls(&saved);
        assert_eq!(after_load.containers[0].items, first);
    }
    #[test]
    fn take_one_and_take_all_update_container_and_player_inventory() {
        let mut state = ContainerTakeState::new();
        let mut container = ContainerRecord {
            ref_form_id: 0x1001, base_form_id: 0x2001, pos: [0.0; 3], lock_level: 0,
            respawns: false, name: "Desk".to_owned(), disabled: false,
            items: vec![
                item(0x3001, "Scrap", 4),
                item(0x3002, "Junk", 2),
                ContainerItem { item_id: 0x4001, count: 1, unit_weight: 0.0, unit_value: 0, kind_code: 0, flags: CONTAINER_ITEM_UNRESOLVED, name: "LVLI".to_owned() },
            ],
        };
        let mut inventory = Inventory::new();
        assert!(take_one(&mut state, &mut container, 0, &mut inventory));
        assert_eq!(container.items[0].count, 3);
        assert_eq!(inventory.count_of(0x3001), 1);
        assert_eq!(take_all(&mut state, &mut container, &mut inventory), 5);
        assert_eq!(container.items[0].count, 0);
        assert_eq!(container.items[1].count, 0);
        assert_eq!(container.items[2].count, 1);
        assert_eq!(inventory.count_of(0x3001), 4);
        assert_eq!(inventory.count_of(0x3002), 2);
        let mut baked = ContainerTable { containers: vec![container.clone()], leveled_lists: Vec::new() };
        baked.containers[0].items[0].count = 4;
        baked.containers[0].items[1].count = 2;
        baked.apply_saved_takes(&state);
        assert_eq!(baked.containers[0].items[0].count, 0);
        assert_eq!(baked.containers[0].items[1].count, 0);
    }
    fn dead_actor_fixture() -> GameReferenceState {
        let mut reference = GameReferenceState::empty();
        reference.form_id = 0x1001;
        reference.base_form_id = 0x2001;
        reference.dead = true;
        reference.position = crate::host::Vec3::new(1.0, 2.0, 3.0);
        assert!(reference.inventory.add_item(0x3001, 4, 0.5, 10));
        assert!(reference.inventory.add_item(0x3002, 2, 1.5, 25));
        assert!(reference.inventory.mark_ref_picked_up(0x9001));
        reference
    }
    fn item_table_fixture() -> Vec<u8> {
        let name = b"Stimpak";
        let mut row = [0u8; crate::items::ITEMS_ENTRY_BYTES];
        row[0..4].copy_from_slice(&0x3001u32.to_le_bytes());
        row[4] = crate::items::ItemType::Alch as u8;
        row[8..12].copy_from_slice(&99i32.to_le_bytes());
        row[12..16].copy_from_slice(&0.25f32.to_le_bytes());
        row[16..20].copy_from_slice(&0u32.to_le_bytes());
        row[20..24].copy_from_slice(&(name.len() as u32).to_le_bytes());
        row[24..28].copy_from_slice(&(name.len() as u32).to_le_bytes());
        row[28..32].copy_from_slice(&0u32.to_le_bytes());
        let mut bytes = Vec::new();
        bytes.extend_from_slice(crate::items::ITEMS_MAGIC);
        bytes.extend_from_slice(&crate::items::ITEMS_VERSION.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&(name.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&row);
        bytes.extend_from_slice(name);
        bytes
    }
    #[test]
    fn corpse_adapter_uses_optional_it1_name_and_kind_but_keeps_live_slot_values() {
        let mut reference = dead_actor_fixture();
        let bytes = item_table_fixture();
        let item_table = ItemTable::parse(&bytes).unwrap();
        let corpse = ContainerRecord::from_actor_inventory(
            &reference, "Powder Ganger", [4.0, 5.0, 6.0], Some(&item_table),
        ).unwrap();
        assert_eq!(corpse.items[0].name, "Stimpak");
        assert_eq!(corpse.items[0].kind_code, crate::items::ItemType::Alch as u8);
        assert_eq!(corpse.items[0].unit_weight, 0.5);
        assert_eq!(corpse.items[0].unit_value, 10);
        assert_eq!(corpse.pos, [4.0, 5.0, 6.0]);
        corpse.write_back_actor_inventory(&mut reference).unwrap();
        assert_eq!(reference.position, Vec3::new(4.0, 5.0, 6.0));
    }
    #[test]
    fn corpse_menu_looting_writes_remaining_rows_back_and_keeps_pick_ledger() {
        let mut reference = dead_actor_fixture();
        let mut corpse = ContainerRecord::from_actor_inventory(&reference, "Powder Ganger", [1.0, 2.0, 3.0], None).unwrap();
        assert_eq!(corpse.ref_form_id, 0x1001);
        assert_eq!(corpse.base_form_id, 0x2001);
        assert_eq!(corpse.pos, [1.0, 2.0, 3.0]);
        assert_eq!(corpse.name, "Powder Ganger");
        assert_eq!(corpse.items.len(), 2);
        assert_eq!((corpse.items[0].item_id, corpse.items[0].count), (0x3001, 4));
        assert_eq!((corpse.items[1].item_id, corpse.items[1].count), (0x3002, 2));

        let mut player_inventory = Inventory::new();
        assert!(take_one_untracked(&mut corpse, 0, &mut player_inventory));
        assert_eq!(corpse.items[0].count, 3);
        assert_eq!(take_all_untracked(&mut corpse, &mut player_inventory), 5);
        assert_eq!(player_inventory.count_of(0x3001), 4);
        assert_eq!(player_inventory.count_of(0x3002), 2);

        corpse.write_back_actor_inventory(&mut reference).unwrap();
        assert_eq!(reference.inventory.count_of(0x3001), 0);
        assert_eq!(reference.inventory.count_of(0x3002), 0);
        assert!(reference.inventory.is_ref_picked_up(0x9001));
        assert_eq!(reference.position, Vec3::new(1.0, 2.0, 3.0));
    }
    #[test]
    fn corpse_adapter_rejects_living_or_mismatched_references_and_is_atomic_on_bad_rows() {
        let mut reference = dead_actor_fixture();
        reference.dead = false;
        assert!(ContainerRecord::from_actor_inventory(&reference, "Living NPC", [1.0, 2.0, 3.0], None).is_err());
        reference.dead = true;
        let mut corpse = ContainerRecord::from_actor_inventory(&reference, "NPC", [1.0, 2.0, 3.0], None).unwrap();
        let mut other = GameReferenceState::empty();
        other.form_id = 0x1002;
        other.base_form_id = 0x2001;
        other.dead = true;
        assert!(corpse.write_back_actor_inventory(&mut other).is_err());

        corpse.items.push(ContainerItem {
            item_id: 0,
            count: 1,
            unit_weight: 0.0,
            unit_value: 0,
            kind_code: 0,
            flags: 0,
            name: String::new(),
        });
        assert!(corpse.write_back_actor_inventory(&mut reference).is_err());
        assert_eq!(reference.inventory.count_of(0x3001), 4);
        assert_eq!(reference.inventory.count_of(0x3002), 2);
    }
    #[test]
    fn locked_container_is_not_openable() {
        assert!(can_open(0));
        assert!(!can_open(1));
        assert!(!can_open(100));
    }
}

