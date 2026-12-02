//! Bake Fallout: New Vegas LSCR records into `ui/loadscreens.bin` (`LSC1`).
//!
//! LSC1 v1 layout (all integers little-endian; strings are UTF-8 bytes):
//!   Header: `LSC1`, version u32 (=1), row count u32.
//!   Row: LSCR FormID u32; ICON path (u16 byte length + bytes); DESC text
//!   (u16 byte length + bytes); location count u16; then each location as
//!   kind u8 (0=runtime cell name, 1=worldspace wildcard, 2=any) and name
//!   (u16 byte length + bytes); finally LSCR header flags u32, WMI1 LSCT
//!   FormID u32, and resolved LSCT.DATA.Type u32.
//!
//! An LSCR with no LNAM rows is encoded as one kind-2 `any` location, matching
//! nv-rs's `LOAD_SCREEN_GENERIC` emptiness test (`0x005A7110`). A direct CELL
//! LNAM becomes its runtime cell key when it is an interior; a direct WRLD
//! becomes `<EDID>_*`; an indirect WRLD/grid LNAM becomes the exact
//! `<EDID>_<gridX>_<gridY>` runtime cell key. Both direct and indirect matches
//! are retained when both fields are populated, as the original matcher can
//! use either path. The grid name preserves the 16-bit Y/X words instead of
//! broadening the match.
//!
//! Sources: TES5Edit fopdoc FalloutNV LSCR/LSCT; nv-rs
//! `tesloadscreen_load`, `tes_load_screen_can_display_for_form`, and
//! `loading_menu_build_candidate_list` (FalloutNV.exe 1.4.0.525 translation).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use esm::plugin::Plugin;
use esm::record::Record;
use esm::types::{sig, FormId, FourCC};

const SIG_LSCR: FourCC = FourCC::new(b"LSCR");
const SIG_LSCT: FourCC = FourCC::new(b"LSCT");
const SIG_LNAM: FourCC = FourCC::new(b"LNAM");
const SIG_ICON: FourCC = FourCC::new(b"ICON");
const SIG_DESC: FourCC = FourCC::new(b"DESC");
const SIG_WMI1: FourCC = FourCC::new(b"WMI1");
const SIG_XCLC: FourCC = FourCC::new(b"XCLC");

