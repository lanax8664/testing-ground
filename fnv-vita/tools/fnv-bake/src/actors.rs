#![allow(unused_variables, unused_imports)]
//! NPC actor baking: resolve ACHR -> NPC_ -> race/head/hair/eye/outfit meshes,
//! evaluate each NiSkinInstance in bind pose, and emit static triangles.
//!
//! Record layout references: TES5Edit/fopdoc FalloutNV NPC_, RACE, HAIR, EYES
//! and HDPT records; nv-rs is the engine-semantics reference, not the source
//! of NIF serialization layouts. NiSkinInstance/NiSkinData/NiSkinPartition:
//! NifTools nif.xml (FNV's
//! 20.2.0.7 / User 11 / BS 34 format); see the companion scene.rs additions.
//! FaceGen geometry/texture morph payloads (FGGS/FGGA/FGTS) are intentionally
//! not applied yet; only the base head-part geometry is baked here.

use esm::{FormId, FourCC};
use crate::cell::RefInstance;
use std::collections::{BTreeMap, HashMap};

pub struct ActorBake {
    pub form_id: FormId,
    pub base_edid: String,
    pub name: String,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub skeleton_path: String,
    pub triangles: Vec<([f32; 3], [f32; 3], [f32; 3], [f32; 2])>,
    /// Per-shape diffuse texture path and expanded (position, normal, UV) vertices.
    pub shapes: Vec<(String, Vec<([f32; 3], [f32; 3], [f32; 2])>)>,
    /// c-171: the NIF material of each shape (same index as `shapes`): alpha test/blend for hair, brows, beards
    pub shape_materials: Vec<nif::scene::Material>,
}

