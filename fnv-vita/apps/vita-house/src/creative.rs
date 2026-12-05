//! c-276: creative mode (owner test aid, not part of the original game):
//! enabled by the file `ux0:data/fnvhouse/creative`; gives 10 000 caps, keeps the
//! player's health full, and lets the Pip-Boy fast-travel to any map marker whose
//! cell is baked (`mapmarkers.txt` from `fnv-bake map-markers`).
use std::fs;
use std::path::Path;

/// FalloutNV.esm Caps001.
pub const CAPS_FORM_ID: u32 = 0x0000_000F;
pub const CREATIVE_CAPS: i32 = 10_000;

pub fn enabled(data_dir: &str) -> bool {
    Path::new(data_dir).join("creative").exists()
}

#[derive(Clone, Debug)]
pub struct Marker {
    pub world: String,
    pub cell: String,
    pub name: String,
    pub pos: [f32; 3],
    pub yaw: f32,
}

/// Parse `mapmarkers.txt` (world<TAB>cell<TAB>x y z rot<TAB>flags<TAB>type<TAB>name).
pub fn parse_markers(text: &str) -> Vec<Marker> {
    let mut out = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() { continue; }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 6 { continue; }
        let nums: Vec<f32> = cols[2].split_whitespace().filter_map(|v| v.parse().ok()).collect();
        if nums.len() < 4 { continue; }
        out.push(Marker {
            world: cols[0].to_owned(),
            cell: cols[1].to_owned(),
            name: cols[5].to_owned(),
            pos: [nums[0], nums[1], nums[2]],
            yaw: nums[3],
        });
    }
    out
}

pub struct FastTravel {
    pub markers: Vec<Marker>,
    pub selected: usize,
}

impl FastTravel {
    /// Markers whose destination cell has a baked pack, sorted by name. The data
    /// folder holds thousands of files: list it once (a stat per marker on the
    /// Vita's exFAT scans the whole directory each time and stalled for minutes).
    pub fn load(data_dir: &str) -> Self {
        let text = fs::read_to_string(Path::new(data_dir).join("mapmarkers.txt")).unwrap_or_default();
        let all = parse_markers(&text);
        // c-280: one listing per folder: the flat folder plus each worldspace folder.
        let mut folders = vec![Path::new(data_dir).to_path_buf()];
        for marker in &all {
            let folder = cells::cell_dir(data_dir, &marker.cell);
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
            .filter(|m| packs.contains(&m.cell))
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
    use super::*;
    #[test]
    fn parses_marker_lines() {
        let text = "# header\nWastelandNV\tWastelandNV_-18_0\t-70992.0 2560.0 9344.0 0.0327\t0\t3\tGoodsprings\n";
        let markers = parse_markers(text);
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].cell, "WastelandNV_-18_0");
        assert_eq!(markers[0].name, "Goodsprings");
        assert_eq!(markers[0].pos, [-70992.0, 2560.0, 9344.0]);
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
        out.push((marker.cell, marker.pos, marker.yaw));
    }
    out
}
