//! c-276: map markers of every worldspace (fast travel / Pip-Boy map).
//!
//! A map marker is a REFR carrying an `XMRK` subrecord, followed by `FNAM`
//! (u8 flags: 1 = visible, 2 = can travel to), `FULL` (the shown name) and
//! `TNAM` (u8 marker type). Its `DATA` holds position[3] and rotation[3].
//! Output `mapmarkers.txt`, one marker per line:
//! `world<TAB>cell<TAB>x y z rot_z<TAB>flags<TAB>type<TAB>name`, where `cell`
//! is the grid cell `<World>_<gx>_<gy>` the marker stands in (4096 units).
use std::fs;
use std::path::Path;

use esm::plugin::Plugin;
use esm::types::{sig, FourCC};

fn f32_at(bytes: &[u8], at: usize) -> Option<f32> {
    Some(f32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

pub fn bake_map_markers(plugin: &Plugin, out: &Path) -> Result<usize, String> {
    let mut worlds = std::collections::HashMap::new();
    for entry in plugin.records().iter().filter(|entry| entry.header.kind == sig::WRLD) {
        if let Ok(record) = plugin.record(entry) {
            worlds.insert(entry.header.form_id, record.editor_id().unwrap_or_default());
        }
    }
    let xmrk = FourCC::new(b"XMRK");
    let mut lines = vec!["# world\tcell\tx y z rot_z\tflags\ttype\tname".to_owned()];
    for entry in plugin.records().iter() {
        if entry.header.kind != sig::REFR { continue; }
        let Some(world_id) = entry.world else { continue };
        let Some(world) = worlds.get(&world_id) else { continue };
        let Ok(record) = plugin.record(entry) else { continue };
        if record.get(xmrk).is_none() { continue; }
        let Some(data) = record.get(FourCC::new(b"DATA")).map(|s| s.data.as_slice()) else { continue };
        let (Some(x), Some(y), Some(z), Some(rot_z)) = (f32_at(data, 0), f32_at(data, 4), f32_at(data, 8), f32_at(data, 20)) else { continue };
        let flags = record.get(FourCC::new(b"FNAM")).and_then(|s| s.data.first().copied()).unwrap_or(0);
        let kind = record.get(FourCC::new(b"TNAM")).and_then(|s| s.data.first().copied()).unwrap_or(0);
        let name = record.get(FourCC::new(b"FULL"))
            .map(|s| String::from_utf8_lossy(&s.data).trim_end_matches('\0').replace(['\t', '\n'], " "))
            .unwrap_or_default();
        if name.is_empty() { continue; }
        let (gx, gy) = ((x / 4096.0).floor() as i32, (y / 4096.0).floor() as i32);
        lines.push(format!("{world}\t{world}_{gx}_{gy}\t{x:.1} {y:.1} {z:.1} {rot_z:.4}\t{flags}\t{kind}\t{name}"));
    }
    let count = lines.len() - 1;
    lines[1..].sort();
    fs::write(out.join("mapmarkers.txt"), lines.join("\n") + "\n").map_err(|e| e.to_string())?;
    Ok(count)
}
