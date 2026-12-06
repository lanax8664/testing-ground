//! The logic plugins (`tools/esm_logic.py`, here so the cooker needs no Python): copies of the
//! load order's plugins holding what NVForever's game layer reads on the Vita, for
//! `nvv-gamesnap`:
//!
//! - without the landscape (LAND, about two thirds of FalloutNV.esm) and the navmeshes (NAVM,
//!   NAVI), which New Vitas cooks apart (`nvv-cook`, `nvv-navcook`);
//! - without the placed references of set dressing (bases STAT, SCOL, TREE, GRAS, MSTT, LIGH,
//!   ADDN, PWAT: drawn from the cooked cells), except those the logic can name: with an Editor
//!   ID (scripts), persistent, an enable parent or a linked reference of another reference, a
//!   teleport's destination.
//!
//! Every record kept is copied byte for byte; the groups' sizes are worked out again; groups
//! left empty are dropped. The game's files are only read.

use std::collections::{HashMap, HashSet};
use std::path::Path;

const DROP: [&[u8; 4]; 3] = [b"LAND", b"NAVM", b"NAVI"];
const DRESSING: [&[u8; 4]; 8] = [b"STAT", b"SCOL", b"TREE", b"GRAS", b"MSTT", b"LIGH", b"ADDN", b"PWAT"];
const PERSISTENT: u32 = 0x400;
const COMPRESSED: u32 = 0x40000;

fn u32_at(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
}

fn u16_at(d: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([d[o], d[o + 1]])
}

/// Calls `f(offset, signature, flags, form id, data size)` for every record in `d[off..end]`.
fn records(d: &[u8], mut off: usize, end: usize, f: &mut dyn FnMut(usize, [u8; 4], u32, u32, usize)) {
    while off + 24 <= end {
        let sig = [d[off], d[off + 1], d[off + 2], d[off + 3]];
        if &sig == b"GRUP" {
            let size = u32_at(d, off + 4) as usize;
            records(d, off + 24, (off + size).min(end), f);
            off += size.max(24);
        } else {
            let size = u32_at(d, off + 4) as usize;
            f(off, sig, u32_at(d, off + 8), u32_at(d, off + 12), size);
            off += 24 + size;
        }
    }
}

/// The fields (signature, payload) of an uncompressed record.
fn fields(d: &[u8], off: usize, size: usize) -> Vec<([u8; 4], &[u8])> {
    let (mut p, end) = (off + 24, (off + 24 + size).min(d.len()));
    let mut out = Vec::new();
    let mut big: Option<usize> = None;
    while p + 6 <= end {
        let sig = [d[p], d[p + 1], d[p + 2], d[p + 3]];
        let mut n = u16_at(d, p + 4) as usize;
        if let Some(b) = big.take() {
            n = b;
        }
        if &sig == b"XXXX" {
            big = Some(u32_at(d, p + 6) as usize);
            p += 10;
            continue;
        }
        let stop = (p + 6 + n).min(end);
        out.push((sig, &d[p + 6..stop]));
        p += 6 + n;
    }
    out
}

struct Plugin {
    data: Vec<u8>,
    index: u32,
    map: Vec<u32>,
}

impl Plugin {
    /// A FormID as this plugin writes it, in load-order terms.
    fn glob(&self, fid: u32) -> u32 {
        let top = (fid >> 24) as usize;
        let idx = self.map.get(top).copied().unwrap_or(self.index);
        (idx << 24) | (fid & 0x00FF_FFFF)
    }
}