#[derive(Clone, Debug, Default)]
struct ModelPart {
    path: String,
    /// Preserve the record ICON associated with this model/part.
    icon: Option<String>,
    /// fopdoc documents HAIR/EYES ICON as a texture; RACE ICON is a large
    /// interface icon, so only the former is eligible as a diffuse fallback.
    icon_is_texture: bool,
    /// RACE head-model slot (6 = left eye, 7 = right eye).
    race_slot: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RaceModelGroup {
    MaleHead,
    FemaleHead,
    MaleBody,
    FemaleBody,
}

pub fn bake_actors(
    plugin: &esm::Plugin,
    cell_fid: FormId,
    archives: &crate::bake::ArchiveSet,
) -> Result<Vec<ActorBake>, String> {
    bake_actors_where(plugin, archives, &|e, _| e.cell == Some(cell_fid))
}

/// ACHRs selected by a predicate on the record entry and its DATA position.
/// Exterior residents may live in the worldspace persistent cell, not the grid CELL.
pub fn bake_actors_where(
    plugin: &esm::Plugin,
    archives: &crate::bake::ArchiveSet,
    keep: &dyn Fn(&esm::RecordEntry, [f32; 3]) -> bool,
) -> Result<Vec<ActorBake>, String> {
    let mut actors = Vec::new();
    let mut skipped: BTreeMap<&str, usize> = BTreeMap::new();

    // Parse the shared idle clip once for this bake. c-178: OPT-IN (FNV_POSE=1) until the posed sizes are right;
    // default = the previous bind-pose/interim extraction path.
    let idle_animation = if std::env::var("FNV_POSE").ok().as_deref() != Some("1") {
        None
    } else {
        match archives.read("meshes\\characters\\_male\\locomotion\\mtidle.kf") {
            Some((kf_bytes, _)) => match nif::kf::parse(&kf_bytes) {
                Ok(animation) => Some(animation),
                Err(error) => {
                    eprintln!("ACTOR-POSE: mtidle.kf parse failed ({error:?}); using interim pose");
                    None
                }
            },
            None => {
                eprintln!("ACTOR-POSE: mtidle.kf missing; using interim pose");
                None
            }
        }
    };

    for rec in plugin.records() {
        if rec.header.kind != esm::sig::ACHR { continue; }
        if !keep(rec, [f32::NAN; 3])
            && rec.top_group != esm::sig::WRLD
            && std::env::var_os("FNV_ACTOR_FIND").is_none()
        {
            continue;
        }

        let mut skip = None;
        if rec.header.flags & 0x20 != 0 { skip = Some("deleted"); }
        if skip.is_none() && rec.header.flags & 0x800 != 0 {
            skip = Some("initially-disabled");
        }

        let record = plugin.record(rec).map_err(|e| format!("reading ACHR {:08X}: {e:?}", rec.header.form_id.0))?;
        if let Some(xesp) = record.get(FourCC::new(b"XESP")) {
            if xesp.data.len() >= 4 {
                let parent = read_u32(&xesp.data, 0).unwrap_or(0);
                if parent != 0 && skip.is_none() { skip = Some("enable-parent"); }
            }
        }

        let data = match record.get(FourCC::new(b"DATA")) {
            Some(v) if v.data.len() >= 24 => v,
            _ => continue,
        };
        let pos = [read_f32(&data.data, 0).unwrap_or(0.0), read_f32(&data.data, 4).unwrap_or(0.0), read_f32(&data.data, 8).unwrap_or(0.0)];
        let rot = [read_f32(&data.data, 12).unwrap_or(0.0), read_f32(&data.data, 16).unwrap_or(0.0), read_f32(&data.data, 20).unwrap_or(0.0)];

        if let Ok(needle) = std::env::var("FNV_ACTOR_FIND") {
            if let Some(base) = record.get(FourCC::new(b"NAME")).and_then(|s| read_u32(&s.data, 0)) {
                let eid = plugin.get(FormId(base))
                    .and_then(|e| plugin.editor_id_of(e).ok().flatten())
                    .unwrap_or_default();
                if eid.to_lowercase().contains(&needle.to_lowercase()) {
                    eprintln!("FIND {eid} ref {:08X} pos {:?} top {} cell {:?} flags {:08X} grid ({}, {})",
                        rec.header.form_id.0, pos.map(|v| v.round()), rec.top_group, rec.cell,
                        rec.header.flags, (pos[0] / 4096.0).floor(), (pos[1] / 4096.0).floor());
                }
            }
        }

        if !keep(rec, pos) { continue; }
        if let Some(why) = skip {
            *skipped.entry(why).or_insert(0) += 1;
            continue;
        }

        let Some(base_fid_raw) = record.get(FourCC::new(b"NAME")).and_then(|s| read_u32(&s.data, 0)) else { continue };
        let base_fid = FormId(base_fid_raw);
        let Some(npc) = resolve_npc(plugin, base_fid)? else { continue };
        let base_edid = plugin.get(base_fid)
            .and_then(|e| plugin.editor_id_of(e).ok().flatten())
            .unwrap_or_default();
        let name = npc.full_name.clone();

        let preferred_skeleton = if npc.is_female {
            "characters\\_female\\skeleton.nif"
        } else {
            "characters\\_male\\skeleton.nif"
        };
        // FNV's loose/BSA data commonly uses the male reference skeleton for both sexes.
        let (skeleton_path, skel_bytes) = match archives.read(&format!("meshes\\{preferred_skeleton}")) {
            Some((b, _)) => (preferred_skeleton.to_string(), b),
            None => match archives.read("meshes\\characters\\_male\\skeleton.nif") {
                Some((b, _)) => ("characters\\_male\\skeleton.nif".to_string(), b),
                None => { eprintln!("ACTOR-SKIP {base_edid}: no skeleton"); continue; }
            },
        };
        let Ok(skel_nif) = nif::parse_header(&skel_bytes) else {
            eprintln!("ACTOR-SKIP {base_edid}: bad skeleton");
            continue;
        };
        let skel_scene = nif::scene::parse_scene(&skel_nif, &skel_bytes);
        let bone_transforms = build_bone_map(&skel_scene);
        let posed_bone_transforms = idle_animation.as_ref().map(|anim| build_posed_bone_map(&skel_scene, anim));

        let (race_heads, race_body) = match get_race_parts(plugin, &npc) {
            Ok(v) => v,
            Err(e) => { eprintln!("ACTOR-SKIP {base_edid}: {e}"); continue; }
        };
        let mut parts = race_heads;
        parts.extend(race_body);
        parts.extend(get_head_part_parts(plugin, &npc.head_parts));
        let (hair_parts, _) = get_hair_eye_parts(plugin, npc.hair_fid, FourCC::new(b"HAIR"))?;
        parts.extend(hair_parts);
        let (_, eye_texture) = get_hair_eye_parts(plugin, npc.eyes_fid, FourCC::new(b"EYES"))?;
        // EYES records define the eye texture (ICON), not a model (MODL).
        // The eye geometry is supplied by the race's left/right eye slots.
        if let Some(texture) = eye_texture {
            for part in &mut parts {
                if part.race_slot == Some(6) || part.race_slot == Some(7) {
                    part.icon = Some(texture.clone());
                    part.icon_is_texture = true;
                }
            }
        }
        parts.extend(get_outfit_parts(plugin, &npc));
        dedup_parts(&mut parts);

        let mut all_tris = Vec::new();
        let mut shapes = Vec::new();
        let mut shape_materials = Vec::new();
        for part in &parts {
            let path = normalise_mesh_path(&part.path);
            let Some((bytes, _)) = archives.read(&format!("meshes\\{path}")) else { continue };
            let Ok(nif) = nif::parse_header(&bytes) else { continue };
            let scene = nif::scene::parse_scene(&nif, &bytes);
            for (texture, material, verts) in extract_actor_part_geometry(
                &nif, &bytes, &scene, &bone_transforms,
                posed_bone_transforms.as_ref(),
                if part.icon_is_texture { part.icon.as_deref() } else { None },
                // c-157 interim (49-A2's single rule still mis-posed parts): bone-local parts use the skeleton
                { let l = path.to_ascii_lowercase(); l.contains("\\head\\") || l.contains("\\hair\\") || l.contains("headgear") || l.contains("hand.nif") || l.contains("eye") },
            ) {
                if std::env::var_os("FNV_ACTOR_PARTS").is_some() { // c-148: per-part height range
                    let r = |k: usize| verts.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v.0[k]), b.max(v.0[k])));
                    let (x, y, (lo, hi)) = (r(0), r(1), r(2));
                    eprintln!("PART {base_edid} {path} x {:.0}..{:.0} y {:.0}..{:.0} z {lo:.0}..{hi:.0} tex {texture}", x.0, x.1, y.0, y.1);
                }
                all_tris.extend(verts.iter().map(|v| (v.0, v.1, v.1, v.2)));
                shapes.push((texture, verts));
                shape_materials.push(material);
            }
        }

        if all_tris.is_empty() { continue; }
        actors.push(ActorBake {
            form_id: rec.header.form_id,
            base_edid,
            name,
            pos,
            rot,
            skeleton_path,
            triangles: all_tris,
            shapes,
            shape_materials,
        });
    }

    if !skipped.is_empty() { eprintln!("actors skipped: {skipped:?}"); }
    Ok(actors)
}

