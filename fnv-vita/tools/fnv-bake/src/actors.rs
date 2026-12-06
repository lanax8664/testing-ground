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
use nif::anim::BoneTransform;
use std::collections::{BTreeMap, HashMap};
pub struct ActorBake {
    pub form_id: FormId,
    /// ACHR's NAME target; used to select the NPC_'s package list at runtime.
    pub base_form_id: u32,
    pub base_edid: String,
    pub name: String,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub skeleton_path: String,
    /// Local skeleton-node transforms in NIF block order, for ANM1 bind fallback.
    pub skeleton_bind_pose: Vec<BoneTransform>,
    pub triangles: Vec<([f32; 3], [f32; 3], [f32; 3], [f32; 2])>,
    /// Per-shape source NIF path, diffuse texture path, and expanded local vertices.
    pub shapes: Vec<(String, String, Vec<([f32; 3], [f32; 3], [f32; 2])>)>,
    /// ACT1 skinning payload in the same order as `shapes`.
    pub shape_skinning: Vec<Option<crate::actor_instances::ActorSkinning>>,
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
    /// BMDT's 20-bit biped slot mask, or the matching slot for a RACE model.
    /// Zero means that this model is not associated with a hideable biped slot.
    slot_mask: u32,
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
    let idle_animation = if std::env::var("FNV_POSE").ok().as_deref() == Some("0") { // c-195: posing ON by default (50-E6 fixed the spikes)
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
        let base_edid = plugin.get(base_fid)
            .and_then(|e| plugin.editor_id_of(e).ok().flatten())
            .unwrap_or_default();
        let Some(npc) = resolve_npc(plugin, base_fid)? else { continue };
        let name = npc_display_name(npc.full_name.as_deref(), &base_edid);
        let skin_diagnostics = actor_skin_diagnostics_enabled(
            std::env::var("FNV_ACT1_SKIN_DIAG").ok().as_deref(),
            &base_edid,
        );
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
        let skeleton_bind_pose = scene_local_bind_pose(&skel_scene);
        let bone_transforms = build_bone_map(&skel_scene);
        let skeleton_indices = build_skeleton_index_map(&skel_scene);
        let skeleton_hierarchy = build_skeleton_hierarchy(&skel_scene);
        let posed_bone_transforms = idle_animation.as_ref().map(|anim| build_posed_bone_map(&skel_scene, anim));
        let pose_spike_threshold = std::env::var("FNV_POSE_SPIKE").ok()
            .and_then(|value| value.parse::<f32>().ok())
            .filter(|value| value.is_finite());
        // c-183: FNV_POSE_DEBUG=1 prints key bones: bind world vs posed world (translation, scale, rotation rows) + raw KF sample
        if std::env::var_os("FNV_POSE_DEBUG").is_some() {
            if let (Some(posed), Some(anim)) = (posed_bone_transforms.as_ref(), idle_animation.as_ref()) {
                let f = |t: &nif::scene::Transform| format!("t=[{:.1},{:.1},{:.1}] s={:.3} r=[{:.2},{:.2},{:.2}|{:.2},{:.2},{:.2}|{:.2},{:.2},{:.2}]",
                    t.translation[0], t.translation[1], t.translation[2], t.scale,
                    t.rotation[0][0], t.rotation[0][1], t.rotation[0][2], t.rotation[1][0], t.rotation[1][1], t.rotation[1][2], t.rotation[2][0], t.rotation[2][1], t.rotation[2][2]);
                for bone in ["Bip01", "Bip01 NonAccum", "Bip01 Pelvis", "Bip01 Spine", "Bip01 Spine2", "Bip01 Neck1", "Bip01 Head", "Bip01 L UpperArm", "Bip01 L Hand", "Bip01 L Foot"] {
                    let kf = anim.tracks.iter().position(|t| t.bone_name == bone).map(|i| { let (t, q, s) = anim.sample(i, 0.0); format!("kf t=[{:.1},{:.1},{:.1}] q(wxyz)=[{:.3},{:.3},{:.3},{:.3}] s={:.3}", t[0], t[1], t[2], q[0], q[1], q[2], q[3], s) }).unwrap_or_else(|| "kf -".into());
                    eprintln!("POSE {bone}\n  bind  {}\n  posed {}\n  {kf}", bone_transforms.get(bone).map(f).unwrap_or_default(), posed.get(bone).map(f).unwrap_or_default());
                }
            }
        }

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
        // ARMO BMDT masks hide the corresponding race body and hair parts.
        // If multiple inventory armors claim a slot, the first CNTO entry is
        // retained as the higher-priority item; overlapping later models lose.
        let (outfit_parts, outfit_mask) = select_outfit_parts(get_outfit_parts(plugin, &npc), &base_edid);
        parts = filter_parts_by_biped_mask(parts, outfit_mask, &base_edid);
        parts.extend(outfit_parts);
        dedup_parts(&mut parts);
        let mut all_tris = Vec::new();
        let mut shapes = Vec::new();
        let mut shape_materials = Vec::new();
        let mut shape_skinning = Vec::new();
        for part in &parts {
            let path = normalise_mesh_path(&part.path);
            let Some((bytes, _)) = archives.read(&format!("meshes\\{path}")) else { continue };
            let Ok(nif) = nif::parse_header(&bytes) else { continue };
            let scene = nif::scene::parse_scene(&nif, &bytes);
            if let (Some(threshold), Some(posed_bones)) = (pose_spike_threshold, posed_bone_transforms.as_ref()) {
                for (shape_index, node) in scene.nodes.iter().enumerate() {
                    let nif::scene::SceneNode::Shape(shape) = node else { continue };
                    if shape.skin < 0 { continue; }
                    if let Err(error) = nif::scene::trace_skin_spikes_with_root_transform(
                        &nif, &bytes, &scene, shape_index, &bone_transforms, posed_bones, &path, threshold,
                        { let l = path.to_ascii_lowercase(); l.contains("\\head\\") || l.contains("\\hair\\") || l.contains("headgear") || l.contains("hand.nif") || l.contains("eye") },
                    ) {
                        eprintln!(
                            "POSE-SPIKE-ERROR mesh={path} shape={shape_index}:{} {error:?}",
                            shape.name.as_deref().unwrap_or("<unnamed>"),
                        );
                    }
                }
            }
            // c-364 (S3): a part with a sibling FaceGen .egm gets the NPC's face shape (EGM modes × FGGS/FGGA) on its
            // source vertices (same coefficients for head, hair, eyes, beard, headgear; each with its own basis).
            let face = face_coefficients(plugin, &npc);
            let egm = face.filter(|_| std::env::var_os("FNV_NO_FACEGEN").is_none()).and_then(|(s, a)| {
                let egm_path = format!("meshes\\{}", path.rsplit_once('.').map_or(path.as_str(), |(stem, _)| stem)) + ".egm";
                let (egm_bytes, _) = archives.read(&egm_path)?;
                nif::egm::Egm::parse(&egm_bytes).ok().map(|e| (e, s, a))
            });
            let morphed = egm.is_some();
            if morphed && std::env::var_os("FNV_FACEGEN_DEBUG").is_some() {
                for (i, info) in nif.blocks.iter().enumerate() {
                    if info.type_name.ends_with("Data") || info.type_name.contains("Partition") { let b = nif::block_bytes(&nif, &bytes, i); let g = nif::parse_geom_data(&info.type_name, b).map(|g| g.num_vertices).ok(); eprintln!("FACEGEN-BLOCK {path} #{i} {} verts={g:?} size={}", info.type_name, info.size); }
                }
            }
            if let Some((e, s, a)) = egm { let tag = path.clone(); nif::scene::set_source_morph(Some(Box::new(move |p: &mut [[f32; 3]]| { if std::env::var_os("FNV_FACEGEN_DEBUG").is_some() { let before = p.to_vec(); let sig: f64 = before.iter().enumerate().map(|(i, v)| (i as f64 + 1.0) * f64::from(v[0] + 2.0 * v[1] + 3.0 * v[2])).sum(); eprintln!("FACEGEN-ORDER {tag} sig={sig:.0} v0={:?}", before.first()); e.apply_prefix(p, &s, &a); let m = before.iter().zip(p.iter()).map(|(b, q)| ((b[0]-q[0]).powi(2)+(b[1]-q[1]).powi(2)+(b[2]-q[2]).powi(2)).sqrt()).fold(0.0f32, f32::max); eprintln!("FACEGEN {tag} verts={} egm={} max_move={m:.2}", p.len(), e.vertex_count()); } else { e.apply_prefix(p, &s, &a); } }))); }
            if std::env::var_os("FNV_POSE_DEBUG").is_some() {
                debug_skin_bone_pose(
                    &path, &nif, &bytes, &scene, &bone_transforms,
                    posed_bone_transforms.as_ref(), idle_animation.as_ref(),
                );
            }
            for (texture, material, verts, skinning) in extract_actor_part_geometry(
                &nif, &bytes, &scene, &bone_transforms,
                posed_bone_transforms.as_ref(),
                &skeleton_indices,
                &skeleton_hierarchy,
                &base_edid,
                &skeleton_path,
                skin_diagnostics,
                &path,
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
                shapes.push((path.clone(), texture, verts));
                shape_skinning.push(skinning);
                shape_materials.push(material);
            }
            if morphed { nif::scene::set_source_morph(None); }
        }
        if skin_diagnostics {
            let skinned_shapes = shape_skinning.iter().filter(|skin| skin.is_some()).count();
            eprintln!(
                "ACT1-SKIN-SUMMARY npc={base_edid} skeleton={skeleton_path} shapes={} skinned_shapes={skinned_shapes}",
                shapes.len(),
            );
        }
        if all_tris.is_empty() { continue; }
        actors.push(ActorBake {
            form_id: rec.header.form_id,
            base_form_id: base_fid.0,
            base_edid,
            name,
            pos,
            rot,
            skeleton_path,
            skeleton_bind_pose,
            triangles: all_tris,
            shapes,
            shape_skinning,
            shape_materials,
        });
    }

