//! Actor meshes: a skeleton's bones, and the shapes of an actor's part files brought into the
//! skeleton's bind pose with up to four bone influences per vertex, so every part of an actor
//! shares one bone palette. Skin conventions from NVForever (engine nif_spawn.rs and
//! docs/spec-notes/nif.md §6, actors.md §1.2): a bone's skin transform is
//! inverse(bone bind world) ∘ shape bind world; skinned shapes bind to skeleton nodes by name;
//! rigid parts hang from the nearest ancestor node the skeleton has, else from the bone their
//! root's `Prn` names, else from `Bip01 Head` (else the skeleton's root).

use crate::{apply, compose, normalize_texture, rotate, Alpha};
use fnv_nif::file::NifFile;
use fnv_nif::scene::{mesh_data, scene_objects, Decoded, SceneObject, Transform};
use fnv_nif::schema::Schema;
use fnv_nif::value::{Struct, Value};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct Bone {
    pub name: String,
    pub parent: Option<usize>,
    /// Transform relative to the parent.
    pub local: Transform,
    /// Bind pose in skeleton space.
    pub world: Transform,
}

/// A skeleton's nodes, parents before children.
#[derive(Clone, Debug, Default)]
pub struct Skeleton {
    pub bones: Vec<Bone>,
    pub by_name: HashMap<String, usize>,
}

/// One shape of an actor part in the skeleton's bind pose.
#[derive(Clone, Debug, Default)]
pub struct ActorShape {
    pub name: String,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub colors: Vec<[u8; 4]>,
    pub indices: Vec<u32>,
    pub texture: Option<String>,
    pub alpha: Option<Alpha>,
    /// Skeleton bone indices and weights (summing to 1) per vertex.
    pub bones: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
    pub skinned: bool,
    /// Drawn with the hair shader (hair, beards, brows): its vertex colours were a mask,
    /// not a colour, and are left white; the hair colour tints it.
    pub hair: bool,
    /// No light on it (`BSShaderNoLightingProperty`): a Securitron's face, a glow.
    pub unlit: bool,
    /// Its shader is the skin shader (type 14): the race's skin and tone go on it, not on
    /// the underwear or clothes beside it.
    pub skin_shader: bool,
    /// The part model it came from (set by the cooker; its `.tri` beside it).
    pub source: String,
    /// A worn model's skin shape: 1 the body's skin, 2 the hands' (set by the cooker); its
    /// texture is the wearer's skin.
    pub skin: u8,
    /// The body part each triangle belongs to (`BSDismemberSkinInstance`: 0-14 the parts, 1xx a
    /// section cap, 2xx a torso cap, x000 a torso section, `NO_PART` where the shape has no
    /// partitions), one a triangle in `indices` order [NVForever dismemberment.md §2.5].
    pub tri_part: Vec<u16>,
    /// A dismemberment cap: not drawn on an intact actor, drawn when its part is gone.
    pub cap: bool,
    /// Which triangles are caps inside a shape of drawn ones (split off when the shape is
    /// done).
    pub cap_tris: Vec<bool>,
}

/// A triangle with no body part (a shape without partitions).
pub const NO_PART: u16 = 0xFFFF;

/// Each partition of a skinned shape: its body part, whether it is a cap (part-flag bit 0
/// clear and a cap body part, 1xx or 2xx), and its triangles in the shape's vertex numbers
/// with the corners sorted.
fn partition_triangles(dec: &Decoded, skin: Option<&Struct>) -> Vec<(i64, bool, std::collections::HashSet<[u32; 3]>)> {
    let Some(parts) = skin.and_then(|si| si.list("partitions")) else { return Vec::new() };
    let info: Vec<(i64, bool)> = parts
        .iter()
        .map(|p| match p {
            Value::Struct(p) => {
                let body = p.int("body_part").unwrap_or(-1);
                (body, p.int("part_flag").is_some_and(|f| f & 1 == 0) && (100..300).contains(&body))
            }
            _ => (-1, false),
        })
        .collect();
    // The triangles of every partition: `cap_triangles` over each one by itself.
    (0..info.len())
        .map(|k| {
            let only: Vec<bool> = (0..info.len()).map(|j| j == k).collect();
            (info[k].0, info[k].1, cap_triangles(dec, skin, &only))
        })
        .collect()
}

