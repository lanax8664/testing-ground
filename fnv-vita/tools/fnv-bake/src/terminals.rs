//! TRM1 baker for Fallout New Vegas TERM records.
//!
//! The outer record sequence and menu-item fields follow fopdoc's TERM page.
//! Each item runs from its ITXT through the subrecord immediately before the
//! next ITXT (or the end of the record). CTDA payloads are copied verbatim;
//! embedded scripts retain SCHR, SCDA and ordered SCRO/SCRV references while
//! SCTX is omitted because it is editor source text.
//!
//! Sources: TES5Edit/fopdoc FalloutNV TERM, Script and CTDA definitions.

#[allow(unused_imports)]
use esm::{FourCC, FormId, Plugin, Record, RecordHeader, Subrecord};
use std::fs;
use std::path::Path;

const HEADER_SIZE: usize = 28;
const TERMINAL_ROW_SIZE: usize = 28;
const ITEM_ROW_SIZE: usize = 36;
const CTDA_SIZE: usize = 28;
const NONE_STRING: u32 = u32::MAX;

#[derive(Debug)]
struct TerminalRow {
    form_id: u32,
    header_str: u32,
    difficulty: u8,
    flags: u8,
    server_type: u8,
    pad: u8,
    password_note: u32,
    sound: u32,
    first_item: u32,
    item_count: u16,
}

#[derive(Debug)]
struct ItemRow {
    text_str: u32,
    result_str: u32,
    flags: u8,
    display_note: u32,
    submenu: u32,
    script_offset: u32,
    script_len: u32,
    first_cond: u32,
    cond_count: u16,
}

fn is_kind(value: FourCC, expected: &[u8; 4]) -> bool {
    value == FourCC::new(expected)
}

fn find_sub<'a>(subs: &'a [Subrecord], kind: &[u8; 4]) -> Option<&'a Subrecord> {
    subs.iter().find(|sub| is_kind(sub.kind, kind))
}

fn cstring_bytes(bytes: &[u8]) -> &[u8] {
    &bytes[..bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len())]
}

