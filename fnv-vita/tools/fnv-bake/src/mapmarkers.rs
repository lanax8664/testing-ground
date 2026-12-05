//! c-276: map markers of every worldspace (fast travel / Pip-Boy map).
//!
//! A map marker is a REFR carrying `XMRK`, followed by `FNAM` (u8 flags),
//! `FULL` (shown name) and `TNAM` (u8 marker type). Its `DATA` holds
//! position[3] and rotation[3]. `XLKR`, when present, links to the native
//! fast-travel landing reference (normally a placed XMarkerHeading REFR).
//!
//! Output `mapmarkers.txt`, one marker per line. The first six columns keep
//! the old format: world, marker cell, x/y/z/rot_z, flags, type, name. The
//! appended columns are marker FormID, marker base FormID, XLKR FormID,
//! landing world, landing cell, landing x/y/z, landing rot_x/rot_y/rot_z,
//! landing base FormID, and landing base EDID. `-` means unavailable.
use std::collections::HashMap;
use std::fs;
use std::path::Path;

use esm::{sig, FormId, FourCC, Plugin};

fn f32_at(bytes: &[u8], at: usize) -> Option<f32> {
    Some(f32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn transform(data: &[u8]) -> Option<([f32; 3], [f32; 3])> {
    let position = [f32_at(data, 0)?, f32_at(data, 4)?, f32_at(data, 8)?];
    let rotation = [f32_at(data, 12)?, f32_at(data, 16)?, f32_at(data, 20)?];
    if position.iter().chain(rotation.iter()).all(|v| v.is_finite()) {
        Some((position, rotation))
    } else {
        None
    }
}

fn clean_field(value: &str) -> String {
    value.replace(['\t', '\n', '\r'], " ")
}

#[derive(Clone)]
struct PlacedReference {
    form_id: u32,
    base_form_id: u32,
    world: String,
    cell: String,
    position: [f32; 3],
    rotation: [f32; 3],
}

struct MapMarker {
    reference: PlacedReference,
    flags: u8,
    kind: u8,
    name: String,
    linked_form_id: Option<u32>,
}

fn reference_location(
    entry: &esm::plugin::RecordEntry,
    position: [f32; 3],
    worlds: &HashMap<u32, String>,
    cells: &HashMap<u32, String>,
) -> Option<(String, String)> {
    if let Some(world_id) = entry.world {
        let world = worlds.get(&world_id.0)?.clone();
        let gx = (position[0] / 4096.0).floor() as i32;
        let gy = (position[1] / 4096.0).floor() as i32;
        return Some((world.clone(), format!("{world}_{gx}_{gy}")));
    }
    let cell_id = entry.cell?;
    Some((String::new(), cells.get(&cell_id.0)?.clone()))
}

fn base_editor_id(plugin: &Plugin, base_form_id: u32) -> String {
    plugin
        .get(FormId(base_form_id))
        .and_then(|entry| plugin.editor_id_of(entry).ok().flatten())
        .map(|value| clean_field(&value))
        .unwrap_or_default()
}

pub fn bake_map_markers(plugin: &Plugin, out: &Path) -> Result<usize, String> {
    let mut worlds = HashMap::new();
    for entry in plugin.records().iter().filter(|entry| entry.header.kind == sig::WRLD) {
        if let Some(editor_id) = plugin.editor_id_of(entry).map_err(|e| e.to_string())? {
            worlds.insert(entry.header.form_id.0, editor_id);
        }
    }

    let mut cells = HashMap::new();
    for entry in plugin.records().iter().filter(|entry| entry.header.kind == sig::CELL) {
        if let Some(editor_id) = plugin.editor_id_of(entry).map_err(|e| e.to_string())? {
            cells.insert(entry.header.form_id.0, editor_id);
        }
    }

    let data_tag = FourCC::new(b"DATA");
    let name_tag = FourCC::new(b"NAME");
    let xmrk_tag = FourCC::new(b"XMRK");
    let xlkr_tag = FourCC::new(b"XLKR");
    let mut placed = HashMap::<u32, PlacedReference>::new();
    let mut markers = Vec::<MapMarker>::new();

    // Index every placed REFR once so XLKR can be resolved regardless of
    // record order. The target's own parent group supplies its cell/world.
    for entry in plugin.records().iter().filter(|entry| entry.header.kind == sig::REFR) {
        let record = match plugin.record(entry) {
            Ok(record) => record,
            Err(_) => continue,
        };
        let Some(data) = record.get(data_tag).map(|sub| sub.data.as_slice()) else {
            continue;
        };
        let Some((position, rotation)) = transform(data) else {
            continue;
        };
        let Some((world, cell)) = reference_location(entry, position, &worlds, &cells) else {
            continue;
        };
        let base_form_id = record.get(name_tag)
            .and_then(|sub| u32_at(&sub.data, 0))
            .unwrap_or(0);
        let reference = PlacedReference {
            form_id: entry.header.form_id.0,
            base_form_id,
            world,
            cell,
            position,
            rotation,
        };
        placed.insert(reference.form_id, reference.clone());

        if record.get(xmrk_tag).is_none() || reference.world.is_empty() {
            continue;
        }
        let flags = record.get(FourCC::new(b"FNAM"))
            .and_then(|sub| sub.data.first().copied())
            .unwrap_or(0);
        let kind = record.get(FourCC::new(b"TNAM"))
            .and_then(|sub| sub.data.first().copied())
            .unwrap_or(0);
        let name = record.get(FourCC::new(b"FULL"))
            .map(|sub| clean_field(String::from_utf8_lossy(&sub.data).trim_end_matches('\0')))
            .unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let linked_form_id = record.get(xlkr_tag)
            .and_then(|sub| u32_at(&sub.data, 0))
            .filter(|form_id| *form_id != 0);
        markers.push(MapMarker { reference, flags, kind, name, linked_form_id });
    }

    let header = "# world\tmarker_cell\tx y z rot_z\tflags\ttype\tname\tmarker_form_id\tmarker_base_form_id\txlkr_form_id\tlanding_world\tlanding_cell\tlanding_x\tlanding_y\tlanding_z\tlanding_rot_x\tlanding_rot_y\tlanding_rot_z\tlanding_base_form_id\tlanding_base_editor_id";
    let mut lines = vec![header.to_owned()];
    for marker in markers {
        let landing = marker.linked_form_id.and_then(|form_id| placed.get(&form_id));
        let linked_id = marker.linked_form_id
            .map(|form_id| format!("{form_id:08X}"))
            .unwrap_or_else(|| "-".to_owned());
        let (landing_world, landing_cell, landing_values, landing_base, landing_base_eid) =
            if let Some(destination) = landing {
                let world = if destination.world.is_empty() { "-" } else { &destination.world };
                let values = [
                    destination.position[0], destination.position[1], destination.position[2],
                    destination.rotation[0], destination.rotation[1], destination.rotation[2],
                ];
                (
                    world.to_owned(),
                    destination.cell.clone(),
                    values,
                    format!("{:08X}", destination.base_form_id),
                    base_editor_id(plugin, destination.base_form_id),
                )
            } else {
                ("-".to_owned(), "-".to_owned(), [f32::NAN; 6], "-".to_owned(), "-".to_owned())
            };
        let values = landing_values.map(|value| {
            if value.is_finite() { value.to_string() } else { "-".to_owned() }
        });
        let reference = &marker.reference;
        lines.push(format!(
            "{}\t{}\t{} {} {} {}\t{}\t{}\t{}\t{:08X}\t{:08X}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            reference.world,
            reference.cell,
            reference.position[0], reference.position[1], reference.position[2], reference.rotation[2],
            marker.flags,
            marker.kind,
            marker.name,
            reference.form_id,
            reference.base_form_id,
            linked_id,
            landing_world,
            landing_cell,
            values[0], values[1], values[2], values[3], values[4], values[5],
            landing_base,
            landing_base_eid,
        ));
    }
    let count = lines.len() - 1;
    lines[1..].sort();
    fs::write(out.join("mapmarkers.txt"), lines.join("\n") + "\n")
        .map_err(|error| error.to_string())?;
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::{transform, u32_at};

    #[test]
    fn xlkr_is_a_little_endian_form_id() {
        let bytes = [0x78, 0x56, 0x34, 0x12];
        assert_eq!(u32_at(&bytes, 0), Some(0x1234_5678));
        assert_eq!(u32_at(&bytes[..3], 0), None);
    }

    #[test]
    fn refr_data_reads_position_and_all_three_rotation_components() {
        let mut bytes = Vec::new();
        for value in [10.25f32, -20.5, 30.75, 0.1, 0.2, 1.5] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        assert_eq!(
            transform(&bytes),
            Some(([10.25, -20.5, 30.75], [0.1, 0.2, 1.5]))
        );
        assert_eq!(transform(&bytes[..20]), None);
    }
}