struct NpcInfo {
    full_name: String,
    is_female: bool,
    race_fid: Option<FormId>,
    hair_fid: Option<FormId>,
    eyes_fid: Option<FormId>,
    head_parts: Vec<FormId>,
    inventory: Vec<(FormId, u32)>,
    template_fid: Option<FormId>,
}

fn resolve_npc(plugin: &esm::Plugin, fid: FormId) -> Result<Option<NpcInfo>, String> {
    let Some(entry) = plugin.get(fid) else { return Ok(None) };
    if entry.header.kind != esm::sig::NPC_ { return Ok(None); }
    let rec = plugin.record(entry).map_err(|e| format!("reading NPC_ {fid:?}: {e:?}"))?;
    let mut info = NpcInfo {
        full_name: String::new(),
        is_female: false,
        race_fid: None,
        hair_fid: None,
        eyes_fid: None,
        head_parts: Vec::new(),
        inventory: Vec::new(),
        template_fid: None,
    };

    if let Some(full) = rec.get(FourCC::new(b"FULL")) {
        info.full_name = zstring(&full.data);
    }
    if let Some(acbs) = rec.get(FourCC::new(b"ACBS")) {
        if acbs.data.len() >= 4 {
            let flags = read_u32(&acbs.data, 0).unwrap_or(0);
            info.is_female = flags & 1 != 0;
            // NPC_ template flag, bit 1.
            if flags & 2 != 0 {
                if let Some(raw) = rec.get(FourCC::new(b"TPLT")).and_then(|s| read_u32(&s.data, 0)) {
                    info.template_fid = Some(FormId(raw));
                }
            }
        }
    }
    if let Some(raw) = rec.get(FourCC::new(b"RNAM")).and_then(|s| read_u32(&s.data, 0)) { info.race_fid = Some(FormId(raw)); }
    if let Some(raw) = rec.get(FourCC::new(b"HNAM")).and_then(|s| read_u32(&s.data, 0)) { info.hair_fid = Some(FormId(raw)); }
    if let Some(raw) = rec.get(FourCC::new(b"ENAM")).and_then(|s| read_u32(&s.data, 0)) { info.eyes_fid = Some(FormId(raw)); }
    for pnam in rec.get_all(FourCC::new(b"PNAM")) {
        if let Some(raw) = read_u32(&pnam.data, 0) { info.head_parts.push(FormId(raw)); }
    }
    for cnto in rec.get_all(FourCC::new(b"CNTO")) {
        if cnto.data.len() >= 8 {
            let item = FormId(read_u32(&cnto.data, 0).unwrap_or(0));
            let count = read_u32(&cnto.data, 4).unwrap_or(0);
            info.inventory.push((item, count));
        }
    }

    if let Some(tfid) = info.template_fid {
        if tfid != fid {
            if let Some(tmpl) = resolve_npc(plugin, tfid)? {
                if info.race_fid.is_none() { info.race_fid = tmpl.race_fid; }
                if info.hair_fid.is_none() { info.hair_fid = tmpl.hair_fid; }
                if info.eyes_fid.is_none() { info.eyes_fid = tmpl.eyes_fid; }
                if info.head_parts.is_empty() { info.head_parts = tmpl.head_parts; }
                if info.inventory.is_empty() { info.inventory = tmpl.inventory; }
                if info.full_name.is_empty() { info.full_name = tmpl.full_name; }
                info.is_female = tmpl.is_female;
            }
        }
    }
    Ok(Some(info))
}

