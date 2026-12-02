use crate::inventory::Inventory;

pub const CONTAINER_ITEM_UNRESOLVED: u8 = 0x01;
pub const MAX_CONTAINER_TAKES: usize = 4096;
const SIDE_MAGIC: &[u8; 4] = b"CNT1";
const SIDE_VERSION: u32 = 1;
const MAX_CONTAINERS: usize = 65_536;
const MAX_ITEMS_PER_CONTAINER: usize = 65_535;
const MAX_STRING_BYTES: usize = 16_384;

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

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ContainerTable {
    pub containers: Vec<ContainerRecord>,
}

impl ContainerTable {
    /// CNT1: magic, u32 version, u32 body byte count, then length-prefixed rows.
    /// Every string is UTF-8 preceded by a u32 byte length. All integers and
    /// floats are little-endian. Reserved fields must be zero.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        if self.containers.len() > MAX_CONTAINERS {
            return Err("CNT1 has too many containers".to_owned());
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
        if version != SIDE_VERSION {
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
        if reader.offset != reader.bytes.len() {
            return Err("CNT1 has trailing bytes".to_owned());
        }
        Ok(Self { containers })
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
        self.entries().iter()
            .find(|row| row.container_ref_id == container_ref_id && row.item_index == item_index)
            .map_or(initial_count, |row| row.remaining_count)
    }

    pub fn can_set_remaining_count(&self, container_ref_id: u32, item_index: u16) -> bool {
        if container_ref_id == 0 { return false; }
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
}

/// FNV XLOC uses level 0 for an unlocked reference. Lockpicking is a later task.
pub const fn can_open(lock_level: u8) -> bool { lock_level == 0 }

/// Take one unit from one CNTO row. Unresolved LVLI rows are visible to the UI
/// but deliberately cannot be transferred until a runtime leveled-list resolver exists.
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

    fn hand_built_fixture() -> Vec<u8> {
        let mut body = Vec::new();
        put_u32(&mut body, 2);
        // Empty-name, empty-content container tests optional FULL/CNTO data.
        put_u32(&mut body, 0x0000_1001);
        put_u32(&mut body, 0x0000_2001);
        for value in [1.0f32, 2.0, 3.0] { put_f32(&mut body, value); }
        body.push(0);
        body.push(1);
        put_u16(&mut body, 0);
        put_u32(&mut body, 0);
        put_u32(&mut body, 0);
        // Named container with resolved and unresolved contents.
        put_u32(&mut body, 0x0000_1002);
        put_u32(&mut body, 0x0000_2002);
        for value in [4.0f32, 5.0, 6.0] { put_f32(&mut body, value); }
        body.push(2);
        body.push(0);
        put_u16(&mut body, 0);
        put_u32(&mut body, 4);
        body.extend_from_slice(b"Desk");
        put_u32(&mut body, 2);
        put_u32(&mut body, 0x0000_3001);
        put_i32(&mut body, 3);
        put_f32(&mut body, 0.5);
        put_i32(&mut body, 12);
        body.push(9);
        body.push(0);
        put_u16(&mut body, 0);
        put_u32(&mut body, 5);
        body.extend_from_slice(b"Scrap");
        put_u32(&mut body, 0x0000_4001);
        put_i32(&mut body, 1);
        put_f32(&mut body, 0.0);
        put_i32(&mut body, 0);
        body.push(0);
        body.push(CONTAINER_ITEM_UNRESOLVED);
        put_u16(&mut body, 0);
        put_u32(&mut body, 8);
        body.extend_from_slice(b"LVLI row");
        let mut bytes = b"CNT1".to_vec();
        put_u32(&mut bytes, 1);
        put_u32(&mut bytes, body.len() as u32);
        bytes.extend_from_slice(&body);
        bytes
    }

    #[test]
    fn sidecar_round_trip_handles_names_empty_contents_and_unresolved_rows() {
        let bytes = hand_built_fixture();
        let parsed = ContainerTable::parse(&bytes).unwrap();
        assert_eq!(parsed.containers.len(), 2);
        assert_eq!(parsed.containers[0].name, "");
        assert!(parsed.containers[0].items.is_empty());
        assert_eq!(parsed.containers[1].name, "Desk");
        assert_eq!(parsed.containers[1].items[0].count, 3);
        assert_eq!(parsed.containers[1].items[1].flags, CONTAINER_ITEM_UNRESOLVED);
        let encoded = parsed.encode().unwrap();
        assert_eq!(ContainerTable::parse(&encoded).unwrap(), parsed);
    }

    #[test]
    fn take_one_and_take_all_update_container_and_player_inventory() {
        let mut state = ContainerTakeState::new();
        let mut container = ContainerRecord {
            ref_form_id: 0x1001, base_form_id: 0x2001, pos: [0.0; 3], lock_level: 0,
            respawns: false, name: "Desk".to_owned(), disabled: false,
            items: vec![
                ContainerItem { item_id: 0x3001, count: 4, unit_weight: 0.5, unit_value: 12, kind_code: 9, flags: 0, name: "Scrap".to_owned() },
                ContainerItem { item_id: 0x3002, count: 2, unit_weight: 1.0, unit_value: 5, kind_code: 1, flags: 0, name: "Junk".to_owned() },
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
        let mut baked = ContainerTable { containers: vec![container.clone()] };
        baked.containers[0].items[0].count = 4;
        baked.containers[0].items[1].count = 2;
        baked.apply_saved_takes(&state);
        assert_eq!(baked.containers[0].items[0].count, 0);
        assert_eq!(baked.containers[0].items[1].count, 0);
    }

    #[test]
    fn locked_container_is_not_openable() {
        assert!(can_open(0));
        assert!(!can_open(1));
        assert!(!can_open(100));
    }
}
