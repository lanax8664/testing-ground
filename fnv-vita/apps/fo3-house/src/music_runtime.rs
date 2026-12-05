use crate::audio::Audio;
use std::fs;
use std::path::{Path, PathBuf};

const HEADER_BYTES: usize = 20;
const CELL_BYTES: usize = 44;
const TRACK_BYTES: usize = 24;
const MARKER_BYTES: usize = 100;
const MUSIC_LAYERS: usize = 3;
const TRACK_LOOPING: u32 = 1;

#[derive(Clone, Copy, Debug)]
struct Track {
    pcm_index: u32,
    layer: u32,
    looping: bool,
}
#[derive(Clone, Debug)]
struct CellEntry {
    form_id: u32,
    name: String,
    first_track: usize,
    track_count: usize,
}
#[derive(Clone, Debug)]
struct MarkerEntry {
    worldspace_form_id: u32,
    cell_form_id: u32,
    reference_form_id: u32,
    position: [f32; 3],
    radius: f32,
    use_controller: bool,
    second_layer_percent: f32,
    third_layer_percent: f32,
    location_delay: f32,
    day_start: u32,
    night_start: u32,
    retrigger_delay: f32,
    first_track: usize,
    track_count: usize,
    layer_boundaries: [f32; 6],
    crossfade_seconds: f32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct PendingMarker {
    target: Option<usize>,
    elapsed: f32,
}

pub struct MusicRuntime {
    music_dir: PathBuf,
    cells: Vec<CellEntry>,
    cell_tracks: Vec<Track>,
    markers: Vec<MarkerEntry>,
    marker_tracks: Vec<Track>,
    cell_worldspaces: Vec<(u32, u32)>,
    active_marker: Option<usize>,
    pending_marker: Option<PendingMarker>,
    retrigger_remaining: f32,
    playing: [Option<u32>; MUSIC_LAYERS],
    requested: [Option<u32>; MUSIC_LAYERS],
    gains: [f32; MUSIC_LAYERS],
    last_logged: Option<(Option<u32>, bool, [Option<u32>; MUSIC_LAYERS])>,
    cell_name: String,
}

fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?))
}
fn f32_at(bytes: &[u8], offset: usize) -> Option<f32> {
    u32_at(bytes, offset).map(f32::from_bits)
}
fn read_string(pool: &[u8], offset: u32, length: u32) -> Result<String, String> {
    let start = offset as usize;
    let end = start.checked_add(length as usize)
        .ok_or_else(|| "MUS1 string range overflow".to_string())?;
    let bytes = pool.get(start..end)
        .ok_or_else(|| "MUS1 string range outside string pool".to_string())?;
    String::from_utf8(bytes.to_vec()).map_err(|_| "MUS1 string is not UTF-8".to_string())
}
fn read_track(bytes: &[u8], offset: usize) -> Result<Track, String> {
    Ok(Track {
        pcm_index: u32_at(bytes, offset).ok_or_else(|| "truncated MUS1 track index".to_string())?,
        layer: u32_at(bytes, offset + 16).ok_or_else(|| "truncated MUS1 track layer".to_string())?,
        looping: u32_at(bytes, offset + 20).ok_or_else(|| "truncated MUS1 track flags".to_string())? & TRACK_LOOPING != 0,
    })
}
fn distance_sq(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}
fn worldspace_for_cell_name(
    cells: &[CellEntry],
    cell_worldspaces: &[(u32, u32)],
    cell_name: &str,
) -> u32 {
    let Some(cell_id) = cells.iter()
        .find(|cell| cell.name == cell_name)
        .map(|cell| cell.form_id)
    else {
        return 0;
    };
    cell_worldspaces.iter()
        .find(|(id, _)| *id == cell_id)
        .map(|(_, worldspace)| *worldspace)
        .unwrap_or(0)
}
/// Native-list order matters: the first marker whose radius contains the
/// player replaces any outside candidate and is never displaced by a later
/// inside marker. If none contains the player, choose the nearest marker.
fn choose_marker(
    markers: &[MarkerEntry],
    cells: &[CellEntry],
    worldspace: u32,
    loaded_cell_names: &[&str],
    player: [f32; 3],
) -> Option<usize> {
    let mut best_outside: Option<(usize, f32)> = None;
    let mut first_inside = None;
    // PlayerCharacter's list is assembled from resident cells. Walk those cells
    // in the same order supplied by the Vita stream, then preserve record order
    // within each cell; this also makes the native first-inside quirk stable.
    for loaded_name in loaded_cell_names {
        let Some(cell) = cells.iter().find(|cell| cell.name == *loaded_name) else { continue; };
        for (index, marker) in markers.iter().enumerate() {
            if marker.cell_form_id != cell.form_id { continue; }
            let same_location = if marker.worldspace_form_id != 0 {
                marker.worldspace_form_id == worldspace
            } else {
                marker.cell_form_id == cell.form_id && worldspace == 0
            };
            if !same_location { continue; }
            let d2 = distance_sq(marker.position, player);
            let inside = marker.radius.is_finite() && marker.radius > 0.0
                && d2 <= marker.radius * marker.radius;
            if inside {
                if first_inside.is_none() { first_inside = Some(index); }
            } else if first_inside.is_none()
                && best_outside.map_or(true, |(_, best_d2)| d2 < best_d2)
            {
                best_outside = Some((index, d2));
            }
        }
    }
    first_inside.or_else(|| best_outside.map(|(index, _)| index))
}
fn is_day(hour: f32, day_start: u32, night_start: u32) -> bool {
    let day = if day_start == 0 && night_start == 0 { 6.0 } else { day_start as f32 };
    let night = if day_start == 0 && night_start == 0 { 18.0 } else { night_start as f32 };
    let hour = hour.rem_euclid(24.0);
    if day <= night { hour >= day && hour < night } else { hour >= day || hour < night }
}
fn normalize_percent(value: f32) -> f32 {
    let value = if value > 1.0 { value / 100.0 } else { value };
    if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 }
}
fn boundary_gain(distance_fraction: f32, boundary: f32) -> f32 {
    let boundary = normalize_percent(boundary);
    if boundary <= 0.0 { return 0.0; }
    if distance_fraction <= boundary { 1.0 } else { 0.0 }
}
fn approach(current: f32, target: f32, dt: f32, seconds: f32) -> f32 {
    if !seconds.is_finite() || seconds <= 0.0 { return target; }
    let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
    let amount = (dt / seconds).clamp(0.0, 1.0);
    current + (target - current) * amount
}

