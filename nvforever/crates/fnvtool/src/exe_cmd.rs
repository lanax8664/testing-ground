//! `fnvtool exe commands <exe>`: dumps the engine's command tables (console commands from
//! opcode 0x0100, script functions from 0x1000) from a plain 32-bit PE image. Only data
//! tables are read: static arrays of command-info structs (xNVSE `CommandInfo` layout:
//! long name ptr, short name ptr, opcode u32, help ptr, needs-parent u16, param count u16,
//! params ptr, handler ptrs...). The stride (36/40/44...) is detected, not assumed.
//! Param entries are `{type-name ptr, type id u32, optional u32}`.

use anyhow::{bail, Context};
use clap::Subcommand;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Subcommand, Debug)]
pub enum ExeCmd {
    /// Find and dump the command tables as JSON.
    Commands {
        exe: PathBuf,
        /// FNV table (schemas/script/functions.json) for `in_fnv` / opcode comparison.
        #[arg(long)]
        fnv: Option<PathBuf>,
        /// Previous fo3_functions.json: `returns` and notes are carried over by name.
        #[arg(long)]
        prev: Option<PathBuf>,
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

pub struct Image<'a> {
    pub data: &'a [u8],
    base: u32,
    /// (rva, vsize, raw offset, raw size)
    secs: Vec<(u32, u32, usize, usize)>,
}

fn u32at(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()))
}
fn u16at(d: &[u8], o: usize) -> Option<u16> {
    d.get(o..o + 2).map(|b| u16::from_le_bytes(b.try_into().unwrap()))
}

impl<'a> Image<'a> {
    pub fn parse(data: &'a [u8]) -> anyhow::Result<Self> {
        if data.get(0..2) != Some(b"MZ") {
            bail!("not a PE file");
        }
        let pe = u32at(data, 0x3c).context("short")? as usize;
        if data.get(pe..pe + 4) != Some(b"PE\0\0") {
            bail!("no PE signature");
        }
        let nsec = u16at(data, pe + 6).context("short")? as usize;
        let optsz = u16at(data, pe + 20).context("short")? as usize;
        let opt = pe + 24;
        if u16at(data, opt) != Some(0x10b) {
            bail!("not PE32");
        }
        let base = u32at(data, opt + 28).context("short")?;
        let mut secs = Vec::new();
        for i in 0..nsec {
            let s = opt + optsz + i * 40;
            let vsize = u32at(data, s + 8).context("short")?;
            let rva = u32at(data, s + 12).context("short")?;
            let rsize = u32at(data, s + 16).context("short")? as usize;
            let roff = u32at(data, s + 20).context("short")? as usize;
            secs.push((rva, vsize, roff, rsize));
        }
        Ok(Image { data, base, secs })
    }
    /// File offset of a virtual address.
    pub fn va_off(&self, va: u32) -> Option<usize> {
        let rva = va.checked_sub(self.base)?;
        for &(r, vs, ro, rs) in &self.secs {
            if rva >= r && rva < r + vs.max(rs as u32) && ((rva - r) as usize) < rs {
                return Some(ro + (rva - r) as usize);
            }
        }
        None
    }
    /// ASCII string at a virtual address (printable, 0..=300 bytes, NUL terminated).
    pub fn cstr(&self, va: u32) -> Option<String> {
        let o = self.va_off(va)?;
        let rest = self.data.get(o..)?;
        let n = rest.iter().take(300).position(|&b| b == 0)?;
        let s = &rest[..n];
        if s.iter().all(|&b| (0x20..0x7f).contains(&b)) {
            Some(String::from_utf8_lossy(s).into_owned())
        } else {
            None
        }
    }
}

#[derive(Debug, Clone)]
pub struct Param {
    pub type_name: String,
    pub type_id: u32,
    pub optional: bool,
}

#[derive(Debug, Clone)]
pub struct Command {
    pub name: String,
    pub short: String,
    pub opcode: u32,
    pub needs_parent: u16,
    pub params: Vec<Param>,
    pub help: String,
}

