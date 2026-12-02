//! Bake container base contents and their leveled-list source tables.
//! CNT1 v2 stores item metadata at bake time and leaves only the original
//! level/chance/flag selection to the Vita runtime.

use esm::plugin::Plugin;
use esm::types::{sig, FormId, FourCC};
use game::containers::{
    ContainerItem, ContainerLeveledEntry, ContainerLeveledList, ContainerRecord,
    ContainerTable, CONTAINER_ITEM_UNRESOLVED,
};

use crate::items;

const SIG_CNTO: FourCC = FourCC::new(b"CNTO");
const SIG_XLOC: FourCC = FourCC::new(b"XLOC");
const SIG_LVLD: FourCC = FourCC::new(b"LVLD");
const SIG_LVLF: FourCC = FourCC::new(b"LVLF");
const SIG_LVLG: FourCC = FourCC::new(b"LVLG");
const SIG_LVLO: FourCC = FourCC::new(b"LVLO");
const MAX_LEVELED_DEPTH: usize = 128;

#[derive(Debug, Default, Clone, Copy)]
pub struct ContainerBakeCounts {
    pub containers: usize,
    pub content_rows: usize,
    pub resolved_rows: usize,
    pub unresolved_rows: usize,
    pub leveled_lists: usize,
    pub leveled_entries: usize,
}

/// `cell_editor_id` is the runtime cell key used by streamed-cell packs. In
/// exteriors it is `<WRLD EDID>_<XCLC x>_<XCLC y>`, not the CELL EDID.
pub fn bake_cell_containers(
    plugin: &Plugin,
    cell_editor_id: &str,
) -> Result<(Vec<u8>, ContainerBakeCounts), String> {
    let cell_names = crate::sfx::collect_runtime_cell_names(plugin);
    let cell_form_id = cell_names
        .iter()
        .find_map(|(form_id, name)| (name == cell_editor_id).then_some(FormId(*form_id)))
        .ok_or_else(|| format!("runtime CELL {cell_editor_id} not found"))?;

    let mut table = ContainerTable::default();
    let mut counts = ContainerBakeCounts::default();
    for reference in plugin.records() {
        if reference.cell != Some(cell_form_id)
            || reference.header.kind != FourCC::new(b"REFR")
            || reference.header.flags & (esm::flags::DELETED | esm::flags::INITIALLY_DISABLED) != 0
        {
            continue;
        }
        let reference_record = match plugin.record(reference) {
            Ok(record) => record,
            Err(_) => continue,
        };
        let Some(base_id) = reference_record
            .get(sig::NAME)
            .and_then(|sub| (sub.data.len() >= 4).then(|| read_u32(&sub.data, 0)))
        else {
            continue;
        };
        if base_id == 0 {
            continue;
        }
        let Some(base_entry) = plugin.get(FormId(base_id)) else { continue };
        if base_entry.header.kind != FourCC::new(b"CONT") {
            continue;
        }
        let base_record = plugin
            .record(base_entry)
            .map_err(|error| format!("CONT {base_id:08X}: {error}"))?;
        let name = base_record
            .full_name()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| {
                base_record
                    .editor_id()
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| format!("CONT {base_id:08X}"))
            });
        let respawns = base_record
            .get(sig::DATA)
            .and_then(|sub| sub.data.first())
            .is_some_and(|flags| flags & 0x02 != 0);
        let lock_level = reference_record
            .get(SIG_XLOC)
            .and_then(|sub| sub.data.first().copied())
            .unwrap_or(0);
        let mut contents = Vec::new();
        for subrecord in base_record.get_all(SIG_CNTO) {
            if subrecord.data.len() < 8 {
                continue;
            }
            let item_id = read_u32(&subrecord.data, 0);
            let item_count = read_i32(&subrecord.data, 4);
            if item_id == 0 || item_count <= 0 {
                continue;
            }
            contents.push(resolve_item(plugin, item_id, item_count, &mut table, 0)?);
        }
        let position = reference_record
            .get(sig::DATA)
            .filter(|sub| sub.data.len() >= 12)
            .map(|sub| [read_f32(&sub.data, 0), read_f32(&sub.data, 4), read_f32(&sub.data, 8)])
            .filter(|pos| pos.iter().all(|value| value.is_finite()))
            .unwrap_or([0.0; 3]);

        counts.containers += 1;
        for item in &contents {
            counts.content_rows += 1;
            let is_baked_list = table.leveled_lists.iter().any(|list| list.form_id == item.item_id);
            if item.flags & CONTAINER_ITEM_UNRESOLVED != 0 && !is_baked_list {
                counts.unresolved_rows += 1;
            } else {
                counts.resolved_rows += 1;
            }
        }
        table.containers.push(ContainerRecord {
            ref_form_id: reference.header.form_id.0,
            base_form_id: base_id,
            pos: position,
            lock_level,
            respawns,
            name,
            items: contents,
            disabled: false,
        });
    }
    counts.leveled_lists = table.leveled_lists.len();
    counts.leveled_entries = table.leveled_lists.iter().map(|list| list.entries.len()).sum();
    Ok((table.encode()?, counts))
}

fn resolve_item(
    plugin: &Plugin,
    item_id: u32,
    count: i32,
    table: &mut ContainerTable,
    depth: usize,
) -> Result<ContainerItem, String> {
    let Some(entry) = plugin.get(FormId(item_id)) else {
        return Ok(unresolved_item(item_id, count, format!("Form {item_id:08X}")));
    };
    if entry.header.kind == FourCC::new(b"LVLI") {
        ensure_lvli(plugin, item_id, table, depth)?;
        let name = plugin
            .record(entry)
            .ok()
            .and_then(|record| record.editor_id())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| format!("LVLI {item_id:08X}"));
        return Ok(unresolved_item(item_id, count, name));
    }
    Ok(resolve_direct_item(plugin, item_id, count))
}