/// The triangles of a skinned shape's cap partitions (`is_cap`, by partition), in the
/// shape's own vertex numbers, corners sorted: from `NiSkinPartition`, whose partitions
/// follow the dismember list's order (nif.xml).
fn cap_triangles(dec: &Decoded, skin: Option<&Struct>, is_cap: &[bool]) -> std::collections::HashSet<[u32; 3]> {
    let mut out = std::collections::HashSet::new();
    let Some(sp) = skin.and_then(|si| si.block_ref("skin_partition")).filter(|&r| r >= 0).and_then(|r| dec.get(r)) else { return out };
    let Some(parts) = sp.list("partitions") else { return out };
    for (k, p) in parts.iter().enumerate() {
        let Value::Struct(p) = p else { continue };
        if !is_cap.get(k).copied().unwrap_or(false) {
            continue;
        }
        let Some(map) = p.ints("vertex_map") else { continue };
        let at = |i: i64| map.get(i as usize).map(|&v| v as u32);
        let mut add = |a: i64, b: i64, c: i64| {
            if let (Some(a), Some(b), Some(c)) = (at(a), at(b), at(c)) {
                if a != b && b != c && a != c {
                    let mut t = [a, b, c];
                    t.sort_unstable();
                    out.insert(t);
                }
            }
        };
        if let Some(t) = p.ints("triangles") {
            for c in t.chunks(3).filter(|c| c.len() == 3) {
                add(c[0], c[1], c[2]);
            }
        }
        // Strips: each as its own list, or all in one cut by their lengths.
        let strips: Vec<Vec<i64>> = match p.get("strips") {
            Some(Value::List(v)) => v.iter().filter_map(|s| if let Value::IntList(s) = s { Some(s.clone()) } else { None }).collect(),
            Some(Value::IntList(all)) => {
                let mut rest = all.as_slice();
                let mut v = Vec::new();
                for &len in p.ints("strip_lengths").unwrap_or(&[]) {
                    let len = (len as usize).min(rest.len());
                    v.push(rest[..len].to_vec());
                    rest = &rest[len..];
                }
                v
            }
            _ => Vec::new(),
        };
        for s in strips {
            for w in s.windows(3) {
                add(w[0], w[1], w[2]);
            }
        }
    }
    out
}

/// Inverse of a rigid transform with uniform scale.
pub fn inverse(t: &Transform) -> Transform {
    let r = &t.rotation;
    let rt = [r[0], r[3], r[6], r[1], r[4], r[7], r[2], r[5], r[8]];
    let s = if t.scale != 0.0 { 1.0 / t.scale } else { 1.0 };
    let inv = Transform { translation: [0.0; 3], rotation: rt, scale: s };
    let p = apply(&inv, t.translation);
    Transform { translation: [-p[0], -p[1], -p[2]], rotation: rt, scale: s }
}

pub fn mul(a: &Transform, b: &Transform) -> Transform {
    compose(a, b)
}

fn parse(data: &[u8], schema: &Schema) -> Result<(NifFile, Vec<u8>), String> {
    let file = NifFile::parse(data, Some(schema)).map_err(|e| e.to_string())?;
    Ok((file, data.to_vec()))
}

