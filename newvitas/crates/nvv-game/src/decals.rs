//! Blood on the floor and the walls: a mark of the flesh decal (`textures\decals\
//! impactdecalflesh01.dds`, four marks in a 2 x 2 grid [NVForever impact-decals.md]) laid flat on
//! the surface where a body fell and where a limb was severed or burst. Each decal is a quad
//! model of its own mark, drawn like any one-bone model, a little off the surface. At most
//! [`MAX`] stay, the oldest going first; the places the rules of the original leave unsaid
//! (how many, how big, how long) are the port's own [design].

use glam::{Mat4, Vec3};
use nvv_cooked::actors::{pack_vertex, ActorBatch, ModelFile};
use nvv_cooked::interiors::Place;

/// The most decals kept at once.
pub const MAX: usize = 24;

/// Decals farther from the player than this are not drawn.
pub const SHOWN: f32 = 4500.0;

/// What `World` is asked to cast: where, along which way (zero: only the floor), how many marks,
/// and how large.
#[derive(Clone, Copy, Debug)]
pub struct Cast {
    pub at: Vec3,
    pub dir: Vec3,
    pub marks: u32,
    pub size: f32,
}

/// One mark on a surface.
#[derive(Clone, Copy, Debug)]
pub struct Decal {
    pub place: Place,
    pub pos: Vec3,
    pub normal: Vec3,
    pub size: f32,
    /// Which of the texture's four marks.
    pub quad: u8,
    /// Turn about the normal, radians.
    pub spin: f32,
}

impl Decal {
    /// Where its quad is drawn: lying on the surface, a hair off it, turned about the normal.
    pub fn matrix(&self) -> Mat4 {
        let n = self.normal.normalize_or(Vec3::Z);
        let t0 = if n.z.abs() > 0.9 { Vec3::X } else { Vec3::Z.cross(n).normalize_or(Vec3::X) };
        let b0 = n.cross(t0);
        let (s, c) = self.spin.sin_cos();
        let t = t0 * c + b0 * s;
        let b = n.cross(t);
        Mat4::from_cols((t * self.size).extend(0.0), (b * self.size).extend(0.0), (n * self.size).extend(0.0), (self.pos + n * 0.7).extend(1.0))
    }
}

/// The name of the model of mark `quad`.
pub fn model_name(quad: u8) -> String {
    format!("decal_blood_{quad}")
}

/// The model of mark `quad` (0 to 3): a unit quad about the origin in the XY plane, facing +Z
/// (both sides drawn), with the quarter of `texture` the mark is in.
pub fn quad_model(texture: &str, quad: u8) -> ModelFile {
    let (u0, v0) = ((quad % 2) as f32 * 0.5, (quad / 2) as f32 * 0.5);
    let mut vertices = Vec::new();
    for (x, y, u, v) in [(-0.5, -0.5, 0.0, 1.0), (0.5, -0.5, 1.0, 1.0), (0.5, 0.5, 1.0, 0.0), (-0.5, 0.5, 0.0, 0.0)] {
        pack_vertex(&mut vertices, [x, y, 0.0], [0.0, 0.0, 1.0], [u0 + u * 0.5, v0 + v * 0.5], [255, 255, 255, 255], [0; 4], [1.0, 0.0, 0.0, 0.0]);
    }
    ModelFile {
        palette: vec![0],
        textures: vec![texture.to_string()],
        batches: vec![ActorBatch { texture: 0, alpha: 2, alpha_ref: 0, vertices, indices: vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2] }],
        min: [-0.5, -0.5, 0.0],
        max: [0.5, 0.5, 0.0],
    }
}

/// The normal of the land at (`x`, `y`), from its heights around.
pub fn land_normal(height: &dyn Fn(f32, f32) -> Option<f32>, x: f32, y: f32) -> Vec3 {
    const D: f32 = 24.0;
    let h = |dx: f32, dy: f32| height(x + dx, y + dy);
    match (h(D, 0.0), h(-D, 0.0), h(0.0, D), h(0.0, -D)) {
        (Some(a), Some(b), Some(c), Some(d)) => Vec3::new(-(a - b) / (2.0 * D), -(c - d) / (2.0 * D), 1.0).normalize_or(Vec3::Z),
        _ => Vec3::Z,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_decal_lies_flat_on_its_surface() {
        let d = Decal { place: Place::Interior(1), pos: Vec3::new(10.0, 20.0, 30.0), normal: Vec3::Z, size: 50.0, quad: 1, spin: 0.7 };
        let m = d.matrix();
        // Its corner is a quarter of the size from the middle, in the plane, a hair above.
        let p = m.transform_point3(Vec3::new(0.5, 0.5, 0.0));
        assert!((p.z - 30.7).abs() < 1e-3);
        assert!((p.truncate() - Vec3::new(10.0, 20.0, 0.0).truncate()).length() - 50.0 * 0.5 * 2f32.sqrt() < 1e-2);
        // On a wall its plane is the wall's.
        let w = Decal { normal: Vec3::X, ..d };
        let q = w.matrix().transform_point3(Vec3::new(0.5, -0.5, 0.0));
        assert!((q.x - 10.7).abs() < 1e-3);
    }

    #[test]
    fn the_quad_has_four_vertices_and_its_quarter_of_the_texture() {
        let m = quad_model("t.dds", 3);
        assert_eq!(m.batches[0].vertices.len(), 4 * nvv_cooked::actors::VERTEX_BYTES);
        assert_eq!(m.batches[0].indices.len(), 12);
    }

    #[test]
    fn the_land_normal_leans_away_from_the_rise() {
        let n = land_normal(&|x, _| Some(x * 0.5), 0.0, 0.0);
        assert!(n.x < 0.0 && n.z > 0.0 && (n.length() - 1.0).abs() < 1e-5);
    }
}