/// Reserve the list index before walking entries, so cycles and shared nested
/// lists become references rather than duplicate or unbounded recursion.
fn ensure_lvli(
    plugin: &Plugin,
    list_id: u32,
    table: &mut ContainerTable,
    depth: usize,
) -> Result<u16, String> {
    if let Some(index) = table.leveled_lists.iter().position(|list| list.form_id == list_id) {
        return u16::try_from(index).map_err(|_| "too many LVLI records".to_owned());
    }
    if depth > MAX_LEVELED_DEPTH {
        return Err(format!("LVLI nesting exceeds {MAX_LEVELED_DEPTH} at {list_id:08X}"));
    }
    if table.leveled_lists.len() >= u16::MAX as usize {
        return Err("too many LVLI records for u16 nested indices".to_owned());
    }
    let index = u16::try_from(table.leveled_lists.len())
        .map_err(|_| "too many LVLI records for u16 nested indices".to_owned())?;
    let entry = plugin
        .get(FormId(list_id))
        .ok_or_else(|| format!("LVLI {list_id:08X} disappeared during bake"))?;
    let record = plugin
        .record(entry)
        .map_err(|error| format!("LVLI {list_id:08X}: {error}"))?;
    let chance_none = record.get(SIG_LVLD).and_then(|sub| sub.data.first()).copied().unwrap_or(0);
    let flags = record.get(SIG_LVLF).and_then(|sub| sub.data.first()).copied().unwrap_or(0);
    let global_form_id = record
        .get(SIG_LVLG)
        .filter(|sub| sub.data.len() >= 4)
        .map(|sub| read_u32(&sub.data, 0))
        .unwrap_or(0);
    table.leveled_lists.push(ContainerLeveledList {
        form_id: list_id,
        chance_none,
        flags,
        global_form_id,
        entries: Vec::new(),
    });

    let mut entries = Vec::new();
    // COED item-extra data is not represented by the agreed compact container
    // item model; LVLO selection/count fields and leaf form metadata are baked.
    for subrecord in record.get_all(SIG_LVLO) {
        if subrecord.data.len() < 12 {
            continue;
        }
        let level = read_u16(&subrecord.data, 0);
        let target_id = read_u32(&subrecord.data, 4);
        let count = read_u16(&subrecord.data, 8);
        if target_id == 0 || count == 0 {
            continue;
        }
        let target_entry = plugin.get(FormId(target_id));
        let (item, nested_list) = if target_entry
            .is_some_and(|target| target.header.kind == FourCC::new(b"LVLI"))
        {
            let nested = ensure_lvli(plugin, target_id, table, depth + 1)?;
            let nested_name = target_entry
                .and_then(|target| plugin.record(target).ok())
                .and_then(|target| target.editor_id())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| format!("LVLI {target_id:08X}"));
            (
                unresolved_item(target_id, i32::from(count), nested_name),
                Some(nested),
            )
        } else {
            (resolve_direct_item(plugin, target_id, i32::from(count)), None)
        };
        entries.push(ContainerLeveledEntry { level, count, item, nested_list });
    }
    // The engine inserts LEVELED_OBJECT rows in ascending level order.
    entries.sort_by_key(|row| row.level);
    table.leveled_lists[usize::from(index)].entries = entries;
    Ok(index)
}

fn resolve_direct_item(plugin: &Plugin, item_id: u32, count: i32) -> ContainerItem {
    let Some(entry) = plugin.get(FormId(item_id)) else {
        return unresolved_item(item_id, count, format!("Form {item_id:08X}"));
    };
    let kind = format!("{}", entry.header.kind);
    let Ok(record) = plugin.record(entry) else {
        return unresolved_item(item_id, count, format!("Form {item_id:08X}"));
    };
    let Some(kind_code) = items::master_item_kind_code(&kind) else {
        let name = record.editor_id().unwrap_or_else(|| format!("Form {item_id:08X}"));
        return unresolved_item(item_id, count, name);
    };
    let editor_id = record.editor_id().unwrap_or_default();
    let name = record
        .full_name()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
            if editor_id.is_empty() {
                format!("Form {item_id:08X}")
            } else {
                editor_id
            }
        });
    let data = record.get(sig::DATA).map(|sub| sub.data.as_slice());
    let dat2 = record.get(FourCC::new(b"DAT2")).map(|sub| sub.data.as_slice());
    let enit = record.get(FourCC::new(b"ENIT")).map(|sub| sub.data.as_slice());
    let bmdt = record.get(FourCC::new(b"BMDT")).map(|sub| sub.data.as_slice());
    let dnam = record.get(FourCC::new(b"DNAM")).map(|sub| sub.data.as_slice());
    let (unit_value, unit_weight, _) = items::parse_master_item_fields(
        &kind,
        data,
        dat2,
        enit,
        bmdt,
        dnam,
        entry.header.flags,
    );
    ContainerItem { item_id, count, unit_weight, unit_value, kind_code, flags: 0, name }
}

fn unresolved_item(item_id: u32, count: i32, name: String) -> ContainerItem {
    ContainerItem {
        item_id,
        count,
        unit_weight: 0.0,
        unit_value: 0,
        kind_code: 0,
        flags: CONTAINER_ITEM_UNRESOLVED,
        name,
    }
}

fn read_u16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}
fn read_u32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}
fn read_i32(bytes: &[u8], offset: usize) -> i32 { read_u32(bytes, offset) as i32 }
fn read_f32(bytes: &[u8], offset: usize) -> f32 { f32::from_bits(read_u32(bytes, offset)) }

