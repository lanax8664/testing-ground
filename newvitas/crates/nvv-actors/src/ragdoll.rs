//! A skeleton's ragdoll for the Vita (`actors/ragdolls/<skeleton stem>.txt`), read with
//! NVForever's `fnv_collide::ragdoll` (docs/spec-notes/ragdoll.md): the Havok bodies of the
//! skeleton's bones and the constraints joining them, in game units and each body's frame.
//! The format is `nvv_cooked::ragdoll`'s.

use fnv_collide::ragdoll::JointKind;
use fnv_collide::{Iso, Shape};
use nvv_mesh::actor::Skeleton;
use std::fmt::Write;

fn iso(out: &mut String, i: &Iso) {
    for v in i.translation.iter().chain(i.rotation.iter()) {
        let _ = write!(out, " {v:.5}");
    }
}

fn v3(out: &mut String, v: &[f32; 3]) {
    let _ = write!(out, " {:.5} {:.5} {:.5}", v[0], v[1], v[2]);
}

/// The primitives of a shape (a compound's children each with its own pose); triangle
/// meshes become hulls of their vertices.
fn shapes(out: &mut String, at: &Iso, s: &Shape, n: &mut usize) {
    match s {
        Shape::Compound { children } => {
            for (c, cs) in children {
                shapes(out, &at.compose(c), cs, n);
            }
        }
        Shape::Box { half_extents } => {
            out.push_str("shape box");
            iso(out, at);
            v3(out, half_extents);
            out.push('\n');
            *n += 1;
        }
        Shape::Sphere { radius } => {
            out.push_str("shape sphere");
            iso(out, at);
            let _ = writeln!(out, " {radius:.5}");
            *n += 1;
        }
        Shape::Capsule { a, b, radius } => {
            out.push_str("shape capsule");
            iso(out, at);
            v3(out, a);
            v3(out, b);
            let _ = writeln!(out, " {radius:.5}");
            *n += 1;
        }
        Shape::ConvexHull { points: p } | Shape::TriMesh { vertices: p, .. } => {
            // At most 48 points (every k-th): a hull for falling bodies, not for aiming.
            let step = p.len().div_ceil(48).max(1);
            let pts: Vec<&[f32; 3]> = p.iter().step_by(step).collect();
            if pts.len() < 4 {
                return;
            }
            out.push_str("shape hull");
            iso(out, at);
            let _ = write!(out, " {}", pts.len());
            for q in pts {
                v3(out, q);
            }
            out.push('\n');
            *n += 1;
        }
    }
}

/// The ragdoll file's text for a skeleton read from `bytes`, None when it has no bodies.
pub fn cook(bytes: &[u8], schema: &fnv_nif::schema::Schema, sk: &Skeleton) -> Option<(String, usize, usize)> {
    let file = fnv_nif::file::NifFile::parse(bytes, Some(schema)).ok()?;
    let dec = fnv_nif::scene::Decoded::new(&file, bytes, schema);
    let rd = fnv_collide::ragdoll::ragdoll(&file, &dec);
    if rd.bodies.is_empty() {
        return None;
    }
    let mut out = String::new();
    // Bodies whose bone the skeleton has; the joints are renumbered to them.
    let mut index = vec![None; rd.bodies.len()];
    let mut n = 0;
    for (k, b) in rd.bodies.iter().enumerate() {
        let Some(&bone) = b.object.node.as_deref().and_then(|name| sk.by_name.get(name)) else { continue };
        let mut text = format!(
            "body {bone} {:.4} {:.3} {:.3} {:.3} {:.3}",
            b.object.mass.max(0.1),
            b.object.friction,
            b.object.restitution,
            b.linear_damping,
            b.angular_damping
        );
        iso(&mut text, &b.object.body_transform);
        text.push('\n');
        let mut count = 0;
        shapes(&mut text, &Iso { translation: [0.0; 3], rotation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] }, &b.object.shape, &mut count);
        if count == 0 {
            continue;
        }
        out += &text;
        index[k] = Some(n);
        n += 1;
    }
    let mut joints = 0;
    for j in &rd.joints {
        let (Some(a), Some(b)) = (index.get(j.a).copied().flatten(), index.get(j.b).copied().flatten()) else { continue };
        let _ = write!(out, "joint {a} {b}");
        v3(&mut out, &j.pivot_a);
        v3(&mut out, &j.pivot_b);
        match j.kind {
            JointKind::Ragdoll { twist_a, plane_a, twist_b, plane_b, cone_max, plane_min, plane_max, twist_min, twist_max } => {
                out.push_str(" ragdoll");
                for v in [twist_a, plane_a, twist_b, plane_b] {
                    v3(&mut out, &v);
                }
                let _ = write!(out, " {cone_max:.5} {plane_min:.5} {plane_max:.5} {twist_min:.5} {twist_max:.5}");
            }
            JointKind::Hinge { axis_a, perp_a, axis_b, perp_b, limits } => {
                out.push_str(" hinge");
                for v in [axis_a, perp_a, axis_b, perp_b] {
                    v3(&mut out, &v);
                }
                match limits {
                    Some([lo, hi]) => {
                        let _ = write!(out, " {lo:.5} {hi:.5}");
                    }
                    None => out.push_str(" - -"),
                }
            }
            JointKind::Spring { length } => {
                let _ = write!(out, " spring {length:.5}");
            }
            JointKind::Ball | JointKind::Other { .. } => out.push_str(" ball"),
        }
        out.push('\n');
        joints += 1;
    }
    Some((out, n, joints))
}
