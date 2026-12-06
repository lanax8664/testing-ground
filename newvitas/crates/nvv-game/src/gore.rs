//! Parts gone from bodies: dismemberment and gore (NVForever docs/spec-notes/dismemberment.md).
//! The rules are `fnv_combat::dismember` on the body part data (BPTD) of the actor; this is
//! what the rest needs and the renderer cannot do alone:
//!
//! - [`GoreData`]: the BPTDs and debris lists, which BPTD an actor base has, and the pieces
//!   the gore models are cut into (all cooked by `nvv-actors --gore` and the actor cook);
//! - [`plan`]: which triangles of a cooked model stay on the body and which leave with a
//!   severed part, from the body part of each triangle (`actors/parts/*.nvp`), where the
//!   shape has no partitions from the bones its vertices hang on [§5];
//! - [`skin_piece`]: the triangles that leave, skinned to where they are now, as a model of
//!   their own about their centre (the severed limb that flies off).
//!
//! The caps (`nvv_cooked::actors::ALPHA_CAP` batches) are drawn where their part is gone:
//! the torso cap (2xx) on the body, the section cap (1xx) on the piece.

use fnv_combat::data::{BodyPartData, DebrisModel};
use fnv_combat::dismember::{self, Blow, Fate, Settings};
use glam::{Mat4, Vec3};
use nvv_cooked::actors::{ActorBatch, ModelFile, PartsFile, ALPHA_CAP, NO_PART, VERTEX_BYTES};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

/// A piece of a gore model: its cooked one-bone model (about its own centre) and where that
/// centre lies in the model, with its half sizes (model units).
#[derive(Clone, Debug)]
pub struct PieceDef {
    pub model: String,
    pub centre: Vec3,
    pub half: Vec3,
}

/// The BPTDs, the debris lists and the gore models' pieces.
#[derive(Default)]
pub struct GoreData {
    pub parts: HashMap<u32, BodyPartData>,
    pub debris: HashMap<u32, Vec<DebrisModel>>,
    /// Actor base -> its BPTD.
    pub map: HashMap<u32, u32>,
    /// Gore model path (lower case, backslashes) -> its pieces.
    pub pieces: HashMap<String, Vec<PieceDef>>,
    pub settings: Settings,
    /// Lines of the cooked JSON files that this build could not read (cooked by an older
    /// NVForever): left out, counted for the log.
    pub unreadable: usize,
}

fn jsonl<T: serde::de::DeserializeOwned>(path: &Path, unreadable: &mut usize) -> HashMap<u32, T> {
    let mut out = HashMap::new();
    let Ok(text) = std::fs::read_to_string(path) else { return out };
    for l in text.lines() {
        let Some((id, json)) = l.split_once(' ') else { continue };
        let Ok(id) = u32::from_str_radix(id, 16) else { continue };
        match serde_json::from_str(json) {
            Ok(x) => {
                out.insert(id, x);
            }
            Err(_) => *unreadable += 1,
        }
    }
    out
}

