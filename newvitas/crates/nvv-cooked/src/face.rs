//! A speaking face: the head parts of a cooked actor model (`actors/faces.txt`) and their
//! morphs (`actors/faces/*.nvf`, both made by `nvv-actors`), moved by the weights of a
//! voice's lip animation (`crate::lips`) and the response's emotion [NVForever
//! docs/spec-notes/lipsync.md §4.3: drawn vertex = model vertex + Σ weight × displacement;
//! §5.2: the emotion's morph by its name at value ÷ 100 × 0.6, in over 0.3 s].

use std::collections::HashMap;
use std::path::Path;

/// Morph ids: the `.lip` channels 0–32, then the emotions 40–46 (Anger … Pained).
pub const IDS: usize = 48;
/// The first emotion's morph id (INFO emotion type 1, Anger).
pub const EMOTION_BASE: usize = 39;

/// One head part in a cooked model: its batch, its first vertex there, its vertex count
/// and its morph set's file.
#[derive(Clone, Debug, PartialEq)]
pub struct FacePart {
    pub batch: usize,
    pub first: usize,
    pub count: usize,
    pub set: String,
}

/// The head parts of every cooked model that has any.
#[derive(Default)]
pub struct FaceRigs {
    by_model: HashMap<String, Vec<FacePart>>,
}

impl FaceRigs {
    pub fn load(cooked: &Path) -> FaceRigs {
        let mut rigs = FaceRigs::default();
        let Ok(text) = std::fs::read_to_string(cooked.join(crate::actors::ACTOR_DIR).join("faces.txt")) else { return rigs };
        for line in text.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if let [model, batch, first, count, set] = f.as_slice() {
                let (Ok(batch), Ok(first), Ok(count)) = (batch.parse(), first.parse(), count.parse()) else { continue };
                rigs.by_model.entry(model.to_string()).or_default().push(FacePart { batch, first, count, set: set.to_string() });
            }
        }
        rigs
    }

    pub fn models(&self) -> usize {
        self.by_model.len()
    }

    pub fn parts(&self, model: &str) -> Option<&[FacePart]> {
        self.by_model.get(model).map(Vec::as_slice)
    }
}

/// One morph: its id and the vertices it moves (index in the part, move at weight 1).
#[derive(Clone, Debug)]
pub struct Morph {
    pub id: u8,
    pub moves: Vec<(u16, [f32; 3])>,
}

/// A head part's morphs.
#[derive(Clone, Debug)]
pub struct MorphSet {
    pub vertices: usize,
    pub morphs: Vec<Morph>,
}

impl MorphSet {
    pub fn load(cooked: &Path, name: &str) -> Option<MorphSet> {
        MorphSet::from_bytes(&std::fs::read(cooked.join(crate::actors::ACTOR_DIR).join("faces").join(name)).ok()?)
    }

    pub fn from_bytes(b: &[u8]) -> Option<MorphSet> {
        if b.len() < 7 || &b[0..4] != b"NVF1" {
            return None;
        }
        let vertices = u16::from_le_bytes([b[4], b[5]]) as usize;
        let count = b[6] as usize;
        let mut at = 7;
        let mut morphs = Vec::with_capacity(count);
        for _ in 0..count {
            let head = b.get(at..at + 7)?;
            let id = head[0];
            let scale = f32::from_le_bytes([head[1], head[2], head[3], head[4]]);
            let n = u16::from_le_bytes([head[5], head[6]]) as usize;
            at += 7;
            let body = b.get(at..at + n * 8)?;
            at += n * 8;
            let moves = body
                .chunks_exact(8)
                .map(|c| {
                    let v = u16::from_le_bytes([c[0], c[1]]);
                    let d = [0, 1, 2].map(|k| i16::from_le_bytes([c[2 + 2 * k], c[3 + 2 * k]]) as f32 * scale);
                    (v, d)
                })
                .collect();
            morphs.push(Morph { id, moves });
        }
        Some(MorphSet { vertices, morphs })
    }

