//! Extract Fallout: New Vegas 1.4.0.525's vanilla script-command table from
//! the owner's local `FalloutNV.exe`.
//!
//! Integration in `tools/fnv-bake/src/main.rs`:
//!
//! ```ignore
//! mod cmdtable;
//! // In the existing `match cmd.as_str()`:
//! "cmdtable" => (|| -> Result<(), String> {
//!     cmdtable::run(&data, &out)
//! })(),
//! ```
//!
//! Address/layout notes (all addresses below are VAs in the 32-bit image):
//! - xNVSE `GameScript.cpp` puts the 38 `g_eventBlockCommandInfos` records at
//!   0x0118E2F0. At a 0x28-byte stride this ends at 0x0118E8E0.
//! - 0x0118E8E0 is the *console* command table, not the script table. The
//!   nv-rs executable research notes it as 206 x 0x28-byte records.
//! - The vanilla script table is at 0x01190910, with 640 slots / opcodes
//!   0x1000..=0x127F.
//!
//! CT1 binary format, version 2 (all integers little-endian):
//! - header: `CT1\0`, u16 version (=2), u16 command_count, u32 param_count,
//!   u32 string_table_bytes;
//! - `command_count` fixed 28-byte command records:
//!   u32 opcode, u32 long_name_offset, u32 short_name_offset,
//!   u16 needs_ref, u16 param_count, u32 first_param,
//!   u8 is_condition, u8 custom_parse, 2 reserved zero bytes, u32 flags;
//! - `param_count` fixed 12-byte parameter records:
//!   u32 type_name_offset, u32 type_id, u32 optional_raw;
//! - NUL-terminated UTF-8 string table. String offsets are relative to its
//!   first byte. A null short-name pointer is encoded as an empty string.
//!
//! `custom_parse` means that the CommandInfo parser/compile pointer differs
//! from the most common non-null parser pointer in this script-command table.
//! The default is computed from the exact executable being baked, not
//! hard-coded. Null pointers are excluded from the mode and are not marked
//! custom. Ties are resolved by choosing the numerically smallest address.
//!
//! CT1 v2 deliberately keeps the v1 record size and consumes one formerly
//! reserved byte. v1 readers that insist all three bytes are zero will reject
//! v2; their loader must be taught to accept v2 and read byte +21 as the flag.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const EXPECTED_PE_TIMESTAMP: u32 = 0x4E0D_50ED;
const KNOWN_STEAM_FILE_SIZE: u64 = 16_549_704;
const EXPECTED_IMAGE_BASE: u32 = 0x0040_0000;

const EVENT_BLOCKS_VA: u32 = 0x0118_E2F0;
const EVENT_BLOCK_COUNT: usize = 38;
const CONSOLE_COMMANDS_VA: u32 = 0x0118_E8E0;
const CONSOLE_COMMAND_COUNT: usize = 206;
const SCRIPT_COMMANDS_VA: u32 = 0x0119_0910;
const SCRIPT_COMMAND_COUNT: usize = 640;
const FIRST_SCRIPT_OPCODE: u32 = 0x1000;
const COMMAND_INFO_SIZE: usize = 0x28;
const PARAM_INFO_SIZE: usize = 12;
const MAX_SECTIONS: usize = 96;
const MAX_CSTRING: usize = 4096;
const CT1_VERSION: u16 = 2;

const IMAGE_FILE_MACHINE_I386: u16 = 0x014C;
const IMAGE_NT_OPTIONAL_HDR32_MAGIC: u16 = 0x010B;
const IMAGE_SCN_MEM_EXECUTE: u32 = 0x2000_0000;

#[derive(Debug, Clone)]
struct Section {
    name: String,
    virtual_size: u32,
    virtual_address: u32,
    raw_size: u32,
    raw_offset: u32,
    characteristics: u32,
}

#[derive(Debug)]
struct Pe32<'a> {
    bytes: &'a [u8],
    timestamp: u32,
    image_base: u32,
    sections: Vec<Section>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Param {
    type_name: String,
    type_id: u32,
    optional_raw: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Command {
    opcode: u32,
    long_name: String,
    short_name: String,
    needs_ref: u16,
    params: Vec<Param>,
    is_condition: bool,
    parse_va: u32,
    custom_parse: bool,
    flags: u32,
}

fn bounds<'a>(bytes: &'a [u8], at: usize, len: usize, what: &str) -> Result<&'a [u8], String> {
    let end = at.checked_add(len).ok_or_else(|| format!("{what}: offset overflow"))?;
    bytes.get(at..end).ok_or_else(|| format!("{what}: range 0x{at:X}..0x{end:X} is outside the file"))
}

