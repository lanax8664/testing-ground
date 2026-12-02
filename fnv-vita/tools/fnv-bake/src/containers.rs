use esm::plugin::Plugin;
use esm::types::{FormId, FourCC};
use game::containers::{
    ContainerItem, ContainerRecord, ContainerTable, CONTAINER_ITEM_UNRESOLVED,
};

use crate::cell::load_cell;
use crate::items;

const SIG_CNTO: FourCC = FourCC::new(b"CNTO");
const SIG_XLOC: FourCC = FourCC::new(b"XLOC");
const SIG_LVLD: FourCC = FourCC::new(b"LVLD");
const SIG_LVLF: FourCC = FourCC::new(b"LVLF");
const SIG_LVLG: FourCC = FourCC::new(b"LVLG");
const SIG_LVLO: FourCC = FourCC::new(b"LVLO");
const SIG_COED: FourCC = FourCC::new(b"COED");

#[derive(Debug, Default, Clone, Copy)]
pub struct ContainerBakeCounts {
    pub containers: usize,
    pub content_rows: usize,
    pub resolved_rows: usize,
    pub unresolved_rows: usize,
}

pub fn bake_cell_containers(plugin: &Plugin, cell_editor_id: &str) -> Result<(Vec<u8>, ContainerBakeCounts), String> {
    let cell = load_cell(plugin, cell_editor_id)?;
    let mut table = ContainerTable::default();
    let mut counts = ContainerBakeCounts::default();
    for reference in &cell.refs {
        if reference.base_kind != "CONT" { continue; }
        let mut name = reference.base_eid.clone();
        let mut respawns = false;
        let mut contents = Vec::new();
        if let Some(base_entry) = plugin.get(reference.base_fid) {
            if let Ok(base_record) = plugin.record(base_entry) {
                if let Some(full_name) = base_record.full_name().filter(|value| !value.is_empty()) {
                    name = full_name;
                }
                respawns = base_record.get(esm::types::sig::DATA)
                    .and_then(|sub| sub.data.first())
                    .is_some_and(|flags| flags & 0x02 != 0);
                for subrecord in base_record.get_all(SIG_CNTO) {
                    if subrecord.data.len() < 8 { continue; }
                    let item_id = read_u32(&subrecord.data, 0);
                    let count = read_i32(&subrecord.data, 4);
                    if item_id == 0 || count <= 0 { continue; }
                    contents.push(resolve_item(plugin, item_id, count));
                }
            }
        }
        let lock_level = plugin.get(reference.form_id)
            .and_then(|entry| plugin.record(entry).ok())
            .and_then(|record| record.get(SIG_XLOC).and_then(|subrecord| subrecord.data.first().copied()))
            .unwrap_or(0);
        counts.containers += 1;
        for item in &contents {
            counts.content_rows += 1;
            if item.flags & CONTAINER_ITEM_UNRESOLVED != 0 {
                counts.unresolved_rows += 1;
            } else {
                counts.resolved_rows += 1;
            }
        }
        table.containers.push(ContainerRecord {
            ref_form_id: reference.form_id.0,
            base_form_id: reference.base_fid.0,
            pos: reference.pos,
            lock_level,
            respawns,
            name,
            items: contents,
            disabled: false,
        });
    }
    Ok((table.encode()?, counts))
}

fn resolve_item(plugin: &Plugin, item_id: u32, count: i32) -> ContainerItem {
    let Some(entry) = plugin.get(FormId(item_id)) else {
        return unresolved_item(item_id, count, format!("Form {:08X}", item_id));
    };
    if format!("{}", entry.header.kind) == "LVLI" {
        return resolve_simple_lvli(plugin, item_id, count);
    }
    resolve_direct_item(plugin, item_id, count)
}

