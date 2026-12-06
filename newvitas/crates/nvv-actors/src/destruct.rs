//! `--destruct`: destructible objects (DEST on a base: stages that explode, burn, disable, or
//! swap the model for a hulk, NVForever `Game::damage_object`). The cook:
//! - lists the bases whose stages matter (`bases`), which `--objects` adds to the toggled
//!   references (`actors/script_toggled.txt`): their references are drawn on their own, out of
//!   the cells' bake, so the game can swap or take them away;
//! - cooks every replacement model (DMDL) those stages name as a model of its own, and writes
//!   `actors/destroyed.txt` (`<path lowercased, backslashes> <cooked model>` a line), which the
//!   game reads to draw a destroyed object's hulk.

use crate::Out;
use fnv_esm::LoadOrder;
use fnv_sim::{FormId, FormStore};
use fnv_world::WorldIndex;
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// One DSTD stage.
#[derive(Clone, Debug, Default)]
pub struct Stage {
    pub index: u8,
    pub flags: u8,
    pub self_damage: i32,
    pub explosion: u32,
    pub debris: u32,
    pub model: Option<String>,
}

fn u32_at(d: &[u8], at: usize) -> u32 {
    d.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The destruction stages of base `base`, when it has DEST.
pub fn read_def(lo: &LoadOrder, base: u32) -> Option<Vec<Stage>> {
    let (_, rec) = fnv_world::fields::winner(lo, base)?;
    let subs = rec.subrecords().ok()?;
    let mut have = false;
    let mut out: Vec<Stage> = Vec::new();
    for s in &subs {
        match &s.sig {
            b"DEST" => have = true,
            b"DSTD" if have => out.push(Stage { index: s.data.get(1).copied().unwrap_or(0), flags: s.data.get(3).copied().unwrap_or(0), self_damage: u32_at(&s.data, 4) as i32, explosion: u32_at(&s.data, 8), debris: u32_at(&s.data, 12), model: None }),
            b"DMDL" if have => {
                let m: String = s.data.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect();
                if let (Some(last), false) = (out.last_mut(), m.trim().is_empty()) {
                    last.model = Some(m.trim().to_string());
                }
            }
            _ => {}
        }
    }
    have.then_some(out)
}

/// Whether the stages change what is seen or happens: an explosion, a replacement model, the
/// object disabled or destroyed.
pub fn matters(stages: &[Stage]) -> bool {
    stages.iter().any(|s| s.explosion != 0 || s.model.is_some() || s.flags & 6 != 0)
}

/// The bases drawn on their own because their destruction matters: movable statics,
/// activators and junk (containers, doors, furniture and terminals stay as they are).
pub fn bases(lo: &LoadOrder, forms: &FormStore) -> BTreeMap<u32, Vec<Stage>> {
    let mut out = BTreeMap::new();
    for b in forms.bases.values() {
        if !(&b.sig == b"MSTT" || &b.sig == b"ACTI" || &b.sig == b"MISC") {
            continue;
        }
        if let Some(stages) = read_def(lo, b.id.0).filter(|s| matches(s)) {
            out.insert(b.id.0, stages);
        }
    }
    out
}

fn matches(s: &[Stage]) -> bool {
    matters(s)
}

/// Cooks `actors/destroyed.txt` and reports how many references are destructible.
pub fn cook(lo: &LoadOrder, schema: &fnv_esm::Schema, ix: &WorldIndex, forms: &FormStore, interiors: &HashSet<u32>, worlds: &[u32], out: &mut Out) -> String {
    let found = bases(lo, forms);
    let mut paths: BTreeSet<String> = BTreeSet::new();
    for stages in found.values() {
        paths.extend(stages.iter().filter_map(|s| s.model.clone()));
    }
    let mut text = String::new();
    let (mut n, mut missing) = (0, 0);
    for p in &paths {
        match crate::weapon::model_with_bounds(out, p, crate::weapon::Glow::None) {
            Ok((model, ..)) => {
                text += &format!("{} {model}\n", p.to_ascii_lowercase().replace('/', "\\"));
                n += 1;
            }
            Err(_) => missing += 1,
        }
    }
    std::fs::create_dir_all(out.dir.join(nvv_cooked::actors::ACTOR_DIR)).expect("actors dir");
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("destroyed.txt"), &text).expect("destroyed.txt");
    // How many placed references that is, and in how many cells.
    let (mut refs, mut cells) = (0usize, BTreeSet::new());
    for (&r, e) in ix.refs.iter().filter(|(_, e)| &e.sig == b"REFR") {
        let Some(c) = ix.cells.get(&e.cell) else { continue };
        if !(c.world.is_some_and(|w| worlds.contains(&w)) || (c.world.is_none() && interiors.contains(&e.cell))) {
            continue;
        }
        let Some(p) = fnv_world::placed::placement(lo, schema, r) else { continue };
        if p.base.is_some_and(|b| found.contains_key(&b)) {
            refs += 1;
            cells.insert(e.cell);
        }
    }
    let _ = FormId(0);
    // Their references are drawn on their own (`--loose`), out of the bake (`nvv-cook --animated`).
    let mut st = nvv_cooked::loose::ScriptToggled::load(&out.dir);
    let before = st.bases.len();
    st.bases.extend(found.keys().copied());
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("script_toggled.txt"), st.write()).expect("script_toggled.txt");
    println!("script toggled: {} bases now ({} destructible ones added)", st.bases.len(), st.bases.len() - before);
    format!("destructibles: {} bases matter, {refs} placed references in {} cells; {n} replacement models cooked ({missing} unusable)", found.len(), cells.len())
}
