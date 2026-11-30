//! c-040 (round 16, GPT-6 adopted + Claude's random-camera check): translucent chunks sorted far → near in a
//! list sized outside the frame loop; no allocation per frame.
#![allow(dead_code)]
use core::cmp::Ordering;

const F_ALPHA_TEST: u16 = 1 << 0;
const F_BLEND: u16 = 1 << 1;
const F_TWO_SIDED: u16 = 1 << 2;
const F_TRANSLUCENT: u16 = 1 << 5;
const SRC_SHIFT: u32 = 8;
const DST_SHIFT: u32 = 12;

#[derive(Clone, Copy, Debug, Default)]
pub struct DrawItem {
    pub cell_slot: u8,
    pub chunk_index: u16,
    pub center: [f32; 3],
    pub flags: u16,
    pub alpha_ref: u8,
    pub sort_distance2: f32,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapacityExceeded;

pub struct TranslucentList {
    items: Vec<DrawItem>,
    overflow_count: u32,
}
impl TranslucentList {
    // Call at cell-load/residency change only.
    pub fn with_capacity_at_cell_load(max_items: usize) -> Self {
        let mut items = Vec::new();
        items.reserve_exact(max_items);
        Self { items, overflow_count: 0 }
    }
    // Call outside the render loop. `reserve_exact`'s argument is additional
    // capacity relative to len, so use max_items - len, not max_items - capacity.
    pub fn reserve_for_resident_chunks(&mut self, max_items: usize) {
        if self.items.capacity() < max_items {
            self.items.reserve_exact(max_items.saturating_sub(self.items.len()));
        }
    }
    pub fn clear(&mut self) { self.items.clear(); self.overflow_count = 0; }
    pub fn capacity(&self) -> usize { self.items.capacity() }
    pub fn len(&self) -> usize { self.items.len() }
    pub fn overflow_count(&self) -> u32 { self.overflow_count }

