//! c-079 (round 29-C, own): frame every compiled script (SCDA) in the ESM with the game VM's
//! `parse_statement` and histogram the statement / command opcodes. Each SCDA takes the SCRO/SCRV
//! references that follow it (until the next SCHR/SCDA), as the result scripts in INFO/QUST/PACK do.
//! Prints counts only. `fnv-bake opcode-scan` (FNV_SCAN_TOP=n rows, default 60).

use game::vm::{parse_statement, ScriptReferences};
use std::collections::BTreeMap;

pub fn run(plugin: &esm::Plugin) -> Result<(), String> {
    let kinds: [&[u8; 4]; 5] = [b"SCPT", b"INFO", b"QUST", b"PACK", b"TERM"];
    let (mut scripts, mut statements, mut bytes) = (0usize, 0usize, 0usize);
    let mut errors: BTreeMap<String, usize> = BTreeMap::new();
    let mut hist: BTreeMap<u16, usize> = BTreeMap::new();
    let mut per_kind: BTreeMap<String, usize> = BTreeMap::new();
    let mut expr_res: BTreeMap<String, usize> = BTreeMap::new();
    for k in kinds {
        for ent in plugin.records_of_type(esm::FourCC::new(k)) {
            let Ok(rec) = plugin.record(ent) else { *errors.entry("unreadable record".into()).or_insert(0) += 1; continue };
            let subs = &rec.subrecords;
            for (i, s) in subs.iter().enumerate() {
                if &s.kind.0 != b"SCDA" || s.data.is_empty() { continue; }
                let mut refs = ScriptReferences::default();
                let mut defs: Vec<game::vm::LocalDef> = Vec::new();
                let mut pending_slsd: Option<&[u8]> = None;
                for t in &subs[i + 1..] {
                    match &t.kind.0 {
                        b"SCHR" | b"SCDA" => break,
                        b"SLSD" => pending_slsd = Some(&t.data),
                        b"SCVR" => { if let Some(sl) = pending_slsd.take() { if let Ok(d) = game::vm::LocalDef::from_slsd_scvr(sl, &t.data) { defs.push(d); } } }
                        b"SCRO" if t.data.len() >= 4 => { let _ = refs.push_scro(u32::from_le_bytes([t.data[0], t.data[1], t.data[2], t.data[3]])); }
                        b"SCRV" if t.data.len() >= 4 => { let _ = refs.push_scrv(u32::from_le_bytes([t.data[0], t.data[1], t.data[2], t.data[3]])); }
                        _ => {}
                    }
                }
                scripts += 1;
                bytes += s.data.len();
                *per_kind.entry(String::from_utf8_lossy(k).into_owned()).or_insert(0) += 1;
                let code = &s.data;
                let locals = game::vm::ScriptLocals::from_definitions(&defs).unwrap_or_default();
                let ctx = game::vm::ExprContext { script_form_id: ent.header.form_id.0, line_reference: None, references: refs.as_slice(), locals: &locals };
                // compiled scripts start with a 4-byte header (ScriptName opcode 0x1D + len 0?) in some layouts:
                // parse from 0 and let the framing decide; on error record it and stop this script.
                let mut at = 0usize;
                while at < code.len() {
                    match parse_statement(code, at, refs.as_slice()) {
                        Ok(st) => {
                            statements += 1; *hist.entry(st.opcode).or_insert(0) += 1;
                            if (st.opcode == game::vm::OP_IF || st.opcode == game::vm::OP_ELSEIF) && st.payload.len() >= 4 {
                                let n = u16::from_le_bytes([st.payload[2], st.payload[3]]) as usize;
                                let r = st.payload.get(4..4 + n).ok_or(game::vm::ExprError::Malformed).and_then(|ex| { let mut z = ZeroFunctions; let mut ev = game::expr::Evaluator::new(&mut z); game::vm::ExprEval::evaluate(&mut ev, ex, &ctx) });
                                *expr_res.entry(match r { Ok(_) => "ok".to_string(), Err(e) => format!("{e:?}") }).or_insert(0) += 1;
                            }
                            if st.next <= at { break; } at = st.next;
                        }
                        Err(e) => { *errors.entry(format!("{e:?}")).or_insert(0) += 1; break; }
                    }
                }
            }
        }
    }
    println!("opcode-scan: {scripts} scripts ({bytes} bytes), {statements} statements, per kind {per_kind:?}");
    println!("framing errors: {errors:?}");
    println!("IF/ELSEIF expressions through game::expr: {expr_res:?}");
    let top: usize = std::env::var("FNV_SCAN_TOP").ok().and_then(|v| v.parse().ok()).unwrap_or(60);
    let mut v: Vec<(u16, usize)> = hist.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1));
    println!("distinct opcodes {}; top {top}:", v.len());
    for (op, n) in v.iter().take(top) { println!("  {op:#06X} {n}"); }
    Ok(())
}

/// c-080: answers every global / referenced variable / function call with 0 so the real ESM's IF/ELSEIF
/// expressions can be pushed through `game::expr::Evaluator` (decode + evaluate check, values meaningless).
struct ZeroFunctions;
impl game::expr::ExprFunctions for ZeroFunctions {
    fn global_value(&mut self, _f: u32) -> Result<f64, game::vm::ExprError> { Ok(0.0) }
    fn referenced_variable(&mut self, _r: game::vm::ScriptReference, _v: u16) -> Result<f64, game::vm::ExprError> { Ok(0.0) }
    fn call(&mut self, _id: u16, _p: &[u8], _t: Option<game::vm::ScriptReference>, _c: &game::vm::ExprContext<'_>) -> Result<f64, game::vm::ExprError> { Ok(0.0) }
    fn is_known_function(&self, _id: u16) -> bool { true }
    fn log_unknown_function_once(&mut self, _id: u16) {}
}