impl GoreData {
    /// Reads `combat/body_parts.jsonl`, `combat/debris.jsonl`, `actors/gore_map.txt` and
    /// `actors/gore_pieces.txt` under the cooked folder (empty without them).
    pub fn load(cooked: &Path) -> GoreData {
        let mut d = GoreData { settings: Settings::default(), ..Default::default() };
        d.parts = jsonl(&cooked.join("combat").join("body_parts.jsonl"), &mut d.unreadable);
        d.debris = jsonl(&cooked.join("combat").join("debris.jsonl"), &mut d.unreadable);
        if let Ok(t) = std::fs::read_to_string(cooked.join("actors").join("gore_map.txt")) {
            for l in t.lines() {
                let mut f = l.split(' ');
                if let (Some(Ok(b)), Some(Ok(p))) = (f.next().map(|x| u32::from_str_radix(x, 16)), f.next().map(|x| u32::from_str_radix(x.trim(), 16))) {
                    d.map.insert(b, p);
                }
            }
        }
        if let Ok(t) = std::fs::read_to_string(cooked.join("actors").join("gore_pieces.txt")) {
            for l in t.lines() {
                let f: Vec<&str> = l.split(' ').collect();
                if f.len() != 8 {
                    continue;
                }
                let n: Vec<f32> = f[2..].iter().filter_map(|x| x.parse().ok()).collect();
                if n.len() != 6 {
                    continue;
                }
                d.pieces.entry(f[0].to_string()).or_default().push(PieceDef { model: f[1].to_string(), centre: Vec3::new(n[0], n[1], n[2]), half: Vec3::new(n[3], n[4], n[5]) });
            }
        }
        d
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// The body part data of an actor base.
    pub fn of_base(&self, base: u32) -> Option<&BodyPartData> {
        self.parts.get(self.map.get(&base)?)
    }

    /// The pieces of a gore model by its path (any case, either slash).
    pub fn pieces_of(&self, path: &str) -> &[PieceDef] {
        let key = path.trim().to_ascii_lowercase().replace('/', "\\");
        self.pieces.get(&key).map_or(&[], Vec::as_slice)
    }

    /// The debris models of DEBR `id` with their chances.
    pub fn debris_of(&self, id: u32) -> &[DebrisModel] {
        self.debris.get(&id).map_or(&[], Vec::as_slice)
    }
}

/// The index of the part of `data` called `name` (as the cooked body part files and the
/// shots name them: spaces or underscores), or the one whose bone is `bone` by name.
pub fn part_named(data: &BodyPartData, name: &str) -> Option<usize> {
    let want = name.replace('_', " ").to_ascii_lowercase();
    data.parts.iter().position(|p| p.name.as_deref().is_some_and(|n| n.replace('_', " ").to_ascii_lowercase() == want))
}

/// The part of `data` that hangs from the bone called `bone` (its node).
pub fn part_of_bone(data: &BodyPartData, bone: &str) -> Option<usize> {
    data.parts.iter().position(|p| p.node.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(bone)))
}

/// What the rules make of a hit on part `hit`: the parts that go (the part and those sharing
/// its actor value) with their fates, for a roll in [0, 1); none when it holds.
pub fn resolve(data: &BodyPartData, hit: usize, blow: &Blow, settings: &Settings, roll: f32) -> Vec<(usize, Fate)> {
    let Some(part) = data.parts.get(hit) else { return Vec::new() };
    match dismember::decide(part, blow, settings, roll) {
        Some(fate) => dismember::parts_gone(data, hit, fate),
        None => Vec::new(),
    }
}

/// One dismemberment: the parts that went together (a head and the brain, an arm's parts).
#[derive(Clone, Debug)]
pub struct Group {
    /// Each part's location (GetHitLocation's numbering) and whether it exploded (else it
    /// was severed).
    pub parts: Vec<(i32, bool)>,
    /// The skeleton bones that go with it: each part's bone and everything under it.
    pub bones: Vec<bool>,
}

impl Group {
    /// Whether a piece flies off (a part of it was severed).
    pub fn severs(&self) -> bool {
        self.parts.iter().any(|p| !p.1)
    }

    fn has(&self, location: i32) -> bool {
        self.parts.iter().any(|p| p.0 == location)
    }

    fn has_severed(&self, location: i32) -> bool {
        self.parts.iter().any(|p| p.0 == location && !p.1)
    }

    /// Whether the torso exploded: none of the body is drawn [§6].
    pub fn torso_gone(&self) -> bool {
        self.parts.iter().any(|p| p.0 == 0 && p.1)
    }
}

/// `root` and every bone under it.
pub fn bones_under(root: usize, parents: &[Option<usize>]) -> Vec<bool> {
    let mut out = vec![false; parents.len()];
    if root >= out.len() {
        return out;
    }
    for b in 0..parents.len() {
        let mut x = Some(b);
        for _ in 0..parents.len() {
            match x {
                Some(y) if y == root => {
                    out[b] = true;
                    break;
                }
                Some(y) => x = parents[y],
                None => break,
            }
        }
    }
    out
}

/// What becomes of a batch.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BatchCut {
    /// The indices the body draws now (None: the batch is as it was; for a cap batch, the
    /// caps shown, which may be none).
    pub body: Option<Vec<u16>>,
    /// The indices of each group's piece (empty for a group that has none here).
    pub pieces: Vec<Vec<u16>>,
}

fn vertex_slots(b: &ActorBatch, v: usize) -> ([u8; 4], [u8; 4]) {
    let o = v * VERTEX_BYTES;
    ([b.vertices[o + 28], b.vertices[o + 29], b.vertices[o + 30], b.vertices[o + 31]], [b.vertices[o + 32], b.vertices[o + 33], b.vertices[o + 34], b.vertices[o + 35]])
}

