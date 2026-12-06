//! `--objects`: the references that move in place, each drawn on its own from its model's
//! nodes and sequences (`nvv_cooked::objects`, `actors/objects.txt`), which the cell cook
//! then leaves out of its bake and collision (`nvv-cook --animated`):
//! - doors without a teleport whose model has Open and Close sequences that move its nodes
//!   (NVForever docs/spec-notes/doors.md §1: 1,844 such references in the masters);
//! - activators with Open and Close sequences (activated, they open like a door:
//!   NVForever `Game::set_ref_open`);
//! - the references scripts play animation groups on (`PlayGroup`: the object's own script,
//!   or a script naming the reference), whose model has a sequence that moves a shape
//!   (activators.md §5: traps, harvestable plants, fans, Helios One's reflectors).
//!
//! A sequence that moves no node (a material or visibility one: neon signs, the broc
//! flower's bud) gives no clip; an object all of whose sequences are such stays baked.
//! Except the parts a sequence fades out or hides whole (`NiAlphaController` on their
//! material, `NiVisController`): the harvestable plants' fruit (`nv_pricklypearcactus.nif`'s
//! Forward fades its five fruit to nothing, Backward brings them back). Their node is scaled
//! to nothing while hidden, in the sequence's clip (the Vita draws no material animation).

use crate::{short_hash, Out};
use fnv_esm::LoadOrder;
use fnv_sim::{FormId, FormStore};
use fnv_world::WorldIndex;
use nvv_cooked::actors::{AnimFile, Pose, SkeletonBone, SkeletonFile};
use nvv_cooked::objects::{flags, Kind, Obj, ObjModel, Objects, Seq};
use std::collections::{BTreeSet, HashMap, HashSet};

/// Object clips are sampled this many times a second (their sequences are short: a door's
/// Open 1 to 1.7 s, a bear trap's 0.1 s).
const FPS: f32 = 30.0;
/// Collision triangles kept per model (a mesh past it keeps its first ones).
const MAX_TRIS: usize = 4000;

/// The PlayGroup calls of the load order: the scripts that play a group on the object
/// carrying them, and the references named as the caller (`Ref.PlayGroup`).
fn playgroup_targets(lo: &LoadOrder, schema: &fnv_esm::Schema, _table: &fnv_script::FunctionTable) -> (HashSet<u32>, HashSet<u32>) {
    calls_on(lo, schema, &[0x1013])
}

/// The scripts that call one of `opcodes` on the object carrying them, and the references
/// named as the caller of one (`Ref.Func`).
pub fn calls_on(lo: &LoadOrder, schema: &fnv_esm::Schema, opcodes: &[u16]) -> (HashSet<u32>, HashSet<u32>) {
    let table = TABLE.get().expect("function table");
    calls_on_with(lo, schema, table, opcodes)
}

/// The function table, set by [`cook`].
static TABLE: std::sync::OnceLock<fnv_script::FunctionTable> = std::sync::OnceLock::new();

fn calls_on_with(lo: &LoadOrder, schema: &fnv_esm::Schema, table: &fnv_script::FunctionTable, opcodes: &[u16]) -> (HashSet<u32>, HashSet<u32>) {
    use fnv_script::ir::{Stmt, Token};
    let (units, _) = fnv_script::unit::read_load_order(lo, schema);
    let (mut own, mut named) = (HashSet::new(), HashSet::new());
    for u in &units {
        let d = fnv_script::decode(&u.bytes, table);
        let mut calls: Vec<Option<fnv_script::ir::RefIndex>> = Vec::new();
        let mut of = |c: &fnv_script::ir::Call| {
            if opcodes.contains(&c.opcode) {
                calls.push(c.on);
            }
        };
        d.program.walk(&mut |s| match s {
            Stmt::Call { call } => of(call),
            Stmt::Set { expr, .. } => expr.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) }),
            Stmt::If { arms, .. } => arms.iter().for_each(|a| a.cond.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) })),
            Stmt::Unmatched { cond: Some(e), .. } => e.0.iter().for_each(|t| if let Token::Call { call } = t { of(call) }),
            _ => {}
        });
        for on in calls {
            match (on.and_then(|r| u.slot(r)), &u.owner) {
                (Some(fnv_script::unit::RefSlot::Form(f)), _) => {
                    named.insert(f);
                }
                (None, fnv_script::unit::UnitOwner::Script { form }) if on.is_none() => {
                    own.insert(*form);
                }
                _ => {}
            }
        }
    }
    (own, named)
}

