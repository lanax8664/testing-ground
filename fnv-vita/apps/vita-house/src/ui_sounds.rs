//! Runtime reader for `ui_sounds/index.bin` (UIS1), baked by fnv-bake.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const MAGIC: &[u8; 4] = b"UIS1";
const VERSION_V1: u32 = 1;
const VERSION_V2: u32 = 2;
const HEADER_BYTES: usize = 40;
const ROW_V1_BYTES: usize = 8;
const ROW_V2_BYTES: usize = 12;
const NO_CLIP: u16 = u16::MAX;

const GENERIC_UP: usize = 0;
const GENERIC_DOWN: usize = 1;
const PIP_BOY_ACCESS_UP: usize = 8;
const PIP_BOY_ACCESS_DOWN: usize = 9;
const PIP_BOY_HUM: usize = 10;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ClipRange {
    first: u16,
    count: u16,
}
impl ClipRange {
    fn none() -> Self {
        Self { first: NO_CLIP, count: 0 }
    }
    fn single(clip: u16) -> Self {
        if clip == NO_CLIP { Self::none() } else { Self { first: clip, count: 1 } }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct UiSoundRow {
    base_form_id: u32,
    up_clip: ClipRange,
    down_clip: ClipRange,
}

/// UIS1 lookup table plus the directory containing its numbered PCM clips.
pub struct UiSounds {
    dir: PathBuf,
    named_clips: [u16; 11],
    rows: Vec<UiSoundRow>,
    random_state: AtomicU32,
    /// c-279: menu sounds by EDID (ui_sounds/menu.txt: "UIMenuFocus 35").
    menu: Vec<(String, u16)>,
}
impl UiSounds {
    /// Load `dir/index.bin`. The caller owns the single failure log line.
    pub fn load(dir: impl AsRef<Path>) -> Option<Self> {
        let dir = dir.as_ref();
        let bytes = fs::read(dir.join("index.bin")).ok()?;
        Self::from_bytes(&bytes, dir).ok()
    }
    fn from_bytes(data: &[u8], dir: &Path) -> Result<Self, &'static str> {
        Self::from_bytes_seeded(data, dir, random_seed())
    }
    fn from_bytes_seeded(data: &[u8], dir: &Path, seed: u32) -> Result<Self, &'static str> {
        if data.len() < HEADER_BYTES || data.get(..4) != Some(&MAGIC[..]) {
            return Err("bad UIS1 header");
        }
        let version = read_u32_at(data, 4).ok_or("missing UIS1 version")?;
        if version != VERSION_V1 && version != VERSION_V2 {
            return Err("unsupported UIS1 version");
        }
        let item_count = usize::try_from(read_u32_at(data, 8).ok_or("missing UIS1 item_count")?)
            .map_err(|_| "UIS1 item_count does not fit usize")?;
        let clip_count = read_u32_at(data, 12).ok_or("missing UIS1 clip_count")?;
        let row_bytes = if version == VERSION_V1 { ROW_V1_BYTES } else { ROW_V2_BYTES };
        let rows_bytes = item_count.checked_mul(row_bytes).ok_or("UIS1 item table size overflow")?;
        let expected_len = HEADER_BYTES.checked_add(rows_bytes).ok_or("UIS1 total size overflow")?;
        if data.len() != expected_len {
            return Err("UIS1 length mismatch");
        }
        if read_u16_at(data, 38) != Some(0) {
            return Err("UIS1 reserved pad is not zero");
        }

        let mut named_clips = [NO_CLIP; 11];
        for (index, named) in named_clips.iter_mut().enumerate() {
            *named = read_u16_at(data, 16 + index * 2).ok_or("truncated UIS1 named clips")?;
            if *named != NO_CLIP && u32::from(*named) >= clip_count {
                return Err("UIS1 named clip is out of range");
            }
        }

        let mut rows = Vec::new();
        rows.try_reserve_exact(item_count).map_err(|_| "cannot allocate UIS1 item rows")?;
        let mut offset = HEADER_BYTES;
        for _ in 0..item_count {
            let base_form_id = read_u32_at(data, offset).ok_or("truncated UIS1 row")?;
            let (up_clip, down_clip) = if version == VERSION_V1 {
                let up = read_u16_at(data, offset + 4).ok_or("truncated UIS1 up clip")?;
                let down = read_u16_at(data, offset + 6).ok_or("truncated UIS1 down clip")?;
                (ClipRange::single(up), ClipRange::single(down))
            } else {
                (
                    ClipRange {
                        first: read_u16_at(data, offset + 4).ok_or("truncated UIS1 pickup range start")?,
                        count: read_u16_at(data, offset + 6).ok_or("truncated UIS1 pickup range count")?,
                    },
                    ClipRange {
                        first: read_u16_at(data, offset + 8).ok_or("truncated UIS1 putdown range start")?,
                        count: read_u16_at(data, offset + 10).ok_or("truncated UIS1 putdown range count")?,
                    },
                )
            };
            for range in [up_clip, down_clip] {
                if !valid_clip_range(range, clip_count) {
                    return Err("UIS1 row clip range is out of range");
                }
            }
            rows.push(UiSoundRow { base_form_id, up_clip, down_clip });
            offset += row_bytes;
        }
        if rows.windows(2).any(|pair| pair[0].base_form_id >= pair[1].base_form_id) {
            return Err("UIS1 item rows are not strictly sorted by base_form_id");
        }
        let menu = std::fs::read_to_string(dir.join("menu.txt")).unwrap_or_default().lines()
            .filter_map(|line| { let (name, clip) = line.split_once(' ')?; Some((name.to_owned(), clip.trim().parse().ok()?)) })
            .collect();
        Ok(Self { dir: dir.to_path_buf(), named_clips, rows, random_state: AtomicU32::new(seed.max(1)), menu })
    }

