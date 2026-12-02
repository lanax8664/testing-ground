//! Runtime for placed SOUN emitters baked into `sfx/index.bin`.
//!
//! SFXI v1 is decoded for compatibility, but it contains no placed-reference
//! identity and therefore cannot be safely assigned to a loaded cell. SFXI v2
//! rows carry the reference, cell EDID/form ID, position, and SOUN playback
//! traits needed for cell-scoped playback.

use std::path::Path;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::audio::{self, Audio};
const MAGIC: &[u8; 4] = b"SFXI";
const VERSION_1: u32 = 1;
const VERSION_2: u32 = 2;
const VERSION_3: u32 = 3;
const HEADER_BYTES: usize = 12;
const V1_RECORD_BYTES: usize = 24;
const V2_FIXED_BYTES: usize = 49;
const V3_FIXED_BYTES: usize = 57;
const MAX_INDEX_RECORDS: usize = 1 << 20;
const MAX_TRACKED_CELLS: usize = 16;
const ROW_KIND_PLACED: u8 = 0;
const ROW_KIND_REGION: u8 = 1;
const REGION_LOOP_FLAGS: u32 = 0x0010 | 0x0200 | 0x0400;
const REGION_PLEASANT: u32 = 0x0001;
const REGION_TIME_SCALE: f32 = 0.09375;
const REGION_CHANCE_DENOMINATOR: u32 = 20_000_000;
const REGION_UPDATE_INTERVAL_MS: u64 = 1_000;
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
    row_kind: u8,
    region_weather_flags: u32,
    region_chance: u32,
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
    /// c-242 diagnostics of the last start_cell: rows of that cell, skipped by time window, by chance, start failures (first failing path)
    pub last_start_diag: (usize, usize, usize, usize),
    pub last_failed_path: String,
    entries: Vec<SfxEntry>,
    active: [Option<ActiveSfx>; audio::NUM_SFX],
    loaded_cells: Vec<LoadedCell>,
    clock_origin: Instant,
    region_clock: RegionClock,
    region_rng_state: u32,
    primary_cell_index: Option<usize>,
    frame_game_hour: Option<f32>,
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
            clock_origin: Instant::now(),
            region_clock: RegionClock::default(),
            region_rng_state: region_rng_seed(),
            last_start_diag: (0, 0, 0, 0),
            last_failed_path: String::new(),
            primary_cell_index: None,
            frame_game_hour: None,
        })
    }
    pub fn empty() -> Self {
        Self {
            version: 0,
            entries: Vec::new(),
            active: [None; audio::NUM_SFX],
            loaded_cells: Vec::with_capacity(MAX_TRACKED_CELLS),
            clock_origin: Instant::now(),
            region_clock: RegionClock::default(),
            region_rng_state: region_rng_seed(),
            last_start_diag: (0, 0, 0, 0),
            last_failed_path: String::new(),
            primary_cell_index: None,
            frame_game_hour: None,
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
        self.primary_cell_index = None;
        self.frame_game_hour = None;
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
        self.frame_game_hour = Some(game_hour);
        if let Some(index) = self
            .loaded_cells
            .iter()
            .position(|cell| cell.name.eq_ignore_ascii_case(cell_name))
        {
            self.loaded_cells[index].seen_this_frame = true;
            if self.primary_cell_index.is_none() {
                self.primary_cell_index = Some(index);
            }
            return None;
        }
        if self.loaded_cells.len() >= MAX_TRACKED_CELLS {
            return None;
        }
        let index = self.loaded_cells.len();
        self.loaded_cells.push(LoadedCell {
            name: cell_name.to_owned(),
            seen_this_frame: true,
        });
        if self.primary_cell_index.is_none() {
            self.primary_cell_index = Some(index);
        }
        Some(self.start_cell(mixer, cell_name, game_hour))
    }

    /// Stops looping emitters whose cell disappeared. One-shots are allowed to
    /// finish naturally after leaving their source cell.
    pub fn end_frame<M: SfxMixer>(&mut self, mixer: &M) {
        if let (Some(primary_index), Some(game_hour)) =
            (self.primary_cell_index, self.frame_game_hour)
        {
            if let Some(primary_name) = self
                .loaded_cells
                .get(primary_index)
                .map(|cell| cell.name.as_str())
            {
                let now_ms = self.clock_origin.elapsed().as_millis().min(u64::MAX as u128) as u64;
                if self.region_clock.is_due(now_ms) {
                    let mut rng = RuntimeRegionRng { state: self.region_rng_state };
                    update_region_sounds(
                        &self.entries,
                        &mut self.active,
                        mixer,
                        primary_name,
                        game_hour,
                        &mut rng,
                    );
                    self.region_rng_state = rng.state;
                }
            }
        }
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
        self.last_start_diag = (0, 0, 0, 0);
        self.last_failed_path.clear();
        // Start loops first so one-shots cannot occupy every mixer channel before
        // the persistent emitters have had a chance to claim their slots.
        for want_looping in [true, false] {
            for record_index in 0..self.entries.len() {
                let entry = &self.entries[record_index];
                if entry.row_kind != ROW_KIND_PLACED
                    || !entry.cell_name.eq_ignore_ascii_case(cell_name)
                    || entry.looping != want_looping
                {
                    continue;
                }
                self.last_start_diag.0 += 1;
                if !time_is_allowed(entry.start_time, entry.stop_time, game_hour) { self.last_start_diag.1 += 1; continue; }
                if !chance_passes(entry) { self.last_start_diag.2 += 1; continue; }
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
                    self.last_start_diag.3 += 1;
                    if self.last_failed_path.is_empty() { self.last_failed_path = entry.path.clone(); }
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
    if version != VERSION_1 && version != VERSION_2 && version != VERSION_3 {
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
                row_kind: ROW_KIND_PLACED,
                region_weather_flags: 0,
                region_chance: 0,
                priority: 0,
                cell_name: String::new(),
                path: clip_path(sfx_dir, sound_form_id, 0),
            };
            (entry, end)
        } else {
            let fixed_bytes = if version == VERSION_3 { V3_FIXED_BYTES } else { V2_FIXED_BYTES };
            let fixed_end = offset
                .checked_add(fixed_bytes)
                .filter(|end| *end <= bytes.len())
                .ok_or_else(|| format!("truncated SFXI v{version} record header"))?;
            let record = &bytes[offset..fixed_end];
            let name_len_offset = if version == VERSION_3 { 56 } else { 48 };
            let name_len = record[name_len_offset] as usize;
            let end = fixed_end
                .checked_add(name_len)
                .filter(|end| *end <= bytes.len())
                .ok_or_else(|| format!("truncated SFXI v{version} cell name"))?;
            let cell_name = std::str::from_utf8(&bytes[fixed_end..end])
                .map_err(|_| format!("SFXI v{version} cell key is not UTF-8"))?;
            let sound_form_id = read_u32(record, 0).unwrap_or(0);
            let file_count = read_u32(record, 4).unwrap_or(0);
            let flags = read_u32(record, 8).unwrap_or(0);
            let min_dist = read_f32(record, 12).ok_or_else(|| "bad SFXI v2 min distance".to_owned())?;
            let max_dist = read_f32(record, 16).ok_or_else(|| "bad SFXI v2 max distance".to_owned())?;
            let ref_form_id = read_u32(record, 24).unwrap_or(0);
            let cell_form_id = read_u32(record, 28).unwrap_or(0);
            let row_kind = if version == VERSION_3 { record[23] } else { ROW_KIND_PLACED };
            if row_kind != ROW_KIND_PLACED && row_kind != ROW_KIND_REGION {
                return Err(format!("invalid SFXI v3 row kind {row_kind}"));
            }
            let region_weather_flags = if version == VERSION_3 {
                read_u32(record, 48).unwrap_or(0)
            } else {
                0
            };
            let region_chance = if version == VERSION_3 {
                read_u32(record, 52).unwrap_or(0)
            } else {
                0
            };
            let pos = [
                read_f32(record, 32).ok_or_else(|| "bad SFXI v2 X position".to_owned())?,
                read_f32(record, 36).ok_or_else(|| "bad SFXI v2 Y position".to_owned())?,
                read_f32(record, 40).ok_or_else(|| "bad SFXI v2 Z position".to_owned())?,
            ];
            if sound_form_id == 0 || file_count == 0 || cell_form_id == 0 || cell_name.is_empty() {
                return Err(format!("invalid SFXI v{version} sound/cell/key"));
            }
            if row_kind == ROW_KIND_REGION && ref_form_id != 0 {
                return Err("SFXI v3 REGION row has a placed-reference FormID".to_owned());
            }
            let chance = record[44];
            let entry = SfxEntry {
                sound_form_id,
                file_count,
                flags,
                min_dist,
                max_dist,
                static_attenuation: i16::from_le_bytes([record[20], record[21]]),
                looping: if row_kind == ROW_KIND_REGION {
                    flags & REGION_LOOP_FLAGS != 0
                } else {
                    record[22] != 0
                },
                ref_form_id,
                cell_form_id,
                pos,
                random_chance: if chance == u8::MAX { None } else { Some(chance) },
                stop_time: record[45],
                start_time: record[46],
                row_kind,
                region_weather_flags,
                region_chance,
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
#[derive(Clone, Copy, Debug)]
struct RegionClock {
    last_update_ms: u64,
}
impl Default for RegionClock {
    fn default() -> Self {
        Self { last_update_ms: 0 }
    }
}
impl RegionClock {
    fn is_due(&mut self, now_ms: u64) -> bool {
        if now_ms.saturating_sub(self.last_update_ms) > REGION_UPDATE_INTERVAL_MS {
            self.last_update_ms = now_ms;
            true
        } else {
            false
        }
    }
}
trait RegionRandom {
    fn next_u32(&mut self) -> u32;
}
fn region_rng_seed() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos() ^ duration.as_secs() as u32)
        .unwrap_or(0xA341_316C)
        .max(1)
}
struct RuntimeRegionRng {
    state: u32,
}
impl RegionRandom for RuntimeRegionRng {
    fn next_u32(&mut self) -> u32 {
        // xorshift32; region one-shots are low-rate and need no heap-backed RNG.
        let mut value = self.state;
        value ^= value << 13;
        value ^= value >> 17;
        value ^= value << 5;
        self.state = value;
        value
    }
}
fn region_chance_passes<R: RegionRandom>(chance: u32, rng: &mut R) -> bool {
    if chance == 0 {
        return false;
    }
    if chance >= REGION_CHANCE_DENOMINATOR {
        return true;
    }
    let sample = rng.next_u32() as f64 / (u32::MAX as f64 + 1.0);
    sample < chance as f64 / REGION_CHANCE_DENOMINATOR as f64
}
fn time_is_allowed_hours(start_time: f32, stop_time: f32, game_hour: f32) -> bool {
    if start_time == stop_time {
        return true;
    }
    if !game_hour.is_finite() {
        return false;
    }
    let hour = game_hour.rem_euclid(24.0);
    if start_time < stop_time {
        hour >= start_time && hour < stop_time
    } else {
        hour >= start_time || hour < stop_time
    }
}
fn region_time_is_allowed(start_time: u8, stop_time: u8, game_hour: f32) -> bool {
    time_is_allowed_hours(
        start_time as f32 * REGION_TIME_SCALE,
        stop_time as f32 * REGION_TIME_SCALE,
        game_hour,
    )
}
fn region_row_is_allowed(entry: &SfxEntry, cell_name: &str, game_hour: f32) -> bool {
    entry.row_kind == ROW_KIND_REGION
        && entry.cell_name.eq_ignore_ascii_case(cell_name)
        && (entry.region_weather_flags == 0
            || entry.region_weather_flags & REGION_PLEASANT != 0)
        && region_time_is_allowed(entry.start_time, entry.stop_time, game_hour)
}
fn update_region_sounds<M: SfxMixer, R: RegionRandom>(
    entries: &[SfxEntry],
    active: &mut [Option<ActiveSfx>],
    mixer: &M,
    primary_cell: &str,
    game_hour: f32,
    rng: &mut R,
) {
    // Keep an existing loop when the same SOUN is also attached to the new
    // primary cell. This is the shared-SOUN case: one mixer voice, not one per cell.
    for slot in 0..active.len().min(audio::NUM_SFX) {
        let Some(current_active) = active[slot] else { continue };
        let Some(current_entry) = entries.get(current_active.record_index) else {
            active[slot] = None;
            continue;
        };
        if current_entry.row_kind != ROW_KIND_REGION || !current_entry.looping {
            continue;
        }
        let sound_form_id = current_entry.sound_form_id;
        let replacement = entries.iter().enumerate().find_map(|(record_index, candidate)| {
            (candidate.sound_form_id == sound_form_id
                && candidate.looping
                && region_row_is_allowed(candidate, primary_cell, game_hour))
            .then_some(record_index)
        });
        if let Some(record_index) = replacement {
            active[slot] = Some(ActiveSfx { record_index });
        } else {
            mixer.stop_sfx(slot);
            active[slot] = None;
        }
    }

    // Persistent region sounds are reconciled before one-shots, preserving
    // their mixer slots when the audio device is close to its channel limit.
    for (record_index, entry) in entries.iter().enumerate() {
        if !entry.looping || !region_row_is_allowed(entry, primary_cell, game_hour) {
            continue;
        }
        let already_active = active.iter().flatten().any(|active_sfx| {
            entries.get(active_sfx.record_index).is_some_and(|active_entry| {
                active_entry.row_kind == ROW_KIND_REGION
                    && active_entry.looping
                    && active_entry.sound_form_id == entry.sound_form_id
            })
        });
        if already_active {
            continue;
        }
        if mixer.active_mask().count_ones() as usize >= audio::NUM_SFX {
            break;
        }
        // Region rows have no placed-reference position and this mixer surface
        // exposes no listener-position query; None is the documented 2D fallback.
        let Some(slot) = mixer.start_sfx(
            &entry.path,
            None,
            entry.min_dist,
            entry.max_dist,
            entry.priority,
            true,
        ) else {
            continue;
        };
        if slot < active.len() {
            active[slot] = Some(ActiveSfx { record_index });
        }
    }

    // Chance-bearing RDSD sounds are evaluated once per eligible region update.
    // They are not tied to cell residency after start, so end_frame lets them finish.
    for (record_index, entry) in entries.iter().enumerate() {
        if entry.looping || !region_row_is_allowed(entry, primary_cell, game_hour) {
            continue;
        }
        if !region_chance_passes(entry.region_chance, rng) {
            continue;
        }
        if mixer.active_mask().count_ones() as usize >= audio::NUM_SFX {
            break;
        }
        let Some(slot) = mixer.start_sfx(
            &entry.path,
            None,
            entry.min_dist,
            entry.max_dist,
            entry.priority,
            false,
        ) else {
            continue;
        };
        if slot < active.len() {
            active[slot] = Some(ActiveSfx { record_index });
        }
    }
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
    // c-243: SNDD flag 0x2 "Play At Random" — the Random Chance % only applies to such sounds (fopdoc FNV SOUN / GECK).
    // v83–v86 rolled it for every emitter: 0 placed sounds started in almost every cell.
    if entry.flags & 0x0000_0002 == 0 { return true; }
    match entry.random_chance {
        None => true,
        Some(chance) if chance >= 100 => true,
        Some(chance) => seed(entry) % 100 < chance as u32,
    }
}

fn time_is_allowed(start_time: u8, stop_time: u8, game_hour: f32) -> bool {
    time_is_allowed_hours(start_time as f32, stop_time as f32, game_hour)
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
            clock_origin: Instant::now(),
            region_clock: RegionClock::default(),
            region_rng_state: 0xA341_316C,
            last_start_diag: (0, 0, 0, 0),
            last_failed_path: String::new(),
            primary_cell_index: None,
            frame_game_hour: None,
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
            clock_origin: Instant::now(),
            region_clock: RegionClock::default(),
            region_rng_state: 0xA341_316C,
            last_start_diag: (0, 0, 0, 0),
            last_failed_path: String::new(),
            primary_cell_index: None,
            frame_game_hour: None,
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

    fn region_entry(
        sound_form_id: u32,
        cell_name: &str,
        sound_flags: u32,
        weather_flags: u32,
        chance: u32,
        start_time: u8,
        stop_time: u8,
    ) -> SfxEntry {
        SfxEntry {
            sound_form_id,
            file_count: 1,
            flags: sound_flags,
            min_dist: 10.0,
            max_dist: 500.0,
            static_attenuation: -12,
            looping: sound_flags & REGION_LOOP_FLAGS != 0,
            ref_form_id: 0,
            cell_form_id: 0x2222,
            pos: [0.0; 3],
            random_chance: None,
            stop_time,
            start_time,
            row_kind: ROW_KIND_REGION,
            region_weather_flags: weather_flags,
            region_chance: chance,
            priority: 128,
            cell_name: cell_name.to_owned(),
            path: format!("sfx/{sound_form_id:08x}_0.pcm"),
        }
    }

    struct FakeRng {
        values: Vec<u32>,
        cursor: usize,
    }
    impl RegionRandom for FakeRng {
        fn next_u32(&mut self) -> u32 {
            let value = self.values.get(self.cursor).copied().unwrap_or(u32::MAX);
            self.cursor += 1;
            value
        }
    }

    fn v3_region_index(
        cell: &str,
        sound_flags: u32,
        weather_flags: u32,
        chance: u32,
        start_time: u8,
        stop_time: u8,
    ) -> Vec<u8> {
        let mut bytes = header(VERSION_3, 1);
        let mut record = Vec::new();
        record.extend_from_slice(&0x0102_0304u32.to_le_bytes());
        record.extend_from_slice(&1u32.to_le_bytes());
        record.extend_from_slice(&sound_flags.to_le_bytes());
        record.extend_from_slice(&10.0f32.to_le_bytes());
        record.extend_from_slice(&500.0f32.to_le_bytes());
        record.extend_from_slice(&(-12i16).to_le_bytes());
        record.push(u8::from(sound_flags & 0x10 != 0));
        record.push(ROW_KIND_REGION);
        record.extend_from_slice(&0u32.to_le_bytes());
        record.extend_from_slice(&0x2222u32.to_le_bytes());
        record.extend_from_slice(&0.0f32.to_le_bytes());
        record.extend_from_slice(&0.0f32.to_le_bytes());
        record.extend_from_slice(&0.0f32.to_le_bytes());
        record.push(u8::MAX);
        record.push(stop_time);
        record.push(start_time);
        record.push(128);
        record.extend_from_slice(&weather_flags.to_le_bytes());
        record.extend_from_slice(&chance.to_le_bytes());
        record.push(cell.len() as u8);
        record.extend_from_slice(cell.as_bytes());
        assert_eq!(record.len(), V3_FIXED_BYTES + cell.len());
        bytes.extend_from_slice(&record);
        bytes
    }

    #[test]
    fn parses_v3_region_metadata_and_keeps_v1_v2_compatibility() {
        let (version1, old_rows) = parse_index(&v1_index(), Path::new("sfx")).unwrap();
        assert_eq!(version1, VERSION_1);
        assert_eq!(old_rows[0].row_kind, ROW_KIND_PLACED);
        let (version2, v2_rows) = parse_index(&v2_index("RoomA", true), Path::new("sfx")).unwrap();
        assert_eq!(version2, VERSION_2);
        assert_eq!(v2_rows[0].row_kind, ROW_KIND_PLACED);

        let bytes = v3_region_index("WastelandNV_-18_0", 0x0200, 0x0001, 12_500_000, 224, 64);
        let (version3, rows) = parse_index(&bytes, Path::new("sfx")).unwrap();
        assert_eq!(version3, VERSION_3);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].row_kind, ROW_KIND_REGION);
        assert_eq!(rows[0].region_weather_flags, REGION_PLEASANT);
        assert_eq!(rows[0].region_chance, 12_500_000);
        assert_eq!(rows[0].cell_name, "WastelandNV_-18_0");
        assert!(rows[0].looping); // 0x200 takes the persistent region-loop path.
    }

    #[test]
    fn fake_clock_ticks_only_after_more_than_one_second_and_fake_rng_controls_one_shots() {
        let entries = vec![region_entry(0x900, "RoomA", 0, 0, 10_000_000, 0, 0)];
        let mixer = FakeMixer::default();
        let mut active = [None; audio::NUM_SFX];
        let mut clock = RegionClock::default();
        let mut rng = FakeRng { values: vec![0, u32::MAX], cursor: 0 };

        for (now_ms, expected_due) in [(1_000, false), (1_001, true), (2_001, false), (2_002, true)] {
            let due = clock.is_due(now_ms);
            assert_eq!(due, expected_due);
            if due {
                update_region_sounds(&entries, &mut active, &mixer, "RoomA", 8.0, &mut rng);
            }
        }
        assert_eq!(mixer.starts.borrow().len(), 1);
        assert_eq!(mixer.starts.borrow()[0].1, false);
        assert_eq!(mixer.starts.borrow()[0].2, None); // listener position is unavailable: 2D fallback.
        assert_eq!(rng.cursor, 2);
    }

    #[test]
    fn region_loops_follow_primary_cell_and_shared_sound_is_not_started_twice() {
        let entries = vec![
            region_entry(0x100, "CellA", 0x0010, 0, 0, 0, 0),
            region_entry(0x100, "CellB", 0x0010, 0, 0, 0, 0),
            region_entry(0x200, "CellB", 0x0400, 0, 0, 0, 0),
        ];
        let mixer = FakeMixer::default();
        let mut active = [None; audio::NUM_SFX];
        let mut rng = FakeRng { values: Vec::new(), cursor: 0 };

        update_region_sounds(&entries, &mut active, &mixer, "CellA", 8.0, &mut rng);
        assert_eq!(mixer.starts.borrow().len(), 1);
        update_region_sounds(&entries, &mut active, &mixer, "CellB", 8.0, &mut rng);
        assert_eq!(mixer.starts.borrow().len(), 2); // shared 0x100 stayed active; 0x200 began.
        assert_eq!(mixer.stops.borrow().len(), 0);
        update_region_sounds(&entries, &mut active, &mixer, "CellC", 8.0, &mut rng);
        assert_eq!(mixer.stops.borrow().len(), 2);
    }

    #[test]
    fn region_one_shot_is_not_stopped_when_its_cell_leaves() {
        let entry = region_entry(0x300, "RoomA", 0, 0, REGION_CHANCE_DENOMINATOR, 0, 0);
        let mut runtime = SfxRuntime {
            version: VERSION_3,
            entries: vec![entry],
            active: [None; audio::NUM_SFX],
            loaded_cells: vec![LoadedCell { name: "RoomA".to_owned(), seen_this_frame: true }],
            clock_origin: Instant::now(),
            region_clock: RegionClock::default(),
            region_rng_state: 0xA341_316C,
            last_start_diag: (0, 0, 0, 0),
            last_failed_path: String::new(),
            primary_cell_index: None,
            frame_game_hour: None,
        };
        let mixer = FakeMixer::default();
        let mut rng = FakeRng { values: Vec::new(), cursor: 0 };
        update_region_sounds(
            &runtime.entries,
            &mut runtime.active,
            &mixer,
            "RoomA",
            8.0,
            &mut rng,
        );
        assert_eq!(mixer.starts.borrow().len(), 1);
        runtime.begin_frame(&mixer);
        runtime.end_frame(&mixer);
        assert!(runtime.loaded_cells.is_empty());
        assert!(runtime.active[0].is_some());
        assert!(mixer.stops.borrow().is_empty());
    }

    #[test]
    fn region_time_window_scales_bytes_and_wraps_midnight() {
        assert!(region_time_is_allowed(224, 64, 23.0)); // 21:00 through 06:00.
        assert!(region_time_is_allowed(224, 64, 3.0));
        assert!(!region_time_is_allowed(224, 64, 12.0));
        assert!(region_time_is_allowed(32, 32, 2.0));
        assert!(!region_row_is_allowed(
            &region_entry(0x400, "RoomA", 0, 0x0002, REGION_CHANCE_DENOMINATOR, 0, 0),
            "RoomA",
            8.0,
        )); // Without weather state, Cloudy/Rainy/Snowy are not eligible.
    }
}

