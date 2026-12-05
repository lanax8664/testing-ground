//! c-276: creative mode (owner test aid, not part of the original game):
//! enabled by the file `ux0:data/fnvhouse/creative`; gives 10 000 caps, keeps the
//! player's health full, and lets the Pip-Boy fast-travel to any map marker whose
//! landing cell is baked (`mapmarkers.txt` from `fnv-bake map-markers`).
use std::fs;
use std::path::Path;

/// FalloutNV.esm Caps001.
pub const CAPS_FORM_ID: u32 = 0x0000_000F;
pub const CREATIVE_CAPS: i32 = 10_000;
pub fn enabled(data_dir: &str) -> bool {
    Path::new(data_dir).join("creative").exists()
}

#[derive(Clone, Debug)]
pub struct LandingRef {
    pub form_id: u32,
    pub base_form_id: u32,
    pub base_editor_id: String,
    pub world: Option<String>,
    pub cell: String,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
}

/// The map-marker REFR plus the linked landing REFR (usually XMarkerHeading).
#[derive(Clone, Debug)]
pub struct MarkerRef {
    pub form_id: u32,
    pub base_form_id: u32,
    pub pos: [f32; 3],
    pub yaw: f32,
    pub linked_form_id: Option<u32>,
    pub linked: Option<LandingRef>,
}

/// Native fast travel uses the linked landing reference when the engine's
/// resolver returns one; otherwise it falls back to the map-marker reference.
pub fn fast_travel_destination(marker: &MarkerRef) -> ([f32; 3], f32) {
    match marker.linked.as_ref() {
        Some(landing) => (landing.pos, landing.rot[2]),
        None => (marker.pos, marker.yaw),
    }
}

#[derive(Clone, Debug)]
pub struct Marker {
    pub world: String,
    /// Original map-marker grid cell (kept for map/list identity).
    pub cell: String,
    pub name: String,
    /// Original map-marker transform; retained for legacy callers/logs.
    pub pos: [f32; 3],
    pub yaw: f32,
    pub reference: MarkerRef,
}
impl Marker {
    /// The cell pack the game will actually enter after following XLKR.
    pub fn travel_cell(&self) -> &str {
        self.reference.linked.as_ref().map_or(self.cell.as_str(), |landing| landing.cell.as_str())
    }
}

/// Parse `mapmarkers.txt`. Old six-column rows remain valid and fall back to
/// the marker transform; the baker's extended rows add the XLKR destination.
pub fn parse_markers(text: &str) -> Vec<Marker> {
    let mut out = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() { continue; }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 6 { continue; }
        let nums: Vec<f32> = cols[2].split_whitespace().filter_map(|value| value.parse().ok()).collect();
        if nums.len() < 4 || !nums[..4].iter().all(|value| value.is_finite()) { continue; }

        let form_id = cols.get(6).and_then(|value| u32::from_str_radix(value, 16).ok()).unwrap_or(0);
        let base_form_id = cols.get(7).and_then(|value| u32::from_str_radix(value, 16).ok()).unwrap_or(0);
        let linked_form_id = cols.get(8)
            .filter(|value| **value != "-")
            .and_then(|value| u32::from_str_radix(value, 16).ok())
            .filter(|value| *value != 0);

        let linked = (|| {
            let world = cols.get(9).copied().filter(|value| *value != "-").map(str::to_owned);
            let cell = cols.get(10).copied().filter(|value| *value != "-")?.to_owned();
            let mut values = [0.0f32; 6];
            for (index, value) in values.iter_mut().enumerate() {
                *value = cols.get(11 + index)?.parse().ok()?;
            }
            if !values.iter().all(|value| value.is_finite()) { return None; }
            Some(LandingRef {
                form_id: linked_form_id?,
                base_form_id: cols.get(17).and_then(|value| u32::from_str_radix(value, 16).ok()).unwrap_or(0),
                base_editor_id: cols.get(18).copied().unwrap_or_default().to_owned(),
                world,
                cell,
                pos: [values[0], values[1], values[2]],
                rot: [values[3], values[4], values[5]],
            })
        })();

        let pos = [nums[0], nums[1], nums[2]];
        let yaw = nums[3];
        out.push(Marker {
            world: cols[0].to_owned(),
            cell: cols[1].to_owned(),
            name: cols[5].to_owned(),
            pos,
            yaw,
            reference: MarkerRef {
                form_id,
                base_form_id,
                pos,
                yaw,
                linked_form_id,
                linked,
            },
        });
    }
    out
}

