//! `fnvtool esm xref --pattern <regex>`: grep every script source (SCTX) of a load order and
// @TL05 fnvtool esm xref
//! print record type, EDID/FormID, context (QUST stage, INFO topic) and the matching code
//! line. `--zones` instead lists records carrying XEZN (encounter zone) grouped by zone.
//! Only script code lines are printed, never dialogue text. (@TL05)

use crate::esm_cmd::open_load_order;
use crate::LoadOrderArgs;
use fancy_regex::Regex;
use fnv_esm::raw::{visit_records, GroupHeader, Record};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// One matched script line.
pub struct Hit {
    pub rec: String,
    pub form_id: u32,
    pub edid: String,
    pub ctx: String,
    pub line: String,
}

type Subs = Vec<([u8; 4], Vec<u8>)>;

/// Grep the SCTX subrecords of one record; `topic` is the owning INFO topic FormID if any.
pub fn grep_subs(rec: &str, form_id: u32, subs: &Subs, topic: Option<u32>, re: &Regex) -> Vec<Hit> {
    let edid = subs
        .iter()
        .find(|(s, _)| s == b"EDID")
        .map(|(_, d)| fnv_util::text::decode_z(d))
        .unwrap_or_default();
    let mut stage: Option<u16> = None;
    let mut out = Vec::new();
    for (sig, d) in subs {
        match sig {
            b"INDX" if rec == "QUST" && d.len() >= 2 => stage = Some(u16::from_le_bytes([d[0], d[1]])),
            b"SCTX" => {
                let text = String::from_utf8_lossy(d);
                let mut ctx = String::new();
                if let Some(s) = stage {
                    ctx = format!("stage {s}");
                }
                if let Some(t) = topic {
                    ctx = format!("topic {t:08X}");
                }
                for l in text.lines() {
                    if re.is_match(l).unwrap_or(false) {
                        out.push(Hit { rec: rec.into(), form_id, edid: edid.clone(), ctx: ctx.clone(), line: l.trim().to_string() });
                    }
                }
            }
            _ => {}
        }
    }
    out
}

fn subs_of(r: &Record) -> Option<Subs> {
    Some(r.subrecords().ok()?.into_iter().map(|s| (s.sig, s.data.to_vec())).collect())
}

pub fn xref(args: &LoadOrderArgs, pattern: &str, zones: bool) -> anyhow::Result<Value> {
    let plugins = open_load_order(args)?;
    if zones {
        let mut by: BTreeMap<u32, Vec<String>> = BTreeMap::new();
        for p in &plugins {
            visit_records(&p.nodes[1..], &mut |r, _| {
                let Some(subs) = subs_of(r) else { return };
                if let Some((_, d)) = subs.iter().find(|(s, d)| s == b"XEZN" && d.len() >= 4) {
                    let z = u32::from_le_bytes([d[0], d[1], d[2], d[3]]);
                    let ed = subs.iter().find(|(s, _)| s == b"EDID").map(|(_, d)| fnv_util::text::decode_z(d)).unwrap_or_default();
                    by.entry(z).or_default().push(format!("{} {:08X} {}", r.sig_str(), r.header.form_id, ed));
                }
            });
        }
        let rows: Vec<Value> = by.iter().map(|(z, v)| json!({"zone": format!("{z:08X}"), "count": v.len(), "records": v})).collect();
        return Ok(json!({"schema": "fnv.esm.xref-zones/1", "zones": rows}));
    }
    let re = Regex::new(&format!("(?i){pattern}"))?;
    let mut hits = Vec::new();
    for p in &plugins {
        visit_records(&p.nodes[1..], &mut |r, groups: &[&GroupHeader]| {
            let topic = groups.iter().rev().find(|g| g.group_type == 7).map(|g| g.label_u32());
            if let Some(subs) = subs_of(r) {
                hits.extend(grep_subs(&r.sig_str(), r.header.form_id, &subs, topic, &re));
            }
        });
    }
    let rows: Vec<Value> = hits
        .iter()
        .map(|h| json!({"rec": h.rec, "form_id": format!("{:08X}", h.form_id), "edid": h.edid, "ctx": h.ctx, "line": h.line}))
        .collect();
    Ok(json!({"schema": "fnv.esm.xref/1", "pattern": pattern, "count": rows.len(), "hits": rows}))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_stage_line() {
        let subs: Subs = vec![
            (*b"EDID", b"MS13\0".to_vec()),
            (*b"INDX", vec![15, 0]),
            (*b"SCTX", b"set X.Foo to 1\nplayer.additem f 1".to_vec()),
        ];
        let re = Regex::new("(?i)\\.foo").unwrap();
        let h = grep_subs("QUST", 0x100, &subs, None, &re);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].ctx, "stage 15");
        assert_eq!(h[0].edid, "MS13");
    }
}
