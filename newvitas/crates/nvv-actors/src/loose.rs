//! `--loose`: the loose objects of the Mojave and the cooked interiors (`nvv_cooked::loose`)
//! to `actors/loose.txt`, each with its model cooked on its own (`actors/models`), which the
//! cell cook leaves out of its bake by the same rule: items the player takes with
//! Activate, and references whose collision is one dynamic body (held, dropped, thrown).

use crate::{weapon, Out};
use fnv_esm::LoadOrder;
use fnv_sim::{FormId, FormStore};
use fnv_world::WorldIndex;
use nvv_cooked::loose::{kind, Bodies, Loose};
use std::collections::{HashMap, HashSet};

/// The model path a base form is drawn with in the world (`MODL`; an armour's `MOD2`, its
/// male world model, as the cell cook's `nvv_esm::typed` model rule; a weapon without
/// `MODL`, worn on the hands, its `MOD4` world object: brass knuckles, gauntlets).
pub(crate) fn model_path(lo: &LoadOrder, base: u32, sig: [u8; 4]) -> Option<String> {
    let (_, rec) = fnv_world::fields::winner(lo, base)?;
    let subs = rec.subrecords().ok()?;
    let path = |want: &[u8; 4]| {
        let s = subs.iter().find(|s| &s.sig == want)?;
        let m: String = s.data.split(|&b| b == 0).next()?.iter().map(|&b| b as char).collect();
        let m = m.trim().to_string();
        (!m.is_empty()).then_some(m)
    };
    match &sig {
        b"ARMO" => path(b"MOD2"),
        b"WEAP" => path(b"MODL").or_else(|| path(b"MOD4")),
        _ => path(b"MODL"),
    }
}

/// A model's collision as counted for loose objects, and its dynamic body's mass.
fn bodies(out: &mut Out, path: &str) -> (Bodies, f32) {
    let Some(bytes) = out.vfs.read(path) else { return (Bodies::default(), 0.0) };
    let Ok(file) = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)) else { return (Bodies::default(), 0.0) };
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
    let (objects, _) = fnv_collide::nif::collision_objects(&file, &dec);
    let dynamic: Vec<&fnv_collide::shape::CollisionObject> = objects.iter().filter(|o| o.motion == fnv_collide::shape::Motion::Dynamic && o.layer as i64 != nvv_cooked::loose::LAYER_NONCOLLIDABLE).collect();
    let mass = dynamic.first().map_or(0.0, |o| o.mass).max(0.0);
    (Bodies { dynamic: dynamic.len(), other: objects.len() - dynamic.len() }, if mass.is_finite() { mass } else { 0.0 })
}

/// Cooks `actors/loose.txt`; returns a summary.
pub fn cook(lo: &LoadOrder, schema: &fnv_esm::Schema, ix: &WorldIndex, forms: &FormStore, interiors: &HashSet<u32>, worlds: &[u32], out: &mut Out) -> String {
    let mut refs: Vec<(u32, u32)> = ix.refs.iter().filter(|(_, e)| &e.sig == b"REFR").map(|(&r, e)| (r, e.cell)).collect();
    refs.sort();
    // Those scripts disable or enable (`nvv-actors --objects` writes the list).
    let scripted = nvv_cooked::loose::ScriptToggled::load(&out.dir);
    // Per model path: its collision counts and mass, and its cooked model with its bounds.
    let mut counted: HashMap<String, (Bodies, f32)> = HashMap::new();
    let mut cooked: HashMap<String, Option<(String, [f32; 3], [f32; 3])>> = HashMap::new();
    let mut text = String::new();
    let (mut items, mut held, mut disabled, mut no_model, mut fixed_n) = (0, 0, 0, 0, 0);
    for (r, cell) in refs {
        let Some(c) = ix.cells.get(&cell) else { continue };
        let place = match c.world {
            Some(w) if worlds.contains(&w) => format!("W{w:08X}"),
            None if interiors.contains(&cell) => format!("I{cell:08X}"),
            _ => continue,
        };
        let Some(p) = fnv_world::placed::placement(lo, schema, r) else { continue };
        let Some(base) = p.base else { continue };
        if p.flags & fnv_world::placed::ref_flags::DELETED != 0 {
            continue;
        }
        let Some(sig) = forms.sig(FormId(base)) else { continue };
        if nvv_cooked::loose::NEVER_LOOSE.contains(&sig) {
            continue;
        }
        let Some(modl) = model_path(lo, base, sig) else { continue };
        let path = format!("meshes\\{}", modl.to_ascii_lowercase().replace('/', "\\"));
        if path.ends_with(".spt") || nvv_cook::is_marker_model(&path) {
            continue;
        }
        let (b, mass) = *counted.entry(path.clone()).or_insert_with(|| bodies(out, &path));
        let posed = fnv_world::xrgd::stored(lo, r).is_some();
        let off = p.flags & fnv_world::placed::ref_flags::INITIALLY_DISABLED != 0;
        // Shown and hidden by the game (initially disabled, or following an enable parent):
        // drawn here, out of its cell's bake (`nvv_cooked::loose::toggled`).
        let switched = nvv_cooked::loose::toggled(sig, off, p.enable_parent.is_some() || scripted.has(r, base));
        let (item, holdable, fixed) = match kind(sig, b, posed) {
            Some((item, holdable)) => (item, holdable, false),
            None if switched && !posed => (false, false, true),
            None => continue,
        };
        // Hidden at the start: its own flag, or its parent's state (the opposite of it when
        // the reference follows the parent the other way round).
        let parent_off = p.enable_parent.map(|(parent, opposite)| {
            let off = fnv_world::placed::placement(lo, schema, parent).is_some_and(|q| q.flags & fnv_world::placed::ref_flags::INITIALLY_DISABLED != 0);
            off != opposite
        });
        let hidden = off || parent_off.unwrap_or(false);
        let model = cooked.entry(path.clone()).or_insert_with(|| weapon::model_with_bounds(out, &modl, weapon::Glow::None).ok()).clone();
        let Some((model, min, max)) = model else {
            no_model += 1;
            continue;
        };
        let centre = [(min[0] + max[0]) * 0.5, (min[1] + max[1]) * 0.5, (min[2] + max[2]) * 0.5];
        let half = [((max[0] - min[0]) * 0.5).max(0.5), ((max[1] - min[1]) * 0.5).max(0.5), ((max[2] - min[2]) * 0.5).max(0.5)];
        // Its shown name; none (`-`) for a nameless one (an editor ID is not shown text).
        let name = forms.get(FormId(base)).and_then(|f| f.name.clone()).map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| "-".into());
        let l = Loose {
            form_id: r,
            base,
            place,
            pos: p.position,
            rot: p.rotation,
            scale: if p.scale > 0.0 && p.scale.is_finite() { p.scale } else { 1.0 },
            model: Some(model),
            mass: if fixed { 0.0 } else { mass },
            centre,
            half,
            item,
            holdable,
            disabled: hidden,
            fixed,
            name,
        };
        text += &l.line();
        text.push('\n');
        items += item as usize;
        held += holdable as usize;
        disabled += hidden as usize;
        fixed_n += fixed as usize;
    }
    std::fs::create_dir_all(out.dir.join(nvv_cooked::actors::ACTOR_DIR)).expect("actors dir");
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("loose.txt"), &text).expect("loose.txt");
    format!(
        "loose: {} objects ({items} taken with Activate, {held} that can be held, {fixed_n} shown and hidden by the game, {disabled} hidden at the start), {} models, {no_model} without a usable model",
        text.lines().count(),
        cooked.values().filter(|m| m.is_some()).count()
    )
}
