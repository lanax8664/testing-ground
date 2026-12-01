//! Indexed, fixed-size inventory icon file (IIC1) and a fixed-capacity RGBA8 LRU.
//!
//! IIC1 stores 64x64 RGBA4444 pixels (8 KiB per icon). `IconFile` borrows the
//! file bytes and validates the whole index once. `IconCache<N>` expands only
//! requested icons to RGBA8 and keeps at most N expanded images in fixed storage.

pub const ICON_WIDTH: usize = 64;
pub const ICON_HEIGHT: usize = 64;
pub const ICON_PIXELS: usize = ICON_WIDTH * ICON_HEIGHT;
pub const ICON_PACKED_BYTES: usize = ICON_PIXELS * 2;
pub const ICON_RGBA_BYTES: usize = ICON_PIXELS * 4;
pub const ICON_HEADER_SIZE: usize = 32;
pub const ICON_ENTRY_SIZE: usize = 16;
pub const ICON_FILE_VERSION: u16 = 1;
pub const ICON_PIXEL_FORMAT_RGBA4444: u16 = 1;

const MAGIC: &[u8; 4] = b"IIC1";
const NO_ICON: usize = usize::MAX;

#[derive(Debug, Clone, Copy)]
struct IconEntry {
    path_offset: u32,
    path_len: u32,
    pixel_offset: u32,
    pixel_len: u32,
}

/// Validated, zero-copy view of an IIC1 file.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)] // c-208: header offsets kept for format validation
pub struct IconFile<'a> {
    bytes: &'a [u8],
    count: usize,
    strings_offset: usize,
    pixels_offset: usize,
}