/// The skeleton's nodes from a `skeleton.nif`.
pub fn skeleton(data: &[u8], schema: &Schema) -> Result<Skeleton, String> {
    let (file, bytes) = parse(data, schema)?;
    let dec = Decoded::new(&file, &bytes, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    let mut sk = Skeleton::default();
    let mut index_of: HashMap<usize, usize> = HashMap::new();
    // Depth-first from the roots so parents come first.
    let mut stack: Vec<usize> = objects.iter().filter(|o| o.is_node && o.parent.is_none()).map(|o| o.block).collect();
    stack.reverse();
    while let Some(b) = stack.pop() {
        let o = by_block[&b];
        let parent = o.parent.and_then(|p| index_of.get(&p).copied());
        let world = match parent {
            Some(p) => compose(&sk.bones[p].world, &o.transform),
            None => o.transform,
        };
        let name = o.name.clone().unwrap_or_default();
        index_of.insert(b, sk.bones.len());
        sk.by_name.entry(name.clone()).or_insert(sk.bones.len());
        sk.bones.push(Bone { name, parent, local: o.transform, world });
        for &c in o.children.iter().rev() {
            if by_block.get(&c).is_some_and(|c| c.is_node) {
                stack.push(c);
            }
        }
    }
    if sk.bones.is_empty() {
        return Err("skeleton without nodes".into());
    }
    Ok(sk)
}

fn root_prn(dec: &Decoded) -> Option<String> {
    let root = dec.get(0)?;
    for &e in root.refs("extra_data").unwrap_or(&[]) {
        let Some(x) = dec.get(e) else { continue };
        if x.text("name").is_some_and(|n| n.eq_ignore_ascii_case("prn")) {
            if let Some(v) = x.text("string_data") {
                return Some(v.to_string());
            }
        }
    }
    None
}

/// Top four influences per vertex from NiSkinData, normalised (NVForever's rule).
fn weights(skin_data: &Struct, vertices: usize) -> Option<(Vec<[u16; 4]>, Vec<[f32; 4]>)> {
    let bones = skin_data.list("bone_list")?;
    let mut infl: Vec<Vec<(u16, f32)>> = vec![Vec::new(); vertices];
    for (b, bone) in bones.iter().enumerate() {
        let Value::Struct(bone) = bone else { continue };
        for w in bone.list("vertex_weights").unwrap_or_default() {
            let Value::Struct(w) = w else { continue };
            let (Some(i), Some(wt)) = (w.int("index"), w.float("weight")) else { continue };
            if let Some(v) = infl.get_mut(i as usize) {
                v.push((b as u16, wt));
            }
        }
    }
    let mut j = Vec::with_capacity(vertices);
    let mut wv = Vec::with_capacity(vertices);
    for mut v in infl {
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        v.truncate(4);
        let sum: f32 = v.iter().map(|x| x.1).sum();
        let mut jj = [0u16; 4];
        let mut ww = [0f32; 4];
        for (k, (b, w)) in v.iter().enumerate() {
            jj[k] = *b;
            ww[k] = if sum > 0.0 { w / sum } else { 0.0 };
        }
        if sum <= 0.0 {
            ww[0] = 1.0;
        }
        j.push(jj);
        wv.push(ww);
    }
    Some((j, wv))
}

fn near(a: &[f32; 9], b: &[f32; 9]) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.02)
}

/// The shapes of one part file in the skeleton's bind pose. `hat`: the actor wears headgear
/// (a hair model's `Hat` shape instead of `NoHat`). `texture`: replaces every shape's diffuse
/// texture (race parts, hair). Shapes whose bones the skeleton lacks are left out (counted in
/// the second value).
pub fn part_shapes(data: &[u8], schema: &Schema, sk: &Skeleton, hat: bool, texture: Option<&str>) -> Result<(Vec<ActorShape>, usize), String> {
    part_shapes_morphed(data, schema, sk, hat, texture, &mut |_, _, _| {})
}