fn u16_at(bytes: &[u8], at: usize, what: &str) -> Result<u16, String> {
    let b = bounds(bytes, at, 2, what)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(bytes: &[u8], at: usize, what: &str) -> Result<u32, String> {
    let b = bounds(bytes, at, 4, what)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

impl<'a> Pe32<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self, String> {
        if bounds(bytes, 0, 2, "DOS signature")? != b"MZ" {
            return Err("not a PE executable: missing MZ DOS signature".into());
        }
        let pe_at = u32_at(bytes, 0x3C, "e_lfanew")? as usize;
        if bounds(bytes, pe_at, 4, "PE signature")? != b"PE\0\0" {
            return Err("not a PE executable: missing PE\\0\\0 signature".into());
        }
        let coff = pe_at.checked_add(4).ok_or("PE header offset overflow")?;
        let machine = u16_at(bytes, coff, "COFF machine")?;
        if machine != IMAGE_FILE_MACHINE_I386 {
            return Err(format!("expected 32-bit x86 PE (machine 0x014C), found 0x{machine:04X}"));
        }
        let section_count = u16_at(bytes, coff + 2, "COFF section count")? as usize;
        if section_count == 0 || section_count > MAX_SECTIONS {
            return Err(format!("invalid PE section count: {section_count}"));
        }
        let timestamp = u32_at(bytes, coff + 4, "COFF timestamp")?;
        let optional_size = u16_at(bytes, coff + 16, "optional-header size")? as usize;
        let optional = coff.checked_add(20).ok_or("optional-header offset overflow")?;
        if optional_size < 96 {
            return Err(format!("PE32 optional header is too short: {optional_size} bytes"));
        }
        if u16_at(bytes, optional, "optional-header magic")? != IMAGE_NT_OPTIONAL_HDR32_MAGIC {
            return Err("expected PE32 optional header (0x10B), not PE32+".into());
        }
        let image_base = u32_at(bytes, optional + 28, "ImageBase")?;
        if image_base != EXPECTED_IMAGE_BASE {
            return Err(format!("unexpected image base 0x{image_base:08X}; expected 0x{EXPECTED_IMAGE_BASE:08X}"));
        }
        let section_table = optional.checked_add(optional_size).ok_or("section-table offset overflow")?;
        bounds(bytes, section_table, section_count.checked_mul(40).ok_or("section-table size overflow")?, "section table")?;
        let mut sections = Vec::with_capacity(section_count);
        for i in 0..section_count {
            let at = section_table + i * 40;
            let raw_name = bounds(bytes, at, 8, "section name")?;
            let name_end = raw_name.iter().position(|b| *b == 0).unwrap_or(raw_name.len());
            let name = String::from_utf8_lossy(&raw_name[..name_end]).into_owned();
            let section = Section {
                name,
                virtual_size: u32_at(bytes, at + 8, "section VirtualSize")?,
                virtual_address: u32_at(bytes, at + 12, "section VirtualAddress")?,
                raw_size: u32_at(bytes, at + 16, "section SizeOfRawData")?,
                raw_offset: u32_at(bytes, at + 20, "section PointerToRawData")?,
                characteristics: u32_at(bytes, at + 36, "section Characteristics")?,
            };
            if section.raw_size != 0 {
                bounds(bytes, section.raw_offset as usize, section.raw_size as usize, "section raw data")?;
            }
            sections.push(section);
        }
        Ok(Self { bytes, timestamp, image_base, sections })
    }

    fn section_for_va(&self, va: u32, len: usize) -> Result<(&Section, usize), String> {
        let rva = va.checked_sub(self.image_base)
            .ok_or_else(|| format!("VA 0x{va:08X} is below ImageBase 0x{:08X}", self.image_base))?;
        for section in &self.sections {
            let span = section.virtual_size.max(section.raw_size);
            let Some(delta) = rva.checked_sub(section.virtual_address) else { continue };
            if delta >= span { continue; }
            let delta_usize = delta as usize;
            let len_u32 = u32::try_from(len).map_err(|_| "requested PE read is too large")?;
            if delta.checked_add(len_u32).filter(|end| *end <= section.raw_size).is_none() {
                return Err(format!("VA 0x{va:08X} maps to section '{}' but requested {len} bytes are not backed by file data", section.name));
            }
            let file_at = (section.raw_offset as usize).checked_add(delta_usize)
                .ok_or("PE file offset overflow")?;
            bounds(self.bytes, file_at, len, "mapped PE data")?;
            return Ok((section, file_at));
        }
        Err(format!("VA 0x{va:08X} is not inside a PE section"))
    }

    fn data_offset(&self, va: u32, len: usize, what: &str) -> Result<usize, String> {
        let (section, offset) = self.section_for_va(va, len)
            .map_err(|e| format!("{what}: {e}"))?;
        if section.name != ".rdata" && section.name != ".data" {
            return Err(format!("{what}: VA 0x{va:08X} is in '{}' (expected .rdata/.data)", section.name));
        }
        Ok(offset)
    }

    fn executable_pointer(&self, va: u32, what: &str) -> Result<(), String> {
        if va == 0 { return Ok(()); }
        let (section, _) = self.section_for_va(va, 1)
            .map_err(|e| format!("{what}: {e}"))?;
        if section.characteristics & IMAGE_SCN_MEM_EXECUTE == 0 {
            return Err(format!("{what}: VA 0x{va:08X} is in non-executable section '{}'", section.name));
        }
        Ok(())
    }

    fn c_string(&self, va: u32, what: &str) -> Result<String, String> {
        if va == 0 { return Err(format!("{what}: null string pointer")); }
        let (section, start) = self.section_for_va(va, 1)
            .map_err(|e| format!("{what}: {e}"))?;
        if section.name != ".rdata" && section.name != ".data" {
            return Err(format!("{what}: string VA 0x{va:08X} is in '{}' (expected .rdata/.data)", section.name));
        }
        let section_end = (section.raw_offset as usize)
            .checked_add(section.raw_size as usize)
            .ok_or("section end overflow")?;
        let max_end = start.saturating_add(MAX_CSTRING).min(section_end).min(self.bytes.len());
        let tail = &self.bytes[start..max_end];
        let nul = tail.iter().position(|b| *b == 0)
            .ok_or_else(|| format!("{what}: no NUL terminator within {MAX_CSTRING} bytes / section boundary"))?;
        let text = std::str::from_utf8(&tail[..nul])
            .map_err(|_| format!("{what}: string at VA 0x{va:08X} is not UTF-8/ASCII"))?;
        Ok(text.to_owned())
    }

    fn optional_c_string(&self, va: u32, what: &str) -> Result<String, String> {
        if va == 0 { Ok(String::new()) } else { self.c_string(va, what) }
    }
}