/// Writes the logic copies of `plugins` (in `data`) into `out`; lines to report.
pub fn write(data: &Path, out: &Path, plugins: &[&str]) -> Result<Vec<String>, String> {
    let lower: Vec<String> = plugins.iter().map(|p| p.to_ascii_lowercase()).collect();
    let mut all = Vec::new();
    for (i, name) in plugins.iter().enumerate() {
        let bytes = std::fs::read(data.join(name)).map_err(|e| format!("{name}: {e}"))?;
        if bytes.len() < 24 {
            return Err(format!("{name}: not a plugin"));
        }
        let header = u32_at(&bytes, 4) as usize;
        let map = fields(&bytes, 0, header)
            .iter()
            .filter(|(s, _)| s == b"MAST")
            .map(|(_, v)| {
                let m = String::from_utf8_lossy(v.split(|&b| b == 0).next().unwrap_or(&[])).to_ascii_lowercase();
                lower.iter().position(|x| *x == m).map(|k| k as u32).ok_or_else(|| format!("{name}: its master {m} is not in the load order"))
            })
            .collect::<Result<Vec<u32>, String>>()?;
        all.push(Plugin { data: bytes, index: i as u32, map });
    }
    // Pass 1: every form's record type; the references other references name.
    let mut sig_of: HashMap<u32, [u8; 4]> = HashMap::new();
    let mut named: HashSet<u32> = HashSet::new();
    for pl in &all {
        records(&pl.data, 0, pl.data.len(), &mut |off, sig, flags, fid, size| {
            sig_of.insert(pl.glob(fid), sig);
            let placed = matches!(&sig, b"REFR" | b"ACHR" | b"ACRE" | b"PGRE");
            if placed && flags & COMPRESSED == 0 {
                for (s, v) in fields(&pl.data, off, size) {
                    if matches!(&s, b"XESP" | b"XLKR" | b"XTEL") && v.len() >= 4 {
                        // Every FormID in the field (XLKR's layout varies).
                        let mut k = 0;
                        while k + 4 <= v.len() {
                            named.insert(pl.glob(u32_at(v, k)));
                            k += 4;
                        }
                    }
                }
            }
        });
    }
    let mut lines = vec![format!("{} forms, {} referenced by other references", sig_of.len(), named.len())];
    std::fs::create_dir_all(out).map_err(|e| format!("{}: {e}", out.display()))?;
    for pl in &all {
        let (mut kept, mut land, mut dressing) = (0usize, 0usize, 0usize);
        let mut buf: Vec<u8> = Vec::with_capacity(pl.data.len());
        copy(pl, 0, pl.data.len(), &mut buf, &sig_of, &named, &mut kept, &mut land, &mut dressing);
        let name = plugins[pl.index as usize];
        std::fs::write(out.join(name), &buf).map_err(|e| format!("{name}: {e}"))?;
        lines.push(format!(
            "{name}: {:.1} -> {:.1} MiB; {kept} records kept, {land} landscape/navmesh and {dressing} set-dressing references left out",
            pl.data.len() as f64 / 1048576.0,
            buf.len() as f64 / 1048576.0
        ));
    }
    Ok(lines)
}

#[allow(clippy::too_many_arguments)]
fn copy(pl: &Plugin, mut off: usize, end: usize, out: &mut Vec<u8>, sig_of: &HashMap<u32, [u8; 4]>, named: &HashSet<u32>, kept: &mut usize, land: &mut usize, dressing: &mut usize) {
    let d = &pl.data;
    while off + 24 <= end {
        let sig = [d[off], d[off + 1], d[off + 2], d[off + 3]];
        if &sig == b"GRUP" {
            let size = (u32_at(d, off + 4) as usize).max(24);
            let kind = u32_at(d, off + 12);
            let start = out.len();
            out.extend_from_slice(&d[off..off + 24]);
            copy(pl, off + 24, (off + size).min(end), out, sig_of, named, kept, land, dressing);
            if out.len() - start == 24 && kind != 0 {
                out.truncate(start);
            } else {
                let n = (out.len() - start) as u32;
                out[start + 4..start + 8].copy_from_slice(&n.to_le_bytes());
            }
            off += size;
            continue;
        }
        let size = u32_at(d, off + 4) as usize;
        let flags = u32_at(d, off + 8);
        let fid = u32_at(d, off + 12);
        let n = (24 + size).min(end - off);
        if DROP.iter().any(|s| **s == sig) {
            *land += 1;
        } else if &sig == b"REFR" && flags & COMPRESSED == 0 && !keep_reference(pl, off, flags, fid, size, sig_of, named) {
            *dressing += 1;
        } else {
            out.extend_from_slice(&d[off..off + n]);
            *kept += 1;
        }
        off += 24 + size;
    }
}