/// A SOUN by editor ID, for the sound keys of sequences (`Sound: <editor ID> [node]`).
fn sounds_by_edid(lo: &LoadOrder) -> HashMap<String, u32> {
    let mut out = HashMap::new();
    for (pi, recs) in lo.records.iter().enumerate() {
        for r in recs.iter().filter(|r| &r.header.sig == b"SOUN") {
            let Some(g) = lo.to_global(pi, r.header.form_id) else { continue };
            let Ok(subs) = r.subrecords() else { continue };
            if let Some(e) = subs.iter().find(|s| &s.sig == b"EDID") {
                let name: String = e.data.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect();
                out.insert(name.to_ascii_lowercase(), g);
            }
        }
    }
    out
}

/// A form a record's subrecord `sig` names (4 bytes, mapped into the load order).
fn form_field(lo: &LoadOrder, id: u32, sig: &[u8; 4]) -> u32 {
    let Some((pi, rec)) = fnv_world::fields::winner(lo, id) else { return 0 };
    let Ok(subs) = rec.subrecords() else { return 0 };
    subs.iter()
        .find(|s| &s.sig == sig && s.data.len() >= 4)
        .and_then(|s| lo.to_global(pi, u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]])))
        .unwrap_or(0)
}

/// Whether a part is shown, at a time into a sequence.
type Shown = Box<dyn Fn(f32) -> bool>;

/// The nodes sequence `s` shows and hides whole (their name, whether shown at a time): a
/// node all of whose shapes' material an `NiAlphaController` fades (shown above half
/// alpha), or that an `NiVisController` switches. A node holding another node, or a shape
/// left alone, is not taken (scaling it would hide those too).
fn fades(objects: &[fnv_nif::scene::SceneObject], dec: &fnv_nif::scene::Decoded, s: &fnv_nif::anim::Sequence) -> Vec<(String, Shown)> {
    use std::rc::Rc;
    let material = |block: usize| -> Option<i32> {
        dec.get(block as i32)?.refs("properties")?.iter().copied().find(|&p| p >= 0 && dec.is_a(p as usize, "NiMaterialProperty"))
    };
    let by_name = |n: &str| objects.iter().find(|o| o.name.as_deref() == Some(n));
    // Per shape block: whether shown at a time.
    let mut shapes: HashMap<usize, Rc<dyn Fn(f32) -> bool>> = HashMap::new();
    // Per node block (a NiVisController on a node).
    let mut nodes: Vec<(usize, Rc<dyn Fn(f32) -> bool>)> = Vec::new();
    for t in &s.tracks {
        let Some(target) = t.node_name.as_deref().and_then(by_name) else { continue };
        match (t.controller_type.as_deref(), &t.values, &t.bools) {
            (Some("NiAlphaController"), Some(v), _) if !target.is_node => {
                let Some(mat) = material(target.block) else { continue };
                let v = v.clone();
                let f: Rc<dyn Fn(f32) -> bool> = Rc::new(move |t| v.at(t).is_none_or(|a| a[0] >= 0.5));
                for o in objects.iter().filter(|o| !o.is_node && material(o.block) == Some(mat)) {
                    shapes.insert(o.block, f.clone());
                }
            }
            (Some("NiVisController"), _, Some(b)) => {
                let b = b.clone();
                let f: Rc<dyn Fn(f32) -> bool> = Rc::new(move |t| b.at(t).unwrap_or(true));
                if target.is_node {
                    nodes.push((target.block, f));
                } else {
                    shapes.insert(target.block, f);
                }
            }
            _ => {}
        }
    }
    let mut out: Vec<(String, Shown)> = Vec::new();
    let mut taken: HashSet<usize> = HashSet::new();
    for o in objects.iter().filter(|o| !o.is_node && shapes.contains_key(&o.block)) {
        let Some(parent) = o.parent.and_then(|p| objects.iter().find(|q| q.block == p)) else { continue };
        if parent.parent.is_none() || !taken.insert(parent.block) {
            continue;
        }
        let kids: Vec<&fnv_nif::scene::SceneObject> = parent.children.iter().filter_map(|c| objects.iter().find(|q| q.block == *c)).collect();
        if kids.iter().any(|k| k.is_node || !shapes.contains_key(&k.block)) {
            continue;
        }
        let Some(name) = parent.name.clone() else { continue };
        let fs: Vec<Rc<dyn Fn(f32) -> bool>> = kids.iter().map(|k| shapes[&k.block].clone()).collect();
        out.push((name, Box::new(move |t| fs.iter().any(|f| f(t)))));
    }
    for (block, f) in nodes {
        let Some(o) = objects.iter().find(|q| q.block == block) else { continue };
        if o.parent.is_none() || !taken.insert(block) {
            continue;
        }
        if let Some(name) = o.name.clone() {
            out.push((name, Box::new(move |t| f(t))));
        }
    }
    out
}

