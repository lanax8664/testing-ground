//! Runtime reader for `ui_sounds/index.bin` (UIS1), baked by fnv-bake.

use std::fs;
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 4] = b"UIS1";
const VERSION: u32 = 1;
const HEADER_BYTES: usize = 40;
const ROW_BYTES: usize = 8;
const NO_CLIP: u16 = u16::MAX;

const GENERIC_UP: usize = 0;
const GENERIC_DOWN: usize = 1;
const PIP_BOY_ACCESS_UP: usize = 8;
const PIP_BOY_ACCESS_DOWN: usize = 9;
const PIP_BOY_HUM: usize = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct UiSoundRow {
    base_form_id: u32,
    up_clip: u16,
    down_clip: u16,
}

/// UIS1 lookup table plus the directory containing its numbered PCM clips.
pub struct UiSounds {
    dir: PathBuf,
    named_clips: [u16; 11],
    rows: Vec<UiSoundRow>,
}

impl UiSounds {
    /// Load `dir/index.bin`. The caller owns the single failure log line.
    pub fn load(dir: impl AsRef<Path>) -> Option<Self> {
        let dir = dir.as_ref();
        let bytes = fs::read(dir.join("index.bin")).ok()?;
        Self::from_bytes(&bytes, dir).ok()
    }

    fn from_bytes(data: &[u8], dir: &Path) -> Result<Self, &'static str> {
        if data.len() < HEADER_BYTES || data.get(..4) != Some(&MAGIC[..]) {
            return Err("bad UIS1 header");
        }
        if read_u32_at(data, 4) != Some(VERSION) {
            return Err("unsupported UIS1 version");
        }

        let item_count = usize::try_from(read_u32_at(data, 8).ok_or("missing UIS1 item_count")?)
            .map_err(|_| "UIS1 item_count does not fit usize")?;
        let clip_count = read_u32_at(data, 12).ok_or("missing UIS1 clip_count")?;
        let rows_bytes = item_count.checked_mul(ROW_BYTES).ok_or("UIS1 item table size overflow")?;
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
            let up_clip = read_u16_at(data, offset + 4).ok_or("truncated UIS1 up clip")?;
            let down_clip = read_u16_at(data, offset + 6).ok_or("truncated UIS1 down clip")?;
            for clip in [up_clip, down_clip] {
                if clip != NO_CLIP && u32::from(clip) >= clip_count {
                    return Err("UIS1 row clip is out of range");
                }
            }
            rows.push(UiSoundRow { base_form_id, up_clip, down_clip });
            offset += ROW_BYTES;
        }
        if rows.windows(2).any(|pair| pair[0].base_form_id >= pair[1].base_form_id) {
            return Err("UIS1 item rows are not strictly sorted by base_form_id");
        }

        Ok(Self { dir: dir.to_path_buf(), named_clips, rows })
    }

    /// Pickup sound: item-specific row when present; generic named clip if absent.
    pub fn pickup(&self, base_form_id: u32) -> Option<String> {
        let clip = match self.rows.binary_search_by_key(&base_form_id, |row| row.base_form_id) {
            Ok(index) => self.rows[index].up_clip,
            Err(_) => self.named_clips[GENERIC_UP],
        };
        self.clip_path(clip)
    }

    /// Put-down sound: item-specific row when present; generic named clip if absent.
    pub fn putdown(&self, base_form_id: u32) -> Option<String> {
        let clip = match self.rows.binary_search_by_key(&base_form_id, |row| row.base_form_id) {
            Ok(index) => self.rows[index].down_clip,
            Err(_) => self.named_clips[GENERIC_DOWN],
        };
        self.clip_path(clip)
    }

    pub fn pip_boy_access_up(&self) -> Option<String> {
        self.clip_path(self.named_clips[PIP_BOY_ACCESS_UP])
    }

    pub fn pip_boy_access_down(&self) -> Option<String> {
        self.clip_path(self.named_clips[PIP_BOY_ACCESS_DOWN])
    }

    pub fn pip_boy_hum(&self) -> Option<String> {
        self.clip_path(self.named_clips[PIP_BOY_HUM])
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
}
