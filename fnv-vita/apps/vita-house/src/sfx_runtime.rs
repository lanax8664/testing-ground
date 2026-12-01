//! Runtime for placed SOUN emitters baked into `sfx/index.bin`.
//!
//! SFXI v1 is decoded for compatibility, but it contains no placed-reference
//! identity and therefore cannot be safely assigned to a loaded cell. SFXI v2
//! rows carry the reference, cell EDID/form ID, position, and SOUN playback
//! traits needed for cell-scoped playback.

use std::path::Path;

use crate::audio::{self, Audio};

const MAGIC: &[u8; 4] = b"SFXI";
const VERSION_1: u32 = 1;
const VERSION_2: u32 = 2;
const HEADER_BYTES: usize = 12;
const V1_RECORD_BYTES: usize = 24;
const V2_FIXED_BYTES: usize = 49;
const MAX_INDEX_RECORDS: usize = 1 << 20;
const MAX_TRACKED_CELLS: usize = 16;

/// A mixer surface small enough to test cell lifecycle without opening Vita audio.
pub trait SfxMixer {
    fn start_sfx(
        &self,
        path: &str,
        pos: Option<[f32; 3]>,
        min_dist: f32,
        max_dist: f32,
        priority: u8,
        looping: bool,
    ) -> Option<usize>;
    fn stop_sfx(&self, slot: usize);
    fn active_mask(&self) -> u8;
}

impl SfxMixer for Audio {
    fn start_sfx(
        &self,
        path: &str,
        pos: Option<[f32; 3]>,
        min_dist: f32,
        max_dist: f32,
        priority: u8,
        looping: bool,
    ) -> Option<usize> {
        if looping {
            self.play_sfx_looping(path, pos, min_dist, max_dist, priority)
        } else {
            self.play_sfx(path, pos, min_dist, max_dist, priority)
        }
    }

    fn stop_sfx(&self, slot: usize) {
        Audio::stop_sfx(self, slot);
    }

    fn active_mask(&self) -> u8 {
        self.sfx_active_mask()
    }
}

#[derive(Clone, Debug)]
struct SfxEntry {
    sound_form_id: u32,
    file_count: u32,
    flags: u32,
    min_dist: f32,
    max_dist: f32,
    static_attenuation: i16,
    looping: bool,
    ref_form_id: u32,
    cell_form_id: u32,
    pos: [f32; 3],
    random_chance: Option<u8>,
    stop_time: u8,
    start_time: u8,
    priority: u8,
    cell_name: String,
    path: String,
}

#[derive(Clone, Copy, Debug)]
struct ActiveSfx {
    record_index: usize,
}

#[derive(Debug)]
struct LoadedCell {
    name: String,
    seen_this_frame: bool,
}

/// Owns the index read once at startup and a fixed six-slot map into the mixer.
pub struct SfxRuntime {
    version: u32,
    entries: Vec<SfxEntry>,
    active: [Option<ActiveSfx>; audio::NUM_SFX],
    loaded_cells: Vec<LoadedCell>,
}

impl SfxRuntime {
    pub fn load(index_path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(index_path)
            .map_err(|error| format!("read {}: {error}", index_path.display()))?;
        let sfx_dir = index_path.parent().unwrap_or_else(|| Path::new("."));
        let (version, entries) = parse_index(&bytes, sfx_dir)?;
        Ok(Self {
            version,
            entries,
            active: [None; audio::NUM_SFX],
            loaded_cells: Vec::with_capacity(MAX_TRACKED_CELLS),
        })
    }