/// What a model offers: (has Open and Close that move it, the names of its sequences
/// that move a shape or show and hide one whole).
struct Look {
    door: bool,
    moving: Vec<String>,
}

fn look(out: &mut Out, path: &str) -> Option<Look> {
    let bytes = out.vfs.read(path)?;
    let file = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)).ok()?;
    let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &out.schema);
    let anim = fnv_collide::anim::ModelAnim::new(&file, &dec);
    if anim.sequences.is_empty() {
        return Some(Look { door: false, moving: Vec::new() });
    }
    let shapes: Vec<usize> = fnv_nif::scene::scene_objects(&file, &dec).iter().filter(|o| !o.is_node).map(|o| o.block).collect();
    let moved = shapes.iter().any(|&b| anim.moves_block(b));
    let mut moving: Vec<String> = if moved { anim.sequences.iter().filter(|s| s.drives_nodes()).map(|s| s.name.clone()).collect() } else { Vec::new() };
    let objects = fnv_nif::scene::scene_objects(&file, &dec);
    for s in fnv_nif::anim::sequences(&file, &dec) {
        if let Some(n) = s.name.clone().filter(|n| !moving.contains(n) && !fades(&objects, &dec, &s).is_empty()) {
            moving.push(n);
        }
    }
    Some(Look { door: moved && anim.door().is_some(), moving })
}

fn pose_of(t: &fnv_nif::scene::Transform) -> Pose {
    Pose { t: t.translation, q: crate::quat(&t.rotation), s: t.scale }
}

/// Cooks one model: its skeleton, model, clips and collision (None when it gives nothing
/// to draw).
fn cook_model(out: &mut Out, path: &str, edids: &HashMap<String, u32>, sounds: &mut BTreeSet<u32>) -> Option<ObjModel> {
    cook_model_with(out, path, edids, sounds, false)
}

