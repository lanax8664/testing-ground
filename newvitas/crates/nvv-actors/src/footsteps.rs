//! The player's footsteps (`--footsteps`): the footstep sound records, linked to their ground
//! by name only (`FST<material><kind>`, NVForever audio.md §10.1), cooked into
//! `sound/footsteps.txt`, one line `fst <material> <kind> <file,...>` each (files under
//! `sound/`), kind `WalkL`, `WalkR`, `RunL`, `RunR`, `Land`, `Jump`.

use crate::{sound_files, Out};
use fnv_esm::LoadOrder;
use std::collections::HashMap;

pub const MATERIALS: [&str; 8] = ["Dirt", "Sand", "Grass", "ConcSolid", "ConcBroken", "Wood", "MetalSolid", "MetalSheet"];
pub const KINDS: [&str; 6] = ["WalkL", "WalkR", "RunL", "RunR", "Land", "Jump"];

pub fn cook(lo: &LoadOrder, out: &mut Out, listing: &[String]) -> Result<String, String> {
    let mut by_edid: HashMap<String, u32> = HashMap::new();
    for (&g, defs) in &lo.index {
        let Some(d) = defs.last() else { continue };
        let r = lo.records[d.plugin as usize][d.ordinal as usize];
        if &r.header.sig != b"SOUN" {
            continue;
        }
        if let Some(e) = r.subrecords().ok().and_then(|s| s.iter().find(|x| &x.sig == b"EDID").map(|x| x.data.split(|&b| b == 0).next().unwrap_or(&[]).to_vec())) {
            let e = String::from_utf8_lossy(&e).to_ascii_lowercase();
            if e.starts_with("fst") {
                by_edid.insert(e, g);
            }
        }
    }
    let mut cache = HashMap::new();
    let mut text = String::new();
    for m in MATERIALS {
        for k in KINDS {
            let Some(&g) = by_edid.get(&format!("fst{m}{k}").to_ascii_lowercase()) else { continue };
            if let Some(files) = sound_files(lo, out, g, &mut cache, listing) {
                let files = files.splitn(3, ' ').nth(2).unwrap_or("");
                if !files.is_empty() {
                    text += &format!("fst {m} {k} {files}\n");
                }
            }
        }
    }
    if text.is_empty() {
        return Err(format!("no footstep sounds ({} FST records)", by_edid.len()));
    }
    std::fs::create_dir_all(out.dir.join("sound")).map_err(|e| e.to_string())?;
    std::fs::write(out.dir.join("sound").join("footsteps.txt"), &text).map_err(|e| e.to_string())?;
    Ok(text)
}