    pub fn push_bounded(&mut self, mut item: DrawItem) -> Result<(), CapacityExceeded> {
        if self.items.len() == self.items.capacity() {
            self.overflow_count = self.overflow_count.saturating_add(1);
            return Err(CapacityExceeded);
        }
        item.sort_distance2 = 0.0;
        self.items.push(item);
        Ok(())
    }
    pub fn sort_back_to_front(&mut self, camera: [f32; 3]) {
        for item in &mut self.items {
            let dx = item.center[0] - camera[0];
            let dy = item.center[1] - camera[1];
            let dz = item.center[2] - camera[2];
            item.sort_distance2 = dx*dx + dy*dy + dz*dz;
        }
        for i in 1..self.items.len() {
            let value = self.items[i];
            let mut j = i;
            while j > 0 && comes_before(value, self.items[j - 1]) {
                self.items[j] = self.items[j - 1];
                j -= 1;
            }
            self.items[j] = value;
        }
    }
    pub fn as_slice(&self) -> &[DrawItem] { &self.items }
}
fn comes_before(a: DrawItem, b: DrawItem) -> bool {
    match a.sort_distance2.partial_cmp(&b.sort_distance2) {
        Some(Ordering::Greater) => true, // farther first
        Some(Ordering::Less) => false,
        _ => (a.cell_slot, a.chunk_index) < (b.cell_slot, b.chunk_index),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlendFactor {
    One, Zero, SrcColor, OneMinusSrcColor, DstColor, OneMinusDstColor,
    SrcAlpha, OneMinusSrcAlpha, DstAlpha, OneMinusDstAlpha, SrcAlphaSaturate,
}
pub fn decode_blend_factor(flags: u16, shift: u32) -> Option<BlendFactor> {
    match (flags >> shift) & 0x0f {
        0 => Some(BlendFactor::One), 1 => Some(BlendFactor::Zero),
        2 => Some(BlendFactor::SrcColor), 3 => Some(BlendFactor::OneMinusSrcColor),
        4 => Some(BlendFactor::DstColor), 5 => Some(BlendFactor::OneMinusDstColor),
        6 => Some(BlendFactor::SrcAlpha), 7 => Some(BlendFactor::OneMinusSrcAlpha),
        8 => Some(BlendFactor::DstAlpha), 9 => Some(BlendFactor::OneMinusDstAlpha),
        10 => Some(BlendFactor::SrcAlphaSaturate), _ => None,
    }
}
pub fn is_translucent(flags: u16) -> bool {
    flags & (F_BLEND | F_TRANSLUCENT) == (F_BLEND | F_TRANSLUCENT)
}
pub fn is_two_sided(flags: u16) -> bool { flags & F_TWO_SIDED != 0 }
pub fn alpha_test_enabled(flags: u16) -> bool { flags & F_ALPHA_TEST != 0 }
#[cfg(test)]
mod tests {
    use super::*;
    fn item(cell: u8, chunk: u16, x: f32) -> DrawItem {
        DrawItem { cell_slot: cell, chunk_index: chunk, center: [x,0.0,0.0],
            flags: F_BLEND | F_TRANSLUCENT, alpha_ref: 0, sort_distance2: 0.0 }
    }

    #[test]
    fn sorts_back_to_front() {
        let mut l = TranslucentList::with_capacity_at_cell_load(4);
        l.push_bounded(item(0,0,2.0)).unwrap();
        l.push_bounded(item(0,1,10.0)).unwrap();
        l.push_bounded(item(1,0,5.0)).unwrap();
        l.sort_back_to_front([0.0;3]);
        assert_eq!(l.as_slice().iter().map(|x| x.chunk_index).collect::<Vec<_>>(),
                   vec![1,0,0]);
        assert!(l.as_slice()[0].sort_distance2 >= l.as_slice()[1].sort_distance2);
        assert!(l.as_slice()[1].sort_distance2 >= l.as_slice()[2].sort_distance2);
    }

    #[test]
    fn capacity_does_not_grow_over_10000_random_camera_positions() {
        let mut l = TranslucentList::with_capacity_at_cell_load(64);
        let cap = l.capacity();
        let mut seed = 0x1234_5678u32;
        for _ in 0..10_000 {
            l.clear();
            for i in 0..64u16 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let x = ((seed >> 8) as i32 % 20_000) as f32;
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let y = ((seed >> 8) as i32 % 20_000) as f32;
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let z = ((seed >> 8) as i32 % 20_000) as f32;
                l.push_bounded(DrawItem { cell_slot: (i%4) as u8, chunk_index: i,
                    center:[x,y,z], flags:F_BLEND|F_TRANSLUCENT, alpha_ref:0,
                    sort_distance2:0.0 }).unwrap();
            }
            let camera = [(seed as i32 % 4096) as f32,
                ((seed >> 4) as i32 % 4096) as f32,
                ((seed >> 8) as i32 % 4096) as f32];
            l.sort_back_to_front(camera);
            assert_eq!(l.capacity(), cap);
            assert_eq!(l.len(), 64);
        }
    }

    #[test]
    fn overflow_is_rejected_without_growth() {
        let mut l = TranslucentList::with_capacity_at_cell_load(1);
        let cap = l.capacity();
        l.push_bounded(item(0,0,1.0)).unwrap();
        assert_eq!(l.push_bounded(item(0,1,2.0)), Err(CapacityExceeded));
        assert_eq!(l.capacity(), cap);
        assert_eq!(l.overflow_count(), 1);
    }

    #[test]
    fn factor_decode_table_matches_nif_values() {
        let expected = [BlendFactor::One, BlendFactor::Zero, BlendFactor::SrcColor,
            BlendFactor::OneMinusSrcColor, BlendFactor::DstColor,
            BlendFactor::OneMinusDstColor, BlendFactor::SrcAlpha,
            BlendFactor::OneMinusSrcAlpha, BlendFactor::DstAlpha,
            BlendFactor::OneMinusDstAlpha, BlendFactor::SrcAlphaSaturate];
        for (n, want) in expected.iter().enumerate() {
            assert_eq!(decode_blend_factor((n as u16) << SRC_SHIFT, SRC_SHIFT), Some(*want));
        }
        assert_eq!(decode_blend_factor(11 << SRC_SHIFT, SRC_SHIFT), None);
        assert_eq!(decode_blend_factor(15 << DST_SHIFT, DST_SHIFT), None);
    }
}

// Claude (round 16 reconcile): independent check — 10 000 frames, random camera, 400 chunks: order is far→near and
// the buffer never reallocates (same capacity and same data pointer every frame).
#[cfg(test)]
mod claude_check {
    use super::*;
    #[test]
    fn random_frames_sorted_and_no_realloc() {
        let mut seed = 0x1234_5678u32;
        let mut rnd = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; (seed % 20000) as f32 - 10000.0 };
        let centres: Vec<[f32; 3]> = (0..400).map(|_| [rnd(), rnd(), rnd() * 0.1]).collect();
        let mut list = TranslucentList::with_capacity_at_cell_load(400);
        let (cap, ptr) = (list.capacity(), list.as_slice().as_ptr());
        for _ in 0..10_000 {
            let cam = [rnd(), rnd(), rnd() * 0.1];
            list.clear();
            for (i, c) in centres.iter().enumerate() {
                list.push_bounded(DrawItem { cell_slot: 0, chunk_index: i as u16, center: *c, flags: 0, alpha_ref: 0, sort_distance2: 0.0 }).unwrap();
            }
            list.sort_back_to_front(cam);
            let s = list.as_slice();
            for w in s.windows(2) { assert!(w[0].sort_distance2 >= w[1].sort_distance2, "not far-to-near"); }
            assert_eq!(list.capacity(), cap);
            assert_eq!(list.as_slice().as_ptr(), ptr);
        }
    }
}