/// Return the most frequent non-null parser pointer. If counts tie, the lower
/// address wins, making the result deterministic across toolchain versions.
fn default_parse_va(commands: &[Command]) -> Option<u32> {
    let mut counts = BTreeMap::<u32, usize>::new();
    for command in commands.iter().filter(|command| command.parse_va != 0) {
        *counts.entry(command.parse_va).or_default() += 1;
    }

    let mut best: Option<(u32, usize)> = None;
    for (address, count) in counts {
        match best {
            None => best = Some((address, count)),
            Some((best_address, best_count)) => {
                if count > best_count || (count == best_count && address < best_address) {
                    best = Some((address, count));
                }
            }
        }
    }
    best.map(|(address, _)| address)
}

/// Classify command pointers relative to the table's mode (the default parser).
fn mark_custom_parsers(commands: &mut [Command]) -> Option<u32> {
    let default = default_parse_va(commands);
    for command in commands {
        command.custom_parse = command.parse_va != 0 && Some(command.parse_va) != default;
    }
    default
}

/// Print the non-default parser addresses and the commands that use each one.
fn print_parser_histogram(commands: &[Command], default: Option<u32>) {
    let mut counts = BTreeMap::<u32, usize>::new();
    let mut custom = BTreeMap::<u32, Vec<String>>::new();
    let mut null_count = 0usize;

    for command in commands {
        if command.parse_va == 0 {
            null_count += 1;
        } else {
            *counts.entry(command.parse_va).or_default() += 1;
        }
        if command.custom_parse {
            custom.entry(command.parse_va).or_default().push(format!(
                "0x{:04X} {}",
                command.opcode, command.long_name
            ));
        }
    }

    match default {
        Some(address) => {
            let count = counts.get(&address).copied().unwrap_or(0);
            eprintln!("[cmdtable] default parse_va: 0x{address:08X} ({count} commands)");
        }
        None => eprintln!("[cmdtable] no non-null parse_va in script command table"),
    }
    eprintln!("[cmdtable] non-default parse_va histogram:");
    if custom.is_empty() {
        eprintln!("  (none)");
    }
    for (address, commands) in custom {
        eprintln!("  0x{address:08X} ({} commands)", commands.len());
        for command in commands {
            eprintln!("    {command}");
        }
    }
    if null_count != 0 {
        eprintln!("[cmdtable] null parse_va: {null_count} commands (not classified as custom)");
    }
}