    /// `base` (the part's resting vertices) moved by `weights` (by morph id) into `out`.
    /// Weights under 0.004 are left out.
    pub fn apply(&self, base: &[[f32; 3]], weights: &[f32; IDS], out: &mut Vec<[f32; 3]>) {
        out.clear();
        out.extend_from_slice(base);
        for m in &self.morphs {
            let w = weights.get(m.id as usize).copied().unwrap_or(0.0);
            if w.abs() < 0.004 {
                continue;
            }
            for (v, d) in &m.moves {
                if let Some(p) = out.get_mut(*v as usize) {
                    for k in 0..3 {
                        p[k] += w * d[k];
                    }
                }
            }
        }
    }
}

/// A response's emotion (INFO type 1–7, value 0–100) as a morph id and its full weight;
/// None for Neutral [lipsync.md §5.2: value ÷ 100 × 0.6, engine choice there].
pub fn emotion_weight(emotion: u8, value: i32) -> Option<(usize, f32)> {
    (1..=7).contains(&emotion).then(|| (EMOTION_BASE + emotion as usize, (value.clamp(0, 100) as f32 / 100.0) * 0.6))
}

/// Resting positions of `count` vertices from `first` in a cooked actor batch's vertex
/// bytes (positions are the first 12 bytes of each).
pub fn positions(vertices: &[u8], first: usize, count: usize) -> Vec<[f32; 3]> {
    let stride = crate::actors::VERTEX_BYTES;
    (first..first + count)
        .filter_map(|v| {
            let b = vertices.get(v * stride..v * stride + 12)?;
            Some([0, 1, 2].map(|k| f32::from_le_bytes([b[4 * k], b[4 * k + 1], b[4 * k + 2], b[4 * k + 3]])))
        })
        .collect()
}

/// Writes `pos` into a batch's vertex bytes from vertex `first`.
pub fn write_positions(vertices: &mut [u8], first: usize, pos: &[[f32; 3]]) {
    let stride = crate::actors::VERTEX_BYTES;
    for (k, p) in pos.iter().enumerate() {
        let at = (first + k) * stride;
        if let Some(b) = vertices.get_mut(at..at + 12) {
            for c in 0..3 {
                b[4 * c..4 * c + 4].copy_from_slice(&p[c].to_le_bytes());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set_bytes() -> Vec<u8> {
        let mut w = b"NVF1".to_vec();
        w.extend_from_slice(&3u16.to_le_bytes());
        w.push(2);
        // Morph 0 (Aah): vertex 1 moves (1, 0, -2) at weight 1.
        w.push(0);
        w.extend_from_slice(&(1.0f32 / 16384.0).to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        for d in [16384i16, 0, -32768 + 1] {
            w.extend_from_slice(&d.to_le_bytes());
        }
        // Morph 44 (Happy): vertex 2 up by 0.5.
        w.push(44);
        w.extend_from_slice(&(0.5f32 / 32767.0).to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        for d in [0i16, 0, 32767] {
            w.extend_from_slice(&d.to_le_bytes());
        }
        w
    }

    #[test]
    fn morphs_move_vertices() {
        let set = MorphSet::from_bytes(&set_bytes()).unwrap();
        assert_eq!((set.vertices, set.morphs.len()), (3, 2));
        let base = [[0.0; 3]; 3];
        let mut w = [0.0f32; IDS];
        w[0] = 0.5;
        w[44] = 1.0;
        let mut out = Vec::new();
        set.apply(&base, &w, &mut out);
        assert!((out[1][0] - 0.5).abs() < 1e-3 && (out[1][2] + 1.0).abs() < 1e-3);
        assert!((out[2][2] - 0.5).abs() < 1e-3);
        assert_eq!(out[0], [0.0; 3]);
    }

    #[test]
    fn emotions() {
        assert_eq!(emotion_weight(0, 50), None);
        let (id, w) = emotion_weight(5, 50).unwrap();
        assert_eq!(id, 44);
        assert!((w - 0.3).abs() < 1e-6);
    }

    #[test]
    fn positions_round_trip() {
        let mut v = vec![0u8; crate::actors::VERTEX_BYTES * 3];
        write_positions(&mut v, 1, &[[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]);
        assert_eq!(positions(&v, 0, 3), vec![[0.0; 3], [1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]);
    }
}