    pub fn empty() -> Self {
        Self {
            version: 0,
            entries: Vec::new(),
            active: [None; audio::NUM_SFX],
            loaded_cells: Vec::with_capacity(MAX_TRACKED_CELLS),
        }
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// Begin a loaded-cell snapshot. Call `touch_cell` for the primary cell and
    /// every streamed cell, then call `end_frame` to stop emitters in unloaded cells.
    /// This path allocates only when a new cell enters residency.
    pub fn begin_frame<M: SfxMixer>(&mut self, mixer: &M) {
        let active_mask = mixer.active_mask();
        for slot in 0..audio::NUM_SFX {
            if active_mask & (1u8 << slot) == 0 {
                self.active[slot] = None;
            }
        }
        for cell in &mut self.loaded_cells {
            cell.seen_this_frame = false;
        }
    }

    /// Marks a cell as resident. Returns `Some(started)` only on its load edge.
    pub fn touch_cell<M: SfxMixer>(
        &mut self,
        mixer: &M,
        cell_name: &str,
        game_hour: f32,
    ) -> Option<usize> {
        if let Some(cell) = self
            .loaded_cells
            .iter_mut()
            .find(|cell| cell.name.eq_ignore_ascii_case(cell_name))
        {
            cell.seen_this_frame = true;
            return None;
        }
        if self.loaded_cells.len() >= MAX_TRACKED_CELLS {
            return None;
        }
        self.loaded_cells.push(LoadedCell {
            name: cell_name.to_owned(),
            seen_this_frame: true,
        });
        Some(self.start_cell(mixer, cell_name, game_hour))
    }

    /// Stops looping emitters whose cell disappeared. One-shots are allowed to
    /// finish naturally after leaving their source cell.
    pub fn end_frame<M: SfxMixer>(&mut self, mixer: &M) {
        let mut index = 0;
        while index < self.loaded_cells.len() {
            if self.loaded_cells[index].seen_this_frame {
                index += 1;
                continue;
            }
            let unloaded_name = self.loaded_cells[index].name.as_str();
            for slot in 0..audio::NUM_SFX {
                let Some(active) = self.active[slot] else { continue };
                let entry = &self.entries[active.record_index];
                if entry.looping && entry.cell_name.eq_ignore_ascii_case(unloaded_name) {
                    mixer.stop_sfx(slot);
                    self.active[slot] = None;
                }
            }
            self.loaded_cells.swap_remove(index);
        }
    }
    /// Cell loops stop immediately; one-shots keep playing to their natural end.
    /// The global SFX index is intentionally retained for the next cell.
    pub fn unload_all_cells<M: SfxMixer>(&mut self, mixer: &M) {
        for slot in 0..audio::NUM_SFX {
            let Some(active) = self.active[slot] else { continue };
            if self.entries.get(active.record_index).is_some_and(|entry| entry.looping) {
                mixer.stop_sfx(slot);
                self.active[slot] = None;
            }
        }
        self.loaded_cells.clear();
    }
     /// Stops every slot owned by this runtime (used at application exit).

    /// Stops every slot owned by this runtime (used at application exit).
    pub fn stop_all<M: SfxMixer>(&mut self, mixer: &M) {
        for slot in 0..audio::NUM_SFX {
            if self.active[slot].take().is_some() {
                mixer.stop_sfx(slot);
            }
        }
        self.loaded_cells.clear();
    }

    fn start_cell<M: SfxMixer>(&mut self, mixer: &M, cell_name: &str, game_hour: f32) -> usize {
        let mut started = 0usize;
        // Start loops first so one-shots cannot occupy every mixer channel before
        // the persistent emitters have had a chance to claim their slots.
        for want_looping in [true, false] {
            for record_index in 0..self.entries.len() {
                let entry = &self.entries[record_index];
                if !entry.cell_name.eq_ignore_ascii_case(cell_name)
                    || entry.looping != want_looping
                    || !time_is_allowed(entry.start_time, entry.stop_time, game_hour)
                    || !chance_passes(entry)
                {
                    continue;
                }
                if mixer.active_mask().count_ones() as usize >= audio::NUM_SFX {
                    return started;
                }
                let pos = if entry.ref_form_id == 0 || (entry.flags & 0x0000_0040) != 0 {
                    None // SOUN 2D flag: do not spatialize this emitter.
                } else {
                    Some(entry.pos)
                };
                let Some(slot) = mixer.start_sfx(
                    &entry.path,
                    pos,
                    entry.min_dist,
                    entry.max_dist,
                    entry.priority,
                    entry.looping,
                ) else {
                    continue;
                };
                if slot < audio::NUM_SFX {
                    self.active[slot] = Some(ActiveSfx { record_index });
                    started += 1;
                }
            }
        }
        started
    }
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_f32(bytes: &[u8], offset: usize) -> Option<f32> {
    let slice = bytes.get(offset..offset.checked_add(4)?)?;
    let value = f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]);
    value.is_finite().then_some(value)
}

