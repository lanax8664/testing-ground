//! <EDID>.doors — runtime load-door links for one CELL (round 11, GPT-6 base + Claude: DOOR base check, skip notes).
//! One line per door: `pos_x pos_y pos_z radius dest_cell dest_x dest_y dest_z dest_yaw_rad\tdest_display_name`; `#` lines are comments.
//! Player lands at the XTEL marker position itself (not the destination door), yaw = XTEL rot Z (round 11 S-2, 3/3 agree).
use esm::{FormId, FourCC};

pub const DOOR_RADIUS: f32 = 80.0;

fn u32_at(b: &[u8], n: usize) -> u32 { u32::from_le_bytes([b[n], b[n + 1], b[n + 2], b[n + 3]]) }
fn f32_at(b: &[u8], n: usize) -> f32 { f32::from_bits(u32_at(b, n)) }

/// Emit runtime door links for one CELL. Unresolvable doors become `# skip` comment lines (visible in review).
pub fn doors_text(plugin: &esm::Plugin, cell_id: FormId) -> String {
    doors_text_where(plugin, &|e, _pos| e.cell == Some(cell_id))
}
/// Same, for every door REFR the filter keeps (exterior: all refs of the worldspace inside the baked block).
pub fn doors_text_where(plugin: &esm::Plugin, keep: &dyn Fn(&esm::RecordEntry, [f32; 3]) -> bool) -> String {
    let mut out = String::from("# pos_x pos_y pos_z radius dest_cell dest_x dest_y dest_z dest_yaw_rad ref_form_id\tdest_display_name\n");
    for entry in plugin.records() {
        if entry.header.kind != esm::sig::REFR || entry.header.flags & 0x20 != 0 {
            continue;
        }
        let Ok(record) = plugin.record(entry) else { continue };
        let Some(xtel) = record.get(FourCC::new(b"XTEL")) else { continue };
        match record.get(FourCC::new(b"DATA")) {  // filter first: no skip lines for doors outside the selection
            Some(d) if d.data.len() >= 12 && keep(entry, [f32_at(&d.data, 0), f32_at(&d.data, 4), f32_at(&d.data, 8)]) => {}
            _ => continue,
        }
        let fid = entry.header.form_id.0;
        let skip = |out: &mut String, why: &str| out.push_str(&format!("# skip {fid:08X}: {why}\n"));
        // fopdoc: XTEL lives on placed refs; only treat it as a load door when the base record is a DOOR
        let is_door = record.get(FourCC::new(b"NAME")).filter(|n| n.data.len() >= 4)
            .and_then(|n| plugin.get(FormId(u32_at(&n.data, 0))))
            .map_or(false, |b| b.header.kind == FourCC::new(b"DOOR"));
        if !is_door { skip(&mut out, "XTEL on a non-DOOR base"); continue; }
        let Some(data) = record.get(FourCC::new(b"DATA")) else { skip(&mut out, "no DATA"); continue };
        if xtel.data.len() < 28 || data.data.len() < 12 { skip(&mut out, "short XTEL/DATA"); continue; }

        let dest_ref = FormId(u32_at(&xtel.data, 0));
        let dest_pos = [f32_at(&xtel.data, 4), f32_at(&xtel.data, 8), f32_at(&xtel.data, 12)];
        let dest_yaw = f32_at(&xtel.data, 24); // XTEL rot Z = yaw
        let src_pos = [f32_at(&data.data, 0), f32_at(&data.data, 4), f32_at(&data.data, 8)];
        if src_pos.iter().chain(dest_pos.iter()).any(|v| !v.is_finite()) || !dest_yaw.is_finite() {
            skip(&mut out, "non-finite position"); continue;
        }
        // Destination REFR → CELL. Keep the EditorID as the runtime pack key,
        // but carry the CELL FULL name separately for the activation prompt.
        let dest_ref_entry = plugin.get(dest_ref);
        let dest_cell_entry = dest_ref_entry
            .and_then(|door_ref| door_ref.cell)
            .and_then(|cell_id| plugin.get(cell_id));
        let dest_cell_record = dest_cell_entry.and_then(|entry| plugin.record(entry).ok());
        let dest_cell = dest_cell_record.as_ref()
            .and_then(|record| record.editor_id())
            .filter(|name| !name.trim().is_empty());
        let dest_cell_full = dest_cell_record.as_ref()
            .and_then(|record| record.full_name())
            .filter(|name| !name.trim().is_empty());
        let dest_world_entry = dest_ref_entry
            .and_then(|door_ref| door_ref.world)
            .and_then(|world_id| plugin.get(world_id));
        let dest_world_record = dest_world_entry.and_then(|entry| plugin.record(entry).ok());
        let dest_world_full = dest_world_record.as_ref()
            .and_then(|record| record.full_name())
            .filter(|name| !name.trim().is_empty());
        let dest_world_eid = dest_world_entry
            .and_then(|entry| plugin.editor_id_of(entry).ok().flatten());
        // [M-18] unnamed exterior cell → per-grid-cell exterior pack "<World>_<gx>_<gy>" (bake-ext with FNV_EXT_CELL)
        let dest_cell = dest_cell.or_else(|| {
            let wname = dest_world_eid.as_deref()?;
            Some(exterior_pack_name(wname, dest_pos[0], dest_pos[1]))
        });
        let Some(dest_cell) = dest_cell else {
            skip(&mut out, &format!("dest {:08X} has no named cell (exterior?) — dest {:.0} {:.0} {:.0}", dest_ref.0, dest_pos[0], dest_pos[1], dest_pos[2]));
            continue;
        };
        // Interior CELL FULL wins; unnamed exterior cells use their parent WRLD FULL.
        // If neither record has a FULL string, retain the pack key as a safe fallback.
        let display_name = dest_cell_full.or(dest_world_full).unwrap_or_else(|| dest_cell.clone())
            .replace('\t', " ").replace('\r', " ").replace('\n', " ");
        out.push_str(&format!(
            "{:.3} {:.3} {:.3} {DOOR_RADIUS} {dest_cell} {:.3} {:.3} {:.3} {:.6} {fid:08X}\t{display_name}\n",
            src_pos[0], src_pos[1], src_pos[2], dest_pos[0], dest_pos[1], dest_pos[2], dest_yaw
        ));
    }
    out
}

/// Exterior pack name for the 4096-unit grid cell holding (x, y), e.g. "WastelandNV_-18_0" (round 12 S-1: floor division).
pub fn exterior_pack_name(world: &str, x: f32, y: f32) -> String {
    format!("{world}_{}_{}", (x / 4096.0).floor() as i32, (y / 4096.0).floor() as i32)
}

#[cfg(test)]
mod tests {
    #[test]
    fn exterior_names_floor_negative() {
        assert_eq!(super::exterior_pack_name("WastelandNV", -73163.0, 1312.0), "WastelandNV_-18_0");
        assert_eq!(super::exterior_pack_name("WastelandNV", -67452.0, 4900.0), "WastelandNV_-17_1");
        assert_eq!(super::exterior_pack_name("W", 0.0, -0.5), "W_0_-1");
    }
}