pub const LSC1_MAGIC: &[u8; 4] = b"LSC1";
pub const LSC1_VERSION: u32 = 1;
pub const LOCATION_CELL: u8 = 0;
pub const LOCATION_WORLDSPACE: u8 = 1;
pub const LOCATION_ANY: u8 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadScreenLocation {
    pub kind: u8,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadScreenRow {
    pub form_id: u32,
    pub texture_path: String,
    pub text: String,
    pub locations: Vec<LoadScreenLocation>,
    /// Original LSCR record-header flags; bit 0x400 is tested by the
    /// original loading-menu overlay candidate path.
    pub record_flags: u32,
    /// Raw WMI1 reference to an LSCT record (zero when absent).
    pub wmi1_form_id: u32,
    /// First u32 of the referenced LSCT.DATA subrecord (zero when WMI1 is
    /// absent); values are documented by fopdoc LSCT.
    pub screen_type: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadScreenTable {
    pub rows: Vec<LoadScreenRow>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadScreenBakeReport {
    pub screens: usize,
    pub with_locations: usize,
    pub without_locations: usize,
    pub icon_paths: Vec<String>,
}

fn read_u32_le(data: &[u8], offset: usize) -> Option<u32> {
    let bytes = data.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_wmi1_form_id(record: &Record) -> Result<u32, String> {
    match record.get(SIG_WMI1) {
        None => Ok(0),
        Some(sub) => read_u32_le(&sub.data, 0).ok_or_else(|| {
            format!(
                "LSCR {:08X} WMI1 has {} bytes; expected at least 4",
                record.header.form_id.0,
                sub.data.len()
            )
        }),
    }
}

/// Read the `Type` field at offset zero in an LSCT `DATA` struct.
fn lsct_screen_type(lsct: &Record, lscr_id: u32, lsct_form_id: u32) -> Result<u32, String> {
    if lsct.header.kind != SIG_LSCT {
        return Err(format!(
            "LSCR {lscr_id:08X} WMI1 {lsct_form_id:08X} resolves to {}, not LSCT",
            lsct.header.kind
        ));
    }
    let data = lsct.get(sig::DATA).ok_or_else(|| {
        format!("LSCT {lsct_form_id:08X} referenced by LSCR {lscr_id:08X} has no DATA")
    })?;
    read_u32_le(&data.data, 0).ok_or_else(|| {
        format!(
            "LSCT {lsct_form_id:08X} DATA has {} bytes; expected at least 4",
            data.data.len()
        )
    })
}

/// Resolve the LSCT reference used by `TESLoadScreen::GetType`.
fn resolve_screen_type(plugin: &Plugin, lscr_id: u32, wmi1_form_id: u32) -> Result<u32, String> {
    if wmi1_form_id == 0 {
        return Ok(0);
    }
    let entry = plugin.get(FormId(wmi1_form_id)).ok_or_else(|| {
        format!(
            "LSCR {lscr_id:08X} WMI1 references missing LSCT {wmi1_form_id:08X}"
        )
    })?;
    let lsct = plugin
        .record(entry)
        .map_err(|error| format!("failed to decode LSCT {wmi1_form_id:08X}: {error}"))?;
    lsct_screen_type(&lsct, lscr_id, wmi1_form_id)
}

fn worldspace_editor_id(plugin: &Plugin, lscr_id: u32, world_id: u32) -> Result<String, String> {
    let entry = plugin.get(FormId(world_id)).ok_or_else(|| {
        format!("LSCR {lscr_id:08X} LNAM references missing WRLD {world_id:08X}")
    })?;
    if entry.header.kind != sig::WRLD {
        return Err(format!(
            "LSCR {lscr_id:08X} LNAM world field {world_id:08X} resolves to {}, not WRLD",
            entry.header.kind
        ));
    }
    let record = plugin
        .record(entry)
        .map_err(|error| format!("failed to decode WRLD {world_id:08X}: {error}"))?;
    let editor_id = record.editor_id().unwrap_or_default();
    if editor_id.is_empty() {
        return Err(format!("WRLD {world_id:08X} has no usable EDID"));
    }
    Ok(editor_id)
}

fn resolve_lnam_locations(
    plugin: &Plugin,
    runtime_cell_names: &std::collections::BTreeMap<u32, String>,
    lscr_id: u32,
    direct_form_id: u32,
    indirect_world_id: u32,
    grid_y: i16,
    grid_x: i16,
) -> Result<Vec<LoadScreenLocation>, String> {
    let mut locations = Vec::new();
    if direct_form_id != 0 {
        let entry = plugin.get(FormId(direct_form_id)).ok_or_else(|| {
            format!("LSCR {lscr_id:08X} LNAM references missing direct form {direct_form_id:08X}")
        })?;
        if entry.header.kind == sig::CELL {
            let record = plugin.record(entry).map_err(|error| {
                format!("failed to decode CELL {direct_form_id:08X}: {error}")
            })?;
            // nv-rs compares a CELL's direct FormID only for interiors.
            // Exterior CELLs use the indirect WRLD/grid words below.
            if record.get(SIG_XCLC).is_none() {
                let name = runtime_cell_names.get(&direct_form_id).cloned().ok_or_else(|| {
                    format!(
                        "LSCR {lscr_id:08X} direct CELL {direct_form_id:08X} has no runtime cell name"
                    )
                })?;
                locations.push(LoadScreenLocation {
                    kind: LOCATION_CELL,
                    name,
                });
            }
        } else if entry.header.kind == sig::WRLD {
            let edid = worldspace_editor_id(plugin, lscr_id, direct_form_id)?;
            locations.push(LoadScreenLocation {
                kind: LOCATION_WORLDSPACE,
                name: format!("{edid}_*"),
            });
        } else {
            return Err(format!(
                "LSCR {lscr_id:08X} LNAM direct form {direct_form_id:08X} is {}, expected CELL or WRLD",
                entry.header.kind
            ));
        }
    }

    if indirect_world_id != 0 {
        let edid = worldspace_editor_id(plugin, lscr_id, indirect_world_id)?;
        locations.push(LoadScreenLocation {
            kind: LOCATION_CELL,
            name: format!("{edid}_{grid_x}_{grid_y}"),
        });
    }
    if locations.is_empty() {
        return Err(format!(
            "LSCR {lscr_id:08X} contains an LNAM with no location path that nv-rs can match"
        ));
    }
    Ok(locations)
}

/// Parse one hand-buildable LSCR record. The resolver is supplied separately
/// so record decoding and LSC1 round-trip tests need no game data.
fn parse_load_screen_record<F>(
    record: &Record,
    screen_type: u32,
    mut resolve_location: F,
) -> Result<LoadScreenRow, String>
where
    F: FnMut(u32, u32, i16, i16) -> Result<Vec<LoadScreenLocation>, String>,
{
    let form_id = record.header.form_id.0;
    let texture_path = record
        .get(SIG_ICON)
        .map(|sub| sub.zstring())
        .unwrap_or_default();
    let text = record
        .get(SIG_DESC)
        .map(|sub| sub.zstring())
        .unwrap_or_default();
    let wmi1_form_id = read_wmi1_form_id(record)?;

    let mut locations = Vec::new();
    for (index, sub) in record.get_all(SIG_LNAM).enumerate() {
        if sub.data.len() != 12 {
            return Err(format!(
                "LSCR {form_id:08X} LNAM #{index} has {} bytes; nv-rs reads exactly 12",
                sub.data.len()
            ));
        }
        let direct_form_id = read_u32_le(&sub.data, 0).unwrap_or(0);
        let indirect_world_id = read_u32_le(&sub.data, 4).unwrap_or(0);
        let grid_y = i16::from_le_bytes([sub.data[8], sub.data[9]]);
        let grid_x = i16::from_le_bytes([sub.data[10], sub.data[11]]);
        locations.extend(resolve_location(
            direct_form_id,
            indirect_world_id,
            grid_y,
            grid_x,
        )?);
    }
    if locations.is_empty() {
        locations.push(LoadScreenLocation {
            kind: LOCATION_ANY,
            name: String::new(),
        });
    }

    Ok(LoadScreenRow {
        form_id,
        texture_path,
        text,
        locations,
        record_flags: record.header.flags,
        wmi1_form_id,
        screen_type,
    })
}

pub fn bake_loadscreens(plugin: &Plugin) -> Result<(Vec<u8>, LoadScreenBakeReport), String> {
    let runtime_cell_names = crate::sfx::collect_runtime_cell_names(plugin);
    let mut rows = Vec::new();
    let mut icon_paths = BTreeSet::new();
    let mut report = LoadScreenBakeReport::default();

    for (record_index, entry) in plugin.records_of_type(SIG_LSCR).enumerate() {
        if entry.header.is_deleted() {
            continue;
        }
        let record = plugin.record(entry).map_err(|error| {
            format!("failed to decode LSCR record #{record_index}: {error}")
        })?;
        let form_id = record.header.form_id.0;
        let wmi1_form_id = read_wmi1_form_id(&record)?;
        let screen_type = resolve_screen_type(plugin, form_id, wmi1_form_id)?;
        let row = parse_load_screen_record(&record, screen_type, |direct, world, grid_y, grid_x| {
            resolve_lnam_locations(
                plugin,
                &runtime_cell_names,
                form_id,
                direct,
                world,
                grid_y,
                grid_x,
            )
        })?;
        if record.get_all(SIG_LNAM).next().is_some() {
            report.with_locations += 1;
        } else {
            report.without_locations += 1;
        }
        if !row.texture_path.is_empty() {
            icon_paths.insert(row.texture_path.clone());
        }
        rows.push(row);
    }

    report.screens = rows.len();
    report.icon_paths = icon_paths.into_iter().collect();
    let bytes = encode_lsc1(&LoadScreenTable { rows })?;
    Ok((bytes, report))
}

pub fn run(data: &Path, out: &Path) -> Result<(), String> {
    let plugin = Plugin::open(data.join("FalloutNV.esm")).map_err(|error| error.to_string())?;
    let (bytes, report) = bake_loadscreens(&plugin)?;
    let ui_dir = out.join("ui");
    fs::create_dir_all(&ui_dir)
        .map_err(|error| format!("failed to create {}: {error}", ui_dir.display()))?;
    let path = ui_dir.join("loadscreens.bin");
    fs::write(&path, &bytes)
        .map_err(|error| format!("failed to write {}: {error}", path.display()))?;

    println!(
        "{}: screens={} with_locations={} without_locations={} bytes={}",
        path.display(), report.screens, report.with_locations, report.without_locations, bytes.len()
    );
    println!("Distinct ICON paths: {}", report.icon_paths.len());
    for icon in &report.icon_paths {
        println!("  {icon}");
    }
    Ok(())
}

pub fn encode_lsc1(table: &LoadScreenTable) -> Result<Vec<u8>, String> {
    let row_count = u32::try_from(table.rows.len())
        .map_err(|_| "LSC1 row count exceeds u32::MAX".to_string())?;
    let mut out = Vec::new();
    out.extend_from_slice(LSC1_MAGIC);
    out.extend_from_slice(&LSC1_VERSION.to_le_bytes());
    out.extend_from_slice(&row_count.to_le_bytes());

    for (index, row) in table.rows.iter().enumerate() {
        if row.locations.is_empty() {
            return Err(format!("LSC1 row #{index} has no locations; encode any as kind 2"));
        }
        let location_count = u16::try_from(row.locations.len())
            .map_err(|_| format!("LSC1 row #{index} has more than 65535 locations"))?;
        out.extend_from_slice(&row.form_id.to_le_bytes());
        push_string_u16(&mut out, &row.texture_path, &format!("row #{index} ICON"))?;
        push_string_u16(&mut out, &row.text, &format!("row #{index} DESC"))?;
        out.extend_from_slice(&location_count.to_le_bytes());
        for (location_index, location) in row.locations.iter().enumerate() {
            if location.kind > LOCATION_ANY {
                return Err(format!(
                    "LSC1 row #{index} location #{location_index} has unknown kind {}",
                    location.kind
                ));
            }
            out.push(location.kind);
            push_string_u16(
                &mut out,
                &location.name,
                &format!("row #{index} location #{location_index}"),
            )?;
        }
        out.extend_from_slice(&row.record_flags.to_le_bytes());
        out.extend_from_slice(&row.wmi1_form_id.to_le_bytes());
        out.extend_from_slice(&row.screen_type.to_le_bytes());
    }
    Ok(out)
}

fn push_string_u16(out: &mut Vec<u8>, value: &str, field: &str) -> Result<(), String> {
    let len = u16::try_from(value.len())
        .map_err(|_| format!("LSC1 {field} string exceeds 65535 UTF-8 bytes"))?;
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(value.as_bytes());
    Ok(())
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize, field: &str) -> Result<&'a [u8], String> {
        let end = self
            .offset
            .checked_add(len)
            .ok_or_else(|| format!("LSC1 {field} range overflow"))?;
        let slice = self
            .bytes
            .get(self.offset..end)
            .ok_or_else(|| format!("LSC1 truncated while reading {field}"))?;
        self.offset = end;
        Ok(slice)
    }

    fn u8(&mut self, field: &str) -> Result<u8, String> {
        Ok(self.take(1, field)?[0])
    }

    fn u16(&mut self, field: &str) -> Result<u16, String> {
        let b = self.take(2, field)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self, field: &str) -> Result<u32, String> {
        let b = self.take(4, field)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn string_u16(&mut self, field: &str) -> Result<String, String> {
        let len = usize::from(self.u16(&format!("{field} length"))?);
        let bytes = self.take(len, field)?;
        std::str::from_utf8(bytes)
            .map(|value| value.to_owned())
            .map_err(|error| format!("LSC1 {field} is not UTF-8: {error}"))
    }
}

/// Strict decoder used by tests and by downstream validation tools.
pub fn decode_lsc1(bytes: &[u8]) -> Result<LoadScreenTable, String> {
    let mut reader = Reader { bytes, offset: 0 };
    if reader.take(4, "magic")? != &LSC1_MAGIC[..] {
        return Err("LSC1 bad magic".into());
    }
    let version = reader.u32("version")?;
    if version != LSC1_VERSION {
        return Err(format!("LSC1 unsupported version {version}"));
    }
    let count = usize::try_from(reader.u32("row count")?)
        .map_err(|_| "LSC1 row count does not fit usize".to_string())?;
    // The smallest encoded row is 25 bytes: fixed fields plus one empty
    // location row. Bound the count before iterating an untrusted file.
    if count > bytes.len().saturating_sub(reader.offset) / 25 {
        return Err(format!("LSC1 row count {count} cannot fit in file"));
    }

    let mut rows = Vec::new();
    for row_index in 0..count {
        let form_id = reader.u32(&format!("row #{row_index} FormID"))?;
        let texture_path = reader.string_u16(&format!("row #{row_index} ICON"))?;
        let text = reader.string_u16(&format!("row #{row_index} DESC"))?;
        let location_count = usize::from(reader.u16(&format!("row #{row_index} location count"))?);
        if location_count == 0 {
            return Err(format!("LSC1 row #{row_index} has zero locations"));
        }
        let mut locations = Vec::new();
        for location_index in 0..location_count {
            let kind = reader.u8(&format!("row #{row_index} location #{location_index} kind"))?;
            if kind > LOCATION_ANY {
                return Err(format!(
                    "LSC1 row #{row_index} location #{location_index} has unknown kind {kind}"
                ));
            }
            let name = reader.string_u16(&format!("row #{row_index} location #{location_index} name"))?;
            locations.push(LoadScreenLocation { kind, name });
        }
        let record_flags = reader.u32(&format!("row #{row_index} record flags"))?;
        let wmi1_form_id = reader.u32(&format!("row #{row_index} WMI1 FormID"))?;
        let screen_type = reader.u32(&format!("row #{row_index} LSCT type"))?;
        rows.push(LoadScreenRow {
            form_id,
            texture_path,
            text,
            locations,
            record_flags,
            wmi1_form_id,
            screen_type,
        });
    }
    if reader.offset != bytes.len() {
        return Err(format!(
            "LSC1 has {} trailing bytes",
            bytes.len() - reader.offset
        ));
    }
    Ok(LoadScreenTable { rows })
}

#[cfg(test)]
mod tests {
    use super::*;
    use esm::record::{RecordHeader, Subrecord};

    fn fourcc(bytes: &'static [u8; 4]) -> FourCC {
        FourCC::new(bytes)
    }

    fn sub(kind: &'static [u8; 4], data: Vec<u8>) -> Subrecord {
        Subrecord {
            kind: fourcc(kind),
            data,
        }
    }

    fn str_sub(kind: &'static [u8; 4], value: &str) -> Subrecord {
        let mut data = value.as_bytes().to_vec();
        data.push(0);
        sub(kind, data)
    }

    fn push_lnam(direct: u32, world: u32, grid_y: i16, grid_x: i16) -> Subrecord {
        let mut data = Vec::with_capacity(12);
        data.extend_from_slice(&direct.to_le_bytes());
        data.extend_from_slice(&world.to_le_bytes());
        data.extend_from_slice(&grid_y.to_le_bytes());
        data.extend_from_slice(&grid_x.to_le_bytes());
        sub(b"LNAM", data)
    }

    fn record(form_id: u32, flags: u32, subrecords: Vec<Subrecord>) -> Record {
        Record {
            header: RecordHeader {
                kind: fourcc(b"LSCR"),
                data_size: 0,
                flags,
                form_id: FormId(form_id),
                revision: 0,
                version: 44,
                unknown: 0,
            },
            subrecords,
        }
    }

    #[test]
    fn hand_built_lscr_decodes_direct_cell_direct_world_and_indirect_grid() {
        let rec = record(
            0x0100_0001,
            0x0000_0400,
            vec![
                str_sub(b"EDID", "LoadingTest"),
                str_sub(b"ICON", "Textures\\LoadScreens\\test.dds"),
                str_sub(b"DESC", "A test loading screen."),
                str_sub(b"MICO", "Textures\\LoadScreens\\small.dds"),
                push_lnam(0x0000_1111, 0, 0, 0),
                push_lnam(0x0000_2222, 0, 0, 0),
                push_lnam(0, 0x0000_3333, -2, 7),
                push_lnam(0x0000_2222, 0x0000_3333, 4, -6),
                {
                    let mut data = Vec::new();
                    data.extend_from_slice(&0x0000_4444u32.to_le_bytes());
                    sub(b"WMI1", data)
                },
            ],
        );
        let row = parse_load_screen_record(&rec, 3, |direct, world, grid_y, grid_x| {
            match (direct, world) {
                (0x1111, 0) => Ok(vec![LoadScreenLocation {
                    kind: LOCATION_CELL,
                    name: "DocMitchellHouse".into(),
                }]),
                (0x2222, 0) => Ok(vec![LoadScreenLocation {
                    kind: LOCATION_WORLDSPACE,
                    name: "WastelandNV_*".into(),
                }]),
                (0, 0x3333) => {
                    assert_eq!((grid_y, grid_x), (-2, 7));
                    Ok(vec![LoadScreenLocation {
                        kind: LOCATION_CELL,
                        name: "WastelandNV_7_-2".into(),
                    }])
                }
                (0x2222, 0x3333) => {
                    assert_eq!((grid_y, grid_x), (4, -6));
                    Ok(vec![
                        LoadScreenLocation {
                            kind: LOCATION_WORLDSPACE,
                            name: "WastelandNV_*".into(),
                        },
                        LoadScreenLocation {
                            kind: LOCATION_CELL,
                            name: "WastelandNV_-6_4".into(),
                        },
                    ])
                }
                other => Err(format!("unexpected LNAM tuple {other:?}")),
            }
        })
        .unwrap();

        assert_eq!(row.form_id, 0x0100_0001);
        assert_eq!(row.texture_path, "Textures\\LoadScreens\\test.dds");
        assert_eq!(row.text, "A test loading screen.");
        assert_eq!(row.record_flags, 0x400);
        assert_eq!(row.wmi1_form_id, 0x4444);
        assert_eq!(row.screen_type, 3);
        assert_eq!(row.locations.len(), 5);
        assert_eq!(row.locations[0].name, "DocMitchellHouse");
        assert_eq!(row.locations[1].name, "WastelandNV_*");
        assert_eq!(row.locations[2].name, "WastelandNV_7_-2");
        assert_eq!(row.locations[3].name, "WastelandNV_*");
        assert_eq!(row.locations[4].name, "WastelandNV_-6_4");
    }

    #[test]
    fn no_lnam_becomes_any_and_optional_strings_remain_empty() {
        let rec = record(0x0100_0002, 0, vec![str_sub(b"EDID", "GenericScreen")]);
        let row = parse_load_screen_record(&rec, 0, |_, _, _, _| {
            Err("resolver must not be called without LNAM".into())
        })
        .unwrap();
        assert_eq!(row.texture_path, "");
        assert_eq!(row.text, "");
        assert_eq!(row.locations, vec![LoadScreenLocation { kind: LOCATION_ANY, name: String::new() }]);
        assert_eq!(row.wmi1_form_id, 0);
        assert_eq!(row.screen_type, 0);
    }

    #[test]
    fn lsc1_round_trip_keeps_optional_strings_locations_and_nvrs_flags() {
        let table = LoadScreenTable {
            rows: vec![
                LoadScreenRow {
                    form_id: 0x0100_0001,
                    texture_path: "Textures\\LoadScreens\\one.dds".into(),
                    text: "A description".into(),
                    locations: vec![
                        LoadScreenLocation { kind: LOCATION_CELL, name: "DocMitchellHouse".into() },
                        LoadScreenLocation { kind: LOCATION_WORLDSPACE, name: "WastelandNV_*".into() },
                    ],
                    record_flags: 0x400,
                    wmi1_form_id: 0x0100_0009,
                    screen_type: 3,
                },
                LoadScreenRow {
                    form_id: 0x0100_0002,
                    texture_path: String::new(),
                    text: String::new(),
                    locations: vec![LoadScreenLocation { kind: LOCATION_ANY, name: String::new() }],
                    record_flags: 0,
                    wmi1_form_id: 0,
                    screen_type: 0,
                },
            ],
        };
        let bytes = encode_lsc1(&table).unwrap();
        assert_eq!(&bytes[..4], b"LSC1");
        assert_eq!(u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]), 1);
        assert_eq!(decode_lsc1(&bytes).unwrap(), table);
    }

    #[test]
    fn lsct_type_is_the_first_word_of_the_full_data_struct() {
        let mut data = 3u32.to_le_bytes().to_vec();
        data.extend_from_slice(&[0x5a; 84]);
        let lsct = Record {
            header: RecordHeader {
                kind: fourcc(b"LSCT"),
                data_size: 0,
                flags: 0,
                form_id: FormId(0x0000_4444),
                revision: 0,
                version: 44,
                unknown: 0,
            },
            subrecords: vec![
                str_sub(b"EDID", "StandardLoadingTip"),
                sub(b"DATA", data),
            ],
        };
        assert_eq!(lsct_screen_type(&lsct, 0x0100_0001, 0x4444).unwrap(), 3);
    }

    #[test]
    fn decoder_rejects_trailing_bytes_and_bad_location_kinds() {
        let table = LoadScreenTable {
            rows: vec![LoadScreenRow {
                form_id: 1,
                texture_path: String::new(),
                text: String::new(),
                locations: vec![LoadScreenLocation { kind: LOCATION_ANY, name: String::new() }],
                record_flags: 0,
                wmi1_form_id: 0,
                screen_type: 0,
            }],
        };
        let mut bytes = encode_lsc1(&table).unwrap();
        bytes.push(0);
        assert!(decode_lsc1(&bytes).unwrap_err().contains("trailing"));
        let mut bytes = encode_lsc1(&table).unwrap();
        // Header (12), row FormID (4), empty ICON (2), empty DESC (2),
        // location count (2): the next byte is the location kind.
        bytes[22] = 9;
        assert!(decode_lsc1(&bytes).unwrap_err().contains("unknown kind"));
    }
}