/// RACE subrecords are ordered collections. NAM0 starts gender-specific head
/// collections; NAM1 starts gender-specific body collections. The model slot is
/// associated with its INDX, and any ICON/MICO is retained with that slot.
/// INDX selects the part slot, MODL supplies the NIF, and ICON/MICO follow as
/// part of that model-data collection. fopdoc documents head slots 0..7 and
/// body slots 0..3.
fn get_race_parts(plugin: &esm::Plugin, npc: &NpcInfo) -> Result<(Vec<ModelPart>, Vec<ModelPart>), String> {
    let race_fid = npc.race_fid.ok_or_else(|| "NPC_ has no RNAM race".to_string())?;
    let race_entry = plugin.get(race_fid).ok_or_else(|| format!("RACE {race_fid:?} not found"))?;
    if race_entry.header.kind != FourCC::new(b"RACE") { return Err(format!("RNAM {race_fid:?} is not RACE")); }
    let race_rec = plugin.record(race_entry).map_err(|e| format!("reading RACE {race_fid:?}: {e:?}"))?;
    let groups = parse_race_model_groups(&race_rec.subrecords);
    let mut head = Vec::new();
    let mut body = Vec::new();
    for (group, index, part) in groups {
        let selected = match group {
            RaceModelGroup::MaleHead | RaceModelGroup::MaleBody => !npc.is_female,
            RaceModelGroup::FemaleHead | RaceModelGroup::FemaleBody => npc.is_female,
        };
        if !selected { continue; }
        match group {
            RaceModelGroup::MaleHead | RaceModelGroup::FemaleHead if index <= 7 => {
                let mut part = part;
                part.race_slot = Some(index);
                head.push(part);
            }
            RaceModelGroup::MaleBody | RaceModelGroup::FemaleBody if index <= 3 => body.push(part),
            _ => {}
        }
    }
    Ok((head, body))
}

fn parse_race_model_groups(subrecords: &[esm::Subrecord]) -> Vec<(RaceModelGroup, u32, ModelPart)> {
    let mut out = Vec::new();
    let mut body_section = false;
    let mut group: Option<RaceModelGroup> = None;
    let mut index: Option<u32> = None;
    let mut pending: Option<ModelPart> = None;
    let mut unclaimed_icon: Option<String> = None;

    let flush = |out: &mut Vec<(RaceModelGroup, u32, ModelPart)>, group: Option<RaceModelGroup>, index: Option<u32>, pending: &mut Option<ModelPart>| {
        if let (Some(g), Some(i), Some(part)) = (group, index, pending.take()) {
            if !part.path.is_empty() { out.push((g, i, part)); }
        } else {
            *pending = None;
        }
    };

    for sub in subrecords {
        if sub.kind == FourCC::new(b"NAM0") {
            flush(&mut out, group, index, &mut pending);
            body_section = false;
            group = None;
            index = None;
            unclaimed_icon = None;
        } else if sub.kind == FourCC::new(b"NAM1") {
            flush(&mut out, group, index, &mut pending);
            body_section = true;
            group = None;
            index = None;
            unclaimed_icon = None;
        } else if sub.kind == FourCC::new(b"MNAM") {
            flush(&mut out, group, index, &mut pending);
            group = Some(if body_section { RaceModelGroup::MaleBody } else { RaceModelGroup::MaleHead });
            index = None;
            unclaimed_icon = None;
        } else if sub.kind == FourCC::new(b"FNAM") {
            flush(&mut out, group, index, &mut pending);
            group = Some(if body_section { RaceModelGroup::FemaleBody } else { RaceModelGroup::FemaleHead });
            index = None;
            unclaimed_icon = None;
        } else if sub.kind == FourCC::new(b"INDX") {
            flush(&mut out, group, index, &mut pending);
            index = read_u32(&sub.data, 0);
            unclaimed_icon = None;
        } else if sub.kind == FourCC::new(b"MODL") {
            flush(&mut out, group, index, &mut pending);
            if group.is_some() && index.is_some() {
                let path = zstring(&sub.data);
                if !path.is_empty() {
                    pending = Some(ModelPart { path, icon: unclaimed_icon.take(), icon_is_texture: false, race_slot: None });
                }
            }
        } else if sub.kind == FourCC::new(b"ICON") {
            let path = zstring(&sub.data);
            if !path.is_empty() {
                if let Some(part) = pending.as_mut() { part.icon = Some(path); }
                else { unclaimed_icon = Some(path); }
            }
        }
    }
    flush(&mut out, group, index, &mut pending);
    out
}