/// [`cook_model`]; `root_tracks`: a sequence's track on the root node is kept (a model shown
/// on its own, not placed: the lockpicking screen's bobby pin, whose root is the pin).
fn cook_model_with(out: &mut Out, path: &str, edids: &HashMap<String, u32>, sounds: &mut BTreeSet<u32>, root_tracks: bool) -> Option<ObjModel> {
    let bytes = out.vfs.read(path)?;
    let (sk, shapes, bone_of) = nvv_mesh::actor::object_parts(&bytes, &out.schema).ok()?;
    if shapes.is_empty() {
        return None;
    }
    let key = short_hash(&format!("obj|{path}"));
    let skeleton = format!("{key}.nvb");
    let file = SkeletonFile { bones: sk.bones.iter().map(|b| SkeletonBone { name: b.name.clone(), parent: b.parent.map(|p| p as u16), bind: pose_of(&b.local) }).collect() };
    out.write("skeletons", &skeleton, &file.to_packed());
    let model = out.write_model(&format!("obj|{path}"), &sk, &shapes)?;
    let (mut min, mut max) = ([f32::MAX; 3], [f32::MIN; 3]);
    for s in &shapes {
        for p in &s.positions {
            for k in 0..3 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
    }
    let nif = fnv_nif::file::NifFile::parse(&bytes, Some(&out.schema)).ok()?;
    let dec = fnv_nif::scene::Decoded::new(&nif, &bytes, &out.schema);
    let mut seqs = Vec::new();
    let objects = fnv_nif::scene::scene_objects(&nif, &dec);
    for s in fnv_nif::anim::sequences(&nif, &dec) {
        let Some(name) = s.name.clone().filter(|n| !n.trim().is_empty()) else { continue };
        let len = Some(s.stop_time - s.start_time).filter(|l| l.is_finite()).unwrap_or(0.0).max(0.0);
        // The bones its transform tracks key; the root's own transform is the placement's
        // (NVForever: a track on the root node is not applied).
        let mut bones: Vec<u16> = Vec::new();
        let mut tracks: Vec<Option<fnv_nif::anim::TransformTrack>> = Vec::new();
        for t in &s.tracks {
            let (Some(n), fnv_nif::anim::TrackData::Transform(tt)) = (&t.node_name, &t.data) else { continue };
            let Some(&b) = sk.by_name.get(n) else { continue };
            if (sk.bones[b].parent.is_none() && !root_tracks) || bones.contains(&(b as u16)) {
                continue;
            }
            bones.push(b as u16);
            tracks.push(Some(tt.clone()));
        }
        // The nodes it fades out or hides whole: scaled to nothing while hidden.
        let mut shown: Vec<Option<Shown>> = (0..bones.len()).map(|_| None).collect();
        for (n, f) in fades(&objects, &dec, &s) {
            let Some(&b) = sk.by_name.get(&n) else { continue };
            if sk.bones[b].parent.is_none() {
                continue;
            }
            match bones.iter().position(|&x| x == b as u16) {
                Some(k) => shown[k] = Some(f),
                None => {
                    bones.push(b as u16);
                    tracks.push(None);
                    shown.push(Some(f));
                }
            }
        }
        let n = ((len * FPS).round() as usize).max(1) + 1;
        let mut frames: Vec<Vec<Pose>> = Vec::with_capacity(n);
        let mut moves = vec![false; bones.len()];
        for f in 0..n {
            let t = s.start_time + (f as f32 / FPS).min(len);
            let row: Vec<Pose> = bones
                .iter()
                .zip(&tracks)
                .enumerate()
                .map(|(k, (&b, tt))| {
                    let bind = pose_of(&sk.bones[b as usize].local);
                    let mut p = match tt {
                        Some(tt) => Pose {
                            t: tt.translation.sample(t).unwrap_or(bind.t),
                            q: tt.rotation_at(t).unwrap_or(bind.q),
                            s: tt.scale.sample(t).map(|[v]| v).filter(|v| v.is_finite()).unwrap_or(bind.s),
                        },
                        None => bind,
                    };
                    if shown[k].as_ref().is_some_and(|f| !f(t)) {
                        p.s = 0.0;
                    }
                    let dq = (p.q[0] * bind.q[0] + p.q[1] * bind.q[1] + p.q[2] * bind.q[2] + p.q[3] * bind.q[3]).abs();
                    if p.t.iter().zip(bind.t).any(|(a, b)| (a - b).abs() > 0.01) || dq < 0.99999 || (p.s - bind.s).abs() > 1e-3 {
                        moves[k] = true;
                    }
                    p
                })
                .collect();
            frames.push(row);
        }
        let moved: Vec<u16> = bones.iter().zip(&moves).filter(|(_, m)| **m).map(|(b, _)| *b).collect();
        let clip = (!moved.is_empty()).then(|| {
            let name = format!("{}.nvk", short_hash(&format!("{path}|{name}")));
            out.write("anims", &name, &AnimFile { fps: FPS, bones: bones.clone(), frames }.to_packed());
            name
        });
        let keyed: Vec<(f32, u32)> = s
            .text_keys
            .iter()
            .filter_map(|(t, k)| {
                let id = *edids.get(&fnv_collide::anim::AnimSequence::sound_of(k)?.to_ascii_lowercase())?;
                Some(((t - s.start_time).clamp(0.0, len), id))
            })
            .collect();
        sounds.extend(keyed.iter().map(|k| k.1));
        seqs.push(Seq { name, clip, length: fnv_collide::anim::sequence_end(s.start_time, s.stop_time, &s.text_keys), clamp: s.cycle_type == 2, moves: moved, sounds: keyed });
    }
    if seqs.iter().all(|s| s.clip.is_none()) {
        return None;
    }
    // Collision under its nodes, in each node's space.
    let mut colls: Vec<(u16, Vec<nvv_cooked::objects::Tri>)> = Vec::new();
    let mut total = 0usize;
    let (objects, _) = fnv_collide::nif::collision_objects(&nif, &dec);
    for o in &objects {
        let Some(&b) = bone_of.get(&o.node_block) else { continue };
        let mut tris = nvv_cook::collision::body_triangles(o);
        tris.truncate(MAX_TRIS.saturating_sub(total));
        total += tris.len();
        if tris.is_empty() {
            continue;
        }
        match colls.iter_mut().find(|c| c.0 == b as u16) {
            Some(c) => c.1.extend(tris),
            None => colls.push((b as u16, tris)),
        }
    }
    out.bump("object models");
    Some(ObjModel { key, skeleton, model, min, max, seqs, colls })
}

/// Cooks `actors/objects.txt` (and `sound/object_sounds.txt`, the doors' and the
/// sequences' sounds); returns a summary.
#[allow(clippy::too_many_arguments)]
pub fn cook(lo: &LoadOrder, schema: &fnv_esm::Schema, ix: &WorldIndex, forms: &FormStore, interiors: &HashSet<u32>, worlds: &[u32], out: &mut Out, table: &fnv_script::FunctionTable) -> String {
    let _ = TABLE.set(table.clone());
    let (own_scripts, named) = playgroup_targets(lo, schema, table);
    // The references scripts disable or enable (`actors/script_toggled.txt`): drawn on their
    // own (`nvv-actors --loose`), out of the cells' bake (`nvv-cook --animated`).
    {
        let ops: Vec<u16> = ["Disable", "Enable", "MarkForDelete"].iter().filter_map(|n| table.by_name(n)).collect();
        let (own, named) = calls_on(lo, schema, &ops);
        let mut bases: HashSet<u32> = forms.bases.values().filter(|b| b.script.is_some_and(|s| own.contains(&s.0))).map(|b| b.id.0).collect();
        // The destructible objects too (`nvv-actors --destruct`): the game swaps or takes them away.
        bases.extend(crate::destruct::bases(lo, forms).keys().copied());
        let st = nvv_cooked::loose::ScriptToggled { refs: named, bases };
        std::fs::create_dir_all(out.dir.join(nvv_cooked::actors::ACTOR_DIR)).expect("actors dir");
        std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("script_toggled.txt"), st.write()).expect("script_toggled.txt");
        println!("script toggled: {} references named, {} bases whose script does it ({:?})", st.refs.len(), st.bases.len(), ops);
    }
    let own_bases: HashSet<u32> = forms.bases.values().filter(|b| b.script.is_some_and(|s| own_scripts.contains(&s.0))).map(|b| b.id.0).collect();
    let edids = sounds_by_edid(lo);
    let mut sounds: BTreeSet<u32> = BTreeSet::new();
    let mut refs: Vec<(u32, u32)> = ix.refs.iter().filter(|(_, e)| &e.sig == b"REFR").map(|(&r, e)| (r, e.cell)).collect();
    refs.sort();
    let mut looks: HashMap<String, Option<Look>> = HashMap::new();
    let mut models: HashMap<String, Option<usize>> = HashMap::new();
    let mut set = Objects::default();
    let mut counts: HashMap<&'static str, usize> = HashMap::new();
    for (r, cell) in refs {
        let Some(c) = ix.cells.get(&cell) else { continue };
        let place = match c.world {
            Some(w) if worlds.contains(&w) => format!("W{w:08X}"),
            None if interiors.contains(&cell) => format!("I{cell:08X}"),
            _ => continue,
        };
        let Some(p) = fnv_world::placed::placement(lo, schema, r) else { continue };
        let Some(base) = p.base else { continue };
        if p.deleted() || p.primitive {
            continue;
        }
        let Some(sig) = forms.sig(FormId(base)) else { continue };
        let targeted = named.contains(&r) || own_bases.contains(&base);
        let candidate = match &sig {
            b"DOOR" => !p.teleport,
            b"ACTI" => true,
            b"STAT" | b"MSTT" | b"CONT" => targeted,
            _ => false,
        };
        if !candidate {
            continue;
        }
        let Some(modl) = crate::loose::model_path(lo, base, sig) else { continue };
        let path = format!("meshes\\{}", modl.to_ascii_lowercase().replace('/', "\\"));
        if !path.ends_with(".nif") || nvv_cook::is_marker_model(&path) {
            continue;
        }
        let l = looks.entry(path.clone()).or_insert_with(|| look(out, &path));
        let Some(l) = l.as_ref() else { continue };
        let kind = match &sig {
            b"DOOR" if l.door => Kind::Door,
            b"DOOR" => continue,
            b"ACTI" if l.door => Kind::Activator,
            _ if targeted && !l.moving.is_empty() => Kind::Group,
            _ => continue,
        };
        let m = match models.get(&path) {
            Some(m) => *m,
            None => {
                let m = cook_model(out, &path, &edids, &mut sounds).map(|m| {
                    set.models.push(m);
                    set.models.len() - 1
                });
                models.insert(path.clone(), m);
                m
            }
        };
        let Some(model) = m else {
            *counts.entry("without a usable model").or_default() += 1;
            continue;
        };
        let off = p.initially_disabled();
        let parent_off = p.enable_parent.map(|(parent, opposite)| {
            let off = fnv_world::placed::placement(lo, schema, parent).is_some_and(|q| q.initially_disabled());
            off != opposite
        });
        let mut f = 0;
        if off || parent_off.unwrap_or(false) {
            f |= flags::HIDDEN;
        }
        if p.enable_parent.is_some() {
            f |= flags::TOGGLED;
        }
        if p.open_by_default {
            f |= flags::OPEN;
        }
        let (open_sound, close_sound) = if kind == Kind::Door { (form_field(lo, base, b"SNAM"), form_field(lo, base, b"ANAM")) } else { (0, 0) };
        sounds.extend([open_sound, close_sound].into_iter().filter(|&s| s != 0));
        let name = forms.get(FormId(base)).and_then(|f| f.name.clone()).map(|n| n.trim().to_string()).unwrap_or_default();
        *counts.entry(match kind {
            Kind::Door => "doors",
            Kind::Activator => "activators that open",
            Kind::Group => "objects scripts animate",
        }).or_default() += 1;
        set.objs.push(Obj {
            form_id: r,
            base,
            place,
            pos: p.position,
            rot: p.rotation,
            scale: if p.scale > 0.0 && p.scale.is_finite() { p.scale } else { 1.0 },
            model,
            kind,
            flags: f,
            open_sound,
            close_sound,
            name,
        });
    }
    std::fs::create_dir_all(out.dir.join(nvv_cooked::actors::ACTOR_DIR)).expect("actors dir");
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("objects.txt"), set.write()).expect("objects.txt");
    // Their sounds, as the scripts' (`sound/object_sounds.txt`).
    let listing = out.vfs.list("sound\\");
    let mut cache: HashMap<u32, Option<String>> = HashMap::new();
    let mut text = String::new();
    for &s in &sounds {
        if let Some(line) = crate::sound_files(lo, out, s, &mut cache, &listing) {
            text.push_str(&format!("{s:08X} {line}\n"));
        }
    }
    std::fs::create_dir_all(out.dir.join("sound")).expect("sound folder");
    std::fs::write(out.dir.join("sound").join("object_sounds.txt"), &text).expect("object_sounds.txt");
    let mut c: Vec<_> = counts.into_iter().collect();
    c.sort();
    format!(
        "objects: {} placed ({}), {} models, {} sounds of {} named; PlayGroup: {} scripts on their own object, {} references named",
        set.objs.len(),
        c.iter().map(|(k, v)| format!("{v} {k}")).collect::<Vec<_>>().join(", "),
        set.models.len(),
        text.lines().count(),
        sounds.len(),
        own_scripts.len(),
        named.len()
    )
}