/// Resolve only a bake-time deterministic one-entry list: no chance-none roll,
/// no LVLI flags/global/COED conditions, and its sole entry is eligible at
/// level 1. All other LVLIs stay visible as unresolved rows; player-level and
/// random-roll semantics are not guessed by the baker.
fn resolve_simple_lvli(plugin: &Plugin, list_id: u32, outer_count: i32) -> ContainerItem {
    let Some(entry) = plugin.get(FormId(list_id)) else {
        return unresolved_item(list_id, outer_count, format!("LVLI {:08X}", list_id));
    };
    let Ok(record) = plugin.record(entry) else {
        return unresolved_item(list_id, outer_count, format!("LVLI {:08X}", list_id));
    };
    let unresolved_name = record.editor_id().filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("LVLI {:08X}", list_id));
    let Some(chance_none) = record.get(SIG_LVLD).and_then(|sub| sub.data.first()).copied() else {
        return unresolved_item(list_id, outer_count, unresolved_name);
    };
    let Some(flags) = record.get(SIG_LVLF).and_then(|sub| sub.data.first()).copied() else {
        return unresolved_item(list_id, outer_count, unresolved_name);
    };
    let rows: Vec<_> = record.get_all(SIG_LVLO).into_iter().collect();
    let conditional_rows: Vec<_> = record.get_all(SIG_COED).into_iter().collect();
    if chance_none != 0 || flags != 0 || record.get(SIG_LVLG).is_some()
        || rows.len() != 1 || !conditional_rows.is_empty() || rows[0].data.len() != 12
    {
        return unresolved_item(list_id, outer_count, unresolved_name);
    }
    let level = i16::from_le_bytes([rows[0].data[0], rows[0].data[1]]);
    let target_id = read_u32(&rows[0].data, 4);
    let entry_count = i16::from_le_bytes([rows[0].data[8], rows[0].data[9]]);
    if level > 1 || target_id == 0 || entry_count <= 0 {
        return unresolved_item(list_id, outer_count, unresolved_name);
    }
    let Some(target_entry) = plugin.get(FormId(target_id)) else {
        return unresolved_item(list_id, outer_count, unresolved_name);
    };
    if format!("{}", target_entry.header.kind) == "LVLI" {
        return unresolved_item(list_id, outer_count, unresolved_name);
    }
    let resolved = resolve_direct_item(
        plugin,
        target_id,
        outer_count.saturating_mul(i32::from(entry_count)),
    );
    if resolved.flags & CONTAINER_ITEM_UNRESOLVED != 0 {
        unresolved_item(list_id, outer_count, unresolved_name)
    } else {
        resolved
    }
}

fn resolve_direct_item(plugin: &Plugin, item_id: u32, count: i32) -> ContainerItem {
    let Some(entry) = plugin.get(FormId(item_id)) else {
        return unresolved_item(item_id, count, format!("Form {:08X}", item_id));
    };
    let kind = format!("{}", entry.header.kind);
    let Ok(record) = plugin.record(entry) else {
        return unresolved_item(item_id, count, format!("Form {:08X}", item_id));
    };
    let Some(kind_code) = items::master_item_kind_code(&kind) else {
        let name = record.editor_id().unwrap_or_else(|| format!("Form {:08X}", item_id));
        return unresolved_item(item_id, count, name);
    };
    let editor_id = record.editor_id().unwrap_or_default();
    let name = record.full_name().filter(|value| !value.is_empty())
        .unwrap_or_else(|| if editor_id.is_empty() { format!("Form {:08X}", item_id) } else { editor_id });
    let data = record.get(esm::types::sig::DATA).map(|sub| sub.data.as_slice());
    let dat2 = record.get(FourCC::new(b"DAT2")).map(|sub| sub.data.as_slice());
    let enit = record.get(FourCC::new(b"ENIT")).map(|sub| sub.data.as_slice());
    let bmdt = record.get(FourCC::new(b"BMDT")).map(|sub| sub.data.as_slice());
    let dnam = record.get(FourCC::new(b"DNAM")).map(|sub| sub.data.as_slice());
    let (unit_value, unit_weight, _) = items::parse_master_item_fields(
        &kind, data, dat2, enit, bmdt, dnam, entry.header.flags,
    );
    ContainerItem {
        item_id, count, unit_weight, unit_value, kind_code, flags: 0, name,
    }
}

fn unresolved_item(item_id: u32, count: i32, name: String) -> ContainerItem {
    ContainerItem {
        item_id, count, unit_weight: 0.0, unit_value: 0, kind_code: 0,
        flags: CONTAINER_ITEM_UNRESOLVED, name,
    }
}

fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]])
}
fn read_i32(bytes: &[u8], offset: usize) -> i32 { read_u32(bytes, offset) as i32 }