impl MusicRuntime {
    pub fn empty(music_dir: &Path) -> Self {
        Self {
            music_dir: music_dir.to_path_buf(), cells: Vec::new(), cell_tracks: Vec::new(),
            markers: Vec::new(), marker_tracks: Vec::new(), cell_worldspaces: Vec::new(),
            active_marker: None, pending_marker: None, retrigger_remaining: 0.0,
            playing: [None; MUSIC_LAYERS], requested: [None; MUSIC_LAYERS],
            gains: [0.0; MUSIC_LAYERS], last_logged: None, cell_name: String::new(),
        }
    }

    pub fn load(index_path: &Path, music_dir: &Path) -> Result<Self, String> {
        let bytes = fs::read(index_path).map_err(|error| format!("{}: {error}", index_path.display()))?;
        Self::parse(&bytes, music_dir)
    }

    fn parse(bytes: &[u8], music_dir: &Path) -> Result<Self, String> {
        if bytes.len() < HEADER_BYTES || bytes.get(..4) != Some(b"MUS1") {
            return Err("invalid or truncated MUS1 header".into());
        }
        let version = u32_at(bytes, 4).ok_or_else(|| "truncated MUS1 version".to_string())?;
        if version != 1 && version != 2 { return Err(format!("unsupported MUS1 version {version}")); }
        let cell_count = u32_at(bytes, 8).ok_or_else(|| "truncated MUS1 cell count".to_string())? as usize;
        let track_count = u32_at(bytes, 12).ok_or_else(|| "truncated MUS1 track count".to_string())? as usize;
        let pool_len = u32_at(bytes, 16).ok_or_else(|| "truncated MUS1 pool length".to_string())? as usize;
        let cells_start = HEADER_BYTES;
        let tracks_start = cells_start.checked_add(cell_count.checked_mul(CELL_BYTES)
            .ok_or_else(|| "MUS1 cell table overflow".to_string())?)
            .ok_or_else(|| "MUS1 track offset overflow".to_string())?;
        let pool_start = tracks_start.checked_add(track_count.checked_mul(TRACK_BYTES)
            .ok_or_else(|| "MUS1 track table overflow".to_string())?)
            .ok_or_else(|| "MUS1 pool offset overflow".to_string())?;
        let pool_end = pool_start.checked_add(pool_len)
            .ok_or_else(|| "MUS1 pool length overflow".to_string())?;
        if pool_end > bytes.len() || (version == 1 && pool_end != bytes.len()) {
            return Err("MUS1 tables or string pool exceed file".into());
        }
        let pool = &bytes[pool_start..pool_end];
        let mut cell_tracks = Vec::with_capacity(track_count);
        for index in 0..track_count {
            cell_tracks.push(read_track(bytes, tracks_start + index * TRACK_BYTES)?);
        }
        let mut cells = Vec::with_capacity(cell_count);
        for index in 0..cell_count {
            let start = cells_start + index * CELL_BYTES;
            let name = read_string(
                pool,
                u32_at(bytes, start + 12).ok_or_else(|| "truncated MUS1 cell name offset".to_string())?,
                u32_at(bytes, start + 16).ok_or_else(|| "truncated MUS1 cell name length".to_string())?,
            )?;
            let first_track = u32_at(bytes, start + 28).ok_or_else(|| "truncated MUS1 cell first track".to_string())? as usize;
            let track_count = u32_at(bytes, start + 32).ok_or_else(|| "truncated MUS1 cell track count".to_string())? as usize;
            let end = first_track.checked_add(track_count).ok_or_else(|| "MUS1 cell track range overflow".to_string())?;
            if end > cell_tracks.len() { return Err("MUS1 cell track range outside table".into()); }
            cells.push(CellEntry {
                form_id: u32_at(bytes, start).ok_or_else(|| "truncated MUS1 cell FormID".to_string())?,
                name,
                first_track,
                track_count,
            });
        }

        let mut markers = Vec::new();
        let mut marker_tracks = Vec::new();
        let mut cell_worldspaces = Vec::new();
        if version == 2 {
            let ext = &bytes[pool_end..];
            if ext.len() < 12 || ext.get(..4) != Some(b"MRK2") {
                return Err("MUS1 v2 marker extension is missing".into());
            }
            let marker_count = u32_at(ext, 4).ok_or_else(|| "truncated MUS1 marker count".to_string())? as usize;
            let marker_track_count = u32_at(ext, 8).ok_or_else(|| "truncated MUS1 marker track count".to_string())? as usize;
            let marker_start = 12usize;
            let marker_tracks_start = marker_start.checked_add(marker_count.checked_mul(MARKER_BYTES)
                .ok_or_else(|| "MUS1 marker table overflow".to_string())?)
                .ok_or_else(|| "MUS1 marker track offset overflow".to_string())?;
            let worldspace_start = marker_tracks_start.checked_add(marker_track_count.checked_mul(TRACK_BYTES)
                .ok_or_else(|| "MUS1 marker track table overflow".to_string())?)
                .ok_or_else(|| "MUS1 worldspace map offset overflow".to_string())?;
            if worldspace_start > ext.len() { return Err("MUS1 marker tables exceed file".into()); }
            for index in 0..marker_track_count {
                marker_tracks.push(read_track(ext, marker_tracks_start + index * TRACK_BYTES)?);
            }
            for index in 0..marker_count {
                let start = marker_start + index * MARKER_BYTES;
                let first_track = u32_at(ext, start + 60).ok_or_else(|| "truncated marker first track".to_string())? as usize;
                let track_count = u32_at(ext, start + 64).ok_or_else(|| "truncated marker track count".to_string())? as usize;
                let end = first_track.checked_add(track_count).ok_or_else(|| "marker track range overflow".to_string())?;
                if end > marker_tracks.len() { return Err("marker track range outside table".into()); }
                let cell_form_id = u32_at(ext, start + 68).ok_or_else(|| "truncated marker cell FormID".to_string())?;
                let mut layer_boundaries = [0.0; 6];
                for (layer, value) in layer_boundaries.iter_mut().enumerate() {
                    *value = f32_at(ext, start + 72 + layer * 4).ok_or_else(|| "truncated marker layer boundary".to_string())?;
                }
                markers.push(MarkerEntry {
                    worldspace_form_id: u32_at(ext, start).ok_or_else(|| "truncated marker worldspace".to_string())?,
                    cell_form_id,
                    reference_form_id: u32_at(ext, start + 4).ok_or_else(|| "truncated marker reference".to_string())?,
                    position: [
                        f32_at(ext, start + 16).ok_or_else(|| "truncated marker X".to_string())?,
                        f32_at(ext, start + 20).ok_or_else(|| "truncated marker Y".to_string())?,
                        f32_at(ext, start + 24).ok_or_else(|| "truncated marker Z".to_string())?,
                    ],
                    radius: f32_at(ext, start + 28).ok_or_else(|| "truncated marker radius".to_string())?,
                    use_controller: u32_at(ext, start + 32).ok_or_else(|| "truncated marker controller flag".to_string())? != 0,
                    second_layer_percent: f32_at(ext, start + 36).ok_or_else(|| "truncated marker second layer".to_string())?,
                    third_layer_percent: f32_at(ext, start + 40).ok_or_else(|| "truncated marker third layer".to_string())?,
                    location_delay: f32_at(ext, start + 44).ok_or_else(|| "truncated marker location delay".to_string())?,
                    day_start: u32_at(ext, start + 48).ok_or_else(|| "truncated marker day start".to_string())?,
                    night_start: u32_at(ext, start + 52).ok_or_else(|| "truncated marker night start".to_string())?,
                    retrigger_delay: f32_at(ext, start + 56).ok_or_else(|| "truncated marker retrigger delay".to_string())?,
                    first_track,
                    track_count,
                    layer_boundaries,
                    crossfade_seconds: f32_at(ext, start + 96).ok_or_else(|| "truncated marker crossfade".to_string())?,
                });
            }
            let tail = &ext[worldspace_start..];
            if tail.len() < 8 || tail.get(..4) != Some(b"WSP2") {
                return Err("MUS1 v2 WSP2 cell/worldspace map is missing; rebake with the part 2 baker extension".into());
            }
            let map_count = u32_at(tail, 4).ok_or_else(|| "truncated WSP2 count".to_string())? as usize;
            let map_bytes = map_count.checked_mul(8).ok_or_else(|| "WSP2 table overflow".to_string())?;
            if tail.len() != 8 + map_bytes { return Err("WSP2 length mismatch".into()); }
            for index in 0..map_count {
                let start = 8 + index * 8;
                cell_worldspaces.push((
                    u32_at(tail, start).ok_or_else(|| "truncated WSP2 cell FormID".to_string())?,
                    u32_at(tail, start + 4).ok_or_else(|| "truncated WSP2 worldspace FormID".to_string())?,
                ));
            }
        }
        Ok(Self {
            music_dir: music_dir.to_path_buf(), cells, cell_tracks, markers, marker_tracks,
            cell_worldspaces, active_marker: None, pending_marker: None, retrigger_remaining: 0.0,
            playing: [None; MUSIC_LAYERS], requested: [None; MUSIC_LAYERS],
            gains: [0.0; MUSIC_LAYERS], last_logged: None, cell_name: String::new(),
        })
    }

