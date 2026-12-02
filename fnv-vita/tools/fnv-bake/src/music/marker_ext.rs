use super::*;
use std::collections::BTreeMap;

const EXT_MAGIC: &[u8; 4] = b"MRK2";
const MARKER_BYTES: usize = 100;

#[derive(Debug, Clone, PartialEq)]
pub(super) struct MusicMarkerEntry {
    pub worldspace_form_id: u32,
    pub reference_form_id: u32,
    pub controller_form_id: u32,
    pub media_set_form_id: u32,
    pub position: [f32; 3],
    pub radius: f32,
    pub use_controller: bool,
    pub second_layer_percent: f32,
    pub third_layer_percent: f32,
    pub location_delay: f32,
    pub day_start: u32,
    pub night_start: u32,
    pub retrigger_delay: f32,
    pub cell_form_id: u32,
    pub layer_boundaries: [f32; 6],
    pub crossfade_seconds: f32,
    pub tracks: Vec<MusicTrackEntry>,
}

#[derive(Clone, Copy)]
pub(super) struct CellReach {
    form_id: u32,
    worldspace_form_id: Option<u32>,
    grid: Option<(i32, i32)>,
}
impl CellReach {
    pub(super) fn from_cell(entry: &RecordEntry, record: &Record) -> Self {
        let grid = super::subrecord_bytes(&record.subrecords, super::SIG_XCLC).and_then(|bytes| {
            Some((super::u32_at(bytes, 0)? as i32, super::u32_at(bytes, 4)? as i32))
        });
        Self {
            form_id: entry.header.form_id.0,
            worldspace_form_id: entry.world.map(|id| id.0),
            grid,
        }
    }
    pub(super) fn worldspace_pair(&self) -> (u32, u32) {
        (self.form_id, self.worldspace_form_id.unwrap_or(0))
    }
}

#[derive(Clone, Copy, Default)]
struct ControllerTiming {
    location_delay: f32,
    day_start: u32,
    night_start: u32,
    retrigger_delay: f32,
}
fn controller_timing(record: &Record) -> ControllerTiming {
    let read_u32 = |kind: FourCC| {
        super::subrecord_bytes(&record.subrecords, kind)
            .and_then(|bytes| super::u32_at(bytes, 0))
            .unwrap_or(0)
    };
    ControllerTiming {
        location_delay: super::float_sub(record, FourCC::new(b"NAM4")).unwrap_or(0.0),
        day_start: read_u32(FourCC::new(b"NAM5")),
        night_start: read_u32(FourCC::new(b"NAM6")),
        retrigger_delay: super::float_sub(record, FourCC::new(b"NAM7")).unwrap_or(0.0),
    }
}

/// The `GetRadius` zero test is supplied by the caller because the native
/// epsilon is an executable global, not an ESM field. The caller must also
/// supply the base-specific fallback selected from the engine's three global
/// base-form pointers. This keeps the arithmetic exact without guessing those
/// globals while baking offline.
fn radius_with_zero_fallback(
    own_radius: Option<f32>,
    zero_fallback: Option<f32>,
    epsilon: f32,
) -> f32 {
    let radius = own_radius.filter(|value| value.is_finite()).unwrap_or(0.0);
    if (radius as f64).abs() <= epsilon as f64 {
        zero_fallback.unwrap_or(radius)
    } else {
        radius
    }
}

fn media_set_layer_controls(plugin: &Plugin, media_set_form_id: u32) -> ([f32; 6], f32) {
    let mut boundaries = [0.0f32; 6];
    if let Some(entry) = super::find_record(plugin, media_set_form_id, FourCC::new(b"MSET")) {
        if let Ok(record) = plugin.record(entry) {
            let mut index = 0usize;
            for sub in record.subrecords.iter().filter(|sub| sub.kind == FourCC::new(b"JNAM")) {
                if index == boundaries.len() { break; }
                if let Some(value) = super::f32_at(&sub.data, 0) {
                    boundaries[index] = value;
                    index += 1;
                }
            }
            let crossfade = super::float_sub(&record, FourCC::new(b"FNAM")).unwrap_or(0.0).max(0.0);
            return (boundaries, crossfade);
        }
    }
    (boundaries, 0.0)
}
fn record_worldspace(plugin: &Plugin, entry: &RecordEntry) -> Option<u32> {
    entry.world.map(|id| id.0).or_else(|| {
        let cell_id = entry.cell.map(|id| id.0)?;
        let cell = plugin.records().iter().find(|candidate| {
            candidate.header.kind == sig::CELL && candidate.header.form_id.0 == cell_id
        })?;
        cell.world.map(|id| id.0)
    })
}