    if !skipped.is_empty() { eprintln!("actors skipped: {skipped:?}"); }
    Ok(actors)
}
fn npc_display_name(full_name: Option<&str>, editor_id: &str) -> String {
    full_name
        .filter(|name| !name.is_empty())
        .unwrap_or(editor_id)
        .to_owned()
}
fn first_missing_skeleton_bone<'a>(
    bone_names: &'a [String],
    skeleton_indices: &HashMap<String, u32>,
) -> Option<&'a str> {
    bone_names.iter()
        .find(|name| !skeleton_indices.contains_key(name.as_str()))
        .map(String::as_str)
}
pub(crate) fn actor_skin_diagnostics_enabled(setting: Option<&str>, base_edid: &str) -> bool {
    let Some(setting) = setting.map(str::trim).filter(|value| !value.is_empty()) else {
        return false;
    };
    setting == "1"
        || setting.split(',').any(|entry| {
            entry.trim().eq_ignore_ascii_case(base_edid)
        })
}
struct NpcInfo {
    full_name: Option<String>,
    is_female: bool,
    race_fid: Option<FormId>,
    hair_fid: Option<FormId>,
    eyes_fid: Option<FormId>,
    head_parts: Vec<FormId>,
    inventory: Vec<(FormId, u32)>,
    template_fid: Option<FormId>,
    /// c-364 (S3): FaceGen geometry coefficients (FGGS 50 symmetric, FGGA 30 asymmetric f32).
    face: Option<([f32; 50], [f32; 30])>,
}