    pub fn on_cell_changed(&mut self, audio: &Audio, cell_name: &str) {
        if self.cell_name == cell_name { return; }
        self.cell_name.clear();
        self.cell_name.push_str(cell_name);
        self.active_marker = None;
        self.pending_marker = None;
        self.retrigger_remaining = 0.0;
        self.playing = [None; MUSIC_LAYERS];
        self.requested = [None; MUSIC_LAYERS];
        self.gains = [0.0; MUSIC_LAYERS];
        self.last_logged = None;
        audio.stop_music();
    }

    pub fn update(
        &mut self,
        audio: &Audio,
        cell_name: &str,
        loaded_cell_names: &[&str],
        player: [f32; 3],
        game_hours: f32,
        dt: f32,
    ) -> Option<String> {
        if self.cell_name != cell_name { self.on_cell_changed(audio, cell_name); }
        self.retrigger_remaining = (self.retrigger_remaining - dt).max(0.0);
        let cell = self.cells.iter().find(|entry| entry.name == cell_name);
        let worldspace = worldspace_for_cell_name(&self.cells, &self.cell_worldspaces, cell_name);
        let target_marker = choose_marker(&self.markers, &self.cells, worldspace, loaded_cell_names, player);
        if target_marker != self.active_marker {
            if self.pending_marker.map(|pending| pending.target) != Some(target_marker) {
                self.pending_marker = Some(PendingMarker { target: target_marker, elapsed: 0.0 });
            }
            if let Some(mut pending) = self.pending_marker {
                pending.elapsed += dt;
                let delay = target_marker.map(|index| self.markers[index].location_delay.max(0.0)).unwrap_or(0.0);
                if pending.elapsed >= delay && self.retrigger_remaining <= 0.0 {
                    self.active_marker = target_marker;
                    self.pending_marker = None;
                    self.retrigger_remaining = target_marker.map(|index| self.markers[index].retrigger_delay.max(0.0)).unwrap_or(0.0);
                } else {
                    self.pending_marker = Some(pending);
                }
            }
        } else {
            self.pending_marker = None;
        }

        let marker = self.active_marker.map(|index| &self.markers[index]);
        let (day_start, night_start) = marker.map(|m| (m.day_start, m.night_start)).unwrap_or((6, 18));
        let day = is_day(game_hours, day_start, night_start);
        let selected_cell = cell;
        let tracks = if let Some(marker) = marker {
            &self.marker_tracks[marker.first_track..marker.first_track + marker.track_count]
        } else if let Some(cell) = selected_cell {
            &self.cell_tracks[cell.first_track..cell.first_track + cell.track_count]
        } else {
            &[]
        };
        let mut desired: [Option<Track>; MUSIC_LAYERS] = [None; MUSIC_LAYERS];
        let mut target_gains = [0.0f32; MUSIC_LAYERS];
        let distance_fraction = marker.map(|m| {
            if m.radius > 0.0 && m.radius.is_finite() {
                distance_sq(m.position, player).sqrt() / m.radius
            } else { f32::INFINITY }
        }).unwrap_or(0.0);
        for layer in 0..MUSIC_LAYERS {
            let baked_layer = if day { layer as u32 } else { layer as u32 + 3 };
            desired[layer] = tracks.iter().find(|track| track.layer == baked_layer).copied()
                .or_else(|| if layer == 0 { tracks.iter().find(|track| track.layer == 0).copied() } else { None });
            if desired[layer].is_some() {
                target_gains[layer] = if let Some(marker) = marker {
                    if marker.use_controller {
                        boundary_gain(distance_fraction, marker.layer_boundaries[baked_layer as usize])
                    } else if layer == 0 { 1.0 }
                    else if layer == 1 {
                        boundary_gain(distance_fraction, marker.second_layer_percent)
                    } else {
                        boundary_gain(distance_fraction, marker.third_layer_percent)
                    }
                } else { 1.0 };
            }
        }
        let crossfade = marker.map(|m| m.crossfade_seconds).unwrap_or(0.0);
        for layer in 0..MUSIC_LAYERS {
            match desired[layer] {
                Some(track) => {
                    if self.requested[layer] != Some(track.pcm_index) {
                        self.requested[layer] = Some(track.pcm_index);
                        let path = self.music_dir.join(format!("{}.pcm", track.pcm_index));
                        let path_text = path.to_string_lossy();
                        if audio.play_music_layer(layer, &path_text, track.looping, self.gains[layer]) {
                            self.playing[layer] = Some(track.pcm_index);
                        } else {
                            self.playing[layer] = None;
                            self.gains[layer] = 0.0;
                        }
                    }
                    self.gains[layer] = approach(self.gains[layer], target_gains[layer], dt, crossfade);
                    audio.set_music_layer_gain(layer, self.gains[layer]);
                }
                None => {
                    self.requested[layer] = None;
                    if self.playing[layer].take().is_some() { audio.stop_music_layer(layer); }
                    self.gains[layer] = 0.0;
                }
            }
        }
        let signature = (marker.map(|m| m.reference_form_id), day, self.playing);
        if self.last_logged != Some(signature) {
            self.last_logged = Some(signature);
            Some(marker.map(|m| format!("marker {:08X} daynight={} distance={:.0}/{:.0}",
                m.reference_form_id, if day { "day" } else { "night" },
                distance_fraction * m.radius, m.radius))
                .unwrap_or_else(|| format!("cell {} daynight={}", cell_name, if day { "day" } else { "night" })))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(form_id: u32, name: &str) -> CellEntry {
        CellEntry { form_id, name: name.to_string(), first_track: 0, track_count: 0 }
    }

    fn marker(id: u32, cell_form_id: u32, x: f32, radius: f32) -> MarkerEntry {
        MarkerEntry {
            worldspace_form_id: 0x0100_0001, cell_form_id, reference_form_id: id,
            position: [x, 0.0, 0.0], radius, use_controller: false,
            second_layer_percent: 0.33, third_layer_percent: 0.67,
            location_delay: 0.0, day_start: 6, night_start: 18,
            retrigger_delay: 0.0, first_track: 0, track_count: 0,
            layer_boundaries: [1.0, 0.5, 0.25, 1.0, 0.5, 0.25],
            crossfade_seconds: 1.0,
        }
    }

    #[test]
    fn layer_boundary_is_a_radius_fraction_and_uses_temporal_fade() {
        assert_eq!(boundary_gain(0.25, 0.33), 1.0);
        assert_eq!(boundary_gain(0.40, 0.33), 0.0);
        assert_eq!(approach(0.0, 1.0, 0.5, 1.0), 0.5);
    }

    #[test]
    fn first_inside_marker_wins_even_when_later_inside_marker_is_nearer() {
        let cells = [cell(10, "Exterior")];
        let markers = [marker(1, 10, 0.0, 10.0), marker(2, 10, 1.0, 10.0)];
        assert_eq!(choose_marker(&markers, &cells, 0x0100_0001, &["Exterior"], [1.0, 0.0, 0.0]), Some(0));
    }

    #[test]
    fn inside_marker_beats_a_closer_outside_candidate() {
        let cells = [cell(10, "Exterior")];
        let markers = [marker(1, 10, 8.0, 1.0), marker(2, 10, 100.0, 200.0)];
        assert_eq!(choose_marker(&markers, &cells, 0x0100_0001, &["Exterior"], [0.0, 0.0, 0.0]), Some(1));
    }

    #[test]
    fn nearest_outside_marker_wins_when_no_radius_contains_player() {
        let cells = [cell(10, "Exterior")];
        let markers = [marker(1, 10, 100.0, 5.0), marker(2, 10, 20.0, 5.0), marker(3, 10, 50.0, 5.0)];
        assert_eq!(choose_marker(&markers, &cells, 0x0100_0001, &["Exterior"], [0.0, 0.0, 0.0]), Some(1));
    }

    #[test]
    fn markers_from_other_worldspaces_are_ignored() {
        let cells = [cell(10, "Exterior")];
        let markers = [marker(1, 10, 0.0, 100.0)];
        assert_eq!(choose_marker(&markers, &cells, 0x0100_0002, &["Exterior"], [0.0, 0.0, 0.0]), None);
    }

    #[test]
    fn markers_in_unloaded_cells_are_not_considered() {
        let cells = [cell(10, "Resident"), cell(11, "NotResident")];
        let markers = [marker(1, 11, 0.0, 100.0)];
        assert_eq!(choose_marker(&markers, &cells, 0x0100_0001, &["Resident"], [0.0, 0.0, 0.0]), None);
    }

    #[test]
    fn interior_markers_are_scoped_to_their_cell() {
        let cells = [cell(0x0000_1234, "InteriorA"), cell(0x0000_5678, "InteriorB")];
        let mut interior = marker(9, 0x0000_1234, 0.0, 100.0);
        interior.worldspace_form_id = 0;
        let markers = [interior];
        assert_eq!(choose_marker(&markers, &cells, 0, &["InteriorA"], [0.0, 0.0, 0.0]), Some(0));
        assert_eq!(choose_marker(&markers, &cells, 0, &["InteriorB"], [0.0, 0.0, 0.0]), None);
    }

    #[test]
    fn goodsprings_exterior_lookup_cell_resolves_worldspace_and_picks_marker() {
        const CELL_ID: u32 = 0x0010_1800;
        const WORLDSPACE_ID: u32 = 0x000D_A726;
        let cells = [cell(CELL_ID, "WastelandNV_-18_0")];
        let cell_worldspaces = [(CELL_ID, WORLDSPACE_ID)];
        let worldspace = worldspace_for_cell_name(
            &cells,
            &cell_worldspaces,
            "WastelandNV_-18_0",
        );
        let mut marker = marker(0x0015_2433, CELL_ID, -70_849.0, 14_000.0);
        marker.worldspace_form_id = WORLDSPACE_ID;
        marker.position = [-70_849.0, 3_430.0, 9_501.0];
        let markers = [marker];
        let selected = choose_marker(
            &markers,
            &cells,
            worldspace,
            &["WastelandNV_-18_0"],
            [-72_000.0, 2_000.0, 9_501.0],
        );
        assert_eq!(worldspace, WORLDSPACE_ID);
        assert_eq!(selected.map(|index| markers[index].reference_form_id), Some(0x0015_2433));
    }
}