fn read_script_commands(pe: &Pe32<'_>, table_va: u32, count: usize) -> Result<Vec<Command>, String> {
    let table_bytes = count.checked_mul(COMMAND_INFO_SIZE).ok_or("command table byte-size overflow")?;
    pe.data_offset(table_va, table_bytes, "script command table")?;
    let mut commands = Vec::with_capacity(count);
    for i in 0..count {
        let record_va = table_va.checked_add((i * COMMAND_INFO_SIZE) as u32)
            .ok_or("command record VA overflow")?;
        let at = pe.data_offset(record_va, COMMAND_INFO_SIZE, &format!("command record {i}"))?;

        let long_name_va = u32_at(pe.bytes, at, "CommandInfo.long_name")?;
        let short_name_va = u32_at(pe.bytes, at + 4, "CommandInfo.short_name")?;
        let opcode = u32_at(pe.bytes, at + 8, "CommandInfo.opcode")?;
        let help_va = u32_at(pe.bytes, at + 12, "CommandInfo.help_text")?;
        let needs_ref = u16_at(pe.bytes, at + 16, "CommandInfo.needs_ref")?;
        let param_count = u16_at(pe.bytes, at + 18, "CommandInfo.param_count")? as usize;
        let params_va = u32_at(pe.bytes, at + 20, "CommandInfo.params")?;
        let execute_va = u32_at(pe.bytes, at + 24, "CommandInfo.execute")?;
        let parse_va = u32_at(pe.bytes, at + 28, "CommandInfo.parse")?;
        let eval_va = u32_at(pe.bytes, at + 32, "CommandInfo.eval")?;
        let flags = u32_at(pe.bytes, at + 36, "CommandInfo.flags")?;

        let expected_opcode = FIRST_SCRIPT_OPCODE.checked_add(i as u32).ok_or("expected opcode overflow")?;
        if opcode != expected_opcode {
            return Err(format!(
                "script table slot {i} at VA 0x{record_va:08X}: opcode 0x{opcode:08X}, expected sequential 0x{expected_opcode:08X}; table end/identity check failed"
            ));
        }
        let long_name = pe.c_string(long_name_va, &format!("opcode 0x{opcode:04X} long_name"))?;
        if long_name.is_empty() {
            return Err(format!("opcode 0x{opcode:04X} has an empty long name"));
        }
        let short_name = pe.optional_c_string(short_name_va, &format!("opcode 0x{opcode:04X} short_name"))?;
        if help_va != 0 {
            let _ = pe.c_string(help_va, &format!("opcode 0x{opcode:04X} help_text"))?;
        }
        pe.executable_pointer(execute_va, &format!("opcode 0x{opcode:04X} execute"))?;
        pe.executable_pointer(parse_va, &format!("opcode 0x{opcode:04X} parse"))?;
        pe.executable_pointer(eval_va, &format!("opcode 0x{opcode:04X} eval"))?;

        let params_bytes = param_count.checked_mul(PARAM_INFO_SIZE).ok_or("parameter array byte-size overflow")?;
        let mut params = Vec::with_capacity(param_count);
        if param_count != 0 {
            if params_va == 0 {
                return Err(format!("opcode 0x{opcode:04X} has {param_count} parameters but a null params pointer"));
            }
            let p_at = pe.data_offset(params_va, params_bytes, &format!("opcode 0x{opcode:04X} parameter array"))?;
            for p in 0..param_count {
                let q = p_at + p * PARAM_INFO_SIZE;
                let name_va = u32_at(pe.bytes, q, "ParamInfo.type_name")?;
                let type_id = u32_at(pe.bytes, q + 4, "ParamInfo.type_id")?;
                let optional_raw = u32_at(pe.bytes, q + 8, "ParamInfo.optional")?;
                let type_name = pe.c_string(name_va, &format!("opcode 0x{opcode:04X} parameter {p} type_name"))?;
                params.push(Param { type_name, type_id, optional_raw });
            }
        }
        commands.push(Command {
            opcode,
            long_name,
            short_name,
            needs_ref,
            params,
            is_condition: eval_va != 0,
            parse_va,
            custom_parse: false,
            flags,
        });
    }
    mark_custom_parsers(&mut commands);
    Ok(commands)
}
fn validate_complete_script_commands(commands: &[Command]) -> Result<(), String> {
    if commands.len() != SCRIPT_COMMAND_COUNT {
        return Err(format!(
            "incomplete vanilla script-command table: found {} of {} slots",
            commands.len(), SCRIPT_COMMAND_COUNT
        ));
    }
    for (index, command) in commands.iter().enumerate() {
        let expected_opcode = FIRST_SCRIPT_OPCODE + index as u32;
        if command.opcode != expected_opcode {
            return Err(format!(
                "incomplete vanilla script-command table: slot {index} is 0x{:04X}, expected 0x{expected_opcode:04X}",
                command.opcode
            ));
        }
    }
    Ok(())
}
fn verify_target_build(pe: &Pe32<'_>, file_size: u64) -> Result<(), String> {
    if pe.timestamp != EXPECTED_PE_TIMESTAMP {
        return Err(format!(
            "unsupported FalloutNV.exe: expected 1.4.0.525 COFF timestamp 0x{EXPECTED_PE_TIMESTAMP:08X}, found 0x{:08X} (file size {} bytes)",
            pe.timestamp, file_size
        ));
    }
    Ok(())
}

fn write_text(commands: &[Command]) -> String {
    let mut out = String::new();
    out.push_str("# FalloutNV.exe 1.4.0.525 vanilla script command table\n");
    out.push_str("# opcode long_name short_name needs_ref condition custom_parse parse_va params(type#id:optional,...)\n");
    for cmd in commands {
        let params = cmd.params.iter().map(|p| {
            let optional = if p.optional_raw & 0xFF != 0 { 1 } else { 0 };
            format!("{}#0x{:X}:{}", p.type_name, p.type_id, optional)
        }).collect::<Vec<_>>().join(",");
        out.push_str(&format!(
            "0x{:04X}\t{}\t{}\t{}\t{}\t{}\t0x{:08X}\t({})\n",
            cmd.opcode,
            cmd.long_name,
            cmd.short_name,
            u8::from(cmd.needs_ref != 0),
            u8::from(cmd.is_condition),
            u8::from(cmd.custom_parse),
            cmd.parse_va,
            params,
        ));
    }
    out
}

#[derive(Default)]
struct StringTable {
    bytes: Vec<u8>,
    offsets: BTreeMap<String, u32>,
}

impl StringTable {
    fn intern(&mut self, value: &str) -> Result<u32, String> {
        if let Some(offset) = self.offsets.get(value) { return Ok(*offset); }
        let offset = u32::try_from(self.bytes.len()).map_err(|_| "CT1 string table exceeds u32 offsets")?;
        self.bytes.extend_from_slice(value.as_bytes());
        self.bytes.push(0);
        self.offsets.insert(value.to_owned(), offset);
        Ok(offset)
    }
}