pub struct FastTravel {
    pub markers: Vec<Marker>,
    pub selected: usize,
}
impl FastTravel {
    /// Markers whose *landing* cell has a baked pack, sorted by name. The data
    /// folder holds thousands of files: list it once (a stat per marker on the
    /// Vita's exFAT scans the whole directory each time and stalled for minutes).
    pub fn load(data_dir: &str) -> Self {
        let text = fs::read_to_string(Path::new(data_dir).join("mapmarkers.txt")).unwrap_or_default();
        let all = parse_markers(&text);
        // c-280: one listing per folder: the flat folder plus each worldspace folder.
        let mut folders = vec![Path::new(data_dir).to_path_buf()];
        for marker in &all {
            let folder = cells::cell_dir(data_dir, marker.travel_cell());
            if !folders.contains(&folder) { folders.push(folder); }
        }
        // c-284: a worldspace archive lists its own names; loose folders are read once.
        let packs: std::collections::HashSet<String> = folders.iter()
            .flat_map(|folder| {
                let archived = cells::archive::list(folder);
                if archived.is_empty() {
                    fs::read_dir(folder).into_iter().flatten()
                        .filter_map(|entry| entry.ok()?.file_name().into_string().ok()).collect::<Vec<_>>()
                } else { archived }
            })
            .filter_map(|name| name.strip_suffix(".vpak").map(str::to_owned))
            .collect();
        let mut markers: Vec<Marker> = all.into_iter()
            .filter(|marker| packs.contains(marker.travel_cell()))
            .collect();
        markers.sort_by(|a, b| a.name.cmp(&b.name));
        Self { markers, selected: 0 }
    }
    pub fn step(&mut self, delta: i32) {
        if self.markers.is_empty() { return; }
        let n = self.markers.len() as i32;
        self.selected = ((self.selected as i32 + delta).rem_euclid(n)) as usize;
    }
    pub fn current(&self) -> Option<&Marker> { self.markers.get(self.selected) }
    /// First visible row so `rows` rows keep the selection in view.
    pub fn window_start(&self, rows: usize) -> usize {
        self.selected.saturating_sub(rows / 2).min(self.markers.len().saturating_sub(rows))
    }
}

#[cfg(test)]
mod tests {
    use super::{fast_travel_destination, parse_markers};

    #[test]
    fn parses_legacy_marker_rows_and_falls_back_to_marker_transform() {
        let text = "# header\nWastelandNV\tWastelandNV_-18_0\t-70992.0 2560.0 9344.0 0.0327\t0\t3\tGoodsprings\n";
        let markers = parse_markers(text);
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].cell, "WastelandNV_-18_0");
        assert_eq!(markers[0].name, "Goodsprings");
        assert_eq!(markers[0].pos, [-70992.0, 2560.0, 9344.0]);
        assert_eq!(fast_travel_destination(&markers[0].reference), ([-70992.0, 2560.0, 9344.0], 0.0327));
        assert_eq!(markers[0].travel_cell(), "WastelandNV_-18_0");
    }

    #[test]
    fn linked_xmarker_heading_supplies_landing_transform_and_cell() {
        let text = concat!(
            "WastelandNV\tWastelandNV_-18_0\t-70992 2560 9344 0.0327\t2\t3\tThe Strip North Gate\t",
            "00012345\t00000010\t000ABCDE\tWastelandNV\tWastelandNV_-17_0\t",
            "-69000.25\t5000.5\t1200\t0\t0\t1.5707964\t0000002A\tXMarkerHeading\n"
        );
        let markers = parse_markers(text);
        assert_eq!(markers.len(), 1);
        let marker = &markers[0];
        assert_eq!(marker.reference.form_id, 0x0001_2345);
        assert_eq!(marker.reference.linked_form_id, Some(0x000A_BCDE));
        assert_eq!(marker.reference.linked.as_ref().unwrap().base_editor_id, "XMarkerHeading");
        assert_eq!(marker.travel_cell(), "WastelandNV_-17_0");
        assert_eq!(
            fast_travel_destination(&marker.reference),
            ([-69000.25, 5000.5, 1200.0], 1.5707964)
        );
    }

    #[test]
    fn unresolved_link_keeps_native_marker_fallback() {
        let text = concat!(
            "WastelandNV\tWastelandNV_-18_0\t-70992 2560 9344 0.0327\t2\t3\tUnresolved\t",
            "00012345\t00000010\t000ABCDE\t-\t-\t-\t-\t-\t-\t-\t-\t-\t-\n"
        );
        let marker = &parse_markers(text)[0];
        assert_eq!(marker.reference.linked_form_id, Some(0x000A_BCDE));
        assert!(marker.reference.linked.is_none());
        assert_eq!(marker.travel_cell(), "WastelandNV_-18_0");
        assert_eq!(fast_travel_destination(&marker.reference), ([-70992.0, 2560.0, 9344.0], 0.0327));
    }
}

/// c-313: Square's test cycle continues past the Goodsprings cells to the first map marker of every
/// other worldspace (owner: "clicking square doesn't get me to Freeside"). Read once from mapmarkers.txt.
pub fn other_world_entries(data_dir: &str) -> Vec<(String, [f32; 3], f32)> {
    let text = fs::read_to_string(Path::new(data_dir).join("mapmarkers.txt")).unwrap_or_default();
    let mut seen: Vec<String> = vec!["WastelandNV".to_owned()];
    let mut out = Vec::new();
    for marker in parse_markers(&text) {
        if seen.contains(&marker.world) { continue; }
        seen.push(marker.world.clone());
        let (position, yaw) = fast_travel_destination(&marker.reference);
        out.push((marker.travel_cell().to_owned(), position, yaw));
    }
    out
}