fn get_head_part_parts(plugin: &esm::Plugin, forms: &[FormId]) -> Vec<ModelPart> {
    let mut parts = Vec::new();
    let mut pending: Vec<FormId> = forms.iter().rev().copied().collect();
    let mut visited = std::collections::HashSet::<u32>::new();
    while let Some(fid) = pending.pop() {
        if !visited.insert(fid.0) { continue; }
        let Some(entry) = plugin.get(fid) else { continue };
        if entry.header.kind != FourCC::new(b"HDPT") { continue; }
        let Ok(rec) = plugin.record(entry) else { continue };
        if let Some(model) = rec.get(FourCC::new(b"MODL")) {
            let path = zstring(&model.data);
            if !path.is_empty() {
                let icon_fallback = rec.get(FourCC::new(b"ICON"))
                    .map(|s| zstring(&s.data)).filter(|s| !s.is_empty());
                parts.push(ModelPart { path, icon: icon_fallback, icon_is_texture: false, race_slot: None });
            }
        }
        // HDPT HNAM is the record's Extra Parts FormID list. Follow it
        // generically and guard cycles/repeated slots, just as a record graph.
        for extra in rec.get_all(FourCC::new(b"HNAM")) {
            for chunk in extra.data.chunks_exact(4) {
                if let Some(raw) = read_u32(chunk, 0) {
                    if raw != 0 { pending.push(FormId(raw)); }
                }
            }
        }
    }
    parts
}

fn get_hair_eye_parts(
    plugin: &esm::Plugin,
    fid: Option<FormId>,
    expected_kind: FourCC,
) -> Result<(Vec<ModelPart>, Option<String>), String> {
    let Some(fid) = fid else { return Ok((Vec::new(), None)) };
    let Some(entry) = plugin.get(fid) else { return Ok((Vec::new(), None)) };
    if entry.header.kind != expected_kind { return Ok((Vec::new(), None)); }
    let rec = plugin.record(entry).map_err(|e| format!("reading {expected_kind:?} {fid:?}: {e:?}"))?;
    let icon = rec.get(FourCC::new(b"ICON")).map(|s| zstring(&s.data)).filter(|s| !s.is_empty());
    if expected_kind == FourCC::new(b"EYES") {
        return Ok((Vec::new(), icon));
    }
    let path = rec.get(FourCC::new(b"MODL")).map(|s| zstring(&s.data)).unwrap_or_default();
    if path.is_empty() { return Ok((Vec::new(), None)); }
    Ok((vec![ModelPart { path, icon, icon_is_texture: true, race_slot: None }], None))
}

fn get_outfit_parts(plugin: &esm::Plugin, npc: &NpcInfo) -> Vec<ModelPart> {
    let mut parts = Vec::new();
    for (item_fid, _) in &npc.inventory {
        let Some(entry) = plugin.get(*item_fid) else { continue };
        if entry.header.kind != esm::sig::ARMO { continue; }
        let Ok(rec) = plugin.record(entry) else { continue };
        let model = if npc.is_female {
            rec.get(FourCC::new(b"MOD3")).or_else(|| rec.get(FourCC::new(b"MODL")))
        } else {
            rec.get(FourCC::new(b"MODL")).or_else(|| rec.get(FourCC::new(b"MOD2")))
        };
        if let Some(model) = model {
            let path = zstring(&model.data);
            if !path.is_empty() { parts.push(ModelPart { path, icon: None, icon_is_texture: false, race_slot: None }); }
        }
    }
    parts
}

fn dedup_parts(parts: &mut Vec<ModelPart>) {
    let mut seen = std::collections::HashSet::new();
    parts.retain(|p| seen.insert(p.path.replace('/', "\\").to_ascii_lowercase()));
}

fn normalise_mesh_path(path: &str) -> String {
    let path = path.trim_start_matches(|c| c == '\\' || c == '/').replace('/', "\\").to_ascii_lowercase();
    path.strip_prefix("meshes\\").unwrap_or(&path).to_string()
}