/// The lockpicking screen's two models [NVForever lockpicking.md §2.1]: the lock (plate,
/// cylinder and screwdriver) and the bobby pin, each with its nodes and its sequences
/// (`Forward`, `Backward`, `Left`), written as `actors/lockpick.txt` in the objects'
/// format (the lock's model first, then the pin's; no placed objects).
pub const LOCK_MODEL: &str = r"meshes\terminals\lockinterface01.nif";
pub const PIN_MODEL: &str = r"meshes\terminals\bobbypin01.nif";

pub fn cook_lockpick(out: &mut Out) -> String {
    let mut sounds = BTreeSet::new();
    let none = HashMap::new();
    let mut set = Objects::default();
    for path in [LOCK_MODEL, PIN_MODEL] {
        match cook_model_with(out, path, &none, &mut sounds, true) {
            Some(m) => set.models.push(m),
            None => return format!("lockpick: {path} gave nothing to draw"),
        }
    }
    let lines: Vec<String> = set.models.iter().map(|m| format!("{} ({})", m.key, m.seqs.iter().map(|s| format!("{} {:.2} s{}", s.name, s.length, if s.clip.is_some() { "" } else { " no clip" })).collect::<Vec<_>>().join(", "))).collect();
    out.write("", "lockpick.txt", set.write().as_bytes());
    format!("lockpick: lock {}; pin {}", lines[0], lines[1])
}