fn parse_index(bytes: &[u8], sfx_dir: &Path) -> Result<(u32, Vec<SfxEntry>), String> {
    if bytes.len() < HEADER_BYTES || &bytes[0..4] != MAGIC {
        return Err("bad SFXI header".to_owned());
    }
    let version = read_u32(bytes, 4).ok_or_else(|| "short SFXI version".to_owned())?;
    let count = read_u32(bytes, 8).ok_or_else(|| "short SFXI count".to_owned())? as usize;
    if count > MAX_INDEX_RECORDS {
        return Err(format!("SFXI record count {count} exceeds limit"));
    }
    if version != VERSION_1 && version != VERSION_2 {
        return Err(format!("unsupported SFXI version {version}"));
    }
    let mut entries = Vec::with_capacity(count);
    let mut offset = HEADER_BYTES;
    for _ in 0..count {
        let (entry, next) = if version == VERSION_1 {
            let end = offset
                .checked_add(V1_RECORD_BYTES)
                .filter(|end| *end <= bytes.len())
                .ok_or_else(|| "truncated SFXI v1 record".to_owned())?;
            let record = &bytes[offset..end];
            let sound_form_id = read_u32(record, 0).unwrap_or(0);
            let file_count = read_u32(record, 4).unwrap_or(0);
            let flags = read_u32(record, 8).unwrap_or(0);
            let min_dist = read_f32(record, 12).ok_or_else(|| "bad SFXI v1 min distance".to_owned())?;
            let max_dist = read_f32(record, 16).ok_or_else(|| "bad SFXI v1 max distance".to_owned())?;
            if sound_form_id == 0 || file_count == 0 {
                return Err("invalid SFXI v1 sound/file count".to_owned());
            }
            let entry = SfxEntry {
                sound_form_id,
                file_count,
                flags,
                min_dist,
                max_dist,
                static_attenuation: i16::from_le_bytes([record[20], record[21]]),
                looping: record[22] != 0,
                ref_form_id: 0,
                cell_form_id: 0,
                pos: [0.0; 3],
                random_chance: None,
                stop_time: 0,
                start_time: 0,
                priority: 0,
                cell_name: String::new(),
                path: clip_path(sfx_dir, sound_form_id, 0),
            };
            (entry, end)
        } else {
            let fixed_end = offset
                .checked_add(V2_FIXED_BYTES)
                .filter(|end| *end <= bytes.len())
                .ok_or_else(|| "truncated SFXI v2 record header".to_owned())?;
            let record = &bytes[offset..fixed_end];
            let name_len = record[48] as usize;
            let end = fixed_end
                .checked_add(name_len)
                .filter(|end| *end <= bytes.len())
                .ok_or_else(|| "truncated SFXI v2 cell name".to_owned())?;
            let cell_name = std::str::from_utf8(&bytes[fixed_end..end])
                .map_err(|_| "SFXI v2 cell key is not UTF-8".to_owned())?;
            let sound_form_id = read_u32(record, 0).unwrap_or(0);
            let file_count = read_u32(record, 4).unwrap_or(0);
            let flags = read_u32(record, 8).unwrap_or(0);
            let min_dist = read_f32(record, 12).ok_or_else(|| "bad SFXI v2 min distance".to_owned())?;
            let max_dist = read_f32(record, 16).ok_or_else(|| "bad SFXI v2 max distance".to_owned())?;
            let ref_form_id = read_u32(record, 24).unwrap_or(0);
            let cell_form_id = read_u32(record, 28).unwrap_or(0);
            let pos = [
                read_f32(record, 32).ok_or_else(|| "bad SFXI v2 X position".to_owned())?,
                read_f32(record, 36).ok_or_else(|| "bad SFXI v2 Y position".to_owned())?,
                read_f32(record, 40).ok_or_else(|| "bad SFXI v2 Z position".to_owned())?,
            ];
            if sound_form_id == 0 || file_count == 0 || cell_form_id == 0 || cell_name.is_empty() {
                return Err("invalid SFXI v2 sound/cell/key".to_owned());
            }
            let chance = record[44];
            let entry = SfxEntry {
                sound_form_id,
                file_count,
                flags,
                min_dist,
                max_dist,
                static_attenuation: i16::from_le_bytes([record[20], record[21]]),
                looping: record[22] != 0,
                ref_form_id,
                cell_form_id,
                pos,
                random_chance: if chance == u8::MAX { None } else { Some(chance) },
                stop_time: record[45],
                start_time: record[46],
                priority: record[47],
                cell_name: cell_name.to_owned(),
                path: clip_path(
                    sfx_dir,
                    sound_form_id,
                    choose_variant(sound_form_id, ref_form_id, cell_form_id, file_count),
                ),
            };
            (entry, end)
        };
        entries.push(entry);
        offset = next;
    }
    if offset != bytes.len() {
        return Err("SFXI has trailing bytes".to_owned());
    }
    Ok((version, entries))
}