    /// Pickup sound: item-specific row when present; generic named clip if absent.
    pub fn pickup(&self, base_form_id: u32) -> Option<String> {
        let range = match self.rows.binary_search_by_key(&base_form_id, |row| row.base_form_id) {
            Ok(index) => self.rows[index].up_clip,
            Err(_) => ClipRange::single(self.named_clips[GENERIC_UP]),
        };
        self.clip_path(self.pick_clip(range)?)
    }
    /// Put-down sound: item-specific row when present; generic named clip if absent.
    pub fn putdown(&self, base_form_id: u32) -> Option<String> {
        let range = match self.rows.binary_search_by_key(&base_form_id, |row| row.base_form_id) {
            Ok(index) => self.rows[index].down_clip,
            Err(_) => ClipRange::single(self.named_clips[GENERIC_DOWN]),
        };
        self.clip_path(self.pick_clip(range)?)
    }

    pub fn pip_boy_access_up(&self) -> Option<String> {
        self.clip_path(self.named_clips[PIP_BOY_ACCESS_UP])
    }

    pub fn pip_boy_access_down(&self) -> Option<String> {
        self.clip_path(self.named_clips[PIP_BOY_ACCESS_DOWN])
    }

    /// c-279: a menu sound by its SOUN EditorID (UIMenuFocus, UIMenuOK, …).
    pub fn menu(&self, edid: &str) -> Option<String> {
        let clip = self.menu.iter().find(|(name, _)| name.eq_ignore_ascii_case(edid))?.1;
        self.clip_path(clip)
    }
    pub fn pip_boy_hum(&self) -> Option<String> {
        self.clip_path(self.named_clips[PIP_BOY_HUM])
    }
    fn pick_clip(&self, range: ClipRange) -> Option<u16> {
        if range.count == 0 {
            return None;
        }
        let mut state = self.random_state.load(Ordering::Relaxed);
        loop {
            let next = next_random_state(state);
            match self.random_state.compare_exchange_weak(
                state,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => return Some(range.first + (next % u32::from(range.count)) as u16),
                Err(observed) => state = observed,
            }
        }
    }
    fn clip_path(&self, clip: u16) -> Option<String> {
        if clip == NO_CLIP {
            return None;
        }
        Some(self.dir.join(format!("{clip}.pcm")).to_string_lossy().into_owned())
    }
}

fn read_u16_at(data: &[u8], offset: usize) -> Option<u16> {
    let end = offset.checked_add(2)?;
    let bytes = data.get(offset..end)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}
fn read_u32_at(data: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let bytes = data.get(offset..end)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}
fn valid_clip_range(range: ClipRange, clip_count: u32) -> bool {
    if range.count == 0 {
        return range.first == NO_CLIP;
    }
    if range.first == NO_CLIP {
        return false;
    }
    u32::from(range.first)
        .checked_add(u32::from(range.count))
        .map_or(false, |end| end <= clip_count && end <= u32::from(NO_CLIP))
}

fn random_seed() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| (duration.as_nanos() as u32).max(1))
        .unwrap_or(0xA341_316C)
}