fn distance_sq_to_cell_rect(x: f32, y: f32, grid_x: i32, grid_y: i32) -> f32 {
    let min_x = grid_x as f32 * 4096.0;
    let min_y = grid_y as f32 * 4096.0;
    let max_x = min_x + 4096.0;
    let max_y = min_y + 4096.0;
    let dx = if x < min_x { min_x - x } else if x > max_x { x - max_x } else { 0.0 };
    let dy = if y < min_y { min_y - y } else if y > max_y { y - max_y } else { 0.0 };
    dx * dx + dy * dy
}

fn marker_reaches_cells(
    marker: &AudioMarkerProbe,
    marker_cell: Option<u32>,
    worldspace_form_id: Option<u32>,
    radius: f32,
    cells: &[CellReach],
) -> bool {
    if marker_cell.map_or(false, |cell_id| cells.iter().any(|cell| cell.form_id == cell_id)) {
        return true;
    }
    let Some(worldspace_form_id) = worldspace_form_id else { return false; };
    let radius_sq = radius * radius;
    cells.iter().filter(|cell| cell.worldspace_form_id == Some(worldspace_form_id)).any(|cell| {
        let Some((grid_x, grid_y)) = cell.grid else { return false; };
        distance_sq_to_cell_rect(marker.position[0], marker.position[1], grid_x, grid_y) <= radius_sq
    })
}

/// Build the marker table for the selected cells. A worldspace marker is
/// included when its radius intersects a selected exterior cell; an in-cell
/// marker is always included for its selected cell (including interiors).
pub(super) fn bake_for_cells(
    plugin: &Plugin,
    data_dir: &Path,
    music_dir: &Path,
    cells: &[CellReach],
    pcm_cache: &mut BTreeMap<(String, u32), u32>,
    total_pcm_bytes: &mut u64,
    missing_paths: &mut usize,
) -> Result<Vec<MusicMarkerEntry>, String> {
    let mut markers = Vec::new();
    let mut seen = BTreeMap::<u32, ()>::new();
    for entry in plugin.records().iter().filter(|entry| {
        entry.header.kind == sig::REFR
            && entry.header.flags & esm::flags::DELETED == 0
            && entry.header.flags & esm::flags::INITIALLY_DISABLED == 0
    }) {
        if seen.contains_key(&entry.header.form_id.0) {
            continue;
        }
        let reference = match plugin.record(entry) {
            Ok(record) => record,
            Err(_) => continue,
        };
        let Some(probe) = super::parse_audio_marker_record(&reference) else { continue; };
        if probe.controller_form_id == 0 {
            continue;
        }
        let worldspace_form_id = record_worldspace(plugin, entry);
        let marker_cell = entry.cell.map(|id| id.0);

        // XRDS is the placed reference's radius extra. For a zero value the
        // engine may select a base-specific fallback; see MISSING at the top
        // of this patch. Until those executable-global FormIDs/settings are
        // supplied, preserve the native raw zero instead of guessing.
        let radius = radius_with_zero_fallback(probe.xrds_radius, None, 0.0);
        if !marker_reaches_cells(&probe, marker_cell, worldspace_form_id, radius, cells) {
            continue;
        }

        let Some((media_set_form_id, _media_set_editor_id, specs)) =
            super::marker_mset_summary(plugin, probe.controller_form_id)
        else {
            continue;
        };
        let Some(aloc_entry) = super::find_record(
            plugin,
            probe.controller_form_id,
            FourCC::new(b"ALOC"),
        ) else {
            continue;
        };
        let aloc = match plugin.record(aloc_entry) {
            Ok(record) => record,
            Err(_) => continue,
        };
        let timing = controller_timing(&aloc);
        let (layer_boundaries, crossfade_seconds) = media_set_layer_controls(plugin, media_set_form_id);
        let mut tracks = Vec::new();
        for spec in specs {
            let files = match super::collect_music_files(data_dir, &spec.path) {
                Ok(files) => files,
                Err(error) => {
                    *missing_paths += 1;
                    eprintln!("music marker {:08X}: {}", probe.form_id, error);
                    continue;
                }
            };
            for (file, relative) in files {
                let pcm_index = super::bake_pcm_file(
                    &file,
                    &relative,
                    spec.volume_db,
                    music_dir,
                    pcm_cache,
                    total_pcm_bytes,
                )?;
                tracks.push(MusicTrackEntry {
                    pcm_index,
                    source_path: relative,
                    volume_db: spec.volume_db,
                    layer: spec.layer,
                    looping: spec.looping,
                });
            }
        }
        if tracks.is_empty() {
            continue;
        }
        let worldspace_form_id = worldspace_form_id.unwrap_or(0);
        println!(
            "music marker world={worldspace_form_id:08X} refr={:08X} base={:08X} aloc={:08X} mset={media_set_form_id:08X} radius={radius:.1} use_controller={} tracks={}",
            probe.form_id,
            probe.base_form_id,
            probe.controller_form_id,
            probe.use_controller,
            tracks.len(),
        );
        seen.insert(probe.form_id, ());
        markers.push(MusicMarkerEntry {
            worldspace_form_id,
            reference_form_id: probe.form_id,
            controller_form_id: probe.controller_form_id,
            media_set_form_id,
            position: probe.position,
            radius,
            use_controller: probe.use_controller,
            second_layer_percent: probe.mnam.unwrap_or(0.0),
            third_layer_percent: probe.nnam.unwrap_or(0.0),
            location_delay: timing.location_delay,
            day_start: timing.day_start,
            night_start: timing.night_start,
            retrigger_delay: timing.retrigger_delay,
            cell_form_id: marker_cell.unwrap_or(0),
            layer_boundaries,
            crossfade_seconds,
            tracks,
        });
    }
    Ok(markers)
}