fn push_u16(out: &mut Vec<u8>, value: u16) { out.extend_from_slice(&value.to_le_bytes()); }
fn push_u32(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_le_bytes()); }

fn encode_ct1(commands: &[Command]) -> Result<Vec<u8>, String> {
    let command_count = u16::try_from(commands.len()).map_err(|_| "CT1 command count exceeds u16")?;
    let total_params: usize = commands.iter().try_fold(0usize, |n, c| n.checked_add(c.params.len()))
        .ok_or("CT1 parameter count overflow")?;
    let param_count = u32::try_from(total_params).map_err(|_| "CT1 parameter count exceeds u32")?;

    let mut strings = StringTable::default();
    let mut records: Vec<(u32, u32, u32, u16, u16, u32, u8, u8, u32)> = Vec::with_capacity(commands.len());
    let mut params: Vec<(u32, u32, u32)> = Vec::with_capacity(total_params);
    let mut first_param = 0u32;

    for command in commands {
        let long_name = strings.intern(&command.long_name)?;
        let short_name = strings.intern(&command.short_name)?;
        let param_count = u16::try_from(command.params.len())
            .map_err(|_| format!("opcode 0x{:04X} has more than u16::MAX parameters", command.opcode))?;
        records.push((
            command.opcode,
            long_name,
            short_name,
            command.needs_ref,
            param_count,
            first_param,
            u8::from(command.is_condition),
            u8::from(command.custom_parse),
            command.flags,
        ));
        for param in &command.params {
            let type_name = strings.intern(&param.type_name)?;
            params.push((type_name, param.type_id, param.optional_raw));
        }
        first_param = first_param.checked_add(param_count as u32).ok_or("CT1 parameter index overflow")?;
    }

    let string_bytes = u32::try_from(strings.bytes.len()).map_err(|_| "CT1 string table exceeds u32 bytes")?;
    let mut out = Vec::new();
    out.extend_from_slice(b"CT1\0");
    push_u16(&mut out, CT1_VERSION);
    push_u16(&mut out, command_count);
    push_u32(&mut out, param_count);
    push_u32(&mut out, string_bytes);

    for (opcode, long_name, short_name, needs_ref, param_count, first_param, is_condition, custom_parse, flags) in records {
        push_u32(&mut out, opcode);
        push_u32(&mut out, long_name);
        push_u32(&mut out, short_name);
        push_u16(&mut out, needs_ref);
        push_u16(&mut out, param_count);
        push_u32(&mut out, first_param);
        out.push(is_condition);
        out.push(custom_parse);
        out.extend_from_slice(&[0, 0]);
        push_u32(&mut out, flags);
    }
    for (type_name, type_id, optional_raw) in params {
        push_u32(&mut out, type_name);
        push_u32(&mut out, type_id);
        push_u32(&mut out, optional_raw);
    }
    out.extend_from_slice(&strings.bytes);
    Ok(out)
}