/// Reads one struct at file offset `o`; None unless the name pointer resolves to a
/// plausible identifier and the param pointer / count are consistent.
fn read_entry(img: &Image, o: usize) -> Option<Command> {
    let name = img.cstr(u32at(img.data, o)?)?;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    let sp = u32at(img.data, o + 4)?;
    let short = if sp == 0 { String::new() } else { img.cstr(sp)? };
    let opcode = u32at(img.data, o + 8)?;
    let hp = u32at(img.data, o + 12)?;
    let help = if hp == 0 { String::new() } else { img.cstr(hp).unwrap_or_default() };
    let needs_parent = u16at(img.data, o + 16)?;
    let np = u16at(img.data, o + 18)? as usize;
    let pp = u32at(img.data, o + 20)?;
    if np > 30 {
        return None;
    }
    let mut params = Vec::new();
    if np > 0 {
        let po = img.va_off(pp)?;
        for i in 0..np {
            let b = po + i * 12;
            let tn = img.cstr(u32at(img.data, b)?)?;
            params.push(Param { type_name: tn, type_id: u32at(img.data, b + 4)?, optional: u32at(img.data, b + 8)? != 0 });
        }
    }
    Some(Command { name, short, opcode, needs_parent, params, help })
}

/// Finds runs of >= `min_run` consecutive structs (stride `stride`) with opcodes going
/// up by one. Returns (file offset, stride, entries).
pub fn find_tables(img: &Image, min_run: usize) -> Vec<(usize, usize, Vec<Command>)> {
    let mut out: Vec<(usize, usize, Vec<Command>)> = Vec::new();
    for stride in (32..=48).step_by(4) {
        let mut o = 0usize;
        while o + stride <= img.data.len() {
            if let Some(first) = read_entry(img, o) {
                let mut run = vec![first];
                let mut p = o + stride;
                while let Some(e) = read_entry(img, p) {
                    if e.opcode == run.last().unwrap().opcode + 1 {
                        run.push(e);
                        p += stride;
                    } else {
                        break;
                    }
                }
                if run.len() >= min_run {
                    let n = run.len();
                    out.push((o, stride, run));
                    o += n * stride;
                    continue;
                }
            }
            o += 4;
        }
        if !out.is_empty() {
            break;
        }
    }
    out
}