/// Append-only v2 extension, after the v1 string pool. Keeping the original
/// 20-byte header and all v1 tables byte-for-byte means v1 readers can still
/// inspect the base cell index and v1 parsers can reject/ignore the trailer.
pub(super) fn encode_extension(
    markers: &[MusicMarkerEntry],
    pool: &mut Vec<u8>,
) -> Result<Vec<u8>, String> {
    let marker_count = u32::try_from(markers.len())
        .map_err(|_| "MUS1 marker count exceeds u32".to_string())?;
    let track_count = markers.iter().try_fold(0usize, |total, marker| {
        total.checked_add(marker.tracks.len())
    }).ok_or_else(|| "MUS1 marker track count overflow".to_string())?;
    let track_count_u32 = u32::try_from(track_count)
        .map_err(|_| "MUS1 marker track count exceeds u32".to_string())?;
    let mut marker_records = Vec::with_capacity(markers.len() * MARKER_BYTES);
    let mut track_records = Vec::with_capacity(track_count * super::TRACK_BYTES);
    let mut first_track = 0u32;
    for marker in markers {
        for track in &marker.tracks {
            let (path_offset, path_len) = super::append_string(pool, &track.source_path)?;
            super::put_u32(&mut track_records, track.pcm_index);
            super::put_u32(&mut track_records, path_offset);
            super::put_u32(&mut track_records, path_len);
            super::put_f32(&mut track_records, track.volume_db);
            super::put_u32(&mut track_records, track.layer);
            super::put_u32(
                &mut track_records,
                if track.looping { super::TRACK_LOOPING } else { 0 },
            );
        }
        super::put_u32(&mut marker_records, marker.worldspace_form_id);
        super::put_u32(&mut marker_records, marker.reference_form_id);
        super::put_u32(&mut marker_records, marker.controller_form_id);
        super::put_u32(&mut marker_records, marker.media_set_form_id);
        for value in marker.position {
            super::put_f32(&mut marker_records, value);
        }
        super::put_f32(&mut marker_records, marker.radius);
        super::put_u32(&mut marker_records, if marker.use_controller { 1 } else { 0 });
        super::put_f32(&mut marker_records, marker.second_layer_percent);
        super::put_f32(&mut marker_records, marker.third_layer_percent);
        super::put_f32(&mut marker_records, marker.location_delay);
        super::put_u32(&mut marker_records, marker.day_start);
        super::put_u32(&mut marker_records, marker.night_start);
        super::put_f32(&mut marker_records, marker.retrigger_delay);
        super::put_u32(&mut marker_records, first_track);
        let marker_track_count = u32::try_from(marker.tracks.len())
            .map_err(|_| "MUS1 marker track range exceeds u32".to_string())?;
        super::put_u32(&mut marker_records, marker_track_count);
        // c-237: the 64-E4 part 2 reader expects these at +68..+100 (the answer extended the reader only)
        super::put_u32(&mut marker_records, marker.cell_form_id);
        for value in marker.layer_boundaries { super::put_f32(&mut marker_records, value); }
        super::put_f32(&mut marker_records, marker.crossfade_seconds);
        first_track = first_track.checked_add(marker_track_count)
            .ok_or_else(|| "MUS1 marker track range overflow".to_string())?;
    }
    let mut out = Vec::with_capacity(12 + marker_records.len() + track_records.len());
    out.extend_from_slice(EXT_MAGIC);
    super::put_u32(&mut out, marker_count);
    super::put_u32(&mut out, track_count_u32);
    out.extend_from_slice(&marker_records);
    out.extend_from_slice(&track_records);
    Ok(out)
}

