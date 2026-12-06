//! The scopes' pictures (a scoped weapon's MOD3 overlay model) for the Vita: every shape of
//! the model, its triangles in screen units, its texture, colours and blend, into
//! `weapon/scopes/<key>.txt`, and which weapon uses which in `weapon/scopes/list.txt`
//! [NVForever weapon-scopes.md §3: the model's X right and Z up, 920 units to the screen's
//! height; masks, reticles and rings over the view, multiply filters tinting the world,
//! additive glare and filters adding to it].
//!
//! A scope file:
//! ```text
//! bars <half width>                      opaque black outside ±this (the mask's extent)
//! part <src> <dst> <texture|->           NiAlphaProperty factors (0 ONE … 7 INV_SRC_ALPHA)
//! v <x> <z> <u> <v> <r> <g> <b> <a>      a vertex in model units, colour 0..1
//! t <a> <b> <c>                          a triangle
//! ```
//! Parts are written multiply first, then additive, then the rest (the masks and reticles
//! over both), each group in the file's order.

use crate::Out;
use std::collections::BTreeMap;
use std::fmt::Write as _;

/// The factors of a part: (source, destination) as NiAlphaProperty numbers [documented:
/// nif.xml AlphaFlags bits 1-4 and 5-8]; an opaque shape draws as a plain blend.
fn factors(alpha: Option<(u16, u8)>) -> (u8, u8) {
    match alpha {
        Some((f, _)) if f & 1 != 0 => (((f >> 1) & 0xF) as u8, ((f >> 5) & 0xF) as u8),
        _ => (6, 7),
    }
}

pub fn cook(combat: &fnv_combat::CombatForms, out: &mut Out) -> String {
    let dir = out.dir.join("weapon").join("scopes");
    std::fs::create_dir_all(&dir).expect("weapon/scopes");
    let mut cooked: BTreeMap<String, bool> = BTreeMap::new();
    let mut list = String::new();
    let mut report = String::new();
    for (id, w) in &combat.weapons {
        let Some(m) = w.scope_nif.as_deref().filter(|m| !m.is_empty()) else { continue };
        let lower = m.replace('/', "\\").to_ascii_lowercase();
        let path = if lower.starts_with("meshes\\") { lower } else { format!("meshes{}{lower}", '\\') };
        let key = nvv_cook::hash_name(&path).replace(".dds", "");
        if !cooked.contains_key(&key) {
            let ok = cook_one(out, &path, &dir.join(format!("{key}.txt")), &mut report);
            cooked.insert(key.clone(), ok);
        }
        if cooked[&key] {
            let _ = writeln!(list, "{:08X} {key} {path}", id.0);
        }
    }
    std::fs::write(dir.join("list.txt"), &list).expect("scopes list");
    let _ = writeln!(report, "scopes: {} pictures, {} weapons", cooked.values().filter(|&&k| k).count(), list.lines().count());
    report
}

fn cook_one(out: &mut Out, path: &str, file: &std::path::Path, report: &mut String) -> bool {
    let Some(bytes) = out.vfs.read(path) else {
        let _ = writeln!(report, "  missing: {path}");
        return false;
    };
    let parts = match nvv_mesh::extract_overlay(&bytes, &out.schema) {
        Ok(p) => p,
        Err(e) => {
            let _ = writeln!(report, "  {path}: {e}");
            return false;
        }
    };
    let mut text = String::new();
    // The black bars: the widest opaque untextured shape (the mask) [weapon-scopes.md §3].
    let bars = parts
        .iter()
        .filter(|p| p.alpha.is_none() && p.texture.is_none())
        .flat_map(|p| p.positions.iter().map(|v| v[0].abs()))
        .fold(0.0f32, f32::max);
    if bars > 0.0 {
        let _ = writeln!(text, "bars {bars:.1}");
    }
    let group = |p: &nvv_mesh::OverlayPart| match factors(p.alpha) {
        (1, _) => 0, // ZERO source: multiply / darken
        (_, 0) => 1, // ONE destination: additive
        _ => 2,
    };
    let mut order: Vec<&nvv_mesh::OverlayPart> = parts.iter().collect();
    order.sort_by_key(|p| group(p));
    let mut shapes = 0;
    for p in order {
        let (src, dst) = factors(p.alpha);
        let tex = p.texture.as_deref().and_then(|t| out.texture(t));
        let _ = writeln!(text, "part {src} {dst} {} {}", tex.as_deref().unwrap_or("-"), p.name.replace(' ', "_"));
        for (k, v) in p.positions.iter().enumerate() {
            let uv = p.uvs.get(k).copied().unwrap_or([0.0, 0.0]);
            let c = match p.colors.get(k) {
                Some(c) => [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, c[3] as f32 / 255.0 * p.material[3]],
                None => p.material,
            };
            let _ = writeln!(text, "v {:.2} {:.2} {:.4} {:.4} {:.3} {:.3} {:.3} {:.3}", v[0], v[2], uv[0], uv[1], c[0], c[1], c[2], c[3]);
        }
        for t in p.indices.chunks_exact(3) {
            let _ = writeln!(text, "t {} {} {}", t[0], t[1], t[2]);
        }
        shapes += 1;
    }
    std::fs::write(file, text).expect("scope file");
    let _ = writeln!(report, "  {path}: {shapes} shapes, bars ±{bars:.0}");
    true
}