pub fn run(c: ExeCmd) -> anyhow::Result<Value> {
    match c {
        ExeCmd::Commands { exe, fnv, prev, out } => {
            let data = std::fs::read(&exe).with_context(|| exe.display().to_string())?;
            let img = Image::parse(&data)?;
            let tables = find_tables(&img, 8);
            if tables.is_empty() {
                bail!("no command table found");
            }
            let mut console = Vec::new();
            let mut funcs = Vec::new();
            for (off, stride, run) in &tables {
                eprintln!("table @file {off:#x} stride {stride} entries {} opcodes {:#x}..{:#x}", run.len(), run[0].opcode, run.last().unwrap().opcode);
                for e in run {
                    if e.opcode >= 0x1000 { funcs.push(e.clone()) } else { console.push(e.clone()) }
                }
            }
            let fnv_map: HashMap<String, u32> = match &fnv {
                Some(p) => {
                    let v: Value = serde_json::from_slice(&std::fs::read(p)?)?;
                    let mut m = HashMap::new();
                    for f in v["functions"].as_array().into_iter().flatten() {
                        let op = f["opcodes"][0].as_str().and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok());
                        if let (Some(n), Some(op)) = (f["name"].as_str(), op) {
                            m.insert(n.to_lowercase(), op);
                        }
                    }
                    m
                }
                None => HashMap::new(),
            };
            let prev_map: HashMap<String, Value> = match &prev {
                Some(p) => {
                    let v: Value = serde_json::from_slice(&std::fs::read(p)?)?;
                    v["functions"].as_array().into_iter().flatten().filter_map(|f| Some((f["name"].as_str()?.to_lowercase(), f.clone()))).collect()
                }
                None => HashMap::new(),
            };
            let params_json = |e: &Command| -> Vec<Value> {
                e.params.iter().map(|p| json!({"type": p.type_name, "id": p.type_id, "optional": p.optional})).collect()
            };
            let (mut shared, mut same, mut only) = (0, 0, 0);
            let functions: Vec<Value> = funcs
                .iter()
                .map(|e| {
                    let k = e.name.to_lowercase();
                    let fo = fnv_map.get(&k).copied();
                    if fo.is_some() { shared += 1; if fo == Some(e.opcode) { same += 1 } } else { only += 1 }
                    let prev = prev_map.get(&k);
                    json!({
                        "opcode": format!("0x{:04X}", e.opcode),
                        "name": e.name,
                        "alias": if e.short.is_empty() { Value::Null } else { json!(e.short) },
                        "params": e.params.iter().map(|p| p.type_name.clone()).collect::<Vec<_>>(),
                        "param_info": params_json(e),
                        "needs_parent": e.needs_parent != 0,
                        "returns": prev.map(|p| p["returns"].clone()).unwrap_or(Value::Null),
                        "in_fnv": fo.is_some(),
                        "fnv_opcode_same": fo.map(|o| o == e.opcode),
                        "note": if fo.is_some_and(|o| o != e.opcode) { format!("FNV opcode 0x{:04X}", fo.unwrap()) } else { String::new() },
                    })
                })
                .collect();
            let cons: Vec<Value> = console
                .iter()
                .map(|e| json!({"opcode": format!("0x{:04X}", e.opcode), "name": e.name, "alias": if e.short.is_empty() { Value::Null } else { json!(e.short) }, "params": e.params.iter().map(|p| p.type_name.clone()).collect::<Vec<_>>()}))
                .collect();
            eprintln!("console commands {}, script functions {}, shared with FNV {shared} (same opcode {same}), FO3-only {only}", cons.len(), functions.len());
            let doc = json!({
                "format": "fo3.script.functions/2",
                "sources": ["Fallout3.exe command-info tables (data read only), extracted by `fnvtool exe commands`; layout per xNVSE CommandInfo", "FNV comparison: nvforever/schemas/script/functions.json"],
                "functions": functions,
                "console_commands": cons,
            });
            let s = serde_json::to_string_pretty(&doc)?;
            match out { Some(p) => std::fs::write(p, s + "\n")?, None => println!("{s}") }
            Ok(json!({"ok": true}))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_table() {
        // One section: rva 0x1000, raw 0x200, base 0x400000. Strings then 3 structs (stride 40).
        let mut d = vec![0u8; 0x200];
        d[0] = b'M'; d[1] = b'Z';
        d[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        let pe = 0x40;
        d[pe..pe + 4].copy_from_slice(b"PE\0\0");
        d[pe + 6..pe + 8].copy_from_slice(&1u16.to_le_bytes());
        d[pe + 20..pe + 22].copy_from_slice(&224u16.to_le_bytes());
        let opt = pe + 24;
        d[opt..opt + 2].copy_from_slice(&0x10bu16.to_le_bytes());
        d[opt + 28..opt + 32].copy_from_slice(&0x400000u32.to_le_bytes());
        let s = opt + 224;
        d[s + 8..s + 12].copy_from_slice(&0x1000u32.to_le_bytes());
        d[s + 12..s + 16].copy_from_slice(&0x1000u32.to_le_bytes());
        d[s + 16..s + 20].copy_from_slice(&0x1000u32.to_le_bytes());
        d[s + 20..s + 24].copy_from_slice(&0x200u32.to_le_bytes());
        d.resize(0x200 + 0x1000, 0);
        let va = |o: usize| 0x400000u32 + 0x1000 + o as u32;
        // strings at section offset 0..: "Foo\0Fo\0Obj\0"
        d[0x200..0x200 + 11].copy_from_slice(b"Foo\0Fo\0Obj\0");
        // param at 0x20: type "Obj", id 5, optional 1
        d[0x220..0x224].copy_from_slice(&va(7).to_le_bytes());
        d[0x224..0x228].copy_from_slice(&5u32.to_le_bytes());
        d[0x228..0x22c].copy_from_slice(&1u32.to_le_bytes());
        for i in 0..10u32 {
            let b = 0x200 + 0x40 + (i as usize) * 40;
            d[b..b + 4].copy_from_slice(&va(0).to_le_bytes());
            d[b + 4..b + 8].copy_from_slice(&va(4).to_le_bytes());
            d[b + 8..b + 12].copy_from_slice(&(0x1000 + i).to_le_bytes());
            if i == 0 {
                d[b + 18..b + 20].copy_from_slice(&1u16.to_le_bytes());
                d[b + 20..b + 24].copy_from_slice(&va(0x20).to_le_bytes());
            }
        }
        let img = Image::parse(&d).unwrap();
        let t = find_tables(&img, 8);
        assert_eq!(t.len(), 1);
        let (_, stride, run) = &t[0];
        assert_eq!((*stride, run.len()), (40, 10));
        assert_eq!(run[0].name, "Foo");
        assert_eq!(run[0].short, "Fo");
        assert_eq!(run[9].opcode, 0x1009);
        assert_eq!(run[0].params.len(), 1);
        assert_eq!(run[0].params[0].type_name, "Obj");
        assert!(run[0].params[0].optional);
    }
}