/// Run the `cmdtable` bake step. `data` is the game's Data directory;
/// `FalloutNV.exe` is expected one directory above it.
pub fn run(data: &Path, out: &Path) -> Result<(), String> {
    let exe_path = data.join("../FalloutNV.exe");
    let exe = fs::read(&exe_path)
        .map_err(|e| format!("could not read {}: {e}", exe_path.display()))?;
    let pe = Pe32::parse(&exe)
        .map_err(|e| format!("{}: {e}", exe_path.display()))?;

    let file_size = exe.len() as u64;
    println!(
        "FalloutNV.exe identity: PE timestamp=0x{:08X}, file_size={} bytes (known Steam size={} bytes)",
        pe.timestamp, file_size, KNOWN_STEAM_FILE_SIZE
    );
    verify_target_build(&pe, file_size)?;

    // These arithmetic checks document the adjacent static tables and catch
    // accidental edits to the constants. They do not parse the console table.
    pe.data_offset(EVENT_BLOCKS_VA, EVENT_BLOCK_COUNT * COMMAND_INFO_SIZE, "event-block table")?;
    pe.data_offset(CONSOLE_COMMANDS_VA, CONSOLE_COMMAND_COUNT * COMMAND_INFO_SIZE, "console command table")?;
    let event_end = EVENT_BLOCKS_VA
        .checked_add((EVENT_BLOCK_COUNT * COMMAND_INFO_SIZE) as u32)
        .ok_or("event-block table end overflow")?;
    if event_end != CONSOLE_COMMANDS_VA {
        return Err(format!("internal table-layout mismatch: event table ends at 0x{event_end:08X}, console table begins at 0x{CONSOLE_COMMANDS_VA:08X}"));
    }
    let console_end = CONSOLE_COMMANDS_VA
        .checked_add((CONSOLE_COMMAND_COUNT * COMMAND_INFO_SIZE) as u32)
        .ok_or("console table end overflow")?;
    if console_end != SCRIPT_COMMANDS_VA {
        return Err(format!("internal table-layout mismatch: console table ends at 0x{console_end:08X}, script table begins at 0x{SCRIPT_COMMANDS_VA:08X}"));
    }

    let commands = read_script_commands(&pe, SCRIPT_COMMANDS_VA, SCRIPT_COMMAND_COUNT)
        .map_err(|e| format!("script command table at 0x{SCRIPT_COMMANDS_VA:08X}: {e}"))?;
    validate_complete_script_commands(&commands)?;
    let default_parser = default_parse_va(&commands);
    print_parser_histogram(&commands, default_parser);
    let txt = write_text(&commands);
    let binary = encode_ct1(&commands)?;
    fs::create_dir_all(out).map_err(|e| format!("could not create {}: {e}", out.display()))?;
    let txt_path = out.join("cmdtable.txt");
    let bin_path = out.join("cmdtable.ct1");
    fs::write(&txt_path, txt).map_err(|e| format!("could not write {}: {e}", txt_path.display()))?;
    fs::write(&bin_path, binary).map_err(|e| format!("could not write {}: {e}", bin_path.display()))?;

    let conditions = commands.iter().filter(|c| c.is_condition).count();
    let custom_parsers = commands.iter().filter(|c| c.custom_parse).count();
    println!(
        "Extracted {} script commands (0x1000..=0x127F; {} condition-capable; {} custom parsers). Console table: 0x{:08X} ({} records).",
        commands.len(), conditions, custom_parsers, CONSOLE_COMMANDS_VA, CONSOLE_COMMAND_COUNT
    );
    println!("Wrote {} and {}", txt_path.display(), bin_path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u16(bytes: &mut [u8], at: usize, value: u16) {
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    fn put_u32(bytes: &mut [u8], at: usize, value: u32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn put_cstr(bytes: &mut [u8], at: usize, value: &str) {
        bytes[at..at + value.len()].copy_from_slice(value.as_bytes());
        bytes[at + value.len()] = 0;
    }
    #[test]
    fn ct1_encoder_keeps_all_640_vanilla_opcode_slots() {
        const IDENTITIES: [(u32, &str); 5] = [
            (0x101F, "GetButtonPressed"),
            (0x1232, "IsImageSpaceActive"),
            (0x125C, "GetCasinoWinningsLevel"),
            (0x1260, "IsPlayerInRegion"),
            (0x126F, "IsDLCInstalled"),
        ];
        let commands: Vec<Command> = (0..SCRIPT_COMMAND_COUNT)
            .map(|index| {
                let opcode = FIRST_SCRIPT_OPCODE + index as u32;
                let long_name = IDENTITIES.iter()
                    .find(|(wanted, _)| *wanted == opcode)
                    .map(|(_, name)| (*name).to_owned())
                    .unwrap_or_else(|| format!("Synthetic{opcode:04X}"));
                Command {
                    opcode,
                    long_name,
                    short_name: String::new(),
                    needs_ref: 0,
                    params: Vec::new(),
                    is_condition: false,
                    parse_va: 0,
                    custom_parse: false,
                    flags: 0,
                }
            })
            .collect();
        assert!(validate_complete_script_commands(&commands).is_ok());
        assert!(validate_complete_script_commands(&commands[..commands.len() - 1]).is_err());
        let bytes = encode_ct1(&commands).unwrap();
        assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]) as usize, SCRIPT_COMMAND_COUNT);
        for index in 0..SCRIPT_COMMAND_COUNT {
            let at = 16 + index * 28;
            let opcode = u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
            assert_eq!(opcode, FIRST_SCRIPT_OPCODE + index as u32);
        }
        let strings_at = 16 + SCRIPT_COMMAND_COUNT * 28;
        for &(opcode, expected_name) in &IDENTITIES {
            let index = (opcode - FIRST_SCRIPT_OPCODE) as usize;
            let at = 16 + index * 28;
            let offset = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
            let start = strings_at + offset;
            let len = bytes[start..].iter().position(|byte| *byte == 0).unwrap();
            assert_eq!(&bytes[start..start + len], expected_name.as_bytes());
        }
    }
    // Minimal 32-bit PE fixture: .text at RVA 0x1000, .rdata at RVA
    // 0x00D80000 and .data at RVA 0x00D90000. The latter therefore contains
    // the real table VA (ImageBase 0x400000 + RVA 0x00D90910).
    fn synthetic_pe() -> Vec<u8> {
        const PE_AT: usize = 0x80;
        const COFF: usize = PE_AT + 4;
        const OPT: usize = COFF + 20;
        const SECTIONS: usize = OPT + 224;
        const TEXT_RAW: usize = 0x400;
        const RDATA_RAW: usize = 0x800;
        const DATA_RAW: usize = 0xC00;
        const DATA_RAW_SIZE: usize = 0x6000;
        const TABLE_RAW: usize = DATA_RAW + 0x910;
        const PARAM_RAW: usize = DATA_RAW + 0x1200;
        const STR_RAW: usize = RDATA_RAW;
        const RDATA_RVA: u32 = 0x00D8_0000;
        const DATA_RVA: u32 = 0x00D9_0000;
        const RDATA_VA: u32 = EXPECTED_IMAGE_BASE + RDATA_RVA;
        const DATA_VA: u32 = EXPECTED_IMAGE_BASE + DATA_RVA;
        const TABLE_VA: u32 = SCRIPT_COMMANDS_VA;
        const LONG_A: u32 = RDATA_VA;
        const SHORT_A: u32 = RDATA_VA + 16;
        const TYPE_A: u32 = RDATA_VA + 24;
        const LONG_B: u32 = RDATA_VA + 32;

        let mut b = vec![0u8; DATA_RAW + DATA_RAW_SIZE];
        b[0..2].copy_from_slice(b"MZ");
        put_u32(&mut b, 0x3C, PE_AT as u32);
        b[PE_AT..PE_AT + 4].copy_from_slice(b"PE\0\0");
        put_u16(&mut b, COFF, IMAGE_FILE_MACHINE_I386);
        put_u16(&mut b, COFF + 2, 3);
        put_u32(&mut b, COFF + 4, EXPECTED_PE_TIMESTAMP);
        put_u16(&mut b, COFF + 16, 224);
        put_u16(&mut b, OPT, IMAGE_NT_OPTIONAL_HDR32_MAGIC);
        put_u32(&mut b, OPT + 28, EXPECTED_IMAGE_BASE);

        let sections = [
            (b".text\0\0\0" as &[u8], 0x400u32, 0x1000u32, 0x400u32, TEXT_RAW as u32, IMAGE_SCN_MEM_EXECUTE | 0x4000_0000),
            (b".rdata\0\0" as &[u8], 0x400u32, RDATA_RVA, 0x400u32, RDATA_RAW as u32, 0x4000_0040),
            (b".data\0\0\0" as &[u8], DATA_RAW_SIZE as u32, DATA_RVA, DATA_RAW_SIZE as u32, DATA_RAW as u32, 0xC000_0040),
        ];
        for (i, (name, virtual_size, virtual_address, raw_size, raw_offset, characteristics)) in sections.iter().enumerate() {
            let at = SECTIONS + i * 40;
            b[at..at + 8].copy_from_slice(name);
            put_u32(&mut b, at + 8, *virtual_size);
            put_u32(&mut b, at + 12, *virtual_address);
            put_u32(&mut b, at + 16, *raw_size);
            put_u32(&mut b, at + 20, *raw_offset);
            put_u32(&mut b, at + 36, *characteristics);
        }

        put_cstr(&mut b, STR_RAW, "GetAlpha");
        put_cstr(&mut b, STR_RAW + 16, "ga");
        put_cstr(&mut b, STR_RAW + 24, "Integer");
        put_cstr(&mut b, STR_RAW + 32, "GetBeta");

        // The two records use the real 0x28-byte CommandInfo layout. They
        // share a default parser in record A; record B uses a custom parser.
        let a = TABLE_RAW;
        put_u32(&mut b, a, LONG_A);
        put_u32(&mut b, a + 4, SHORT_A);
        put_u32(&mut b, a + 8, FIRST_SCRIPT_OPCODE);
        put_u32(&mut b, a + 12, 0); // help text
        put_u16(&mut b, a + 16, 1); // needs reference
        put_u16(&mut b, a + 18, 1); // one parameter
        put_u32(&mut b, a + 20, DATA_VA + 0x1200);
        put_u32(&mut b, a + 24, EXPECTED_IMAGE_BASE + 0x1010);
        put_u32(&mut b, a + 28, EXPECTED_IMAGE_BASE + 0x1020); // default parser
        put_u32(&mut b, a + 32, EXPECTED_IMAGE_BASE + 0x1030);
        put_u32(&mut b, a + 36, 0xA5A5_0001);

        let p = PARAM_RAW;
        put_u32(&mut b, p, TYPE_A);
        put_u32(&mut b, p + 4, 2);
        put_u32(&mut b, p + 8, 1);

        let z = TABLE_RAW + COMMAND_INFO_SIZE;
        put_u32(&mut b, z, LONG_B);
        put_u32(&mut b, z + 4, 0); // null short name
        put_u32(&mut b, z + 8, FIRST_SCRIPT_OPCODE + 1);
        put_u32(&mut b, z + 12, 0);
        put_u16(&mut b, z + 16, 0);
        put_u16(&mut b, z + 18, 0);
        put_u32(&mut b, z + 20, 0);
        put_u32(&mut b, z + 24, EXPECTED_IMAGE_BASE + 0x1010);
        put_u32(&mut b, z + 28, EXPECTED_IMAGE_BASE + 0x1024); // custom parser
        put_u32(&mut b, z + 32, 0); // no condition evaluator
        put_u32(&mut b, z + 36, 0);

        let _ = (TABLE_VA, STR_RAW, PARAM_RAW);
        b
    }

    #[test]
    fn pe32_reader_extracts_two_sequential_commands_and_parameters() {
        let bytes = synthetic_pe();
        let pe = Pe32::parse(&bytes).unwrap();
        assert_eq!(pe.timestamp, EXPECTED_PE_TIMESTAMP);
        assert_eq!(pe.image_base, EXPECTED_IMAGE_BASE);
        let commands = read_script_commands(&pe, SCRIPT_COMMANDS_VA, 2).unwrap();
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].long_name, "GetAlpha");
        assert_eq!(commands[0].short_name, "ga");
        assert_eq!(commands[0].needs_ref, 1);
        assert!(commands[0].is_condition);
        assert_eq!(commands[0].params, [Param { type_name: "Integer".into(), type_id: 2, optional_raw: 1 }]);
        assert_eq!(commands[0].parse_va, EXPECTED_IMAGE_BASE + 0x1020);
        assert!(!commands[0].custom_parse);
        assert_eq!(commands[1].long_name, "GetBeta");
        assert_eq!(commands[1].short_name, "");
        assert!(!commands[1].is_condition);
        assert_eq!(commands[1].parse_va, EXPECTED_IMAGE_BASE + 0x1024);
        assert!(commands[1].custom_parse);
        assert!(commands[1].params.is_empty());
    }

    #[test]
    fn ct1_v2_encodes_the_custom_parse_flag_in_the_former_reserved_byte() {
        let bytes = synthetic_pe();
        let pe = Pe32::parse(&bytes).unwrap();
        let commands = read_script_commands(&pe, SCRIPT_COMMANDS_VA, 2).unwrap();
        let ct1 = encode_ct1(&commands).unwrap();
        assert_eq!(&ct1[0..4], b"CT1\0");
        assert_eq!(u16::from_le_bytes([ct1[4], ct1[5]]), CT1_VERSION);
        assert_eq!(u16::from_le_bytes([ct1[6], ct1[7]]), 2);
        assert_eq!(u32::from_le_bytes(ct1[8..12].try_into().unwrap()), 1);
        // Header 16 + two 28-byte command records + one 12-byte param record.
        let first = 16;
        let second = first + 28;
        assert_eq!(ct1[first + 20], 1); // is_condition
        assert_eq!(ct1[first + 21], 0); // default parser
        assert_eq!(ct1[first + 22..first + 24], [0, 0]);
        assert_eq!(ct1[second + 21], 1); // custom parser
        assert_eq!(ct1[second + 22..second + 24], [0, 0]);
        let string_at = 16 + 2 * 28 + 12;
        assert_eq!(u32::from_le_bytes(ct1[12..16].try_into().unwrap()) as usize, ct1.len() - string_at);
        assert_eq!(u32::from_le_bytes(ct1[16 + 4..16 + 8].try_into().unwrap()), 0);
        assert_eq!(u32::from_le_bytes(ct1[16 + 28 + 4..16 + 28 + 8].try_into().unwrap()), 20);
        assert!(ct1[string_at..].windows(9).any(|w| w == b"GetAlpha\0"));
        assert!(ct1[string_at..].windows(8).any(|w| w == b"GetBeta\0"));
    }

    #[test]
    fn default_parser_mode_ignores_null_and_uses_low_address_for_a_tie() {
        let mut commands = vec![
            Command { opcode: 0x1000, long_name: "A".into(), short_name: String::new(), needs_ref: 0, params: Vec::new(), is_condition: false, parse_va: 0x2000, custom_parse: false, flags: 0 },
            Command { opcode: 0x1001, long_name: "B".into(), short_name: String::new(), needs_ref: 0, params: Vec::new(), is_condition: false, parse_va: 0x1000, custom_parse: false, flags: 0 },
            Command { opcode: 0x1002, long_name: "C".into(), short_name: String::new(), needs_ref: 0, params: Vec::new(), is_condition: false, parse_va: 0, custom_parse: false, flags: 0 },
        ];
        assert_eq!(mark_custom_parsers(&mut commands), Some(0x1000));
        assert!(commands[0].custom_parse);
        assert!(!commands[1].custom_parse);
        assert!(!commands[2].custom_parse);
    }

    #[test]
    fn rejects_wrong_machine_and_wrong_timestamp() {
        let mut bytes = synthetic_pe();
        let coff = 0x84;
        put_u16(&mut bytes, coff, 0x8664);
        assert!(Pe32::parse(&bytes).unwrap_err().contains("32-bit x86"));

        let mut bytes = synthetic_pe();
        put_u32(&mut bytes, coff + 4, 0x1234_5678);
        let pe = Pe32::parse(&bytes).unwrap();
        assert!(verify_target_build(&pe, bytes.len() as u64).unwrap_err().contains("expected 1.4.0.525"));
    }

    #[test]
    fn rejects_non_sequential_opcode_and_bad_data_pointer() {
        let mut bytes = synthetic_pe();
        // Second record's opcode is at table raw offset + 0x28 + 8.
        put_u32(&mut bytes, 0xC00 + 0x910 + COMMAND_INFO_SIZE + 8, FIRST_SCRIPT_OPCODE + 9);
        let pe = Pe32::parse(&bytes).unwrap();
        assert!(read_script_commands(&pe, SCRIPT_COMMANDS_VA, 2).unwrap_err().contains("expected sequential"));

        let mut bytes = synthetic_pe();
        // First record long name points into executable .text rather than data.
        put_u32(&mut bytes, 0xC00 + 0x910, EXPECTED_IMAGE_BASE + 0x1010);
        let pe = Pe32::parse(&bytes).unwrap();
        assert!(read_script_commands(&pe, SCRIPT_COMMANDS_VA, 2).unwrap_err().contains("expected .rdata/.data"));
    }
}