/// The bone most of a triangle's weight hangs on.
fn dominant_bone(m: &ModelFile, b: &ActorBatch, tri: &[u16]) -> Option<usize> {
    let mut weight: HashMap<usize, u32> = HashMap::new();
    for &v in tri {
        let v = v as usize;
        if (v + 1) * VERTEX_BYTES > b.vertices.len() {
            return None;
        }
        let (slots, ws) = vertex_slots(b, v);
        for k in 0..4 {
            if ws[k] > 0 {
                if let Some(&bone) = m.palette.get(slots[k] as usize) {
                    *weight.entry(bone as usize).or_default() += u32::from(ws[k]);
                }
            }
        }
    }
    weight.into_iter().max_by_key(|x| (x.1, std::cmp::Reverse(x.0))).map(|x| x.0)
}

/// Which triangles of the batches of model `m` stay on the body and which leave with each
/// of the `groups`, from the body part of each triangle (`parts`).
pub fn plan(m: &ModelFile, parts: &PartsFile, groups: &[Group]) -> Vec<BatchCut> {
    let any_torso = groups.iter().any(Group::torso_gone);
    let mut out = Vec::with_capacity(m.batches.len());
    for (bi, b) in m.batches.iter().enumerate() {
        let codes = parts.batches.get(bi);
        let cap_batch = b.alpha & ALPHA_CAP != 0;
        let tris = b.indices.len() / 3;
        let mut body: Vec<u16> = Vec::with_capacity(b.indices.len());
        let mut pieces: Vec<Vec<u16>> = vec![Vec::new(); groups.len()];
        let mut changed = cap_batch;
        for t in 0..tris {
            let tri = &b.indices[t * 3..t * 3 + 3];
            let code = codes.and_then(|c| c.get(t)).copied().unwrap_or(NO_PART);
            if cap_batch {
                // A torso cap shows on the body where its part is gone; a section cap on the
                // piece of a part severed.
                let loc = i32::from(code % 100);
                if (200..300).contains(&code) && groups.iter().any(|g| g.has(loc)) && !any_torso {
                    body.extend_from_slice(tri);
                } else if (100..200).contains(&code) {
                    for (gi, g) in groups.iter().enumerate() {
                        if g.has_severed(loc) {
                            pieces[gi].extend_from_slice(tri);
                        }
                    }
                }
                continue;
            }
            // The torso exploded: none of the body is drawn.
            if any_torso {
                changed = true;
                continue;
            }
            // A torso section (the stump) and a torso cap stay.
            let stays = code != NO_PART && (code >= 1000 || (200..300).contains(&code));
            let mut owner: Option<usize> = None;
            if !stays {
                let dom = if code == NO_PART { dominant_bone(m, b, tri) } else { None };
                for (gi, g) in groups.iter().enumerate() {
                    let hit = if code == NO_PART { dom.is_some_and(|d| g.bones.get(d).copied().unwrap_or(false)) } else { g.has(i32::from(code)) };
                    if hit {
                        owner = Some(gi);
                        break;
                    }
                }
            }
            match owner {
                Some(gi) => {
                    changed = true;
                    // The triangle goes with a severed part; an exploded one is gone.
                    let g = &groups[gi];
                    let severed = if code == NO_PART { g.severs() } else { g.has_severed(i32::from(code)) };
                    if severed {
                        pieces[gi].extend_from_slice(tri);
                    }
                }
                None => body.extend_from_slice(tri),
            }
        }
        out.push(BatchCut { body: if changed { Some(body) } else { None }, pieces });
    }
    out
}