fn keep_reference(pl: &Plugin, off: usize, flags: u32, fid: u32, size: usize, sig_of: &HashMap<u32, [u8; 4]>, named: &HashSet<u32>) -> bool {
    if flags & PERSISTENT != 0 || named.contains(&pl.glob(fid)) {
        return true;
    }
    let (mut base, mut edid) = (None, false);
    for (s, v) in fields(&pl.data, off, size) {
        // A radiation marker (XRAD, its rads a second): NVForever's radiation reads every one
        // (the 119 of FalloutNV.esm are references of the static RadiationMarker; 2026-12-02,
        // left out as set dressing, the Vita gave no rads anywhere).
        if &s == b"EDID" || &s == b"XRAD" {
            edid = true;
        } else if &s == b"NAME" && v.len() >= 4 {
            base = Some(pl.glob(u32_at(v, 0)));
        }
    }
    edid || !base.and_then(|b| sig_of.get(&b)).is_some_and(|s| DRESSING.iter().any(|d| *d == s))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(sig: &[u8; 4], flags: u32, fid: u32, fields: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        for (s, v) in fields {
            body.extend_from_slice(*s);
            body.extend_from_slice(&(v.len() as u16).to_le_bytes());
            body.extend_from_slice(v);
        }
        let mut r = Vec::new();
        r.extend_from_slice(sig);
        r.extend_from_slice(&(body.len() as u32).to_le_bytes());
        r.extend_from_slice(&flags.to_le_bytes());
        r.extend_from_slice(&fid.to_le_bytes());
        r.extend_from_slice(&[0; 8]);
        r.extend_from_slice(&body);
        r
    }

    fn group(kind: u32, inner: &[u8]) -> Vec<u8> {
        let mut g = Vec::new();
        g.extend_from_slice(b"GRUP");
        g.extend_from_slice(&((24 + inner.len()) as u32).to_le_bytes());
        g.extend_from_slice(&[0; 4]);
        g.extend_from_slice(&kind.to_le_bytes());
        g.extend_from_slice(&[0; 8]);
        g.extend_from_slice(inner);
        g
    }

    #[test]
    fn landscape_and_dressing_go_and_named_references_stay() {
        let dir = std::env::temp_dir().join(format!("nvv-logic-{}", std::process::id()));
        let (data, out) = (dir.join("data"), dir.join("out"));
        std::fs::create_dir_all(&data).unwrap();
        let rock = 0x0000_0100u32;
        let mut cell = Vec::new();
        cell.extend(record(b"REFR", 0, 0x200, &[(b"NAME", &rock.to_le_bytes())])); // dressing: goes
        cell.extend(record(b"REFR", 0, 0x201, &[(b"EDID", b"Named\0"), (b"NAME", &rock.to_le_bytes())])); // stays
        cell.extend(record(b"REFR", PERSISTENT, 0x202, &[(b"NAME", &rock.to_le_bytes())])); // stays
        cell.extend(record(b"LAND", 0, 0x203, &[(b"DATA", &[1, 2, 3])])); // goes
        cell.extend(record(b"REFR", 0, 0x204, &[(b"NAME", &rock.to_le_bytes()), (b"XRAD", &15.0f32.to_le_bytes())])); // a radiation marker: stays
        let mut file = record(b"TES4", 0, 0, &[(b"HEDR", &[0; 12])]);
        file.extend(group(0, &record(b"STAT", 0, rock, &[(b"EDID", b"Rock\0")])));
        file.extend(group(6, &cell));
        std::fs::write(data.join("FalloutNV.esm"), &file).unwrap();
        let lines = write(&data, &out, &["FalloutNV.esm"]).unwrap();
        assert!(lines[1].contains("2 landscape") == false && lines[1].contains("1 landscape/navmesh and 1 set-dressing"), "{lines:?}");
        let written = std::fs::read(out.join("FalloutNV.esm")).unwrap();
        let mut refs = Vec::new();
        records(&written, 0, written.len(), &mut |_, sig, _, fid, _| refs.push((sig, fid)));
        assert_eq!(refs, vec![(*b"TES4", 0), (*b"STAT", rock), (*b"REFR", 0x201), (*b"REFR", 0x202), (*b"REFR", 0x204)]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