/// c-364 (S3): FaceGen geometry coefficients = the NPC's FGGS/FGGA + its race's for the NPC's sex (RACE carries
/// male then female FaceGen data; GECK: a racial face baseline; NVForever actors.md §4.2/4.3, checked against the game).
fn face_coefficients(plugin: &esm::Plugin, npc: &NpcInfo) -> Option<([f32; 50], [f32; 30])> {
    let (mut s, mut a) = npc.face?;
    let race = npc.race_fid.and_then(|fid| plugin.get(fid)).and_then(|entry| plugin.record(entry).ok());
    if let Some(race) = race {
        let sex = usize::from(npc.is_female);
        let f = |d: &[u8], i: usize| d.get(i * 4..i * 4 + 4).map_or(0.0, |b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        if let Some(rs) = race.get_all(FourCC::new(b"FGGS")).nth(sex) { for i in 0..50 { s[i] += f(&rs.data, i); } }
        if let Some(ra) = race.get_all(FourCC::new(b"FGGA")).nth(sex) { for i in 0..30 { a[i] += f(&ra.data, i); } }
    }
    Some((s, a))
}

fn resolve_npc(plugin: &esm::Plugin, fid: FormId) -> Result<Option<NpcInfo>, String> {
    let Some(entry) = plugin.get(fid) else { return Ok(None) };
    if entry.header.kind != esm::sig::NPC_ { return Ok(None); }
    let rec = plugin.record(entry).map_err(|e| format!("reading NPC_ {fid:?}: {e:?}"))?;
    let mut info = NpcInfo {
        full_name: rec.full_name().filter(|name| !name.is_empty()),
        is_female: false,
        race_fid: None,
        hair_fid: None,
        eyes_fid: None,
        head_parts: Vec::new(),
        inventory: Vec::new(),
        template_fid: None,
        face: None,
    };
    if let (Some(s), Some(a)) = (rec.get(FourCC::new(b"FGGS")), rec.get(FourCC::new(b"FGGA"))) {
        if s.data.len() >= 200 && a.data.len() >= 120 {
            let f = |d: &[u8], i: usize| f32::from_le_bytes([d[i * 4], d[i * 4 + 1], d[i * 4 + 2], d[i * 4 + 3]]);
            info.face = Some((std::array::from_fn(|i| f(&s.data, i)), std::array::from_fn(|i| f(&a.data, i))));
        }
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
                if info.face.is_none() { info.face = tmpl.face; }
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
            RaceModelGroup::MaleBody | RaceModelGroup::FemaleBody if index <= 3 => {
                let mut part = part;
                part.slot_mask = race_body_biped_mask(index);
                body.push(part);
            }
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
                    pending = Some(ModelPart { path, icon: unclaimed_icon.take(), icon_is_texture: false, slot_mask: 0, race_slot: None });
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
                parts.push(ModelPart { path, icon: icon_fallback, icon_is_texture: false, slot_mask: 0, race_slot: None });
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
    let slot_mask = if expected_kind == FourCC::new(b"HAIR") { 1 << 1 } else { 0 };
    Ok((vec![ModelPart { path, icon, icon_is_texture: true, slot_mask, race_slot: None }], None))
}
fn get_outfit_parts(plugin: &esm::Plugin, npc: &NpcInfo) -> Vec<ModelPart> {
    let mut parts = Vec::new();
    for (item_fid, _) in &npc.inventory {
        let Some(entry) = plugin.get(*item_fid) else { continue };
        if entry.header.kind != esm::sig::ARMO { continue; }
        let Ok(rec) = plugin.record(entry) else { continue };
        let slot_mask = biped_mask_from_subrecords(&rec.subrecords);
        let model = if npc.is_female {
            rec.get(FourCC::new(b"MOD3")).or_else(|| rec.get(FourCC::new(b"MODL")))
        } else {
            rec.get(FourCC::new(b"MODL")).or_else(|| rec.get(FourCC::new(b"MOD2")))
        };
        if let Some(model) = model {
            let path = zstring(&model.data);
            if !path.is_empty() { parts.push(ModelPart { path, icon: None, icon_is_texture: false, slot_mask, race_slot: None }); }
        }
    }
    parts
}

/// The first four RACE body indices are documented as Upper Body, Left Hand,
/// Right Hand, and Upper Body Texture. Biped slots are zero-based bit indices.
fn race_body_biped_mask(index: u32) -> u32 {
    match index {
        0 | 3 => 1 << 2, // UpperBody
        1 => 1 << 3,     // LeftHand
        2 => 1 << 4,     // RightHand
        _ => 0,
    }
}

/// BMDT starts with its uint32 Biped Flags field; later bytes are general
/// flags and reserved data and must not be included in the slot mask.
fn biped_mask_from_subrecords(subrecords: &[esm::Subrecord]) -> u32 {
    subrecords.iter()
        .find(|sub| sub.kind == FourCC::new(b"BMDT"))
        .and_then(|sub| read_u32(&sub.data, 0))
        .unwrap_or(0)
}

/// NPC_ item (CNTO) order is the only priority information retained by this
/// static baker. Keep the first model claiming any already-claimed slot and
/// reject later overlapping models as lower priority. A zero mask is unknown
/// and is kept without claiming slots.
fn select_outfit_parts(parts: Vec<ModelPart>, actor: &str) -> (Vec<ModelPart>, u32) {
    let debug = std::env::var_os("FNV_ACTOR_PARTS").is_some();
    let mut selected = Vec::with_capacity(parts.len());
    let mut occupied = 0u32;
    for part in parts {
        let overlap = part.slot_mask & occupied;
        let keep = overlap == 0;
        if debug {
            eprintln!(
                "PART-SELECT {actor} {} {} slot_mask=0x{:08X} occupied=0x{:08X}",
                part.path, if keep { "kept" } else { "skipped" }, part.slot_mask, occupied,
            );
        }
        if keep {
            occupied |= part.slot_mask;
            selected.push(part);
        }
    }
    (selected, occupied)
}

fn filter_parts_by_biped_mask(parts: Vec<ModelPart>, outfit_mask: u32, actor: &str) -> Vec<ModelPart> {
    let debug = std::env::var_os("FNV_ACTOR_PARTS").is_some();
    parts.into_iter().filter(|part| {
        let covered = part.slot_mask & outfit_mask;
        let keep = covered == 0;
        if debug {
            eprintln!(
                "PART-SELECT {actor} {} {} slot_mask=0x{:08X} outfit_mask=0x{:08X}",
                part.path, if keep { "kept" } else { "skipped" }, part.slot_mask, outfit_mask,
            );
        }
        keep
    }).collect()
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
fn build_skeleton_index_map(scene: &nif::scene::Scene) -> HashMap<String, u32> {
    let mut out = HashMap::new();
    for (index, node) in scene.nodes.iter().enumerate() {
        if let nif::scene::SceneNode::Node(node) = node {
            if let Some(name) = node.name.as_ref() {
                out.entry(name.clone()).or_insert(index as u32);
            }
        }
    }
    out
}
fn build_skeleton_hierarchy(
    scene: &nif::scene::Scene,
) -> Vec<crate::actor_instances::ActorSkeletonBone> {
    let mut parents = vec![None; scene.nodes.len()];
    for (parent_index, node) in scene.nodes.iter().enumerate() {
        let nif::scene::SceneNode::Node(node) = node else { continue };
        for &child in &node.children {
            if child >= 0 {
                let child_index = child as usize;
                if child_index < parents.len() && parents[child_index].is_none() {
                    parents[child_index] = Some(parent_index as u32);
                }
            }
        }
    }
    scene.nodes.iter().enumerate().filter_map(|(index, source)| {
        let nif::scene::SceneNode::Node(node) = source else { return None };
        let mut parent = parents[index];
        while let Some(parent_index) = parent {
            let parent_slot = parent_index as usize;
            if matches!(scene.nodes.get(parent_slot), Some(nif::scene::SceneNode::Node(_))) {
                break;
            }
            parent = parents.get(parent_slot).copied().flatten();
        }
        Some(crate::actor_instances::ActorSkeletonBone {
            skeleton_index: index as u32,
            parent_skeleton_index: parent,
            name: node.name.clone().unwrap_or_default(),
            local_translation: node.transform.translation,
            local_rotation: node.transform.rotation,
            local_scale: node.transform.scale,
        })
    }).collect()
}
fn transform_to_mat4(value: nif::scene::Transform) -> [[f32; 4]; 4] {
    let mut out = [[0.0f32; 4]; 4];
    for row in 0..3 {
        for column in 0..3 { out[row][column] = value.rotation[row][column] * value.scale; }
        out[row][3] = value.translation[row];
    }
    out[3][3] = 1.0;
    out
}

/// c-184: compare every skinned shape's referenced bones with the actor
/// skeleton and sampled KF pose. This is diagnostic only; it does not alter
/// the pose or skinning inputs.
fn debug_skin_bone_pose(
    mesh_path: &str,
    nif: &nif::Nif,
    bytes: &[u8],
    scene: &nif::scene::Scene,
    bind_bones: &HashMap<String, nif::scene::Transform>,
    posed_bones: Option<&HashMap<String, nif::scene::Transform>>,
    animation: Option<&nif::kf::KfAnimation>,
) {
    for (shape_index, node) in scene.nodes.iter().enumerate() {
        let nif::scene::SceneNode::Shape(shape) = node else { continue };
        if shape.skin < 0 { continue; }
        let shape_name = shape.name.as_deref().unwrap_or("<unnamed>");
        let bone_names = match nif::scene::skin_bone_names(nif, bytes, scene, shape_index) {
            Ok(names) => names,
            Err(error) => {
                eprintln!("POSE-SKIN-ERROR mesh={mesh_path} shape={shape_index}:{shape_name} {error:?}");
                continue;
            }
        };
        if let Some(anim) = animation {
            let track_names: Vec<&str> = anim.tracks.iter()
                .map(|track| track.bone_name.as_str())
                .collect();
            eprintln!("POSE-SKIN-KF-TRACKS mesh={mesh_path} shape={shape_index}:{shape_name} tracks={track_names:?}");
        }
        for (bone_index, name) in bone_names.iter().enumerate() {
            let bind = bind_bones.get(name);
            let posed = posed_bones.and_then(|bones| bones.get(name));
            let exact_track = animation.is_some_and(|anim| {
                anim.tracks.iter().any(|track| track.bone_name.as_str() == name.as_str())
            });
            let case_insensitive_track = animation.is_some_and(|anim| {
                anim.tracks.iter().any(|track| track.bone_name.eq_ignore_ascii_case(name))
            });
            if bind.is_none() || (posed_bones.is_some() && posed.is_none()) {
                eprintln!(
                    "POSE-SKIN-MISSING mesh={mesh_path} shape={shape_index}:{shape_name} bone[{bone_index}]={name:?} actor_bind={} actor_posed={} kf_exact={} kf_case_insensitive={}",
                    bind.is_some(), posed.is_some(), exact_track, case_insensitive_track,
                );
                continue;
            }
            if let (Some(bind), Some(posed)) = (bind, posed) {
                let delta = [
                    posed.translation[0] - bind.translation[0],
                    posed.translation[1] - bind.translation[1],
                    posed.translation[2] - bind.translation[2],
                ];
                let distance = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
                if distance > 40.0 {
                    eprintln!(
                        "POSE-SKIN-DELTA mesh={mesh_path} shape={shape_index}:{shape_name} bone[{bone_index}]={name:?} distance={distance:.1} bind={:?} posed={:?} kf_exact={exact_track}",
                        bind.translation, posed.translation,
                    );
                }
            }
        }
    }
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
/// Convert a row-major NIF rotation matrix into a KF (w,x,y,z) quaternion.
fn rotation_to_quat(r: [[f32; 3]; 3]) -> [f32; 4] {
    let identity = [1.0, 0.0, 0.0, 0.0];
    if r.iter().flatten().any(|value| !value.is_finite()) {
        return identity;
    }
    let trace = r[0][0] + r[1][1] + r[2][2];
    let mut q;
    if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        if s <= 1.0e-12 { return identity; }
        q = [0.25 * s, (r[2][1] - r[1][2]) / s,
            (r[0][2] - r[2][0]) / s, (r[1][0] - r[0][1]) / s];
    } else if r[0][0] > r[1][1] && r[0][0] > r[2][2] {
        let s = (1.0 + r[0][0] - r[1][1] - r[2][2]).max(0.0).sqrt() * 2.0;
        if s <= 1.0e-12 { return identity; }
        q = [(r[2][1] - r[1][2]) / s, 0.25 * s,
            (r[0][1] + r[1][0]) / s, (r[0][2] + r[2][0]) / s];
    } else if r[1][1] > r[2][2] {
        let s = (1.0 + r[1][1] - r[0][0] - r[2][2]).max(0.0).sqrt() * 2.0;
        if s <= 1.0e-12 { return identity; }
        q = [(r[0][2] - r[2][0]) / s, (r[0][1] + r[1][0]) / s,
            0.25 * s, (r[1][2] + r[2][1]) / s];
    } else {
        let s = (1.0 + r[2][2] - r[0][0] - r[1][1]).max(0.0).sqrt() * 2.0;
        if s <= 1.0e-12 { return identity; }
        q = [(r[1][0] - r[0][1]) / s, (r[0][2] + r[2][0]) / s,
            (r[1][2] + r[2][1]) / s, 0.25 * s];
    }
    let length_sq = q.iter().map(|value| value * value).sum::<f32>();
    if !length_sq.is_finite() || length_sq <= 1.0e-12 { return identity; }
    let inverse = 1.0 / length_sq.sqrt();
    for value in &mut q { *value *= inverse; }
    q
}

fn scene_transform_to_bone(value: nif::scene::Transform) -> BoneTransform {
    BoneTransform {
        translation: value.translation,
        rotation: rotation_to_quat(value.rotation),
        scale: value.scale,
    }
}

/// Preserve local transforms in the same NIF block-index order used by ACT1.
fn scene_local_bind_pose(scene: &nif::scene::Scene) -> Vec<BoneTransform> {
    scene.nodes.iter().map(|node| match node {
        nif::scene::SceneNode::Node(node) => scene_transform_to_bone(node.transform),
        _ => BoneTransform::default(),
    }).collect()
}

/// Build world-space bone transforms from the skeleton hierarchy. Each KF
/// track is sampled exactly once at t=0; nodes without a matching track retain
/// their NIF bind-local transform.
fn build_posed_bone_map(
    scene: &nif::scene::Scene,
    animation: &nif::kf::KfAnimation,
) -> HashMap<String, nif::scene::Transform> {
    let mut sampled_tracks = HashMap::<String, nif::scene::Transform>::with_capacity(animation.tracks.len());
    let bad = |v: f32| !v.is_finite() || v.abs() > 1.0e30;
    for (track_index, track) in animation.tracks.iter().enumerate() {
        let (translation, rotation, scale) = animation.sample(track_index, 0.0);
        let translation_is_unset = track.translation_is_unset();
        let rotation_is_unset = track.rotation_is_unset();
        sampled_tracks.insert(track.bone_name.clone(), nif::scene::Transform {
            translation: if translation_is_unset || translation.iter().any(|v| bad(*v)) {
                [f32::MAX; 3]
            } else {
                translation
            },
            // Preserve a marker for visit(): an absent rotation channel must
            // keep this bone's NIF bind-local rotation, not become identity.
            rotation: if rotation_is_unset || rotation.iter().any(|v| bad(*v)) {
                [[f32::MAX; 3]; 3]
            } else {
                quat_to_rotation(rotation)
            },
            scale,
        });
    }
    build_bone_world_map_from_local_tracks(scene, &sampled_tracks)
}

/// Compose the hierarchy after replacing each animated node's local
/// transform. KF transform channels are local-to-parent values; they are not
/// world transforms and must not be composed with the node's bind transform.
fn build_bone_world_map_from_local_tracks(
    scene: &nif::scene::Scene,
    sampled_tracks: &HashMap<String, nif::scene::Transform>,
) -> HashMap<String, nif::scene::Transform> {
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
        // c-183: Gamebryo accumulation root: when the clip drives "<X> NonAccum", X itself (the accum root, e.g. Bip01)
        // contributes no transform to the pose; its height/turn belong to the clip (else height 67.8 + 66.3 = 134 and a
        // double 90° turn, measured with FNV_POSE_DEBUG).
        let local = match node.name.as_ref() {
            Some(name) if sampled_tracks.contains_key(&format!("{name} NonAccum")) => nif::scene::Transform::default(),
            _ => local,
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
        visit(scene, root, &identity, sampled_tracks, &mut path, &mut output);
    }
    output
}
fn trace_actor_positions(
    part_path: &str,
    shape_index: usize,
    stage: &str,
    transform: Option<nif::scene::Transform>,
    positions: &[[f32; 3]],
) {
    if std::env::var_os("FNV_ACT1_DEBUG").is_none() { return; }
    if positions.is_empty() {
        eprintln!("ACT1-BAKE part={part_path} shape={shape_index} stage={stage} bounds=empty");
        return;
    }
    let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    for p in positions {
        for axis in 0..3 {
            lo[axis] = lo[axis].min(p[axis]);
            hi[axis] = hi[axis].max(p[axis]);
        }
    }
    match transform {
        Some(value) => eprintln!(
            "ACT1-BAKE part={part_path} shape={shape_index} stage={stage} transform={value:?} bounds={lo:?}..{hi:?}"
        ),
        None => eprintln!(
            "ACT1-BAKE part={part_path} shape={shape_index} stage={stage} transform=none bounds={lo:?}..{hi:?}"
        ),
    }
}
/// Return the root-to-parent chain and its accumulated transform for a shape.
/// The shape's own transform is deliberately excluded: it is a geometry-local
/// transform, while this parent frame is the NIF's attachment coordinate frame.
fn shape_parent_frame(
    scene: &nif::scene::Scene,
    target: usize,
) -> Option<(Vec<usize>, nif::scene::Transform, bool)> {
    fn find(
        scene: &nif::scene::Scene,
        index: usize,
        target: usize,
        path: &mut Vec<usize>,
    ) -> bool {
        if index >= scene.nodes.len() || path.contains(&index) {
            return false;
        }
        path.push(index);
        match &scene.nodes[index] {
            nif::scene::SceneNode::Shape(_) if index == target => return true,
            nif::scene::SceneNode::Node(node) => {
                for &child in &node.children {
                    if child >= 0 && find(scene, child as usize, target, path) {
                        return true;
                    }
                }
            }
            _ => {}
        }
        path.pop();
        false
    }

    let mut path = Vec::new();
    let mut found = false;
    for &root in &scene.roots {
        if find(scene, root, target, &mut path) {
            found = true;
            break;
        }
        path.clear();
    }
    if !found {
        return None;
    }

    let mut parent = nif::scene::Transform::default();
    let mut has_bip01_head = false;
    for &index in path.iter().take(path.len().saturating_sub(1)) {
        if let nif::scene::SceneNode::Node(node) = &scene.nodes[index] {
            parent = parent.mul(&node.transform);
            has_bip01_head |= node.name.as_deref() == Some("Bip01 Head");
        }
    }
    Some((path, parent, has_bip01_head))
}

/// FNV head-part NIFs can carry the inverse of the actor Head bone's bind
/// orientation in their own root/parent chain. In that case the correct
/// attachment is HeadWorld * PartParent * ShapeLocal. Check the relationship
/// from the actual NIF and skeleton transforms instead of special-casing files.
fn head_part_has_inverse_bind_frame(
    bind_head: &nif::scene::Transform,
    part_parent: &nif::scene::Transform,
) -> bool {
    let aligned = bind_head.mul(part_parent);
    let mut rotation_error = 0.0f32;
    for row in 0..3 {
        for column in 0..3 {
            let expected = if row == column { 1.0 } else { 0.0 };
            rotation_error = rotation_error.max((aligned.rotation[row][column] - expected).abs());
        }
    }
    rotation_error <= 0.02 && (aligned.scale - 1.0).abs() <= 0.02
}

fn is_head_attachment_part_path(part_path: &str) -> bool {
    let path = part_path.to_ascii_lowercase();
    path.contains("\\head\\")
        || path.contains("\\hair\\")
        || path.contains("headgear")
        || path.contains("eye")
}

/// Print every NiNode from the NIF root to this shape and compare its
/// accumulated parent frame with the actor's Bip01 Head bind frame.
fn trace_actor_nif_head_chain(
    part_path: &str,
    shape_index: usize,
    scene: &nif::scene::Scene,
    chain: Option<&(Vec<usize>, nif::scene::Transform, bool)>,
    bind_head: Option<&nif::scene::Transform>,
    shape_world: &nif::scene::Transform,
) {
    if std::env::var_os("FNV_ACT1_DEBUG").is_none() {
        return;
    }
    let Some((path, parent_frame, has_bip01_head)) = chain else {
        eprintln!("ACT1-NIF-CHAIN part={part_path} shape={shape_index} missing=shape-parent-chain");
        return;
    };
    let mut accumulated = nif::scene::Transform::default();
    for &index in path {
        match &scene.nodes[index] {
            nif::scene::SceneNode::Node(node) => {
                accumulated = accumulated.mul(&node.transform);
                eprintln!(
                    "ACT1-NIF-NODE part={part_path} shape={shape_index} index={index} name={:?} local={:?} accumulated={accumulated:?}",
                    node.name.as_deref().unwrap_or("<unnamed>"),
                    node.transform,
                );
            }
            nif::scene::SceneNode::Shape(shape) => {
                eprintln!(
                    "ACT1-NIF-SHAPE part={part_path} shape={shape_index} name={:?} local={:?} accumulated={:?}",
                    shape.name.as_deref().unwrap_or("<unnamed>"),
                    shape.transform,
                    accumulated.mul(&shape.transform),
                );
            }
            nif::scene::SceneNode::Other => {}
        }
    }
    let mut alignment = None;
    if let Some(bind) = bind_head {
        let value = bind.mul(parent_frame);
        let mut rotation_error = 0.0f32;
        for row in 0..3 {
            for column in 0..3 {
                let expected = if row == column { 1.0 } else { 0.0 };
                rotation_error = rotation_error.max((value.rotation[row][column] - expected).abs());
            }
        }
        let parent_matches = head_part_has_inverse_bind_frame(bind, parent_frame);
        let shape_matches = head_part_has_inverse_bind_frame(bind, shape_world);
        eprintln!(
            "ACT1-HEAD-FRAME part={part_path} shape={shape_index} has_Bip01_Head_node={has_bip01_head} parent_frame={parent_frame:?} actor_bind_head={bind:?} bind_head_mul_parent={value:?} rotation_error={rotation_error:.6} inverse_bind_parent={parent_matches} inverse_bind_shape={shape_matches} shape_world={shape_world:?}"
        );
        alignment = Some(parent_matches || shape_matches);
    }
    if alignment.is_none() {
        eprintln!(
            "ACT1-HEAD-FRAME part={part_path} shape={shape_index} has_Bip01_Head_node={has_bip01_head} parent_frame={parent_frame:?} actor_bind_head=missing shape_world={shape_world:?}"
        );
    }
}
/// Convert NIF skin matrices into the model-space frame of ACT1's vertices.
/// The vertex stream already includes `shape_transform` (S), so the runtime
/// matrix must be `S * M * inverse(S)` rather than the source-NIF matrix `M`.
fn actor_skinning_frame(
    data: &nif::scene::SkinningData,
    skeleton_indices: &HashMap<String, u32>,
) -> Option<(nif::scene::Transform, Option<u32>, nif::scene::Transform)> {
    let inverse_shape = nif::scene::inverse_transform(&data.shape_transform)?;
    let placed_root_parent_to_skin = data.shape_transform.mul(&data.root_parent_to_skin);
    let root_parent_skeleton_index = data.root_parent_name.as_ref()
        .and_then(|name| skeleton_indices.get(name).copied());
    let root_parent_to_skin = match root_parent_skeleton_index {
        Some(_) => placed_root_parent_to_skin,
        None => {
            let inverse_root_parent = nif::scene::inverse_transform(&data.root_parent_world)?;
            placed_root_parent_to_skin.mul(&inverse_root_parent)
        }
    };
    Some((root_parent_to_skin, root_parent_skeleton_index, inverse_shape))
}

fn extract_actor_part_geometry(
    nif: &nif::Nif,
    bytes: &[u8],
    scene: &nif::scene::Scene,
    bone_transforms: &HashMap<String, nif::scene::Transform>,
    posed_bone_transforms: Option<&HashMap<String, nif::scene::Transform>>,
    skeleton_indices: &HashMap<String, u32>,
    skeleton_hierarchy: &[crate::actor_instances::ActorSkeletonBone],
    actor_edid: &str,
    skeleton_path: &str,
    skin_diagnostics: bool,
    part_path: &str,
    diffuse_override: Option<&str>,
    bone_local: bool,
) -> Vec<(String, nif::scene::Material, Vec<([f32; 3], [f32; 3], [f32; 2])>, Option<crate::actor_instances::ActorSkinning>)> {
    let mut out = Vec::new();
    let skip_skinned = std::env::var("FNV_SKIP_SKINNED").ok().as_deref() == Some("1");
    // Actor head-part NIFs are attached to a skeleton bone, not placed by a
    // world REFR, so their standalone root transform remains part of the mesh.
    // Body/world-style actor parts keep the existing REFR-compatible walk.
    let mut static_world = HashMap::<usize, (nif::scene::Transform, Vec<i32>)>::new();
    let shape_worlds = if bone_local {
        nif::scene::world_shapes_with_root_transform(nif, bytes, scene)
    } else {
        nif::scene::world_shapes(nif, bytes, scene)
    };
    for (shape_index, world, properties) in shape_worlds {
        static_world.insert(shape_index, (world, properties));
    }
    for (si, node) in scene.nodes.iter().enumerate() {
        let nif::scene::SceneNode::Shape(shape) = node else { continue };
        if skin_diagnostics && shape.skin < 0 {
            eprintln!(
                "ACT1-SKIN-SHAPE npc={actor_edid} mesh={part_path} shape={si} skeleton={skeleton_path} result=unskinned reason=no-NiSkinInstance"
            );
        }
        let mut properties = shape.properties.clone();
        #[allow(unused_assignments)] // c-203: debug label, every branch overwrites it
        let mut placement_path = "unclassified";
        // c-275 (G1): bind-pose geometry of an unskinned head part (positions,
        // normals as they stand on the BIND head) + the head bind transform, so
        // the part is emitted with a one-bone skin on Bip01 Head and follows it.
        let mut head_attachment: Option<(Vec<[f32; 3]>, Vec<[f32; 3]>, nif::scene::Transform)> = None;
        let mesh = if shape.skin >= 0 {
            if skip_skinned {
                if std::env::var_os("FNV_ACTOR_PARTS").is_some() {
                    eprintln!("PART-PLACEMENT {part_path} shape={si} skinned=true path=skipped-by-FNV_SKIP_SKINNED");
                }
                continue;
            }
            // bind_pose_mesh performs the NiSkinData overall transform,
            // per-bone SkinToBone transforms, and the serialized LBS weights.
            // Supplying the posed skeleton map therefore evaluates the same
            // skinning path at the sampled idle pose for bodies and outfits too.
            let posed_mesh = posed_bone_transforms.and_then(|bones| {
                match nif::scene::bind_pose_mesh_with_root_transform(nif, bytes, scene, si, Some(bones), bone_local) {
                    Ok(mesh) => Some(mesh),
                    Err(error) => {
                        eprintln!("ACTOR-POSE-FALLBACK shape {si}: {error:?}");
                        None
                    }
                }
            });
            if let Some(mesh) = posed_mesh {
                placement_path = "skinned/posed-skeleton";
                mesh
            } else if bone_local {
                let Ok(mesh) = nif::scene::bind_pose_mesh_with_root_transform(nif, bytes, scene, si, Some(bone_transforms), true) else { continue };
                placement_path = "skinned/bind-skeleton";
                mesh
            } else {
                // body/outfit: vertices already in model space; place with the shape's own node transform
                let Ok(mut mesh) = nif::scene::parse_mesh(nif, bytes, shape.data as usize) else { continue };
                nif::scene::apply_source_morph(&mut mesh.positions); // c-364
                let wx = compute_world_transform(scene, si);
                for p in mesh.positions.iter_mut() { *p = apply_mat4(&wx, *p); }
                for n in mesh.normals.iter_mut() { *n = apply_mat4_dir(&wx, *n); }
                placement_path = "skinned/model-transform-fallback";
                mesh
            }
        } else {
            let Some((world, inherited_properties)) = static_world.get(&si) else { continue };
            properties = inherited_properties.clone();
            let Ok(mut mesh) = nif::scene::parse_mesh(nif, bytes, shape.data as usize) else { continue };
            nif::scene::apply_source_morph(&mut mesh.positions); // c-364
            trace_actor_positions(part_path, si, "shape-local", None, &mesh.positions);
            for position in &mut mesh.positions { *position = world.transform_point(*position); }
            for normal in &mut mesh.normals { *normal = world.transform_normal(*normal); }
            trace_actor_positions(part_path, si, "NIF-root+shape", Some(*world), &mesh.positions);
            // c-157: unskinned head parts (hair, eyebrows, beards, eyes, hats) hang on the head bone in the original
            let mut head_attached = false;
            let mut full_head_frame_attached = false;
            if bone_local {
                if let Some(bind) = bone_transforms.get("Bip01 Head") {
                    head_attached = true;
                    let part_chain = if is_head_attachment_part_path(part_path) {
                        shape_parent_frame(scene, si)
                    } else {
                        None
                    };
                    if is_head_attachment_part_path(part_path) {
                        trace_actor_nif_head_chain(
                            part_path,
                            si,
                            scene,
                            part_chain.as_ref(),
                            Some(bind),
                            world,
                        );
                    }
                    let inverse_bind_frame = part_chain.as_ref().map_or(false, |(_, parent, _)| {
                        head_part_has_inverse_bind_frame(bind, parent)
                    }) || head_part_has_inverse_bind_frame(bind, world);
                    if inverse_bind_frame {
                        // The NIF node/shape chain supplies the inverse Head
                        // bind basis (confirmed by the per-shape matrix check). Attach it as
                        // a child of the full current Head transform:
                        // PosedHead * NIF-parent-chain * Shape-local * vertex.
                        // The old position-only transform dropped this cancelling
                        // rotation, leaving mouth/eye width aligned along Z.
                        let head_world = posed_bone_transforms
                            .and_then(|bones| bones.get("Bip01 Head"))
                            .unwrap_or(bind);
                        head_attachment = Some((
                            mesh.positions.iter().map(|p| bind.transform_point(*p)).collect(),
                            mesh.normals.iter().map(|n| bind.transform_normal(*n)).collect(),
                            *bind,
                        ));
                        for position in &mut mesh.positions {
                            *position = head_world.transform_point(*position);
                        }
                        for normal in &mut mesh.normals {
                            *normal = head_world.transform_normal(*normal);
                        }
                        full_head_frame_attached = true;
                        trace_actor_positions(
                            part_path,
                            si,
                            "Bip01-Head-full-frame-compose",
                            Some(*head_world),
                            &mesh.positions,
                        );
                    } else {
                        // Keep the existing fallback for head assets whose
                        // NIF root is not the inverse of this skeleton's Head
                        // bind frame, and for non-head bone-local meshes.
                        let head = nif::scene::Transform { translation: bind.translation, rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], scale: bind.scale };
                        for position in &mut mesh.positions { *position = head.transform_point(*position); }
                        for normal in &mut mesh.normals { *normal = head.transform_normal(*normal); }
                        head_attachment = Some((mesh.positions.clone(), mesh.normals.clone(), *bind));
                        if let Some(posed) = posed_bone_transforms.and_then(|m| m.get("Bip01 Head")) {
                            let r = &bind.rotation;
                            let inv_rot = [[r[0][0], r[1][0], r[2][0]], [r[0][1], r[1][1], r[2][1]], [r[0][2], r[1][2], r[2][2]]];
                            let inv_s = if bind.scale.abs() > 1e-6 { 1.0 / bind.scale } else { 1.0 };
                            let t = bind.translation;
                            let it = [
                                -(inv_rot[0][0] * t[0] + inv_rot[0][1] * t[1] + inv_rot[0][2] * t[2]) * inv_s,
                                -(inv_rot[1][0] * t[0] + inv_rot[1][1] * t[1] + inv_rot[1][2] * t[2]) * inv_s,
                                -(inv_rot[2][0] * t[0] + inv_rot[2][1] * t[1] + inv_rot[2][2] * t[2]) * inv_s,
                            ];
                            let bind_inv = nif::scene::Transform { translation: it, rotation: inv_rot, scale: inv_s };
                            let delta = posed.mul(&bind_inv);
                            for position in &mut mesh.positions { *position = delta.transform_point(*position); }
                            for normal in &mut mesh.normals { *normal = delta.transform_normal(*normal); }
                            trace_actor_positions(part_path, si, "Bip01-Head-idle-delta-fallback", Some(delta), &mesh.positions);
                        }
                    }
                }
            }
            placement_path = if bone_local {
                if head_attached {
                    if full_head_frame_attached {
                        "unskinned/NIF-root+shape+full-Bip01-Head-frame"
                    } else {
                        "unskinned/NIF-root+shape-to-Bip01-Head+idle-delta-fallback"
                    }
                } else {
                    "unskinned/NIF-root+shape (missing-Bip01-Head)"
                }
            } else {
                "unskinned/NIF-root+shape"
            };
            mesh
        };
        // Preserve the sampled idle pose in the existing ACT1 vertex stream,
        // but evaluate the same geometry against the skeleton's local bind pose.
        let bind_skin_mesh = if shape.skin >= 0 {
            match nif::scene::bind_pose_mesh_with_root_transform(
                nif, bytes, scene, si, Some(bone_transforms), bone_local,
            ) {
                Ok(mesh) => Some(mesh),
                Err(error) => {
                    if skin_diagnostics {
                        eprintln!("ACT1-SKIN-BIND-ERROR npc={actor_edid} mesh={part_path} shape={si} skeleton={skeleton_path} {error:?}");
                    }
                    None
                }
            }
        } else { None };
        trace_actor_positions(part_path, si, "ACT1-serialized-space", None, &mesh.positions);
        if std::env::var_os("FNV_ACT1_DEBUG").is_some() {
            eprintln!("ACT1-BAKE part={part_path} shape={si} skinned={} placement={placement_path} per_mesh_transform=identity", shape.skin >= 0);
        }
        if std::env::var_os("FNV_ACTOR_PARTS").is_some() {
            eprintln!("PART-PLACEMENT {part_path} shape={si} skinned={} path={placement_path}", shape.skin >= 0);
        }
        // Dismemberment caps (gore meat caps) are hidden until a limb is severed.
        let material = nif::scene::material(nif, bytes, &properties);
        let first_texture = material.textures.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
        if first_texture.contains("gore\\meatcap") { continue; }
        let texture = diffuse_override.map(str::to_owned)
            .or_else(|| material.textures.first().filter(|s| !s.is_empty()).cloned())
            .unwrap_or_default();
        let source_skin = if shape.skin >= 0 {
            match nif::scene::skinning_data_with_root_transform(nif, bytes, scene, si, bone_local) {
                Ok(data) => Some(data),
                Err(error) => {
                    eprintln!("ACT1-SKIN-EXPORT-ERROR npc={actor_edid} mesh={part_path} shape={si} skeleton={skeleton_path} {error:?}");
                    None
                }
            }
        } else { None };
        let triangles = &mesh.triangles;
        let mut verts = Vec::with_capacity(triangles.len() * 3);
        let mut raw_expanded_weights = Vec::with_capacity(triangles.len() * 3);
        let mut bind_expanded_vertices = Vec::with_capacity(triangles.len() * 3);
        for tri in triangles {
            for &vi in tri {
                let i = vi as usize;
                if i >= mesh.positions.len() { continue; }
                let p = mesh.positions[i];
                let n = mesh.normals.get(i).copied().unwrap_or([0.0, 0.0, 1.0]);
                let uv = mesh.uvs.get(i).copied().unwrap_or([0.0, 0.0]);
                verts.push((p, n, uv));
                if let Some((positions, normals, _)) = head_attachment.as_ref() {
                    if let (Some(position), Some(normal)) = (positions.get(i).copied(), normals.get(i).copied()) {
                        bind_expanded_vertices.push(crate::actor_instances::ActorBindVertex { position, normal });
                    }
                }
                if let Some(data) = source_skin.as_ref() {
                    raw_expanded_weights.push(data.vertex_weights.get(i).cloned().unwrap_or_default());
                    if let Some(bind_mesh) = bind_skin_mesh.as_ref() {
                        if let (Some(position), Some(normal)) = (
                            bind_mesh.positions.get(i).copied(),
                            bind_mesh.normals.get(i).copied(),
                        ) {
                            bind_expanded_vertices.push(crate::actor_instances::ActorBindVertex { position, normal });
                        }
                    }
                }
            }
        }
        if skin_diagnostics && source_skin.is_some() && bind_expanded_vertices.len() != verts.len() {
            eprintln!("ACT1-SKIN-BIND-DIAG npc={actor_edid} mesh={part_path} shape={si} bind_vertices={} expected_vertices={}", bind_expanded_vertices.len(), verts.len());
        }
        // c-275 (G1): an unskinned head part rides Bip01 Head: one bone, weight 255,
        // inverse bind = inverse(head bind), runtime = PosedHead · HeadBind⁻¹ · bind vertex.
        let attached_skinning = (|| {
            let (_, _, bind) = head_attachment.as_ref()?;
            if bind_expanded_vertices.len() != verts.len() { return None; }
            let skeleton_index = *skeleton_indices.get("Bip01 Head")?;
            let inverse = nif::scene::inverse_transform(bind)?;
            Some(crate::actor_instances::ActorSkinning {
                root_parent_to_skin: identity_mat4(),
                root_parent_skeleton_index: None,
                bones: vec![crate::actor_instances::ActorSkinBone {
                    skeleton_index,
                    name: "Bip01 Head".to_owned(),
                    inverse_bind: transform_to_mat4(inverse),
                }],
                influences: vec![crate::actor_instances::ActorInfluence { bone_indices: [0; 4], weights: [255, 0, 0, 0] }; verts.len()],
                skeleton_bones: skeleton_hierarchy.to_vec(),
                bind_vertices: bind_expanded_vertices.clone(),
            })
        })();
        let skinning = source_skin.and_then(|data| {
            if data.bone_names.is_empty() || data.bone_names.len() > 256 {
                if skin_diagnostics {
                    let reason = if data.bone_names.is_empty() { "empty-bone-list" } else { "more-than-256-bones" };
                    eprintln!("ACT1-SKIN-REJECT npc={actor_edid} mesh={part_path} shape={si} skeleton={skeleton_path} reason={reason}");
                }
                return None;
            }
            if raw_expanded_weights.len() != verts.len() {
                if skin_diagnostics {
                    eprintln!("ACT1-SKIN-REJECT npc={actor_edid} mesh={part_path} shape={si} skeleton={skeleton_path} reason=expanded-weight/vertex-count-mismatch weights={} vertices={}", raw_expanded_weights.len(), verts.len());
                }
                return None;
            }
            let (root_parent_to_skin, root_parent_skeleton_index, inverse_shape) =
                match actor_skinning_frame(&data, skeleton_indices) {
                    Some(value) => value,
                    None => {
                        if skin_diagnostics {
                            eprintln!("ACT1-SKIN-REJECT npc={actor_edid} mesh={part_path} shape={si} skeleton={skeleton_path} reason=invalid-skinning-frame");
                        }
                        return None;
                    }
                };
            let bones: Option<Vec<crate::actor_instances::ActorSkinBone>> = data.bone_names.iter()
                .zip(data.skin_to_bone.iter())
                .map(|(name, inverse_bind)| skeleton_indices.get(name).map(|&skeleton_index| {
                    let model_space_inverse_bind = inverse_bind.mul(&inverse_shape);
                    crate::actor_instances::ActorSkinBone {
                        skeleton_index,
                        name: name.clone(),
                        inverse_bind: transform_to_mat4(model_space_inverse_bind),
                    }
                }))
                .collect();
            let bones = match bones {
                Some(bones) => bones,
                None => {
                    if skin_diagnostics {
                        let missing = first_missing_skeleton_bone(&data.bone_names, skeleton_indices)
                            .unwrap_or("<unknown>");
                        eprintln!("ACT1-SKIN-REJECT npc={actor_edid} mesh={part_path} shape={si} skeleton={skeleton_path} reason=bone-not-in-skeleton bone={missing:?}");
                    }
                    return None;
                }
            };
            let influences = match raw_expanded_weights.iter()
                .map(|weights| crate::actor_instances::quantize_vertex_influences(weights))
                .collect::<Result<Vec<_>, _>>() {
                    Ok(influences) => influences,
                    Err(error) => {
                        if skin_diagnostics {
                            eprintln!("ACT1-SKIN-REJECT npc={actor_edid} mesh={part_path} shape={si} skeleton={skeleton_path} reason=invalid-influence detail={error:?}");
                        }
                        return None;
                    }
                };
            Some(crate::actor_instances::ActorSkinning {
                root_parent_to_skin: transform_to_mat4(root_parent_to_skin),
                root_parent_skeleton_index,
                bones,
                influences,
                skeleton_bones: skeleton_hierarchy.to_vec(),
                bind_vertices: bind_expanded_vertices,
            })
        });
        let skinning = skinning.or(attached_skinning);
        if !verts.is_empty() { out.push((texture, material.clone(), verts, skinning)); }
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
    fn hand_built_npc(full_name: Option<&[u8]>) -> esm::Record {
        let mut subrecords = vec![sub(b"EDID", b"GSChet\0")];
        if let Some(name) = full_name {
            subrecords.push(sub(b"FULL", name));
        }
        let data_size = subrecords.iter()
            .map(|subrecord| 6 + subrecord.data.len())
            .sum::<usize>() as u32;
        esm::Record {
            header: esm::RecordHeader {
                kind: esm::sig::NPC_,
                data_size,
                flags: 0,
                form_id: FormId(0x0000_1234),
                revision: 0,
                version: 0,
                unknown: 0,
            },
            subrecords,
        }
    }
    #[test]
    fn npc_display_name_uses_base_npc_full_or_edid() {
        let named = hand_built_npc(Some(b"Chet\0"));
        assert_eq!(named.header.kind, esm::sig::NPC_);
        let named_edid = named.editor_id().unwrap();
        assert_eq!(npc_display_name(named.full_name().as_deref(), &named_edid), "Chet");

        let unnamed = hand_built_npc(None);
        assert_eq!(unnamed.header.kind, esm::sig::NPC_);
        let unnamed_edid = unnamed.editor_id().unwrap();
        assert_eq!(npc_display_name(unnamed.full_name().as_deref(), &unnamed_edid), "GSChet");
    }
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
    fn armor_bmdt_reads_only_the_biped_flags_word() {
        let mut bmdt = 0x0000_001c_u32.to_le_bytes().to_vec();
        bmdt.extend_from_slice(&[0x04, 0xAA, 0xBB]); // general flags and unused bytes
        let subs = vec![sub(b"EDID", b"TestArmor\0"), sub(b"BMDT", &bmdt)];
        assert_eq!(biped_mask_from_subrecords(&subs), 0x1c);
        assert_eq!(biped_mask_from_subrecords(&[sub(b"DATA", &[1, 2, 3, 4])]), 0);
    }

    #[test]
    fn race_body_indices_map_to_biped_body_and_hand_slots() {
        assert_eq!(race_body_biped_mask(0), 0x04); // Upper Body
        assert_eq!(race_body_biped_mask(1), 0x08); // Left Hand
        assert_eq!(race_body_biped_mask(2), 0x10); // Right Hand
        assert_eq!(race_body_biped_mask(3), 0x04); // Upper Body Texture
    }

    #[test]
    fn outfit_masks_hide_covered_race_parts_and_lower_priority_armors() {
        let armor = |path: &str, slot_mask| ModelPart {
            path: path.to_owned(), slot_mask, ..ModelPart::default()
        };
        let (outfit, covered) = select_outfit_parts(vec![
            armor("armor\\republican_02.nif", 0x04),
            armor("armor\\duplicate_upperbody.nif", 0x04),
            armor("armor\\left_glove.nif", 0x08),
        ], "TestNPC");
        assert_eq!(outfit.iter().map(|p| p.path.as_str()).collect::<Vec<_>>(), vec![
            "armor\\republican_02.nif", "armor\\left_glove.nif",
        ]);
        assert_eq!(covered, 0x0c);

        let race_parts = vec![
            armor("characters\\_male\\upperbody.nif", 0x04),
            armor("characters\\_male\\lefthand.nif", 0x08),
            armor("characters\\_male\\righthand.nif", 0x10),
        ];
        let visible = filter_parts_by_biped_mask(race_parts, covered, "TestNPC");
        assert_eq!(visible.iter().map(|p| p.path.as_str()).collect::<Vec<_>>(), vec![
            "characters\\_male\\righthand.nif",
        ]);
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

    #[test]
    fn posed_child_local_rotation_replaces_bind_rotation_before_skinning() {
        use nif::scene::{NodeData, Scene, SceneNode, Transform};

        let bind_child = Transform {
            translation: [0.0, 0.0, 2.0],
            // Non-identity bind-local rotation: +90 degrees about X.
            rotation: [
                [1.0, 0.0, 0.0],
                [0.0, 0.0, -1.0],
                [0.0, 1.0, 0.0],
            ],
            scale: 1.0,
        };
        let posed_child = Transform {
            translation: [0.0, 0.0, 2.0],
            // KF local rotation: +90 degrees about Y. It replaces bind_child.rotation.
            rotation: [
                [0.0, 0.0, 1.0],
                [0.0, 1.0, 0.0],
                [-1.0, 0.0, 0.0],
            ],
            scale: 1.0,
        };
        let scene = Scene {
            roots: vec![0],
            nodes: vec![
                SceneNode::Node(NodeData {
                    name: Some("Root".to_owned()),
                    flags: 0,
                    transform: Transform::default(),
                    children: vec![1],
                    properties: Vec::new(),
                    extra_data: Vec::new(),
                }),
                SceneNode::Node(NodeData {
                    name: Some("Child".to_owned()),
                    flags: 0,
                    transform: bind_child,
                    children: Vec::new(),
                    properties: Vec::new(),
                    extra_data: Vec::new(),
                }),
            ],
            errors: Vec::new(),
        };
        let local_tracks = HashMap::from([("Child".to_owned(), posed_child)]);
        let posed_world = build_bone_world_map_from_local_tracks(&scene, &local_tracks);

        // SkinToBone = inverse(bind_child); root-parent and skin transforms are identity.
        let skin_to_bone = Transform {
            translation: [0.0, -2.0, 0.0],
            rotation: [
                [1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.0, -1.0, 0.0],
            ],
            scale: 1.0,
        };
        let child_skin_matrix = posed_world["Child"].mul(&skin_to_bone);
        let result = child_skin_matrix.transform_point([0.0, 1.0, 0.0]);
        assert!((result[0] - -1.0).abs() < 1.0e-5, "x = {:?}", result);
        assert!((result[1] - -2.0).abs() < 1.0e-5, "y = {:?}", result);
        assert!((result[2] - 2.0).abs() < 1.0e-5, "z = {:?}", result);
    }
}

#[cfg(test)]
mod head_part_frame_tests {
    use super::*;

    #[test]
    fn inverse_head_bind_basis_restores_mouth_width_axis() {
        let bind_head = nif::scene::Transform {
            translation: [0.0, 0.0, 100.0],
            rotation: [
                [0.0, 0.0, -1.0],
                [0.0, 1.0, 0.0],
                [1.0, 0.0, 0.0],
            ],
            scale: 1.0,
        };
        // Rounded NIF-root matrix from FNV_ACT1_DEBUG (including its small tilt).
        let part_parent = nif::scene::Transform {
            translation: [0.0; 3],
            rotation: [
                [0.0000024, 0.0024, 0.99999],
                [0.0, 0.99999, -0.0024],
                [-1.0, 0.0, 0.0000024],
            ],
            scale: 1.0,
        };
        assert!(head_part_has_inverse_bind_frame(&bind_head, &part_parent));
        let attachment = bind_head.mul(&part_parent);
        let left = attachment.transform_point([-2.24, 4.5, 0.36]);
        let right = attachment.transform_point([2.23, 4.5, 0.36]);
        assert!((left[0] + 2.24).abs() < 0.03, "left={left:?}");
        assert!((right[0] - 2.23).abs() < 0.03, "right={right:?}");
        assert!((left[2] - 100.36).abs() < 0.03, "left={left:?}");
        assert!((right[2] - 100.36).abs() < 0.03, "right={right:?}");
    }
}
#[cfg(test)]
mod actor_skin_frame_tests {
    use super::*;
    #[test]
    fn actor_skin_diagnostics_filter_exact_npc_editor_ids_case_insensitively() {
        let filter = Some("GSEasyPete,GSSettlerAAM,GSSettlerAM");
        assert!(actor_skin_diagnostics_enabled(filter, "GSEasyPete"));
        assert!(actor_skin_diagnostics_enabled(filter, "gssettleraam"));
        assert!(actor_skin_diagnostics_enabled(filter, "GSSettlerAM"));
        assert!(!actor_skin_diagnostics_enabled(filter, "GSSettler"));
        assert!(!actor_skin_diagnostics_enabled(None, "GSEasyPete"));
    }
    #[test]
    fn first_missing_skeleton_bone_reports_exact_source_name() {
        let names = vec!["Bip01".to_owned(), "Bip01 Spine2".to_owned()];
        let skeleton = HashMap::from([("Bip01".to_owned(), 0)]);
        assert_eq!(first_missing_skeleton_bone(&names, &skeleton), Some("Bip01 Spine2"));
    }
    #[test]
    fn act1_skin_matrices_are_conjugated_into_part_model_space() {
        let shape = nif::scene::Transform {
            translation: [100.0, 0.0, 0.0],
            rotation: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            scale: 1.0,
        };
        let source = nif::scene::SkinningData {
            root_parent_to_skin: nif::scene::Transform::default(),
            root_parent_world: nif::scene::Transform::default(),
            root_parent_name: Some("Bip01 Head".to_owned()),
            shape_transform: shape,
            bone_names: vec!["Bip01 Head".to_owned()],
            skin_to_bone: vec![nif::scene::Transform::default()],
            vertex_weights: Vec::new(),
        };
        let skeleton_indices = HashMap::from([("Bip01 Head".to_owned(), 7)]);
        let (root_parent_to_skin, parent_index, inverse_shape) =
            actor_skinning_frame(&source, &skeleton_indices).unwrap();
        assert_eq!(parent_index, Some(7));

        // The source NIF pose moves this vertex five units along local Y.
        let posed_bone = nif::scene::Transform {
            translation: [0.0, 5.0, 0.0],
            ..nif::scene::Transform::default()
        };
        let source_vertex = [1.0, 2.0, 3.0];
        let original_matrix = source.root_parent_to_skin.mul(&posed_bone)
            .mul(&nif::scene::Transform::default());
        let adjusted_inverse_bind = nif::scene::Transform::default().mul(&inverse_shape);
        let root_parent_pose = nif::scene::Transform::default();
        let root_parent_inverse = nif::scene::inverse_transform(&root_parent_pose).unwrap();
        let runtime_matrix = root_parent_to_skin.mul(&root_parent_inverse)
            .mul(&posed_bone).mul(&adjusted_inverse_bind);
        let bind_model_vertex = shape.transform_point(source_vertex);
        let expected = shape.transform_point(original_matrix.transform_point(source_vertex));
        let actual = runtime_matrix.transform_point(bind_model_vertex);
        for axis in 0..3 {
            assert!((actual[axis] - expected[axis]).abs() < 1.0e-5);
        }

        let old_actual = original_matrix.transform_point(bind_model_vertex);
        let old_error = (0..3)
            .map(|axis| (old_actual[axis] - expected[axis]).powi(2))
            .sum::<f32>()
            .sqrt();
        assert!(old_error > 0.5, "old frame mismatch was only {old_error}");
    }
}