/// A model of the triangles `picks` (a batch and its indices) of `m`, skinned to where they
/// lie now by `skin` (a matrix a bone, in the world), as a one-bone model about their
/// centre; with that centre (where the model stands in the world). The batches are plain
/// (no cap flag), so it is drawn whole.
pub fn skin_piece(m: &ModelFile, picks: &[(usize, Vec<u16>)], skin: &[Mat4]) -> Option<(ModelFile, Vec3)> {
    struct Out {
        batch: usize,
        verts: Vec<(Vec3, Vec3, [f32; 2], [u8; 4])>,
        indices: Vec<u16>,
    }
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    let mut outs: Vec<Out> = Vec::new();
    for (bi, idx) in picks {
        let b = m.batches.get(*bi)?;
        if idx.is_empty() {
            continue;
        }
        let mut map: HashMap<u16, u16> = HashMap::new();
        let mut o = Out { batch: *bi, verts: Vec::new(), indices: Vec::new() };
        for &i in idx {
            let n = match map.get(&i) {
                Some(&n) => n,
                None => {
                    let v = i as usize;
                    if (v + 1) * VERTEX_BYTES > b.vertices.len() || o.verts.len() >= u16::MAX as usize {
                        return None;
                    }
                    let base = v * VERTEX_BYTES;
                    let f = |k: usize| f32::from_le_bytes([b.vertices[base + k], b.vertices[base + k + 1], b.vertices[base + k + 2], b.vertices[base + k + 3]]);
                    let pos = Vec3::new(f(0), f(4), f(8));
                    let nrm = Vec3::new(f32::from(b.vertices[base + 12] as i8) / 127.0, f32::from(b.vertices[base + 13] as i8) / 127.0, f32::from(b.vertices[base + 14] as i8) / 127.0);
                    let uv = [f(16), f(20)];
                    let col = [b.vertices[base + 24], b.vertices[base + 25], b.vertices[base + 26], b.vertices[base + 27]];
                    let (slots, ws) = vertex_slots(b, v);
                    let (mut p, mut nn, mut wsum) = (Vec3::ZERO, Vec3::ZERO, 0.0);
                    for k in 0..4 {
                        if ws[k] == 0 {
                            continue;
                        }
                        let bone = m.palette.get(slots[k] as usize).copied().unwrap_or(0) as usize;
                        let mat = skin.get(bone).copied().unwrap_or(Mat4::IDENTITY);
                        let w = f32::from(ws[k]) / 255.0;
                        p += mat.transform_point3(pos) * w;
                        nn += mat.transform_vector3(nrm) * w;
                        wsum += w;
                    }
                    if wsum <= 0.0 {
                        p = pos;
                        nn = nrm;
                    }
                    lo = lo.min(p);
                    hi = hi.max(p);
                    let n = o.verts.len() as u16;
                    o.verts.push((p, nn.normalize_or_zero(), uv, col));
                    map.insert(i, n);
                    n
                }
            };
            o.indices.push(n);
        }
        outs.push(o);
    }
    if outs.is_empty() || !lo.is_finite() {
        return None;
    }
    let centre = (lo + hi) * 0.5;
    let mut file = ModelFile { palette: vec![0], textures: m.textures.clone(), min: (lo - centre).to_array(), max: (hi - centre).to_array(), ..Default::default() };
    for o in outs {
        let src = &m.batches[o.batch];
        let mut b = ActorBatch { texture: src.texture, alpha: src.alpha & !(ALPHA_CAP | 0x60), alpha_ref: src.alpha_ref, vertices: Vec::with_capacity(o.verts.len() * VERTEX_BYTES), indices: o.indices };
        for (p, n, uv, col) in o.verts {
            nvv_cooked::actors::pack_vertex(&mut b.vertices, (p - centre).to_array(), n.to_array(), uv, col, [0; 4], [1.0, 0.0, 0.0, 0.0]);
        }
        file.batches.push(b);
    }
    Some((file, centre))
}

/// The group a dismemberment of `parts` (location, exploded) makes on an actor whose bones
/// are `names` under `parents`: each part's bone, and everything under it, goes with it.
pub fn group_of(data: &BodyPartData, parts: &[(i32, bool)], names: &[String], parents: &[Option<usize>]) -> Group {
    let mut bones = vec![false; parents.len()];
    for &(loc, _) in parts {
        for p in data.parts.iter().filter(|p| p.location() == loc) {
            let Some(node) = p.node.as_deref() else { continue };
            let Some(root) = names.iter().position(|n| n.eq_ignore_ascii_case(node)) else { continue };
            for (b, under) in bones_under(root, parents).into_iter().enumerate() {
                bones[b] |= under;
            }
        }
    }
    Group { parts: parts.to_vec(), bones }
}

/// A piece cut from an actor, a model of its own now (`ActorSet::add_model`): where it
/// stands in the world, and its half sizes.
#[derive(Clone, Debug)]
pub struct PieceOut {
    pub model: String,
    pub centre: Vec3,
    pub half: Vec3,
}

