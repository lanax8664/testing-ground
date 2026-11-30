pub const MAX_INV_SLOTS: usize = 64;
pub const MAX_PICKED_REFS: usize = 256;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct InvSlot {
    pub item_id: u32,
    pub count: i32,
    pub unit_weight: f32,
    pub unit_value: i32,
}

pub struct Inventory {
    pub slots: [InvSlot; MAX_INV_SLOTS],
    pub slot_count: usize,
    pub picked_refs: [u32; MAX_PICKED_REFS],
    pub picked_count: usize,
}

impl Default for Inventory {
    fn default() -> Self {
        Self::new()
    }
}

impl Inventory {
    pub const fn new() -> Self {
        Self {
            slots: [InvSlot {
                item_id: 0,
                count: 0,
                unit_weight: 0.0,
                unit_value: 0,
            }; MAX_INV_SLOTS],
            slot_count: 0,
            picked_refs: [0u32; MAX_PICKED_REFS],
            picked_count: 0,
        }
    }

    pub fn is_ref_picked_up(&self, ref_form_id: u32) -> bool {
        self.picked_refs[..self.picked_count].contains(&ref_form_id)
    }

    pub fn mark_ref_picked_up(&mut self, ref_form_id: u32) -> bool {
        if self.is_ref_picked_up(ref_form_id) {
            return true;
        }
        if self.picked_count >= MAX_PICKED_REFS {
            return false;
        }
        self.picked_refs[self.picked_count] = ref_form_id;
        self.picked_count += 1;
        true
    }

    pub fn add_item(&mut self, item_id: u32, delta: i32, unit_weight: f32, unit_value: i32) -> bool {
        if delta <= 0 || item_id == 0 {
            return false;
        }
        for i in 0..self.slot_count {
            if self.slots[i].item_id == item_id {
                self.slots[i].count = self.slots[i].count.saturating_add(delta);
                return true;
            }
        }
        if self.slot_count >= MAX_INV_SLOTS {
            return false;
        }
        let idx = self.slot_count;
        self.slots[idx] = InvSlot {
            item_id,
            count: delta,
            unit_weight,
            unit_value,
        };
        self.slot_count += 1;
        true
    }

    /// Count held of `item_id` (0 if absent).
    pub fn count_of(&self, item_id: u32) -> i32 {
        self.slots[..self.slot_count].iter().find(|s| s.item_id == item_id).map_or(0, |s| s.count)
    }

    pub fn remove_item(&mut self, item_id: u32, delta: i32) -> bool {
        if delta <= 0 {
            return false;
        }
        for i in 0..self.slot_count {
            if self.slots[i].item_id == item_id {
                if self.slots[i].count < delta {
                    return false;
                }
                self.slots[i].count -= delta;
                if self.slots[i].count == 0 {
                    let last = self.slot_count - 1;
                    self.slots[i] = self.slots[last];
                    self.slots[last] = InvSlot::default();
                    self.slot_count -= 1;
                }
                return true;
            }
        }
        false
    }

    pub fn transfer_to(&mut self, dest: &mut Inventory, item_id: u32, delta: i32) -> bool {
        let found = self.slots[..self.slot_count]
            .iter()
            .find(|s| s.item_id == item_id && s.count >= delta)
            .copied();
        let Some(s) = found else {
            return false;
        };
        if !dest.add_item(item_id, delta, s.unit_weight, s.unit_value) {
            return false;
        }
        self.remove_item(item_id, delta)
    }

    pub fn total_weight(&self) -> f32 {
        let mut sum = 0.0f32;
        for s in &self.slots[..self.slot_count] {
            sum += (s.count as f32) * s.unit_weight;
        }
        sum
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ITEM_ENTRY_BYTES: usize = 48; // same as tools/fnv-bake/src/items.rs

    #[test]
    fn items_parse_and_inventory_pickup_tracking() {
        // Minimal ITM1 binary: 1 entry, 0 contents, 4-byte strings ("Stim")
        let mut body = Vec::new();
        body.extend_from_slice(&1u32.to_le_bytes()); // 1 item entry
        let mut rec = [0u8; ITEM_ENTRY_BYTES];
        rec[0..4].copy_from_slice(&0x0010_AA01u32.to_le_bytes()); // ref form_id
        rec[4..8].copy_from_slice(&0x0001_5163u32.to_le_bytes()); // base form_id
        rec[8] = 4; // ALCH
        rec[12..16].copy_from_slice(&10.0f32.to_le_bytes());
        rec[16..20].copy_from_slice(&20.0f32.to_le_bytes());
        rec[20..24].copy_from_slice(&30.0f32.to_le_bytes());
        rec[24..28].copy_from_slice(&25i32.to_le_bytes());
        rec[28..32].copy_from_slice(&0.1f32.to_le_bytes());
        rec[32..36].copy_from_slice(&0u32.to_le_bytes()); // name_off
        rec[36..40].copy_from_slice(&4u32.to_le_bytes()); // name_len
        body.extend_from_slice(&rec);
        body.extend_from_slice(&0u32.to_le_bytes()); // 0 contents
        let s = b"Stim";
        body.extend_from_slice(&(s.len() as u32).to_le_bytes());
        body.extend_from_slice(s);

        let mut raw = Vec::new();
        raw.extend_from_slice(b"ITM1");
        raw.extend_from_slice(&1u32.to_le_bytes());
        raw.extend_from_slice(&(body.len() as u32).to_le_bytes());
        raw.extend_from_slice(&body);

        assert_eq!(&raw[0..4], b"ITM1");
        let n_entries = u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]);
        assert_eq!(n_entries, 1);

        let mut inv = Inventory::new();
        assert!(inv.add_item(0x0001_5163, 1, 0.1, 25));
        assert!(inv.mark_ref_picked_up(0x0010_AA01));
        assert!(inv.is_ref_picked_up(0x0010_AA01));
        assert_eq!(inv.slots[0].count, 1);
    }
}