fn next_random_state(mut value: u32) -> u32 {
    if value == 0 {
        value = 0xA341_316C;
    }
    value ^= value << 13;
    value ^= value >> 17;
    value ^= value << 5;
    value
}
#[cfg(test)]
mod tests {
    use super::*;

    fn test_index() -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(b"UIS1");
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&2u32.to_le_bytes()); // two sorted item rows
        data.extend_from_slice(&11u32.to_le_bytes()); // clips 0..=10
        for index in 0..11u16 {
            let clip = if index == 10 { NO_CLIP } else { index };
            data.extend_from_slice(&clip.to_le_bytes());
        }
        data.extend_from_slice(&0u16.to_le_bytes()); // reserved pad
        data.extend_from_slice(&0x0100_0001u32.to_le_bytes());
        data.extend_from_slice(&10u16.to_le_bytes());
        data.extend_from_slice(&9u16.to_le_bytes());
        data.extend_from_slice(&0x0100_0002u32.to_le_bytes());
        data.extend_from_slice(&NO_CLIP.to_le_bytes());
        data.extend_from_slice(&0u16.to_le_bytes());
        data
    }
    fn test_index_v2() -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(b"UIS1");
        data.extend_from_slice(&2u32.to_le_bytes());
        data.extend_from_slice(&1u32.to_le_bytes());
        data.extend_from_slice(&8u32.to_le_bytes());
        for _ in 0..11 {
            data.extend_from_slice(&NO_CLIP.to_le_bytes());
        }
        data.extend_from_slice(&0u16.to_le_bytes());
        data.extend_from_slice(&0x0100_0001u32.to_le_bytes());
        data.extend_from_slice(&2u16.to_le_bytes());
        data.extend_from_slice(&3u16.to_le_bytes());
        data.extend_from_slice(&5u16.to_le_bytes());
        data.extend_from_slice(&1u16.to_le_bytes());
        data
    }
    #[test]
    fn parses_realistic_header_rows_and_missing_named_clip() {
        let dir = Path::new("ux0:data/fnvhouse/ui_sounds");
        let sounds = UiSounds::from_bytes(&test_index(), dir).unwrap();

        assert_eq!(sounds.pickup(0x0100_0001).as_deref(), Some("ux0:data/fnvhouse/ui_sounds/10.pcm"));
        assert_eq!(sounds.putdown(0x0100_0001).as_deref(), Some("ux0:data/fnvhouse/ui_sounds/9.pcm"));
        assert_eq!(sounds.pickup(0x0100_0002), None); // explicit 0xFFFF is not generic
        assert_eq!(sounds.putdown(0x0100_0002).as_deref(), Some("ux0:data/fnvhouse/ui_sounds/0.pcm"));
        assert_eq!(sounds.pickup(0x0100_9999).as_deref(), Some("ux0:data/fnvhouse/ui_sounds/0.pcm"));
        assert_eq!(sounds.putdown(0x0100_9999).as_deref(), Some("ux0:data/fnvhouse/ui_sounds/1.pcm"));
        assert_eq!(sounds.pip_boy_access_up().as_deref(), Some("ux0:data/fnvhouse/ui_sounds/8.pcm"));
        assert_eq!(sounds.pip_boy_access_down().as_deref(), Some("ux0:data/fnvhouse/ui_sounds/9.pcm"));
        assert_eq!(sounds.pip_boy_hum(), None);
    }

    #[test]
    fn v2_pickup_range_selects_a_seeded_clip_each_time() {
        let dir = Path::new("ux0:data/fnvhouse/ui_sounds");
        let first = UiSounds::from_bytes_seeded(&test_index_v2(), dir, 0x1234_5678).unwrap();
        let second = UiSounds::from_bytes_seeded(&test_index_v2(), dir, 0x1234_5678).unwrap();
        let mut selected = [false; 3];
        for _ in 0..16 {
            let a = first.pickup(0x0100_0001).unwrap();
            let b = second.pickup(0x0100_0001).unwrap();
            assert_eq!(a, b);
            let clip_name = Path::new(&a).file_name().and_then(|name| name.to_str()).unwrap();
            let clip_number = clip_name.strip_suffix(".pcm").unwrap().parse::<usize>().unwrap();
            assert!((2..=4).contains(&clip_number));
            selected[clip_number - 2] = true;
        }
        assert_eq!(selected, [true, true, true], "selection should visit each clip in the range");
    }
}