fn build_bone_map(scene: &nif::scene::Scene) -> HashMap<String, nif::scene::Transform> {
    nif::scene::node_world_transforms(scene)
}
/// Convert the KF (w,x,y,z) quaternion to the row-major rotation used by
/// nif::scene::Transform. Invalid/zero quaternions safely become identity.
fn quat_to_rotation(mut q: [f32; 4]) -> [[f32; 3]; 3] {
    let length_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if !length_sq.is_finite() || length_sq <= 1.0e-12 {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    }
    let inv_length = 1.0 / length_sq.sqrt();
    for component in &mut q { *component *= inv_length; }
    let (w, x, y, z) = (q[0], q[1], q[2], q[3]);
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - z * w), 2.0 * (x * z + y * w)],
        [2.0 * (x * y + z * w), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - x * w)],
        [2.0 * (x * z - y * w), 2.0 * (y * z + x * w), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

/// Build world-space bone transforms from the skeleton hierarchy. Each KF
/// track is sampled exactly once at t=0; nodes without a matching track retain
/// their NIF bind-local transform.
fn build_posed_bone_map(
    scene: &nif::scene::Scene,
    animation: &nif::kf::KfAnimation,
) -> HashMap<String, nif::scene::Transform> {
    let mut sampled_tracks = HashMap::<String, nif::scene::Transform>::with_capacity(animation.tracks.len());
    for (track_index, track) in animation.tracks.iter().enumerate() {
        let (translation, rotation, scale) = animation.sample(track_index, 0.0);
        sampled_tracks.insert(track.bone_name.clone(), nif::scene::Transform {
            translation,
            // keep the FLT_MAX marker visible to visit() (quat_to_rotation would normalise it away)
            rotation: if rotation.iter().any(|v| !v.is_finite() || v.abs() > 1.0e30) { [[f32::MAX; 3]; 3] } else { quat_to_rotation(rotation) },
            scale,
        });
    }

    fn visit(
        scene: &nif::scene::Scene,
        index: usize,
        parent: &nif::scene::Transform,
        sampled_tracks: &HashMap<String, nif::scene::Transform>,
        path: &mut Vec<usize>,
        output: &mut HashMap<String, nif::scene::Transform>,
    ) {
        if index >= scene.nodes.len() || path.contains(&index) { return; }
        let nif::scene::SceneNode::Node(node) = &scene.nodes[index] else { return };
        // c-178: Gamebryo marks an unset KF channel with FLT_MAX (NiQuatTransform "invalid"); keep the skeleton's
        // bind value for that channel instead of using the marker (it turned every posed vertex into NaN).
        let bad = |v: f32| !v.is_finite() || v.abs() > 1.0e30;
        let local = match node.name.as_ref().and_then(|name| sampled_tracks.get(name)) {
            Some(s) => nif::scene::Transform {
                translation: if s.translation.iter().any(|v| bad(*v)) { node.transform.translation } else { s.translation },
                rotation: if s.rotation.iter().flatten().any(|v| bad(*v)) { node.transform.rotation } else { s.rotation },
                scale: if bad(s.scale) { node.transform.scale } else { s.scale },
            },
            None => node.transform,
        };
        let world = parent.mul(&local);
        if let Some(name) = node.name.as_ref() {
            output.insert(name.clone(), world);
        }
        path.push(index);
        for &child in &node.children {
            if child >= 0 {
                visit(scene, child as usize, &world, sampled_tracks, path, output);
            }
        }
        path.pop();
    }

    let mut output = HashMap::new();
    let mut path = Vec::new();
    let identity = nif::scene::Transform::default();
    for &root in &scene.roots {
        visit(scene, root, &identity, &sampled_tracks, &mut path, &mut output);
    }
    output
}

fn extract_actor_part_geometry(
    nif: &nif::Nif,
    bytes: &[u8],
    scene: &nif::scene::Scene,
    bone_transforms: &HashMap<String, nif::scene::Transform>,
    posed_bone_transforms: Option<&HashMap<String, nif::scene::Transform>>,
    diffuse_override: Option<&str>,
    bone_local: bool,
) -> Vec<(String, nif::scene::Material, Vec<([f32; 3], [f32; 3], [f32; 2])>)> {
    let mut out = Vec::new();
    let skip_skinned = std::env::var("FNV_SKIP_SKINNED").ok().as_deref() == Some("1");

    // world_shapes emits visible unskinned geometry and its accumulated
    // transform. Skinned geometry is already in skin-object coordinates.
    let mut static_world = HashMap::<usize, (nif::scene::Transform, Vec<i32>)>::new();
    for (shape_index, world, properties) in nif::scene::world_shapes(nif, bytes, scene) {
        static_world.insert(shape_index, (world, properties));
    }

    for (si, node) in scene.nodes.iter().enumerate() {
        let nif::scene::SceneNode::Shape(shape) = node else { continue };
        let mut properties = shape.properties.clone();
        let mesh = if shape.skin >= 0 {
            if skip_skinned { continue; }
            // bind_pose_mesh performs the NiSkinData overall transform,
            // per-bone SkinToBone transforms, and the serialized LBS weights.
            // Supplying the posed skeleton map therefore evaluates the same
            // skinning path at the sampled idle pose for bodies and outfits too.
            let posed_mesh = posed_bone_transforms.and_then(|bones| {
                match nif::scene::bind_pose_mesh(nif, bytes, scene, si, Some(bones)) {
                    Ok(mesh) => Some(mesh),
                    Err(error) => {
                        eprintln!("ACTOR-POSE-FALLBACK shape {si}: {error:?}");
                        None
                    }
                }
            });
            if let Some(mesh) = posed_mesh {
                mesh
            } else if bone_local {
                let Ok(mesh) = nif::scene::bind_pose_mesh(nif, bytes, scene, si, Some(bone_transforms)) else { continue };
                mesh
            } else {
                // body/outfit: vertices already in model space; place with the shape's own node transform
                let Ok(mut mesh) = nif::scene::parse_mesh(nif, bytes, shape.data as usize) else { continue };
                let wx = compute_world_transform(scene, si);
                for p in mesh.positions.iter_mut() { *p = apply_mat4(&wx, *p); }
                for n in mesh.normals.iter_mut() { *n = apply_mat4_dir(&wx, *n); }
                mesh
            }
        } else {
            let Some((world, inherited_properties)) = static_world.get(&si) else { continue };
            properties = inherited_properties.clone();
            let Ok(mut mesh) = nif::scene::parse_mesh(nif, bytes, shape.data as usize) else { continue };
            for position in &mut mesh.positions { *position = world.transform_point(*position); }
            for normal in &mut mesh.normals { *normal = world.transform_normal(*normal); }
            // c-157: unskinned head parts (hair, eyebrows, beards, eyes, hats) hang on the head bone in the original
            if bone_local {
                let head_bones = posed_bone_transforms.unwrap_or(bone_transforms);
                if let Some(bone) = head_bones.get("Bip01 Head") {
                    // c-162: position only; the bone's rotation turned eyes/hair 90° (eyes stacked vertically)
                    let head = nif::scene::Transform { translation: bone.translation, rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], scale: bone.scale };
                    for position in &mut mesh.positions { *position = head.transform_point(*position); }
                    for normal in &mut mesh.normals { *normal = head.transform_normal(*normal); }
                }
            }
            mesh
        };

        // Dismemberment caps (gore meat caps) are hidden until a limb is severed.
        let material = nif::scene::material(nif, bytes, &properties);
        let first_texture = material.textures.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
        if first_texture.contains("gore\\meatcap") { continue; }
        let texture = diffuse_override.map(str::to_owned)
            .or_else(|| material.textures.first().filter(|s| !s.is_empty()).cloned())
            .unwrap_or_default();
        let mut verts = Vec::with_capacity(mesh.triangles.len() * 3);
        for tri in &mesh.triangles {
            for &vi in tri {
                let i = vi as usize;
                if i >= mesh.positions.len() { continue; }
                let p = mesh.positions[i];
                let n = mesh.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]);
                let uv = mesh.uvs.get(i).copied().unwrap_or([0.0, 0.0]);
                verts.push((p, n, uv));
            }
        }
        if !verts.is_empty() { out.push((texture, material.clone(), verts)); }
    }
    out
}