fn push_string(strings: &mut Vec<u8>, sub: Option<&Subrecord>) -> Result<u32, String> {
    let Some(sub) = sub else { return Ok(NONE_STRING) };
    let offset = u32::try_from(strings.len())
        .map_err(|_| "terminals.trm1 string table exceeds u32::MAX bytes".to_owned())?;
    // c-308: the TRM1 reader (game::terminals) takes UTF-8; the ESM text is Windows-1252.
    strings.extend_from_slice(cp1252_to_utf8(cstring_bytes(&sub.data)).as_bytes());
    strings.push(0);
    Ok(offset)
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

fn optional_form_id(subs: &[Subrecord], kind: &[u8; 4], context: &str) -> Result<u32, String> {
    match find_sub(subs, kind) {
        None => Ok(0),
        Some(sub) => read_u32(&sub.data, 0).ok_or_else(|| {
            format!("{context}: {} is shorter than a FormID", String::from_utf8_lossy(kind))
        }),
    }
}

fn append_u32(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn to_u32(value: usize, what: &str) -> Result<u32, String> {
    u32::try_from(value).map_err(|_| format!("{what} exceeds u32::MAX"))
}

/// Append one embedded result script and return its (offset, length).
/// Zero-size SCHR-only groups are empty scripts, matching the existing
/// questrun embedded-script reader. Local variable declarations (SLSD/SCVR)
/// are not part of TRM1; SCRV operands are retained in the reference table.
fn append_script(
    blob: &mut Vec<u8>,
    subs: &[Subrecord],
    form_id: u32,
    item_index: usize,
) -> Result<(u32, u32), String> {
    let context = format!("TERM {form_id:08X} item {item_index}");
    let schr = find_sub(subs, b"SCHR");
    let scda = find_sub(subs, b"SCDA");

    let Some(scda) = scda else {
        if let Some(schr) = schr {
            let compiled_size = read_u32(&schr.data, 8).ok_or_else(|| {
                format!("{context}: SCHR is shorter than its compiled-size field")
            })?;
            if compiled_size != 0 {
                return Err(format!("{context}: SCHR declares {compiled_size} compiled bytes but has no SCDA"));
            }
        }
        return Ok((0, 0));
    };

    let mut references = Vec::new();
    for sub in subs {
        if is_kind(sub.kind, b"SCRO") {
            let form = read_u32(&sub.data, 0)
                .ok_or_else(|| format!("{context}: truncated SCRO reference"))?;
            references.push(form);
        } else if is_kind(sub.kind, b"SCRV") {
            let index = read_u32(&sub.data, 0)
                .or_else(|| read_u16(&sub.data, 0).map(u32::from))
                .ok_or_else(|| format!("{context}: truncated SCRV local reference"))?;
            references.push(0x8000_0000 | index);
        }
    }

    let offset = to_u32(blob.len(), "terminals.trm1 script offset")?;
    let start = blob.len();
    let header = schr.map_or(&[][..], |sub| sub.data.as_slice());
    append_u32(blob, to_u32(header.len(), "TERM SCHR length")?);
    blob.extend_from_slice(header);
    append_u32(blob, to_u32(scda.data.len(), "TERM SCDA length")?);
    blob.extend_from_slice(&scda.data);
    append_u32(blob, to_u32(references.len(), "TERM script reference count")?);
    for reference in references {
        append_u32(blob, reference);
    }
    let length = to_u32(blob.len() - start, "TERM script length")?;
    Ok((offset, length))
}

/// Encode all TERM records into the fixed TRM1 layout.
///
/// Strings are copied as raw Windows-1252 bytes (up to their first NUL),
/// followed by one NUL terminator. Missing string fields use u32::MAX;
/// missing FormID fields use zero.
fn encode_terminals(records: &[Record]) -> Result<(Vec<u8>, usize, usize), String> {
    let mut sorted: Vec<&Record> = records.iter()
        .filter(|record| is_kind(record.header.kind, b"TERM"))
        .collect();
    sorted.sort_unstable_by_key(|record| record.header.form_id.0);

    let mut terminal_rows = Vec::<TerminalRow>::with_capacity(sorted.len());
    let mut item_rows = Vec::<ItemRow>::new();
    let mut condition_rows = Vec::<[u8; CTDA_SIZE]>::new();
    let mut strings = Vec::<u8>::new();
    let mut scripts = Vec::<u8>::new();

    for record in sorted {
        let form_id = record.header.form_id.0;
        let context = format!("TERM {form_id:08X}");
        let subs = &record.subrecords;
        let header_str = push_string(&mut strings, find_sub(subs, b"DESC"))?;
        let sound = optional_form_id(subs, b"SNAM", &context)?;
        let password_note = optional_form_id(subs, b"PNAM", &context)?;

        let (difficulty, flags, server_type, pad) = match find_sub(subs, b"DNAM") {
            Some(dnam) if dnam.data.len() >= 4 => (dnam.data[0], dnam.data[1], dnam.data[2], dnam.data[3]),
            Some(dnam) if dnam.data.len() == 3 => (dnam.data[0], dnam.data[1], dnam.data[2], 0), // c-308: some FalloutNV.esm TERMs (0004D847) carry a 3-byte DNAM
            Some(dnam) => return Err(format!("{context}: DNAM is {} bytes; expected at least 4", dnam.data.len())),
            None => (0, 0, 0, 0),
        };

        let first_item = to_u32(item_rows.len(), "TRM1 first_item")?;
        let item_starts: Vec<usize> = subs.iter().enumerate()
            .filter_map(|(index, sub)| is_kind(sub.kind, b"ITXT").then_some(index))
            .collect();
        let terminal_item_count = item_starts.len();
        let terminal_item_count_u16 = u16::try_from(terminal_item_count)
            .map_err(|_| format!("{context}: {terminal_item_count} menu items exceed u16::MAX"))?;

        for (local_index, &start) in item_starts.iter().enumerate() {
            let end = item_starts.get(local_index + 1).copied().unwrap_or(subs.len());
            let item_subs = &subs[start..end];
            let item_context = format!("{context} item {local_index}");
            let text_str = push_string(&mut strings, item_subs.first())?;
            let result_str = push_string(&mut strings, find_sub(item_subs, b"RNAM"))?;
            let flags = find_sub(item_subs, b"ANAM")
                .and_then(|sub| sub.data.first().copied())
                .unwrap_or(0);
            let display_note = optional_form_id(item_subs, b"INAM", &item_context)?;
            let submenu = optional_form_id(item_subs, b"TNAM", &item_context)?;

            let first_cond = to_u32(condition_rows.len(), "TRM1 first_cond")?;
            let mut item_cond_count = 0usize;
            for condition in item_subs.iter().filter(|sub| is_kind(sub.kind, b"CTDA")) {
                if condition.data.len() != CTDA_SIZE {
                    return Err(format!("{item_context}: CTDA is {} bytes; expected {CTDA_SIZE}", condition.data.len()));
                }
                let mut raw = [0u8; CTDA_SIZE];
                raw.copy_from_slice(&condition.data);
                condition_rows.push(raw);
                item_cond_count += 1;
            }
            let cond_count = u16::try_from(item_cond_count)
                .map_err(|_| format!("{item_context}: {item_cond_count} conditions exceed u16::MAX"))?;
            let (script_offset, script_len) = append_script(&mut scripts, item_subs, form_id, local_index)?;

            item_rows.push(ItemRow {
                text_str,
                result_str,
                flags,
                display_note,
                submenu,
                script_offset,
                script_len,
                first_cond,
                cond_count,
            });
        }

        terminal_rows.push(TerminalRow {
            form_id,
            header_str,
            difficulty,
            flags,
            server_type,
            pad,
            password_note,
            sound,
            first_item,
            item_count: terminal_item_count_u16,
        });
    }

    let terminal_count = to_u32(terminal_rows.len(), "TRM1 terminal count")?;
    let item_count = to_u32(item_rows.len(), "TRM1 item count")?;
    let cond_count = to_u32(condition_rows.len(), "TRM1 condition count")?;
    let string_bytes = to_u32(strings.len(), "TRM1 string table length")?;
    let script_bytes = to_u32(scripts.len(), "TRM1 script blob length")?;

    let table_bytes = terminal_rows.len().checked_mul(TERMINAL_ROW_SIZE)
        .and_then(|size| item_rows.len().checked_mul(ITEM_ROW_SIZE).and_then(|items| size.checked_add(items)))
        .and_then(|size| condition_rows.len().checked_mul(CTDA_SIZE).and_then(|conditions| size.checked_add(conditions)))
        .ok_or_else(|| "TRM1 fixed table size overflow".to_owned())?;
    let total_len = HEADER_SIZE.checked_add(table_bytes)
        .and_then(|size| size.checked_add(strings.len()))
        .and_then(|size| size.checked_add(scripts.len()))
        .ok_or_else(|| "TRM1 output size overflow".to_owned())?;
    let mut output = Vec::with_capacity(total_len);
    output.extend_from_slice(b"TRM1");
    append_u32(&mut output, 1);
    append_u32(&mut output, terminal_count);
    append_u32(&mut output, item_count);
    append_u32(&mut output, cond_count);
    append_u32(&mut output, string_bytes);
    append_u32(&mut output, script_bytes);

    for row in &terminal_rows {
        append_u32(&mut output, row.form_id);
        append_u32(&mut output, row.header_str);
        output.extend_from_slice(&[row.difficulty, row.flags, row.server_type, row.pad]);
        append_u32(&mut output, row.password_note);
        append_u32(&mut output, row.sound);
        append_u32(&mut output, row.first_item);
        output.extend_from_slice(&row.item_count.to_le_bytes());
        output.extend_from_slice(&0u16.to_le_bytes());
    }
    for row in &item_rows {
        append_u32(&mut output, row.text_str);
        append_u32(&mut output, row.result_str);
        output.extend_from_slice(&[row.flags, 0, 0, 0]);
        append_u32(&mut output, row.display_note);
        append_u32(&mut output, row.submenu);
        append_u32(&mut output, row.script_offset);
        append_u32(&mut output, row.script_len);
        append_u32(&mut output, row.first_cond);
        output.extend_from_slice(&row.cond_count.to_le_bytes());
        output.extend_from_slice(&0u16.to_le_bytes());
    }
    for condition in &condition_rows {
        output.extend_from_slice(condition);
    }
    output.extend_from_slice(&strings);
    output.extend_from_slice(&scripts);
    debug_assert_eq!(output.len(), total_len);
    Ok((output, terminal_rows.len(), item_rows.len()))
}

/// Bake FalloutNV.esm (or FNV_ESM) into `<out>/terminals.trm1`.
pub fn run(data_dir: &Path, out_dir: &Path) -> Result<(), String> {
    let esm_path = crate::esm_path(data_dir);
    let plugin = Plugin::open(&esm_path)
        .map_err(|error| format!("opening {}: {error}", esm_path.display()))?;
    let term_kind = FourCC::new(b"TERM");
    let mut records = Vec::new();
    for entry in plugin.records().iter().filter(|entry| entry.header.kind == term_kind) {
        let record = plugin.record(entry)
            .map_err(|error| format!("reading TERM {:08X}: {error}", entry.header.form_id.0))?;
        records.push(record);
    }
    let (bytes, terminal_count, item_count) = encode_terminals(&records)?;
    fs::create_dir_all(out_dir)
        .map_err(|error| format!("creating output directory {}: {error}", out_dir.display()))?;
    let path = out_dir.join("terminals.trm1");
    fs::write(&path, &bytes)
        .map_err(|error| format!("writing {}: {error}", path.display()))?;
    eprintln!("terminals: {terminal_count} terminals, {item_count} items");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(kind: [u8; 4], data: &[u8]) -> Subrecord {
        Subrecord { kind: FourCC::new(&kind), data: data.to_vec() }
    }

    fn test_record(form_id: u32, subrecords: Vec<Subrecord>) -> Record {
        Record {
            header: RecordHeader {
                kind: FourCC::new(b"TERM"),
                data_size: 0,
                flags: 0,
                form_id: FormId(form_id),
                revision: 0,
                version: 0,
                unknown: 0,
            },
            subrecords,
        }
    }

    fn u32_at(bytes: &[u8], at: usize) -> u32 {
        read_u32(bytes, at).unwrap()
    }

    fn u16_at(bytes: &[u8], at: usize) -> u16 {
        read_u16(bytes, at).unwrap()
    }

    #[test]
    fn encodes_term_with_script_conditions_and_submenu_item_offsets() {
        let mut schr = vec![0u8; 20];
        schr[8..12].copy_from_slice(&4u32.to_le_bytes());
        let record = test_record(0x0100_1234, vec![
            sub(*b"DESC", b"Terminal Caf\xE9\0"),
            sub(*b"SNAM", &0x0000_1111u32.to_le_bytes()),
            sub(*b"PNAM", &0x0000_2222u32.to_le_bytes()),
            sub(*b"DNAM", &[3, 0x04, 7, 0xA5]),
            sub(*b"ITXT", b"Open door\0"),
            sub(*b"RNAM", b"Door unlocked\0"),
            sub(*b"ANAM", &[0x02]),
            sub(*b"INAM", &0x0000_3333u32.to_le_bytes()),
            sub(*b"SCHR", &schr),
            sub(*b"SCDA", &[0x15, 0, 0, 0]),
            sub(*b"SCRO", &0x0100_4444u32.to_le_bytes()),
            sub(*b"SCTX", b"ignored editor source\0"),
            sub(*b"SCRV", &7u32.to_le_bytes()),
            sub(*b"CTDA", &[0x11; CTDA_SIZE]),
            sub(*b"CTDA", &[0x22; CTDA_SIZE]),
            sub(*b"ITXT", b"More options\0"),
            sub(*b"TNAM", &0x0100_5555u32.to_le_bytes()),
        ]);

        let (bytes, terminals, items) = encode_terminals(&[record]).unwrap();
        assert_eq!(&bytes[..4], b"TRM1");
        assert_eq!(u32_at(&bytes, 4), 1);
        assert_eq!(u32_at(&bytes, 8), 1);
        assert_eq!(u32_at(&bytes, 12), 2);
        assert_eq!(u32_at(&bytes, 16), 2);
        assert_eq!((terminals, items), (1, 2));

        let terminal = HEADER_SIZE;
        assert_eq!(u32_at(&bytes, terminal), 0x0100_1234);
        assert_eq!(u32_at(&bytes, terminal + 4), 0);
        assert_eq!(&bytes[terminal + 8..terminal + 12], &[3, 0x04, 7, 0xA5]);
        assert_eq!(u32_at(&bytes, terminal + 12), 0x0000_2222);
        assert_eq!(u32_at(&bytes, terminal + 16), 0x0000_1111);
        assert_eq!(u32_at(&bytes, terminal + 20), 0);
        assert_eq!(u16_at(&bytes, terminal + 24), 2);

        let items_start = HEADER_SIZE + TERMINAL_ROW_SIZE;
        let first_item = items_start;
        let second_item = items_start + ITEM_ROW_SIZE;
        assert_eq!(u32_at(&bytes, first_item), 15); // DESC: 13 CP1252 bytes = 14 UTF-8 bytes + NUL (c-308), then ITXT.
        assert_eq!(u32_at(&bytes, first_item + 4), 25);
        assert_eq!(bytes[first_item + 8], 0x02);
        assert_eq!(u32_at(&bytes, first_item + 12), 0x0000_3333);
        assert_eq!(u32_at(&bytes, first_item + 20), 0);
        assert_eq!(u32_at(&bytes, first_item + 24), 44);
        assert_eq!(u32_at(&bytes, first_item + 28), 0);
        assert_eq!(u16_at(&bytes, first_item + 32), 2);
        assert_eq!(u32_at(&bytes, second_item + 28), 2);
        assert_eq!(u16_at(&bytes, second_item + 32), 0);
        assert_eq!(u32_at(&bytes, second_item + 16), 0x0100_5555);
        assert_eq!(u32_at(&bytes, second_item + 24), 0);

        let conditions_start = items_start + ITEM_ROW_SIZE * 2;
        assert_eq!(&bytes[conditions_start..conditions_start + CTDA_SIZE], &[0x11; CTDA_SIZE]);
        assert_eq!(&bytes[conditions_start + CTDA_SIZE..conditions_start + CTDA_SIZE * 2], &[0x22; CTDA_SIZE]);

        let strings_start = conditions_start + CTDA_SIZE * 2;
        let string_bytes = u32_at(&bytes, 20) as usize;
        assert!(bytes[strings_start..strings_start + string_bytes].windows(6).any(|w| w == "Café\0".as_bytes()));
        let scripts_start = strings_start + string_bytes;
        assert_eq!(u32_at(&bytes, 24), 44);
        assert_eq!(u32_at(&bytes, scripts_start), 20);
        assert_eq!(&bytes[scripts_start + 4..scripts_start + 24], &schr);
        assert_eq!(u32_at(&bytes, scripts_start + 24), 4);
        assert_eq!(&bytes[scripts_start + 28..scripts_start + 32], &[0x15, 0, 0, 0]);
        assert_eq!(u32_at(&bytes, scripts_start + 32), 2);
        assert_eq!(u32_at(&bytes, scripts_start + 36), 0x0100_4444);
        assert_eq!(u32_at(&bytes, scripts_start + 40), 0x8000_0007);
    }

    #[test]
    fn rejects_non_28_byte_ctda_and_truncated_script_references() {
        let bad_condition = test_record(1, vec![
            sub(*b"ITXT", b"Bad condition\0"),
            sub(*b"CTDA", &[0; 27]),
        ]);
        assert!(encode_terminals(&[bad_condition]).unwrap_err().contains("CTDA is 27 bytes"));

        let bad_reference = test_record(2, vec![
            sub(*b"ITXT", b"Bad script\0"),
            sub(*b"SCDA", &[0x1E, 0, 0, 0]),
            sub(*b"SCRO", &[1, 2, 3]),
        ]);
        assert!(encode_terminals(&[bad_reference]).unwrap_err().contains("truncated SCRO"));
    }
}

/// Windows-1252 → UTF-8 (0x80..=0x9F use the CP1252 table; undefined codes map to U+FFFD).
fn cp1252_to_utf8(bytes: &[u8]) -> String {
    const HIGH: [char; 32] = [
        '\u{20AC}', '\u{FFFD}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}', '\u{2021}',
        '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{FFFD}', '\u{017D}', '\u{FFFD}',
        '\u{FFFD}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}', '\u{2013}', '\u{2014}',
        '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}', '\u{FFFD}', '\u{017E}', '\u{0178}',
    ];
    bytes.iter().map(|&b| if (0x80..0xA0).contains(&b) { HIGH[usize::from(b - 0x80)] } else { char::from(b) }).collect()
}