fn clip_path(sfx_dir: &Path, sound_form_id: u32, variant: u32) -> String {
    sfx_dir
        .join(format!("{sound_form_id:08x}_{variant}.pcm"))
        .to_string_lossy()
        .into_owned()
}

fn seed(entry: &SfxEntry) -> u32 {
    let mut value = entry.ref_form_id
        ^ entry.sound_form_id.rotate_left(11)
        ^ entry.cell_form_id.rotate_left(23);
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846c_a68b);
    value ^ (value >> 16)
}

fn choose_variant(sound_form_id: u32, ref_form_id: u32, cell_form_id: u32, count: u32) -> u32 {
    if count <= 1 {
        return 0;
    }
    let mut value = ref_form_id ^ sound_form_id.rotate_left(11) ^ cell_form_id.rotate_left(23);
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    value % count
}

fn chance_passes(entry: &SfxEntry) -> bool {
    match entry.random_chance {
        None => true,
        Some(chance) if chance >= 100 => true,
        Some(chance) => seed(entry) % 100 < chance as u32,
    }
}

fn time_is_allowed(start_time: u8, stop_time: u8, game_hour: f32) -> bool {
    if start_time == stop_time {
        return true;
    }
    if !game_hour.is_finite() {
        return false;
    }
    let hour = game_hour.rem_euclid(24.0);
    if start_time < stop_time {
        hour >= start_time as f32 && hour < stop_time as f32
    } else {
        hour >= start_time as f32 || hour < stop_time as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    #[derive(Default)]
    struct FakeMixer {
        mask: Cell<u8>,
        starts: RefCell<Vec<(String, bool, Option<[f32; 3]>)>>,
        stops: RefCell<Vec<usize>>,
    }

    impl SfxMixer for FakeMixer {
        fn start_sfx(
            &self,
            path: &str,
            pos: Option<[f32; 3]>,
            _min_dist: f32,
            _max_dist: f32,
            _priority: u8,
            looping: bool,
        ) -> Option<usize> {
            let slot = (0..audio::NUM_SFX).find(|slot| self.mask.get() & (1 << slot) == 0)?;
            self.mask.set(self.mask.get() | (1 << slot));
            self.starts.borrow_mut().push((path.to_owned(), looping, pos));
            Some(slot)
        }

        fn stop_sfx(&self, slot: usize) {
            self.mask.set(self.mask.get() & !(1 << slot));
            self.stops.borrow_mut().push(slot);
        }

        fn active_mask(&self) -> u8 {
            self.mask.get()
        }
    }

    fn header(version: u32, count: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&version.to_le_bytes());
        bytes.extend_from_slice(&count.to_le_bytes());
        bytes
    }

    fn v1_index() -> Vec<u8> {
        let mut bytes = header(VERSION_1, 1);
        bytes.extend_from_slice(&0x0102_0304u32.to_le_bytes());
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&0x8u32.to_le_bytes());
        bytes.extend_from_slice(&10.0f32.to_le_bytes());
        bytes.extend_from_slice(&500.0f32.to_le_bytes());
        bytes.extend_from_slice(&(-12i16).to_le_bytes());
        bytes.push(1);
        bytes.push(0);
        bytes
    }

    fn v2_index(cell: &str, looping: bool) -> Vec<u8> {
        let mut bytes = header(VERSION_2, 1);
        let mut record = Vec::new();
        record.extend_from_slice(&0x0102_0304u32.to_le_bytes());
        record.extend_from_slice(&2u32.to_le_bytes());
        record.extend_from_slice(&0x8u32.to_le_bytes());
        record.extend_from_slice(&10.0f32.to_le_bytes());
        record.extend_from_slice(&500.0f32.to_le_bytes());
        record.extend_from_slice(&(-12i16).to_le_bytes());
        record.push(u8::from(looping));
        record.push(0);
        record.extend_from_slice(&0x0000_1111u32.to_le_bytes());
        record.extend_from_slice(&0x0000_2222u32.to_le_bytes());
        record.extend_from_slice(&1.0f32.to_le_bytes());
        record.extend_from_slice(&2.0f32.to_le_bytes());
        record.extend_from_slice(&3.0f32.to_le_bytes());
        record.push(u8::MAX);
        record.push(0);
        record.push(0);
        record.push(128);
        record.push(cell.len() as u8);
        record.extend_from_slice(cell.as_bytes());
        assert_eq!(record.len(), V2_FIXED_BYTES + cell.len());
        bytes.extend_from_slice(&record);
        bytes
    }
    #[test]
    fn explicit_cell_unload_stops_loops_but_preserves_one_shots() {
        let mut bytes = v2_index("RoomA", true);
        let one_shot = v2_index("RoomA", false);
        bytes[8..12].copy_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&one_shot[HEADER_BYTES..]);
        let (version, entries) = parse_index(&bytes, Path::new("sfx")).unwrap();
        let mut runtime = SfxRuntime {
            version,
            entries,
            active: [None; audio::NUM_SFX],
            loaded_cells: Vec::new(),
        };
        let mixer = FakeMixer::default();
        assert_eq!(runtime.touch_cell(&mixer, "RoomA", 8.0), Some(2));
        assert_eq!(mixer.active_mask(), 0b11);

        runtime.unload_all_cells(&mixer);

        assert_eq!(mixer.stops.borrow().as_slice(), &[0]);
        assert_eq!(mixer.active_mask(), 0b10);
        assert!(runtime.active[0].is_none());
        assert!(runtime.active[1].is_some());
        assert!(runtime.loaded_cells.is_empty());
    }
    #[test]
    fn parses_v1_and_v2_index_rows() {
        let (version1, old_rows) = parse_index(&v1_index(), Path::new("sfx")).unwrap();
        assert_eq!(version1, VERSION_1);
        assert_eq!(old_rows.len(), 1);
        assert_eq!(old_rows[0].sound_form_id, 0x0102_0304);
        assert!(old_rows[0].cell_name.is_empty());
        assert!(old_rows[0].looping);

        let (version2, rows) = parse_index(&v2_index("GSDocMitchellHouse", true), Path::new("sfx")).unwrap();
        assert_eq!(version2, VERSION_2);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].ref_form_id, 0x1111);
        assert_eq!(rows[0].cell_form_id, 0x2222);
        assert_eq!(rows[0].cell_name, "GSDocMitchellHouse");
        assert_eq!(rows[0].pos, [1.0, 2.0, 3.0]);
        assert_eq!(rows[0].random_chance, None);
    }

    #[test]
    fn cell_load_starts_and_unload_stops_only_loops() {
        let mixer = FakeMixer::default();
        let bytes = {
            let mut first = v2_index("RoomA", true);
            let mut second = v2_index("RoomA", false);
            first[8..12].copy_from_slice(&2u32.to_le_bytes());
            second.drain(..HEADER_BYTES);
            first.extend_from_slice(&second);
            first
        };
        let (version, entries) = parse_index(&bytes, Path::new("sfx")).unwrap();
        let mut runtime = SfxRuntime {
            version,
            entries,
            active: [None; audio::NUM_SFX],
            loaded_cells: Vec::with_capacity(MAX_TRACKED_CELLS),
        };

        runtime.begin_frame(&mixer);
        assert_eq!(runtime.touch_cell(&mixer, "RoomA", 8.0), Some(2));
        runtime.end_frame(&mixer);
        assert_eq!(mixer.starts.borrow().len(), 2);
        assert_eq!(mixer.stops.borrow().len(), 0);

        runtime.begin_frame(&mixer);
        runtime.end_frame(&mixer); // RoomA disappeared.
        assert_eq!(mixer.stops.borrow().len(), 1);
        assert_eq!(mixer.stops.borrow()[0], 0);
    }

    #[test]
    fn time_window_wraps_midnight_and_equal_times_mean_all_day() {
        assert!(time_is_allowed(21, 6, 23.0));
        assert!(time_is_allowed(21, 6, 3.0));
        assert!(!time_is_allowed(21, 6, 12.0));
        assert!(time_is_allowed(8, 8, 2.0));
    }
}