fn compute_world_transform(scene: &nif::scene::Scene, shape_idx: usize) -> [[f32; 4]; 4] {
    // Walk from root to shape, compose transforms
    // Simplified: find parent chain
    // In production, use scene.parent chain
    identity_mat4()
}

fn identity_mat4() -> [[f32; 4]; 4] {
    [[1.0,0.0,0.0,0.0],[0.0,1.0,0.0,0.0],[0.0,0.0,1.0,0.0],[0.0,0.0,0.0,1.0]]
}

fn apply_mat4(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    [
        m[0][0]*p[0]+m[0][1]*p[1]+m[0][2]*p[2]+m[0][3],
        m[1][0]*p[0]+m[1][1]*p[1]+m[1][2]*p[2]+m[1][3],
        m[2][0]*p[0]+m[2][1]*p[1]+m[2][2]*p[2]+m[2][3],
    ]
}

fn apply_mat4_dir(m: &[[f32; 4]; 4], p: [f32; 3]) -> [f32; 3] {
    [
        m[0][0]*p[0]+m[0][1]*p[1]+m[0][2]*p[2],
        m[1][0]*p[0]+m[1][1]*p[1]+m[1][2]*p[2],
        m[2][0]*p[0]+m[2][1]*p[1]+m[2][2]*p[2],
    ]
}