/// [`part_shapes`], each shape's vertices first given to `morph` (the shape's name, how
/// many shapes the file has, its vertex positions in its own space, the file's order):
/// an NPC's FaceGen shape on its head and the parts fitted to it.
pub fn part_shapes_morphed(data: &[u8], schema: &Schema, sk: &Skeleton, hat: bool, texture: Option<&str>, morph: &mut dyn FnMut(&str, usize, &mut [[f32; 3]])) -> Result<(Vec<ActorShape>, usize), String> {
    let (file, bytes) = parse(data, schema)?;
    let dec = Decoded::new(&file, &bytes, schema);
    let objects = scene_objects(&file, &dec);
    let shape_count = objects.iter().filter(|o| !o.is_node && dec.get(o.block as i32).and_then(|s| s.block_ref("data")).is_some()).count();
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    let prn = root_prn(&dec).and_then(|n| sk.by_name.get(&n).copied());
    let mut out = Vec::new();
    let mut skins: Vec<bool> = Vec::new();
    let mut dropped = 0;
    for o in objects.iter().filter(|o| !o.is_node) {
        let Some(shape) = dec.get(o.block as i32) else { continue };
        let name = o.name.clone().unwrap_or_default();
        // Hidden or marker shapes, and the hair shape for the other headgear state.
        let mut hidden = false;
        let mut cur = Some(o);
        while let Some(c) = cur {
            if dec.get(c.block as i32).and_then(|s| s.int("flags")).is_some_and(|f| f & 1 != 0) {
                hidden = true;
            }
            if c.name.as_deref().is_some_and(|n| n.to_ascii_lowercase().starts_with("editormarker")) {
                hidden = true;
            }
            cur = c.parent.and_then(|p| by_block.get(&p).copied());
        }
        let lname = name.to_ascii_lowercase();
        if hidden || (lname == "hat" && !hat) || (lname == "nohat" && hat) {
            continue;
        }
        let Some(sdata) = shape.block_ref("data").and_then(|d| dec.get(d)) else { continue };
        let mut mesh = mesh_data(sdata);
        morph(&name, shape_count, &mut mesh.positions);
        let n = mesh.positions.len();
        if n == 0 || mesh.triangles.is_empty() {
            continue;
        }
        if texture.is_none() && crate::helper_shape(&dec, shape) {
            continue;
        }
        let (tex, alpha, unlit) = crate::material_lit(&dec, shape);
        // The part's texture is laid on after the loop (skin shapes only, when it has any).
        let tex = if texture.is_some() { tex.or_else(|| texture.and_then(normalize_texture)) } else { tex };
        let skin_shader = crate::skin_shader(&dec, shape);
        let indices: Vec<u32> = mesh.triangles.iter().filter(|t| t.iter().all(|&i| (i as usize) < n)).flatten().copied().collect();
        let uvs = mesh.uv_sets.first().cloned().filter(|u| u.len() == n).unwrap_or_else(|| vec![[0.0; 2]; n]);
        // Hair-shader shapes keep a mask in their vertex colours (red 0.04-0.39, green and
        // blue 1 in `hairbase.nif`): multiplied in, the hair turned cyan [observed by
        // NVForever, nvf-assets actor.rs]; left white.
        let hair = crate::hair_shader(&dec, shape);
        let colors: Vec<[u8; 4]> = if mesh.colors.len() == n && !hair {
            mesh.colors.iter().map(|c| c.map(|x| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)).collect()
        } else {
            vec![[255; 4]; n]
        };
        let normals_in = if mesh.normals.len() == n { mesh.normals.clone() } else { vec![[0.0, 0.0, 1.0]; n] };
        let mut s = ActorShape { name, uvs, colors, indices, texture: tex, alpha, hair, unlit, skin_shader, ..Default::default() };

        let skin = shape.block_ref("skin_instance").filter(|&r| r >= 0).and_then(|r| dec.get(r));
        // Dismemberment caps: a shape all of whose partitions clear part-flag bit 0 is a cap,
        // not drawn on an intact actor [observed: NVForever dismemberment.md §2.5].
        if let Some(parts) = skin.and_then(|si| si.list("partitions")) {
            let flags: Vec<i64> = parts
                .iter()
                .filter_map(|p| match p {
                    Value::Struct(p) => p.int("part_flag"),
                    _ => None,
                })
                .collect();
            // A cap shape is kept, every triangle a cap (drawn only where its part is gone).
            if !flags.is_empty() && flags.iter().all(|f| f & 1 == 0) {
                s.cap = true;
            }
            // In a shape with drawn partitions, a partition of a cap body part (section caps
            // 1xx, torso caps 2xx) with bit 0 clear is hidden by itself; any other is drawn
            // (radscorpion `meatcapbody`, Mister Gutsy, combat ranger `GorecapsBody:0`)
            // [NVForever dismemberment.md §2.5, hypothesis there].
            let by_part = partition_triangles(&dec, skin);
            let mut seen: HashMap<[u32; 3], (u16, bool)> = HashMap::new();
            for (body, cap, tris) in &by_part {
                for t in tris {
                    seen.entry(*t).or_insert((if (0..=0xFFFE).contains(body) { *body as u16 } else { NO_PART }, *cap));
                }
            }
            let key = |t: &[u32]| {
                let mut k = [t[0], t[1], t[2]];
                k.sort_unstable();
                k
            };
            s.tri_part = s.indices.chunks(3).map(|t| if t.len() == 3 { seen.get(&key(t)).map_or(NO_PART, |c| c.0) } else { NO_PART }).collect();
            if !s.cap {
                // A triangle of a cap partition inside a shape of drawn ones is a cap too.
                let caps: Vec<bool> = s.indices.chunks(3).map(|t| t.len() == 3 && seen.get(&key(t)).is_some_and(|c| c.1)).collect();
                if caps.iter().any(|&c| c) {
                    s.name += "|cutcaps";
                    // Remembered for the split below.
                    s.cap_tris = caps;
                }
            }
        }
        if let Some(si) = skin {
            let Some(sd) = si.block_ref("data").and_then(|r| dec.get(r)) else { continue };
            let bone_blocks = si.refs("bones").unwrap_or(&[]);
            let mut bones = Vec::with_capacity(bone_blocks.len());
            let mut ok = true;
            for &b in bone_blocks {
                match dec.get(b).and_then(|s| s.text("name")).and_then(|n| sk.by_name.get(n)) {
                    Some(&i) => bones.push(i),
                    None => ok = false,
                }
            }
            let binds: Vec<Transform> = sd
                .list("bone_list")
                .unwrap_or_default()
                .iter()
                .filter_map(|b| match b {
                    Value::Struct(b) => b.strukt("skin_transform").and_then(Transform::from_struct),
                    _ => None,
                })
                .collect();
            let Some((joints, ws)) = weights(sd, n) else { continue };
            if !ok || binds.len() != bones.len() {
                dropped += 1;
                continue;
            }
            // Per skin bone: skeleton bind world ∘ skin transform (shape space → skeleton).
            let to_skel: Vec<Transform> = bones.iter().zip(&binds).map(|(&b, t)| compose(&sk.bones[b].world, t)).collect();
            for v in 0..n {
                let (mut p, mut nn) = ([0f32; 3], [0f32; 3]);
                for k in 0..4 {
                    let w = ws[v][k];
                    if w <= 0.0 {
                        continue;
                    }
                    let t = &to_skel[joints[v][k] as usize];
                    let q = apply(t, mesh.positions[v]);
                    let m = rotate(t, normals_in[v]);
                    for c in 0..3 {
                        p[c] += w * q[c];
                        nn[c] += w * m[c];
                    }
                }
                s.positions.push(p);
                s.normals.push(nn);
                s.bones.push(joints[v].map(|j| bones.get(j as usize).copied().unwrap_or(0) as u16));
                s.weights.push(ws[v]);
            }
            s.skinned = true;
        } else {
            // Rigid: the nearest ancestor the skeleton has, else Prn, else the root.
            let mut chain = vec![o];
            let mut anchor = None;
            let mut cur = o.parent.and_then(|p| by_block.get(&p).copied());
            while let Some(c) = cur {
                if let Some(&b) = c.name.as_ref().and_then(|n| sk.by_name.get(n)) {
                    if c.parent.is_some() {
                        anchor = Some(b);
                        break;
                    }
                }
                chain.push(c);
                cur = c.parent.and_then(|p| by_block.get(&p).copied());
            }
            let mut local = Transform::IDENTITY;
            for c in chain.iter().rev() {
                local = compose(&local, &c.transform);
            }
            let (bone, t) = match anchor {
                Some(b) => (b, compose(&sk.bones[b].world, &local)),
                None => {
                    // Without a Prn: the head, as NVForever's DEFAULT_RIGID_BONE (headgear).
                    let b = prn.or_else(|| sk.by_name.get("Bip01 Head").copied()).unwrap_or(0);
                    let bw = &sk.bones[b].world;
                    let root = chain.last().map_or(Transform::IDENTITY, |r| r.transform);
                    let inv = inverse(bw);
                    let head = sk.by_name.get("Bip01 Head").copied();
                    if prn.is_some() && prn != head {
                        // A part named onto another bone by its Prn (the Pip-Boy on the left
                        // forearm, a weapon in the hand) is that bone's child, as a Gamebryo
                        // node attached there [documented: NVForever nif.md, Prn "parent node"].
                        (b, compose(bw, &local))
                    } else if near(&root.rotation, &inv.rotation) {
                        // The part's root already undoes the bone's bind rotation: a child of it.
                        (b, compose(bw, &local))
                    } else {
                        // Vertices in the skeleton's axes about the bone (actors.md §1.2).
                        let at = Transform { translation: bw.translation, rotation: Transform::IDENTITY.rotation, scale: bw.scale };
                        (b, compose(&at, &local))
                    }
                }
            };
            for v in 0..n {
                s.positions.push(apply(&t, mesh.positions[v]));
                s.normals.push(rotate(&t, normals_in[v]));
                s.bones.push([bone as u16, 0, 0, 0]);
                s.weights.push([1.0, 0.0, 0.0, 0.0]);
            }
        }
        for nrm in s.normals.iter_mut() {
            let l = (nrm[0] * nrm[0] + nrm[1] * nrm[1] + nrm[2] * nrm[2]).sqrt();
            if l > 0.0 {
                *nrm = nrm.map(|x| x / l);
            }
        }
        if s.tri_part.is_empty() {
            s.tri_part = vec![NO_PART; s.indices.len() / 3];
        }
        // The caps inside a shape of drawn partitions become a shape of their own (the same
        // vertices, their triangles), so a batch is all caps or none.
        if s.cap_tris.iter().any(|&c| c) {
            let (mut keep, mut cap) = (s.clone(), s.clone());
            keep.name = s.name.replace("|cutcaps", "");
            cap.name = s.name.replace("|cutcaps", "|cap");
            cap.cap = true;
            let (mut ki, mut kp, mut ci, mut cp) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
            for (t, tri) in s.indices.chunks(3).enumerate() {
                if s.cap_tris.get(t).copied().unwrap_or(false) {
                    ci.extend_from_slice(tri);
                    cp.push(s.tri_part[t]);
                } else {
                    ki.extend_from_slice(tri);
                    kp.push(s.tri_part[t]);
                }
            }
            keep.indices = ki;
            keep.tri_part = kp;
            keep.cap_tris = Vec::new();
            cap.indices = ci;
            cap.tri_part = cp;
            cap.cap_tris = Vec::new();
            if !keep.indices.is_empty() {
                out.push(keep);
                skins.push(skin_shader);
            }
            if !cap.indices.is_empty() {
                out.push(cap);
                skins.push(skin_shader);
            }
        } else if !s.indices.is_empty() {
            if s.cap {
                s.name += "|cap";
            }
            out.push(s);
            skins.push(skin_shader);
        }
    }
    // A texture given for the whole part (a race part's, the hair's) replaces the diffuse of
    // its skin-shader shapes when it has any, else of every shape: the race upper body's
    // underwear (`upperbody.nif` `Arms:0`, `underwearm.dds`) keeps its own [NVForever
    // nvf-assets actor.rs `texture_targets`; hypothesis there, actors.md §3.1].
    if let Some(t) = texture.and_then(normalize_texture) {
        let any_skin = skins.iter().any(|&k| k);
        for (sh, &k) in out.iter_mut().zip(&skins) {
            if k || !any_skin {
                sh.texture = Some(t.clone());
            }
        }
    }
    Ok((out, dropped))
}