/// Cuts `groups` from actor `i`: every model it is drawn from (its own, or its layers) is
/// read with its body parts, the triangles of what is gone are left off its draw, the caps of
/// what is gone are added, and, for group `spawn`, what a severed part takes with it is
/// returned as models skinned to where they lie now (the actor's pose as drawn). `serial`
/// numbers the models made. False when the actor's models are not up (nothing is cut then).
pub fn cut_actor(r: &mut nvv_render::Renderer, a: &mut nvv_render::actors::ActorSet, i: usize, groups: &[Group], spawn: Option<usize>, cooked: &Path, serial: &mut u32) -> Option<Vec<PieceOut>> {
    let pose = a.skin_pose(i)?;
    let models: Vec<String> = match a.layers.get(&i) {
        Some(l) => l.models.clone(),
        None => vec![a.placed.get(i)?.model.clone()],
    };
    let mut out = Vec::new();
    let mut cut_any = false;
    for name in &models {
        let Some(bytes) = nvv_cooked::texpak::read_actor_file(cooked, "models", name) else { continue };
        let Ok(file) = ModelFile::from_bytes(&bytes) else { continue };
        let stem = name.trim_end_matches(".nvm");
        let parts = nvv_cooked::texpak::read_actor_file(cooked, "parts", &format!("{stem}.nvp"))
            .and_then(|b| PartsFile::from_bytes(&b).ok())
            .unwrap_or_default();
        let plans = plan(&file, &parts, groups);
        // The batches the body draws now.
        let mut copies: Vec<(usize, &[u8], &[u16])> = Vec::new();
        for (bi, c) in plans.iter().enumerate() {
            if let Some(ids) = &c.body {
                copies.push((bi, file.batches[bi].vertices.as_slice(), ids.as_slice()));
            }
        }
        if a.cut_begin(r, i, name, &copies, &[]) {
            cut_any = true;
        }
        // What a severed part takes with it, skinned where it lies now.
        if let Some(g) = spawn {
            let picks: Vec<(usize, Vec<u16>)> = plans.iter().enumerate().filter_map(|(bi, c)| c.pieces.get(g).filter(|p| !p.is_empty()).map(|p| (bi, p.clone()))).collect();
            if let Some((piece, centre)) = skin_piece(&file, &picks, &pose.skin) {
                *serial += 1;
                let model = format!("gore_piece_{serial}.nvm");
                let half = (Vec3::from(piece.max) - Vec3::from(piece.min)) * 0.5;
                a.add_model(r, &model, &piece);
                out.push(PieceOut { model, centre, half: half.max(Vec3::splat(1.0)) });
            }
        }
    }
    cut_any.then_some(out)
}