impl<'a> IconFile<'a> {
    /// Validate the complete header, table, path pool, and fixed-size pixel area.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, String> {
        if bytes.len() < ICON_HEADER_SIZE {
            return Err(format!("IIC1 header is truncated: {} bytes", bytes.len()));
        }
        if bytes.get(..4) != Some(&MAGIC[..]) {
            return Err("invalid IIC1 magic".to_owned());
        }
        let version = read_u16(bytes, 4)?;
        if version != ICON_FILE_VERSION {
            return Err(format!("unsupported IIC1 version {version}"));
        }
        let width = read_u16(bytes, 6)? as usize;
        let height = read_u16(bytes, 8)? as usize;
        if width != ICON_WIDTH || height != ICON_HEIGHT {
            return Err(format!("unsupported IIC1 dimensions {width}x{height}"));
        }
        let format = read_u16(bytes, 10)?;
        if format != ICON_PIXEL_FORMAT_RGBA4444 {
            return Err(format!("unsupported IIC1 pixel format {format}"));
        }
        let count = read_u32(bytes, 12)? as usize;
        let entry_size = read_u32(bytes, 16)? as usize;
        if entry_size != ICON_ENTRY_SIZE {
            return Err(format!("unsupported IIC1 entry size {entry_size}"));
        }
        let table_offset = read_u32(bytes, 20)? as usize;
        let strings_offset = read_u32(bytes, 24)? as usize;
        let pixels_offset = read_u32(bytes, 28)? as usize;
        if table_offset != ICON_HEADER_SIZE {
            return Err(format!("invalid IIC1 table offset {table_offset}"));
        }
        let table_bytes = count
            .checked_mul(ICON_ENTRY_SIZE)
            .ok_or_else(|| "IIC1 entry table size overflow".to_owned())?;
        let table_end = table_offset
            .checked_add(table_bytes)
            .ok_or_else(|| "IIC1 entry table end overflow".to_owned())?;
        if table_end > strings_offset || strings_offset > pixels_offset || pixels_offset > bytes.len() {
            return Err("IIC1 table/string/pixel offsets are out of order or out of bounds".to_owned());
        }
        let pixel_bytes = count
            .checked_mul(ICON_PACKED_BYTES)
            .ok_or_else(|| "IIC1 pixel array size overflow".to_owned())?;
        let expected_len = pixels_offset
            .checked_add(pixel_bytes)
            .ok_or_else(|| "IIC1 total length overflow".to_owned())?;
        if expected_len != bytes.len() {
            return Err(format!(
                "IIC1 length mismatch: header describes {expected_len} bytes, file has {}",
                bytes.len()
            ));
        }
        let file = Self { bytes, count, strings_offset, pixels_offset };
        for index in 0..count {
            let entry = file.entry(index)?;
            if entry.path_len == 0 {
                return Err(format!("IIC1 entry {index} has an empty path"));
            }
            let path_start = entry.path_offset as usize;
            let path_end = path_start
                .checked_add(entry.path_len as usize)
                .ok_or_else(|| format!("IIC1 entry {index} path range overflow"))?;
            if path_start < strings_offset || path_end > pixels_offset {
                return Err(format!("IIC1 entry {index} path is outside the string pool"));
            }
            std::str::from_utf8(&bytes[path_start..path_end])
                .map_err(|_| format!("IIC1 entry {index} path is not UTF-8"))?;
            let expected_pixel_offset = pixels_offset
                .checked_add(index.checked_mul(ICON_PACKED_BYTES)
                    .ok_or_else(|| format!("IIC1 entry {index} pixel offset overflow"))?)
                .ok_or_else(|| format!("IIC1 entry {index} pixel offset overflow"))?;
            if entry.pixel_offset as usize != expected_pixel_offset
                || entry.pixel_len as usize != ICON_PACKED_BYTES
            {
                return Err(format!("IIC1 entry {index} has an invalid fixed-size pixel range"));
            }
        }
        Ok(file)
    }

    pub fn len(&self) -> usize { self.count }
    pub fn is_empty(&self) -> bool { self.count == 0 }

    /// Return the canonical texture path for an indexed icon.
    pub fn path(&self, index: usize) -> Option<&'a str> {
        let entry = self.entry(index).ok()?;
        let start = entry.path_offset as usize;
        let end = start.checked_add(entry.path_len as usize)?;
        let source: &'a [u8] = self.bytes;
        std::str::from_utf8(source.get(start..end)?).ok()
    }

    /// Find a path without allocating; slash direction and ASCII case are ignored.
    pub fn find_path(&self, path: &str) -> Option<usize> {
        (0..self.count).find(|index| self.path(*index).map_or(false, |candidate| {
            candidate.bytes().map(path_byte).eq(path.bytes().map(path_byte))
        }))
    }

    /// Expand one indexed RGBA4444 icon into caller-provided RGBA8 storage.
    /// `output` must be at least `ICON_RGBA_BYTES` bytes.
    pub fn decode_rgba(&self, index: usize, output: &mut [u8]) -> Result<(), String> {
        if output.len() < ICON_RGBA_BYTES {
            return Err(format!("IIC1 output is {} bytes; need {ICON_RGBA_BYTES}", output.len()));
        }
        let entry = self.entry(index)?;
        let start = entry.pixel_offset as usize;
        let end = start.checked_add(ICON_PACKED_BYTES)
            .ok_or_else(|| format!("IIC1 icon {index} pixel range overflow"))?;
        let packed = self.bytes.get(start..end)
            .ok_or_else(|| format!("IIC1 icon {index} pixel data is truncated"))?;
        for pixel in 0..ICON_PIXELS {
            let value = u16::from_le_bytes([packed[pixel * 2], packed[pixel * 2 + 1]]);
            output[pixel * 4] = (((value >> 12) & 0x0f) as u8) * 17;
            output[pixel * 4 + 1] = (((value >> 8) & 0x0f) as u8) * 17;
            output[pixel * 4 + 2] = (((value >> 4) & 0x0f) as u8) * 17;
            output[pixel * 4 + 3] = ((value & 0x0f) as u8) * 17;
        }
        Ok(())
    }

    fn entry(&self, index: usize) -> Result<IconEntry, String> {
        if index >= self.count {
            return Err(format!("IIC1 icon index {index} is out of range ({} icons)", self.count));
        }
        let start = ICON_HEADER_SIZE + index * ICON_ENTRY_SIZE;
        Ok(IconEntry {
            path_offset: read_u32(self.bytes, start)?,
            path_len: read_u32(self.bytes, start + 4)?,
            pixel_offset: read_u32(self.bytes, start + 8)?,
            pixel_len: read_u32(self.bytes, start + 12)?,
        })
    }
}