/// An object model that moves in place (a door, an activator scripts animate): its nodes as
/// a skeleton (every node a bone, parents first) and its shapes in the model's bind pose,
/// each rigid shape hanging from the node above it (the root included), each skinned one
/// from the nodes its skin names. Also the bone of each node block (for the collision
/// bodies attached to nodes).
pub fn object_parts(data: &[u8], schema: &Schema) -> Result<(Skeleton, Vec<ActorShape>, HashMap<usize, usize>), String> {
    let (file, bytes) = parse(data, schema)?;
    let dec = Decoded::new(&file, &bytes, schema);
    let objects = scene_objects(&file, &dec);
    let by_block: HashMap<usize, &SceneObject> = objects.iter().map(|o| (o.block, o)).collect();
    let mut sk = Skeleton::default();
    let mut bone_of: HashMap<usize, usize> = HashMap::new();
    let mut stack: Vec<usize> = objects.iter().filter(|o| o.is_node && o.parent.is_none()).map(|o| o.block).collect();
    stack.reverse();
    while let Some(b) = stack.pop() {
        let o = by_block[&b];
        let parent = o.parent.and_then(|p| bone_of.get(&p).copied());
        let world = match parent {
            Some(p) => compose(&sk.bones[p].world, &o.transform),
            None => o.transform,
        };
        let name = o.name.clone().unwrap_or_default();
        bone_of.insert(b, sk.bones.len());
        sk.by_name.entry(name.clone()).or_insert(sk.bones.len());
        sk.bones.push(Bone { name, parent, local: o.transform, world });
        for &c in o.children.iter().rev() {
            if by_block.get(&c).is_some_and(|c| c.is_node) {
                stack.push(c);
            }
        }
    }
    if sk.bones.is_empty() {
        return Err("model without nodes".into());
    }
    let mut out = Vec::new();
    for o in objects.iter().filter(|o| !o.is_node) {
        let Some(shape) = dec.get(o.block as i32) else { continue };
        let name = o.name.clone().unwrap_or_default();
        let mut hidden = false;
        let mut cur = Some(o);
        while let Some(c) = cur {
            if dec.get(c.block as i32).and_then(|s| s.int("flags")).is_some_and(|f| f & 1 != 0) {
                hidden = true;
            }
            if c.name.as_deref().is_some_and(|n| n.to_ascii_lowercase().starts_with("editormarker")) {
                hidden = true;
            }
            cur = c.parent.and_then(|p| by_block.get(&p).copied());
        }
        if hidden {
            continue;
        }
        let Some(sdata) = shape.block_ref("data").and_then(|d| dec.get(d)) else { continue };
        let mesh = mesh_data(sdata);
        let n = mesh.positions.len();
        if n == 0 || mesh.triangles.is_empty() || crate::helper_shape(&dec, shape) {
            continue;
        }
        let (tex, alpha, unlit) = crate::material_lit(&dec, shape);
        let indices: Vec<u32> = mesh.triangles.iter().filter(|t| t.iter().all(|&i| (i as usize) < n)).flatten().copied().collect();
        let uvs = mesh.uv_sets.first().cloned().filter(|u| u.len() == n).unwrap_or_else(|| vec![[0.0; 2]; n]);
        let colors: Vec<[u8; 4]> = if mesh.colors.len() == n {
            mesh.colors.iter().map(|c| c.map(|x| (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)).collect()
        } else {
            vec![[255; 4]; n]
        };
        let normals_in = if mesh.normals.len() == n { mesh.normals.clone() } else { vec![[0.0, 0.0, 1.0]; n] };
        let mut s = ActorShape { name, uvs, colors, indices, texture: tex, alpha, unlit, ..Default::default() };
        let skin = shape.block_ref("skin_instance").filter(|&r| r >= 0).and_then(|r| dec.get(r));
        if let Some(si) = skin {
            let Some(sd) = si.block_ref("data").and_then(|r| dec.get(r)) else { continue };
            let bones: Vec<Option<usize>> = si.refs("bones").unwrap_or(&[]).iter().map(|&b| usize::try_from(b).ok().and_then(|b| bone_of.get(&b).copied())).collect();
            let binds: Vec<Transform> = sd
                .list("bone_list")
                .unwrap_or_default()
                .iter()
                .filter_map(|b| match b {
                    Value::Struct(b) => b.strukt("skin_transform").and_then(Transform::from_struct),
                    _ => None,
                })
                .collect();
            let Some((joints, ws)) = weights(sd, n) else { continue };
            if bones.iter().any(Option::is_none) || binds.len() != bones.len() {
                continue;
            }
            let bones: Vec<usize> = bones.into_iter().flatten().collect();
            let to_skel: Vec<Transform> = bones.iter().zip(&binds).map(|(&b, t)| compose(&sk.bones[b].world, t)).collect();
            for v in 0..n {
                let (mut p, mut nn) = ([0f32; 3], [0f32; 3]);
                for k in 0..4 {
                    let w = ws[v][k];
                    if w <= 0.0 {
                        continue;
                    }
                    let Some(t) = to_skel.get(joints[v][k] as usize) else { continue };
                    let q = apply(t, mesh.positions[v]);
                    let m = rotate(t, normals_in[v]);
                    for c in 0..3 {
                        p[c] += w * q[c];
                        nn[c] += w * m[c];
                    }
                }
                s.positions.push(p);
                s.normals.push(nn);
                s.bones.push(joints[v].map(|j| bones.get(j as usize).copied().unwrap_or(0) as u16));
                s.weights.push(ws[v]);
            }
            s.skinned = true;
        } else {
            let bone = o.parent.and_then(|p| bone_of.get(&p).copied()).unwrap_or(0);
            let t = compose(&sk.bones[bone].world, &o.transform);
            for v in 0..n {
                s.positions.push(apply(&t, mesh.positions[v]));
                s.normals.push(rotate(&t, normals_in[v]));
                s.bones.push([bone as u16, 0, 0, 0]);
                s.weights.push([1.0, 0.0, 0.0, 0.0]);
            }
        }
        for nrm in s.normals.iter_mut() {
            let l = (nrm[0] * nrm[0] + nrm[1] * nrm[1] + nrm[2] * nrm[2]).sqrt();
            if l > 0.0 {
                *nrm = nrm.map(|x| x / l);
            }
        }
        if !s.indices.is_empty() {
            out.push(s);
        }
    }
    Ok((sk, out, bone_of))
}
