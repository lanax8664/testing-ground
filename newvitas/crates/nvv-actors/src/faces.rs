//! Face rigs for lip sync (NVForever docs/spec-notes/lipsync.md §4, §5): the morphs of each
//! head part's `.tri` (the head, mouth, lower teeth, tongue, beards, brows) that the `.lip`
//! channels drive, carried into the cooked model's space, and where each head part lies
//! in each cooked actor model.
//!
//! - `actors/faces/<hash>.nvf`, one per head part shape (shared by every actor that wears
//!   it): `NVF1`, the vertex count (u16), the morph count (u8), then per morph its id (u8:
//!   the `.lip` channel 0–32, or 40 + an emotion 0–6: Anger, Disgust, Fear, Sad, Happy,
//!   Surprise, Pained), its scale (f32) and its moved vertices (u16 count; each a vertex
//!   (u16) and its move (3 × i16, times the scale)).
//! - `actors/faces.txt`: `<model> <batch> <first vertex> <vertex count> <morph set>` for each
//!   head part in each cooked model.
//!
//! The morphs are found by label (`fnv_actor::tri::label_aliases`); a difference morph's
//! deltas are added as they are, a statistical one (the blinks) moves its vertices toward
//! the file's own targets [lipsync.md §4.3: the targets after the FaceGen shape are not
//! taken here]. The deltas are in the part's own space; the cooked model holds the part in
//! the skeleton's bind pose, so each delta is carried by the linear part of that move,
//! measured by moving the part's vertices by one unit along each axis.

use crate::Out;
use fnv_actor::tri::{label_aliases, Tri};
use nvv_mesh::actor::{part_shapes_morphed, Skeleton};

/// The `.lip` channels a face set keeps: the 16 phonemes, the blinks, the brows up and the
/// looks [lipsync.md §5: the channels applied to morphs; the brow-down, brow-in and squint
/// ones are never used].
const CHANNELS: [(u8, &str); 24] = [
    (0, "Aah"),
    (1, "BigAah"),
    (2, "BMP"),
    (3, "ChJSh"),
    (4, "DST"),
    (5, "Ee"),
    (6, "Eh"),
    (7, "FV"),
    (8, "I"),
    (9, "K"),
    (10, "N"),
    (11, "Oh"),
    (12, "OohQ"),
    (13, "R"),
    (14, "Th"),
    (15, "W"),
    (16, "BlinkLeft"),
    (17, "BlinkRight"),
    (22, "BrowUpLeft"),
    (23, "BrowUpRight"),
    // The eyes' looks: the eye `.tri` turns the whole eye, the head's moves the lids
    // (lipsync.md §3.3, §4.2).
    (24, "LookDown"),
    (25, "LookLeft"),
    (26, "LookRight"),
    (27, "LookUp"),
];

/// The emotions by their INFO `TRDT` type 1–7, as morph ids 40–46 [lipsync.md §4.4].
pub const EMOTIONS: [&str; 7] = ["Anger", "Disgust", "Fear", "Sad", "Happy", "Surprise", "Pained"];

/// The morph set of shape `shape` (with `n` vertices) of part model `model`, cooked once
/// (its file name); None when the part has no `.tri` of that vertex count or none of the
/// morphs.
pub fn morph_set(out: &mut Out, model: &str, shape: &str, n: usize, sk: &Skeleton) -> Option<String> {
    let key = format!("{model}|{shape}|{n}");
    if let Some(s) = out.face_sets.get(&key) {
        return s.clone();
    }
    let r = cook_set(out, model, shape, n, sk);
    out.bump(if r.is_some() { "face morph sets" } else { "head parts without face morphs" });
    out.face_sets.insert(key, r.clone());
    r
}

fn cook_set(out: &mut Out, model: &str, shape: &str, n: usize, sk: &Skeleton) -> Option<String> {
    let tri_path = crate::sibling(model, "tri");
    let tri = Tri::parse(&out.vfs.read(&tri_path)?).ok()?;
    if tri.vertices != n {
        return None;
    }
    let bytes = out.vfs.read(model)?;
    // The part's move into the bind pose: where its vertices land, and where they land
    // moved one unit along x, y and z.
    let placed = |axis: Option<usize>| -> Option<Vec<[f32; 3]>> {
        let mut nudge = |name: &str, _: usize, pos: &mut [[f32; 3]]| {
            if let (Some(a), true) = (axis, name == shape) {
                for p in pos.iter_mut() {
                    p[a] += 1.0;
                }
            }
        };
        let (shapes, _) = part_shapes_morphed(&bytes, &out.schema, sk, false, None, &mut nudge).ok()?;
        shapes.into_iter().find(|s| s.name == shape && s.positions.len() == n).map(|s| s.positions)
    };
    let base = placed(None)?;
    let mut cols = [[0f32; 3]; 3];
    for (a, col) in cols.iter_mut().enumerate() {
        let moved = placed(Some(a))?;
        *col = [0, 1, 2].map(|k| moved[0][k] - base[0][k]);
    }
    let carry = |d: [f32; 3]| [0, 1, 2].map(|k| cols[0][k] * d[0] + cols[1][k] * d[1] + cols[2][k] * d[2]);
    let mut morphs: Vec<(u8, Vec<(u32, [f32; 3])>)> = Vec::new();
    let named = CHANNELS.iter().map(|&(id, l)| (id, l)).chain(EMOTIONS.iter().enumerate().map(|(k, &l)| (40 + k as u8, l)));
    for (id, label) in named {
        let Some(d) = label_aliases(label).into_iter().find_map(|a| tri.displacements(a, None)) else { continue };
        let moved: Vec<(u32, [f32; 3])> = d.into_iter().filter(|(v, _)| (*v as usize) < n).map(|(v, d)| (v, carry(d))).filter(|(_, d)| d.iter().any(|x| x.abs() > 1e-4)).collect();
        if !moved.is_empty() {
            morphs.push((id, moved));
        }
    }
    if morphs.is_empty() {
        return None;
    }
    let mut w = b"NVF1".to_vec();
    w.extend_from_slice(&(n as u16).to_le_bytes());
    w.push(morphs.len() as u8);
    for (id, moved) in &morphs {
        let top = moved.iter().flat_map(|(_, d)| d.iter().map(|x| x.abs())).fold(0f32, f32::max).max(1e-6);
        let scale = top / 32767.0;
        w.push(*id);
        w.extend_from_slice(&scale.to_le_bytes());
        w.extend_from_slice(&(moved.len() as u16).to_le_bytes());
        for (v, d) in moved {
            w.extend_from_slice(&(*v as u16).to_le_bytes());
            for x in d {
                w.extend_from_slice(&((x / scale).round().clamp(-32767.0, 32767.0) as i16).to_le_bytes());
            }
        }
    }
    let name = format!("{}.nvf", crate::short_hash(&format!("face|{model}|{shape}|{n}")));
    out.write("faces", &name, &w);
    Some(name)
}