pub(super) fn parse_extension(
    bytes: &[u8],
    pool: &[u8],
) -> Result<(Vec<MusicMarkerEntry>, Vec<(u32, u32)>), String> {
    if bytes.len() < 12 || bytes.get(..4) != Some(&EXT_MAGIC[..]) {
        return Err("invalid or truncated MUS1 marker extension".into());
    }
    let marker_count = super::u32_at(bytes, 4)
        .ok_or_else(|| "truncated MUS1 marker count".to_string())? as usize;
    let track_count = super::u32_at(bytes, 8)
        .ok_or_else(|| "truncated MUS1 marker track count".to_string())? as usize;
    let marker_bytes = marker_count.checked_mul(MARKER_BYTES)
        .ok_or_else(|| "MUS1 marker table overflow".to_string())?;
    let track_bytes = track_count.checked_mul(super::TRACK_BYTES)
        .ok_or_else(|| "MUS1 marker track table overflow".to_string())?;
    let records_start = 12usize;
    let tracks_start = records_start.checked_add(marker_bytes)
        .ok_or_else(|| "MUS1 marker track offset overflow".to_string())?;
    let expected_len = tracks_start.checked_add(track_bytes)
        .ok_or_else(|| "MUS1 marker extension length overflow".to_string())?;
    if expected_len > bytes.len() {
        return Err(format!("MUS1 marker extension truncated: expected {expected_len}, got {}", bytes.len()));
    }
    let mut flat_tracks = Vec::with_capacity(track_count);
    for index in 0..track_count {
        let start = tracks_start + index * super::TRACK_BYTES;
        flat_tracks.push(MusicTrackEntry {
            pcm_index: super::u32_at(bytes, start).ok_or_else(|| "truncated MUS1 marker track".to_string())?,
            source_path: super::read_string(
                pool,
                super::u32_at(bytes, start + 4).ok_or_else(|| "truncated MUS1 marker path offset".to_string())?,
                super::u32_at(bytes, start + 8).ok_or_else(|| "truncated MUS1 marker path length".to_string())?,
            )?,
            volume_db: super::f32_at(bytes, start + 12).ok_or_else(|| "truncated MUS1 marker volume".to_string())?,
            layer: super::u32_at(bytes, start + 16).ok_or_else(|| "truncated MUS1 marker layer".to_string())?,
            looping: super::u32_at(bytes, start + 20).ok_or_else(|| "truncated MUS1 marker flags".to_string())? & super::TRACK_LOOPING != 0,
        });
    }
    let mut markers = Vec::with_capacity(marker_count);
    for index in 0..marker_count {
        let start = records_start + index * MARKER_BYTES;
        let first = super::u32_at(bytes, start + 60)
            .ok_or_else(|| "truncated MUS1 marker first track".to_string())? as usize;
        let count = super::u32_at(bytes, start + 64)
            .ok_or_else(|| "truncated MUS1 marker track count".to_string())? as usize;
        let end = first.checked_add(count)
            .ok_or_else(|| "MUS1 marker track range overflow".to_string())?;
        let tracks = flat_tracks.get(first..end)
            .ok_or_else(|| "MUS1 marker track range outside table".to_string())?.to_vec();
        markers.push(MusicMarkerEntry {
            worldspace_form_id: super::u32_at(bytes, start).ok_or_else(|| "truncated MUS1 marker worldspace".to_string())?,
            reference_form_id: super::u32_at(bytes, start + 4).ok_or_else(|| "truncated MUS1 marker reference".to_string())?,
            controller_form_id: super::u32_at(bytes, start + 8).ok_or_else(|| "truncated MUS1 marker controller".to_string())?,
            media_set_form_id: super::u32_at(bytes, start + 12).ok_or_else(|| "truncated MUS1 marker media set".to_string())?,
            position: [
                super::f32_at(bytes, start + 16).ok_or_else(|| "truncated MUS1 marker X".to_string())?,
                super::f32_at(bytes, start + 20).ok_or_else(|| "truncated MUS1 marker Y".to_string())?,
                super::f32_at(bytes, start + 24).ok_or_else(|| "truncated MUS1 marker Z".to_string())?,
            ],
            radius: super::f32_at(bytes, start + 28).ok_or_else(|| "truncated MUS1 marker radius".to_string())?,
            use_controller: super::u32_at(bytes, start + 32).ok_or_else(|| "truncated MUS1 marker controller flag".to_string())? != 0,
            second_layer_percent: super::f32_at(bytes, start + 36).ok_or_else(|| "truncated MUS1 marker second layer percent".to_string())?,
            third_layer_percent: super::f32_at(bytes, start + 40).ok_or_else(|| "truncated MUS1 marker third layer percent".to_string())?,
            location_delay: super::f32_at(bytes, start + 44).ok_or_else(|| "truncated MUS1 marker location delay".to_string())?,
            day_start: super::u32_at(bytes, start + 48).ok_or_else(|| "truncated MUS1 marker day start".to_string())?,
            night_start: super::u32_at(bytes, start + 52).ok_or_else(|| "truncated MUS1 marker night start".to_string())?,
            retrigger_delay: super::f32_at(bytes, start + 56).ok_or_else(|| "truncated MUS1 marker retrigger delay".to_string())?,
            cell_form_id: super::u32_at(bytes, start + 68).ok_or_else(|| "truncated marker cell FormID".to_string())?,
            layer_boundaries: [
                super::f32_at(bytes, start + 72).ok_or_else(|| "truncated marker boundary 0".to_string())?,
                super::f32_at(bytes, start + 76).ok_or_else(|| "truncated marker boundary 1".to_string())?,
                super::f32_at(bytes, start + 80).ok_or_else(|| "truncated marker boundary 2".to_string())?,
                super::f32_at(bytes, start + 84).ok_or_else(|| "truncated marker boundary 3".to_string())?,
                super::f32_at(bytes, start + 88).ok_or_else(|| "truncated marker boundary 4".to_string())?,
                super::f32_at(bytes, start + 92).ok_or_else(|| "truncated marker boundary 5".to_string())?,
            ],
            crossfade_seconds: super::f32_at(bytes, start + 96).ok_or_else(|| "truncated marker crossfade".to_string())?,
            tracks,
        });
    }
    let mut cell_worldspaces = Vec::new();
    let tail = &bytes[expected_len..];
    if !tail.is_empty() {
        if tail.len() < 8 || tail.get(..4) != Some(b"WSP2") {
            return Err("invalid MUS1 WSP2 trailer".into());
        }
        let count = super::u32_at(tail, 4).ok_or_else(|| "truncated WSP2 count".to_string())? as usize;
        let map_bytes = count.checked_mul(8).ok_or_else(|| "WSP2 table overflow".to_string())?;
        if tail.len() != 8 + map_bytes { return Err("WSP2 length mismatch".into()); }
        for index in 0..count {
            let start = 8 + index * 8;
            cell_worldspaces.push((
                super::u32_at(tail, start).ok_or_else(|| "truncated WSP2 cell FormID".to_string())?,
                super::u32_at(tail, start + 4).ok_or_else(|| "truncated WSP2 worldspace FormID".to_string())?,
            ));
        }
    }
    Ok((markers, cell_worldspaces))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reach_uses_radius_to_intersect_a_cell_rectangle() {
        assert_eq!(distance_sq_to_cell_rect(4096.0, 2048.0, 0, 0), 0.0);
        assert_eq!(distance_sq_to_cell_rect(5000.0, 2048.0, 0, 0), 904.0 * 904.0);
    }

    #[test]
    fn zero_radius_can_use_a_base_specific_fallback_when_known() {
        assert_eq!(radius_with_zero_fallback(Some(0.0), Some(5000.0), 0.001), 5000.0);
        assert_eq!(radius_with_zero_fallback(Some(0.0005), Some(5000.0), 0.001), 5000.0);
        assert_eq!(radius_with_zero_fallback(Some(12.0), Some(5000.0), 0.001), 12.0);
        assert_eq!(radius_with_zero_fallback(None, Some(250.0), 0.001), 250.0);
    }
}