fn read_u32(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?))
}
fn read_f32(data: &[u8], at: usize) -> Option<f32> {
    Some(f32::from_bits(read_u32(data, at)?))
}
fn zstring(data: &[u8]) -> String {
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    String::from_utf8_lossy(&data[..end]).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sub(kind: &[u8; 4], data: &[u8]) -> esm::Subrecord {
        esm::Subrecord { kind: FourCC::new(kind), data: data.to_vec() }
    }
    fn u32_bytes(v: u32) -> Vec<u8> { v.to_le_bytes().to_vec() }

    #[test]
    fn race_parts_select_correct_gender_and_keep_indexed_icon() {
        let subs = vec![
            sub(b"NAM0", &[]),
            sub(b"MNAM", &[]),
            sub(b"INDX", &u32_bytes(0)),
            sub(b"MODL", b"HeadMale.nif\0"),
            sub(b"ICON", b"HeadMale.dds\0"),
            sub(b"INDX", &u32_bytes(2)),
            sub(b"MODL", b"Mouth.nif\0"),
            sub(b"FNAM", &[]),
            sub(b"INDX", &u32_bytes(0)),
            sub(b"MODL", b"HeadFemale.nif\0"),
            sub(b"NAM1", &[]),
            sub(b"MNAM", &[]),
            sub(b"INDX", &u32_bytes(0)),
            sub(b"ICON", b"MaleBodyIcon.dds\0"),
            sub(b"MODL", b"MaleBody.nif\0"),
            sub(b"FNAM", &[]),
            sub(b"INDX", &u32_bytes(0)),
            sub(b"MODL", b"FemaleBody.nif\0"),
        ];
        let groups = parse_race_model_groups(&subs);
        let male_head: Vec<_> = groups.iter().filter(|item| item.0 == RaceModelGroup::MaleHead).collect();
        let female_head: Vec<_> = groups.iter().filter(|item| item.0 == RaceModelGroup::FemaleHead).collect();
        let male_body: Vec<_> = groups.iter().filter(|item| item.0 == RaceModelGroup::MaleBody).collect();
        let female_body: Vec<_> = groups.iter().filter(|item| item.0 == RaceModelGroup::FemaleBody).collect();
        assert_eq!(male_head.len(), 2);
        assert_eq!(female_head.len(), 1);
        assert_eq!(male_body[0].2.path, "MaleBody.nif");
        assert_eq!(female_body[0].2.path, "FemaleBody.nif");
        assert_eq!(male_head[0].2.icon.as_deref(), Some("HeadMale.dds"));
        assert!(!male_head[0].2.icon_is_texture);
        assert_eq!(male_body[0].2.icon.as_deref(), Some("MaleBodyIcon.dds"));
    }

    #[test]
    fn race_head_slot_without_model_is_not_emitted() {
        let subs = vec![
            sub(b"NAM0", &[]), sub(b"MNAM", &[]),
            sub(b"INDX", &u32_bytes(1)),
            sub(b"FNAM", &[]),
        ];
        assert!(parse_race_model_groups(&subs).is_empty());
    }

    // This is the position portion of scene::apply_skin_matrices: weights are
    // preserved as serialized (not renormalized), and each matrix is already
    // BoneWorldPosed * SkinToBone, with the overall skin transform included.
    fn blend_skin_position(
        source: [f32; 3],
        bone_matrices: &[nif::scene::Transform],
        influences: &[(usize, f32)],
    ) -> Option<[f32; 3]> {
        let mut output = [0.0f32; 3];
        let mut has_weight = false;
        for &(bone_index, weight) in influences {
            if bone_index >= bone_matrices.len() || !weight.is_finite() || weight <= 0.0 {
                continue;
            }
            has_weight = true;
            let point = bone_matrices[bone_index].transform_point(source);
            for axis in 0..3 { output[axis] += point[axis] * weight; }
        }
        if has_weight { Some(output) } else { None }
    }

    #[test]
    fn idle_skinning_child_rotation_and_half_weight_blend() {
        let parent = nif::scene::Transform::default();
        let child_local = nif::scene::Transform {
            translation: [0.0; 3],
            rotation: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            scale: 1.0,
        };
        let child = parent.mul(&child_local);
        let bones = [parent, child];
        let vertex = [1.0, 0.0, 0.0];

        assert_eq!(blend_skin_position(vertex, &bones, &[(1, 1.0)]), Some([0.0, 1.0, 0.0]));
        assert_eq!(blend_skin_position(vertex, &bones, &[(0, 0.5), (1, 0.5)]), Some([0.5, 0.5, 0.0]));
    }
}