fn path_byte(value: u8) -> u8 {
    if value == b'/' { b'\\' } else { value.to_ascii_lowercase() }
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let end = offset.checked_add(2).ok_or_else(|| "IIC1 u16 offset overflow".to_owned())?;
    let value = bytes.get(offset..end).ok_or_else(|| format!("truncated IIC1 u16 at {offset}"))?;
    Ok(u16::from_le_bytes([value[0], value[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let end = offset.checked_add(4).ok_or_else(|| "IIC1 u32 offset overflow".to_owned())?;
    let value = bytes.get(offset..end).ok_or_else(|| format!("truncated IIC1 u32 at {offset}"))?;
    Ok(u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}

#[derive(Clone, Copy)]
struct CacheSlot {
    index: usize,
    used: u64,
    rgba: [u8; ICON_RGBA_BYTES],
}

impl CacheSlot {
    const EMPTY: Self = Self { index: NO_ICON, used: 0, rgba: [0; ICON_RGBA_BYTES] };
}

/// Fixed-capacity LRU of expanded RGBA8 icons. A cache slot costs 16 KiB.
pub struct IconCache<const SLOTS: usize> {
    slots: [CacheSlot; SLOTS],
    clock: u64,
}

impl<const SLOTS: usize> IconCache<SLOTS> {
    pub const fn new() -> Self {
        Self { slots: [CacheSlot::EMPTY; SLOTS], clock: 0 }
    }

    /// Load on first use; subsequent accesses return the cached pixel slice.
    pub fn get<'s>(&'s mut self, file: &IconFile<'_>, index: usize) -> Result<&'s [u8], String> {
        if SLOTS == 0 {
            return Err("IIC1 icon cache has zero slots".to_owned());
        }
        self.clock = self.clock.wrapping_add(1);
        if self.clock == 0 {
            self.clock = 1;
            for slot in &mut self.slots { slot.used = 0; }
        }
        if let Some(slot_index) = self.slots.iter().position(|slot| slot.index == index) {
            self.slots[slot_index].used = self.clock;
            return Ok(&self.slots[slot_index].rgba);
        }
        let victim = self.slots.iter().position(|slot| slot.index == NO_ICON)
            .or_else(|| self.slots.iter().enumerate().min_by_key(|(_, slot)| slot.used).map(|(i, _)| i))
            .ok_or_else(|| "IIC1 icon cache has no available slot".to_owned())?;
        file.decode_rgba(index, &mut self.slots[victim].rgba)?;
        self.slots[victim].index = index;
        self.slots[victim].used = self.clock;
        Ok(&self.slots[victim].rgba)
    }

    pub fn is_cached(&self, index: usize) -> bool {
        self.slots.iter().any(|slot| slot.index == index)
    }

    pub fn clear(&mut self) {
        for slot in &mut self.slots { slot.index = NO_ICON; slot.used = 0; }
    }
}

impl<const SLOTS: usize> Default for IconCache<SLOTS> {
    fn default() -> Self { Self::new() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_u16(bytes: &mut Vec<u8>, value: u16) { bytes.extend_from_slice(&value.to_le_bytes()); }
    fn push_u32(bytes: &mut Vec<u8>, value: u32) { bytes.extend_from_slice(&value.to_le_bytes()); }

    fn fixture() -> Vec<u8> {
        let paths = ["textures\\icons\\a.dds", "textures\\icons\\b.dds", "textures\\icons\\c.dds"];
        let strings_offset = ICON_HEADER_SIZE + paths.len() * ICON_ENTRY_SIZE;
        let string_len: usize = paths.iter().map(|path| path.len()).sum();
        let pixels_offset = strings_offset + string_len;
        let mut bytes = Vec::new();
        bytes.extend_from_slice(MAGIC);
        push_u16(&mut bytes, ICON_FILE_VERSION);
        push_u16(&mut bytes, ICON_WIDTH as u16);
        push_u16(&mut bytes, ICON_HEIGHT as u16);
        push_u16(&mut bytes, ICON_PIXEL_FORMAT_RGBA4444);
        push_u32(&mut bytes, paths.len() as u32);
        push_u32(&mut bytes, ICON_ENTRY_SIZE as u32);
        push_u32(&mut bytes, ICON_HEADER_SIZE as u32);
        push_u32(&mut bytes, strings_offset as u32);
        push_u32(&mut bytes, pixels_offset as u32);
        let mut path_cursor = strings_offset;
        for index in 0..paths.len() {
            push_u32(&mut bytes, path_cursor as u32);
            push_u32(&mut bytes, paths[index].len() as u32);
            push_u32(&mut bytes, (pixels_offset + index * ICON_PACKED_BYTES) as u32);
            push_u32(&mut bytes, ICON_PACKED_BYTES as u32);
            path_cursor += paths[index].len();
        }
        for path in paths { bytes.extend_from_slice(path.as_bytes()); }
        for value in [0xf00fu16, 0x0f0fu16, 0x00ffu16] {
            for _ in 0..ICON_PIXELS { bytes.extend_from_slice(&value.to_le_bytes()); }
        }
        bytes
    }

    #[test]
    fn parses_index_and_decodes_one_icon_to_rgba8() {
        let bytes = fixture();
        let file = IconFile::parse(&bytes).unwrap();
        assert_eq!(file.len(), 3);
        assert_eq!(file.path(1), Some("textures\\icons\\b.dds"));
        assert_eq!(file.find_path("TEXTURES/icons/A.DDS"), Some(0));
        let mut rgba = vec![0u8; ICON_RGBA_BYTES];
        file.decode_rgba(0, &mut rgba).unwrap();
        assert_eq!(&rgba[..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn cache_is_lru_and_reloads_an_evicted_icon() {
        let bytes = fixture();
        let file = IconFile::parse(&bytes).unwrap();
        let mut cache = IconCache::<2>::new();
        assert_eq!(&cache.get(&file, 0).unwrap()[..4], &[255, 0, 0, 255]);
        assert_eq!(&cache.get(&file, 1).unwrap()[..4], &[0, 255, 0, 255]);
        let _ = cache.get(&file, 0).unwrap(); // Make icon 1 least recently used.
        assert_eq!(&cache.get(&file, 2).unwrap()[..4], &[0, 0, 255, 255]);
        assert!(cache.is_cached(0));
        assert!(cache.is_cached(2));
        assert!(!cache.is_cached(1));
        assert_eq!(&cache.get(&file, 1).unwrap()[..4], &[0, 255, 0, 255]);
        cache.clear();
        assert!(!cache.is_cached(0));
    }

    #[test]
    fn rejects_truncated_tables_and_wrong_pixel_lengths() {
        let bytes = fixture();
        assert!(IconFile::parse(&bytes[..bytes.len() - 1]).is_err());
        let mut wrong = bytes;
        let first_entry_pixel_len = ICON_HEADER_SIZE + 12;
        wrong[first_entry_pixel_len..first_entry_pixel_len + 4]
            .copy_from_slice(&0u32.to_le_bytes());
        assert!(IconFile::parse(&wrong).is_err());
    }
}