/// The locations a set of groups took, for the log.
pub fn locations(groups: &[Group]) -> BTreeSet<i32> {
    groups.iter().flat_map(|g| g.parts.iter().map(|p| p.0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model of two bones (0 the pelvis, 1 a leg under it) and three batches: the body
    /// (a triangle of the torso, one of the leg, one of the leg's stump, 1000-numbered), a
    /// torso cap, and a section cap.
    fn model() -> (ModelFile, PartsFile) {
        let mut verts = Vec::new();
        let v = |x: f32, slot: u8| {
            let mut o = Vec::new();
            nvv_cooked::actors::pack_vertex(&mut o, [x, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0], [255; 4], [slot, 0, 0, 0], [1.0, 0.0, 0.0, 0.0]);
            o
        };
        for k in 0..9u32 {
            verts.extend(v(k as f32, if k >= 3 { 1 } else { 0 }));
        }
        let body = ActorBatch { texture: 0, alpha: 0, alpha_ref: 0, vertices: verts.clone(), indices: vec![0, 1, 2, 3, 4, 5, 6, 7, 8] };
        let torso_cap = ActorBatch { texture: 0, alpha: 1 | ALPHA_CAP, alpha_ref: 127, vertices: verts.clone(), indices: vec![0, 1, 2] };
        let section_cap = ActorBatch { texture: 0, alpha: 1 | ALPHA_CAP, alpha_ref: 127, vertices: verts, indices: vec![3, 4, 5] };
        let m = ModelFile { palette: vec![0, 1], textures: vec!["t.dds".into()], batches: vec![body, torso_cap, section_cap], min: [0.0; 3], max: [8.0, 0.0, 0.0] };
        // Left leg is location 7: its triangle 7, its stump 7000, the torso 0.
        let parts = PartsFile { batches: vec![vec![0, 7, 7000], vec![207], vec![107]] };
        (m, parts)
    }

    #[test]
    fn a_severed_leg_leaves_with_its_section_cap_and_the_stump_stays_capped() {
        let (m, p) = model();
        let g = Group { parts: vec![(7, false)], bones: vec![false, true] };
        let c = plan(&m, &p, &[g]);
        // The body keeps the torso and the stump (7000); the leg's triangle is the piece's.
        assert_eq!(c[0].body, Some(vec![0, 1, 2, 6, 7, 8]));
        assert_eq!(c[0].pieces[0], vec![3, 4, 5]);
        // The torso cap shows; the section cap goes with the piece.
        assert_eq!(c[1].body, Some(vec![0, 1, 2]));
        assert_eq!(c[2].body, Some(vec![]));
        assert_eq!(c[2].pieces[0], vec![3, 4, 5]);
    }

    #[test]
    fn an_exploded_leg_is_gone_and_leaves_no_piece() {
        let (m, p) = model();
        let g = Group { parts: vec![(7, true)], bones: vec![false, true] };
        let c = plan(&m, &p, &[g]);
        assert_eq!(c[0].body, Some(vec![0, 1, 2, 6, 7, 8]));
        assert!(c[0].pieces[0].is_empty() && c[2].pieces[0].is_empty());
        assert_eq!(c[1].body, Some(vec![0, 1, 2]));
    }

    #[test]
    fn an_exploded_torso_draws_none_of_the_body() {
        let (m, p) = model();
        let g = Group { parts: vec![(0, true)], bones: vec![true, true] };
        let c = plan(&m, &p, &[g]);
        assert_eq!(c[0].body, Some(vec![]));
        assert_eq!(c[1].body, Some(vec![]));
    }

    #[test]
    fn a_batch_without_partitions_goes_by_its_bones() {
        let (m, mut p) = model();
        p.batches[0] = vec![NO_PART; 3];
        let g = Group { parts: vec![(7, false)], bones: vec![false, true] };
        let c = plan(&m, &p, &[g]);
        // Triangle 1 and 2 hang on bone 1: they go; the first stays.
        assert_eq!(c[0].body, Some(vec![0, 1, 2]));
        assert_eq!(c[0].pieces[0], vec![3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn the_piece_is_skinned_where_the_bones_are_and_stands_about_its_centre() {
        let (m, _) = model();
        // Bone 1 moved 100 units up.
        let skin = vec![Mat4::IDENTITY, Mat4::from_translation(Vec3::new(0.0, 0.0, 100.0))];
        let (f, centre) = skin_piece(&m, &[(0, vec![3, 4, 5])], &skin).unwrap();
        assert!((centre.z - 100.0).abs() < 1e-3, "{centre}");
        assert_eq!(f.batches.len(), 1);
        assert_eq!(f.batches[0].indices, vec![0, 1, 2]);
        assert!(f.min[2].abs() < 1e-3 && f.max[2].abs() < 1e-3);
    }

    #[test]
    fn the_cooked_gore_data_reads_and_a_head_shot_takes_a_head_at_the_odds_measured() {
        let dir = Path::new("cooked");
        if !dir.join("combat").join("body_parts.jsonl").exists() {
            return;
        }
        let d = GoreData::load(dir);
        assert!(d.parts.len() > 40 && !d.map.is_empty() && !d.pieces.is_empty());
        // An NCR trooper template has the people's body part data.
        let data = d.of_base(0x0013_1DEE).expect("its body part data");
        let head = part_named(data, "Head").expect("a head");
        let torso = part_named(data, "Torso").expect("a torso");
        let blow = Blow { on_hit: fnv_combat::dismember::OnHit::Normal, ..Default::default() };
        // 75% of the killing head hits take it (the odds measured, §4.1), by the roll.
        let gone = resolve(data, head, &blow, &d.settings, 0.5);
        assert!(!gone.is_empty(), "a roll of 0.5 takes the head: {gone:?}");
        assert!(resolve(data, head, &blow, &d.settings, 0.9).is_empty(), "a roll of 0.9 spares it");
        // The torso goes only with Bloody Mess.
        assert!(resolve(data, torso, &blow, &d.settings, 0.01).is_empty());
        let mess = Blow { bloody_mess: true, ..blow };
        assert!(!resolve(data, torso, &Blow { crippled: true, ..mess }, &d.settings, 0.5).is_empty());
        // The explosion's pieces are cooked for the head's replacement model.
        let model = data.parts[head].limb_replacement_model.clone().expect("a head replacement model");
        assert!(!d.pieces_of(&model).is_empty(), "{model} in pieces");
    }

    #[test]
    fn bones_under_a_root_are_those_it_parents() {
        let parents = vec![None, Some(0), Some(1), Some(0)];
        assert_eq!(bones_under(1, &parents), vec![false, true, true, false]);
    }
}
