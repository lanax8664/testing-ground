#![allow(dead_code)]
//! Conservative index-only QEM simplifier for static meshes.
//! It never edits positions/UVs/normals: output triangles reference the input
//! vertex arrays. Open boundaries and UV seams are hard locked. This is an
//! offline quality-first pass; worst-case complexity is intentionally higher
//! than meshoptimizer and should be benchmarked on large meshes.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug)]
pub struct SimplifyOpts {
    /// UV distance penalty in world-error units. Start around 0.05..0.5.
    pub uv_weight: f32,
    /// Normal difference penalty in world-error units. Start around 0.5..2.
    pub normal_weight: f32,
    /// Position equality tolerance used to find duplicated UV seam vertices.
    pub seam_epsilon: f32,
    /// Minimum dot product for old/new face normals; values <= 0 reject flips.
    pub normal_flip_cos: f32,
}

impl Default for SimplifyOpts {
    fn default() -> Self {
        Self {
            uv_weight: 0.15,
            normal_weight: 0.75,
            seam_epsilon: 1.0e-5,
            normal_flip_cos: 0.05,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Quadric {
    // Symmetric 4x4 matrix, upper triangle: 00,01,02,03,11,12,13,22,23,33.
    q: [f64; 10],
}

impl Quadric {
    fn add_plane(&mut self, n: [f64; 3], d: f64) {
        let p = [n[0], n[1], n[2], d];
        let mut k = 0;
        for i in 0..4 {
            for j in i..4 {
                self.q[k] += p[i] * p[j];
                k += 1;
            }
        }
    }

    fn add(&self, rhs: &Self) -> Self {
        let mut out = Self::default();
        for i in 0..10 { out.q[i] = self.q[i] + rhs.q[i]; }
        out
    }

    fn eval(&self, p: [f32; 3]) -> f64 {
        let x = [p[0] as f64, p[1] as f64, p[2] as f64, 1.0];
        let mut sum = 0.0;
        let mut k = 0;
        for i in 0..4 {
            for j in i..4 {
                let mul = if i == j { 1.0 } else { 2.0 };
                sum += mul * self.q[k] * x[i] * x[j];
                k += 1;
            }
        }
        sum.max(0.0)
    }
}

#[derive(Clone, Copy, Debug)]
struct Candidate {
    cost: f64,
    keep: u32,
    remove: u32,
}

/// Simplifies a triangle list while preserving the original vertex buffer.
/// `target_ratio` is the desired remaining triangle ratio (0..=1).
/// `max_error_world` is a maximum positional QEM error in world units.
/// Invalid/mismatched input is returned unchanged rather than panicking.
pub fn simplify(
    positions: &[[f32; 3]],
    uvs: &[[f32; 2]],
    normals: &[[f32; 3]],
    tris: &[[u32; 3]],
    target_ratio: f32,
    max_error_world: f32,
    opts: SimplifyOpts,
) -> Vec<[u32; 3]> {
    if positions.len() != uvs.len() || positions.len() != normals.len()
        || tris.iter().flatten().any(|&i| i as usize >= positions.len())
        || !target_ratio.is_finite() || !max_error_world.is_finite()
        || positions.iter().flatten().any(|v| !v.is_finite())
        || uvs.iter().flatten().any(|v| !v.is_finite())
        || normals.iter().flatten().any(|v| !v.is_finite())
    {
        return tris.to_vec();
    }
    if tris.len() < 4 || target_ratio >= 1.0 || max_error_world <= 0.0 {
        return tris.to_vec();
    }

    let ratio = target_ratio.clamp(0.0, 1.0);
    let target = ((tris.len() as f32 * ratio).ceil() as usize).max(1);
    let mut faces: Vec<[u32; 3]> = tris.to_vec();
    let mut active = vec![true; positions.len()];
    let mut locked = seam_locks(positions, uvs, opts.seam_epsilon.max(0.0));
    lock_open_borders(&faces, &mut locked);

    while faces.len() > target {
        let quadrics = build_quadrics(positions, &faces);
        let edges = unique_edges(&faces);
        let mut best: Option<Candidate> = None;

        for (a, b) in edges {
            if !active[a as usize] || !active[b as usize]
                || locked[a as usize] || locked[b as usize]
            {
                continue;
            }
            if !edge_collapse_topology_ok(a, b, &faces) { continue; }
            let q = quadrics[a as usize].add(&quadrics[b as usize]);
            // Index-only collapse: keep one existing endpoint; never move it.
            let ca = q.eval(positions[a as usize]);
            let cb = q.eval(positions[b as usize]);
            let attr = attribute_penalty(a, b, uvs, normals, opts);
            let (keep, remove, geom) = if ca <= cb { (a, b, ca) } else { (b, a, cb) };
            let cost = geom + attr;
            // Enforce the world-space bound on geometric QEM only; UV/normal
            // penalties influence priority but do not consume positional error.
            if geom.sqrt() > max_error_world as f64 { continue; }
            if !collapse_preserves_faces(keep, remove, positions, &faces, opts.normal_flip_cos) {
                continue;
            }
            let candidate = Candidate { cost, keep, remove };
            if best.map_or(true, |old| candidate_less(candidate, old)) {
                best = Some(candidate);
            }
        }

        let Some(chosen) = best else { break };
        let old_face_count = faces.len();
        let mut next = Vec::with_capacity(old_face_count);
        for mut tri in faces.drain(..) {
            for index in &mut tri {
                if *index == chosen.remove { *index = chosen.keep; }
            }
            if tri[0] == tri[1] || tri[1] == tri[2] || tri[2] == tri[0] {
                continue;
            }
            next.push(tri);
        }
        if next.len() >= old_face_count {
            // Defensive guard; a valid edge collapse must remove at least one face.
            faces = next;
            break;
        }
        faces = next;
        active[chosen.remove as usize] = false;
    }
    faces
}

fn candidate_less(a: Candidate, b: Candidate) -> bool {
    a.cost.total_cmp(&b.cost)
        .then_with(|| a.keep.cmp(&b.keep))
        .then_with(|| a.remove.cmp(&b.remove))
        .is_lt()
}

fn attribute_penalty(
    a: u32,
    b: u32,
    uvs: &[[f32; 2]],
    normals: &[[f32; 3]],
    opts: SimplifyOpts,
) -> f64 {
    let ua = uvs[a as usize];
    let ub = uvs[b as usize];
    let du = (ua[0] - ub[0]) as f64;
    let dv = (ua[1] - ub[1]) as f64;
    let uv = (du * du + dv * dv).sqrt() * opts.uv_weight.max(0.0) as f64;
    let na = normalize(normals[a as usize]);
    let nb = normalize(normals[b as usize]);
    let dot = (na[0] * nb[0] + na[1] * nb[1] + na[2] * nb[2]).clamp(-1.0, 1.0);
    let normal = (1.0 - dot) * opts.normal_weight.max(0.0) as f64;
    uv + normal
}

fn normalize(v: [f32; 3]) -> [f64; 3] {
    let x = v[0] as f64;
    let y = v[1] as f64;
    let z = v[2] as f64;
    let len = (x*x + y*y + z*z).sqrt();
    if len <= 1.0e-20 { [0.0, 0.0, 1.0] } else { [x/len, y/len, z/len] }
}

fn seam_locks(positions: &[[f32; 3]], uvs: &[[f32; 2]], eps: f32) -> Vec<bool> {
    // Quantized spatial buckets find duplicated position vertices with differing UVs.
    let scale = if eps > 0.0 { 1.0 / eps } else { 1.0e6 };
    let mut buckets: BTreeMap<(i64, i64, i64), Vec<usize>> = BTreeMap::new();
    for (i, p) in positions.iter().enumerate() {
        let key = ((p[0] as f64 * scale as f64).round() as i64,
                    (p[1] as f64 * scale as f64).round() as i64,
                    (p[2] as f64 * scale as f64).round() as i64);
        buckets.entry(key).or_default().push(i);
    }
    let mut locked = vec![false; positions.len()];
    for ids in buckets.values() {
        if ids.len() < 2 { continue; }
        let first = uvs[ids[0]];
        let differs = ids.iter().skip(1).any(|&i| {
            (uvs[i][0] - first[0]).abs() > 1.0e-6
                || (uvs[i][1] - first[1]).abs() > 1.0e-6
        });
        if differs { for &i in ids { locked[i] = true; } }
    }
    locked
}

fn edge_key(a: u32, b: u32) -> (u32, u32) {
    if a < b { (a, b) } else { (b, a) }
}

fn unique_edges(faces: &[[u32; 3]]) -> BTreeSet<(u32, u32)> {
    let mut edges = BTreeSet::new();
    for t in faces {
        edges.insert(edge_key(t[0], t[1]));
        edges.insert(edge_key(t[1], t[2]));
        edges.insert(edge_key(t[2], t[0]));
    }
    edges
}

fn lock_open_borders(faces: &[[u32; 3]], locked: &mut [bool]) {
    let mut counts: BTreeMap<(u32, u32), u8> = BTreeMap::new();
    for t in faces {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            let count = counts.entry(edge_key(a, b)).or_insert(0);
            *count = count.saturating_add(1);
        }
    }
    for ((a, b), count) in counts {
        if count == 1 {
            locked[a as usize] = true;
            locked[b as usize] = true;
        }
    }
}

fn edge_collapse_topology_ok(a: u32, b: u32, faces: &[[u32; 3]]) -> bool {
    let mut neighbors_a = BTreeSet::new();
    let mut neighbors_b = BTreeSet::new();
    let mut opposite = BTreeSet::new();
    let mut edge_faces = 0usize;
    for t in faces {
        let has_a = t.contains(&a);
        let has_b = t.contains(&b);
        if has_a {
            for &v in t { if v != a { neighbors_a.insert(v); } }
        }
        if has_b {
            for &v in t { if v != b { neighbors_b.insert(v); } }
        }
        if has_a && has_b {
            edge_faces += 1;
            for &v in t { if v != a && v != b { opposite.insert(v); } }
        }
    }
    // Border vertices are locked earlier. Only ordinary two-manifold interior
    // edges with the standard link condition are eligible for collapse.
    if edge_faces != 2 || opposite.len() != 2 { return false; }
    let common: BTreeSet<u32> = neighbors_a.intersection(&neighbors_b).copied().collect();
    common == opposite
}

fn build_quadrics(positions: &[[f32; 3]], faces: &[[u32; 3]]) -> Vec<Quadric> {
    let mut out = vec![Quadric::default(); positions.len()];
    for t in faces {
        let a = positions[t[0] as usize];
        let b = positions[t[1] as usize];
        let c = positions[t[2] as usize];
        let ab = sub(b, a);
        let ac = sub(c, a);
        let n0 = cross(ab, ac);
        let len = (n0[0]*n0[0] + n0[1]*n0[1] + n0[2]*n0[2]).sqrt();
        if len <= 1.0e-12 { continue; }
        let n = [n0[0]/len, n0[1]/len, n0[2]/len];
        let d = -(n[0]*a[0] as f64 + n[1]*a[1] as f64 + n[2]*a[2] as f64);
        let mut q = Quadric::default();
        q.add_plane(n, d);
        for &i in t { out[i as usize] = out[i as usize].add(&q); }
    }
    out
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f64; 3] {
    [(a[0]-b[0]) as f64, (a[1]-b[1]) as f64, (a[2]-b[2]) as f64]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0]]
}

fn collapse_preserves_faces(
    keep: u32,
    remove: u32,
    positions: &[[f32; 3]],
    faces: &[[u32; 3]],
    min_dot: f32,
) -> bool {
    let p_keep = positions[keep as usize];
    for t in faces {
        if !t.contains(&remove) || t.contains(&keep) { continue; }
        let old = face_normal(
            positions[t[0] as usize], positions[t[1] as usize], positions[t[2] as usize]);
        let mut nt = *t;
        for i in &mut nt { if *i == remove { *i = keep; } }
        let new = face_normal(
            if nt[0] == keep { p_keep } else { positions[nt[0] as usize] },
            if nt[1] == keep { p_keep } else { positions[nt[1] as usize] },
            if nt[2] == keep { p_keep } else { positions[nt[2] as usize] });
        let old_len = length(old);
        let new_len = length(new);
        if old_len <= 1.0e-12 || new_len <= 1.0e-12 { return false; }
        let dot = dot3(old, new) / (old_len * new_len);
        if dot < min_dot as f64 { return false; }
    }
    true
}

fn face_normal(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f64; 3] {
    cross(sub(b, a), sub(c, a))
}
fn length(v: [f64; 3]) -> f64 { (v[0]*v[0] + v[1]*v[1] + v[2]*v[2]).sqrt() }
fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 { a[0]*b[0] + a[1]*b[1] + a[2]*b[2] }

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(n: usize) -> (Vec<[f32;3]>, Vec<[f32;2]>, Vec<[f32;3]>, Vec<[u32;3]>) {
        let mut p = Vec::new();
        let mut uv = Vec::new();
        let mut no = Vec::new();
        for y in 0..=n { for x in 0..=n {
            p.push([x as f32, y as f32, 0.0]);
            uv.push([x as f32 / n as f32, y as f32 / n as f32]);
            no.push([0.0, 0.0, 1.0]);
        }}
        let mut t = Vec::new();
        let w = n + 1;
        for y in 0..n { for x in 0..n {
            let a = (y*w+x) as u32; let b = a+1; let c = a+w as u32; let d = c+1;
            t.push([a,b,d]); t.push([a,d,c]);
        }}
        (p,uv,no,t)
    }

    #[test]
    fn open_grid_keeps_border_and_uv_seam() {
        let (mut p, mut uv, no, tris) = grid(8);
        // Duplicate the x=4 seam column, preserving positions but assigning a second UV island.
        let mut remap = BTreeMap::new();
        for i in 0..p.len() {
            if (i % 9) == 4 {
                let new = p.len() as u32;
                remap.insert(i as u32, new);
                p.push(p[i]); uv.push([uv[i][0] + 1.0, uv[i][1]]);
            }
        }
        let mut split = tris.clone();
        for tri in &mut split {
            let centroid_x = tri.iter().map(|&i| p[i as usize][0]).sum::<f32>() / 3.0;
            if centroid_x > 4.0 {
                for idx in tri {
                    if let Some(&new) = remap.get(idx) { *idx = new; }
                }
            }
        }
        let out = simplify(&p, &uv, &no, &split, 0.5, 10.0, SimplifyOpts::default());
        let original_border: BTreeSet<u32> = boundary_vertices(&split);
        let output_vertices: BTreeSet<u32> = out.iter().flatten().copied().collect();
        assert!(original_border.is_subset(&output_vertices));
        for &seam in remap.values() { assert!(output_vertices.contains(&seam)); }
        for &seam in remap.keys() { assert!(output_vertices.contains(&seam)); }
    }

    fn boundary_vertices(tris: &[[u32;3]]) -> BTreeSet<u32> {
        let mut counts = BTreeMap::new();
        for t in tris { for (a,b) in [(t[0],t[1]),(t[1],t[2]),(t[2],t[0])] {
            *counts.entry(edge_key(a,b)).or_insert(0usize) += 1;
        }}
        let mut out = BTreeSet::new();
        for ((a,b), count) in counts { if count == 1 { out.insert(a); out.insert(b); } }
        out
    }

    #[test]
    fn no_output_triangle_flips() {
        let (p, uv, no, tris) = grid(10);
        let out = simplify(&p, &uv, &no, &tris, 0.55, 100.0, SimplifyOpts::default());
        for t in out {
            let n = face_normal(p[t[0] as usize], p[t[1] as usize], p[t[2] as usize]);
            assert!(n[2] > 0.0);
        }
    }

    #[test]
    fn closed_sphere_volume_within_two_percent_at_half_target() {
        let lat = 24usize;
        let lon = 48usize;
        let mut p = Vec::new();
        let mut uv = Vec::new();
        let mut no = Vec::new();
        for y in 0..=lat {
            let theta = std::f32::consts::PI * y as f32 / lat as f32;
            for x in 0..lon {
                let phi = 2.0 * std::f32::consts::PI * x as f32 / lon as f32;
                let v = [theta.sin()*phi.cos(), theta.cos(), theta.sin()*phi.sin()];
                p.push(v); no.push(v); uv.push([x as f32/lon as f32, y as f32/lat as f32]);
            }
        }
        let mut tris = Vec::new();
        for y in 0..lat { for x in 0..lon {
            let a = (y*lon+x) as u32;
            let b = (y*lon+(x+1)%lon) as u32;
            let c = ((y+1)*lon+x) as u32;
            let d = ((y+1)*lon+(x+1)%lon) as u32;
            if y > 0 { tris.push([a,c,b]); }
            if y + 1 < lat { tris.push([b,c,d]); }
        }}
        let before = volume(&p, &tris);
        let out = simplify(&p, &uv, &no, &tris, 0.5, 0.5, SimplifyOpts {
            uv_weight: 0.0, normal_weight: 0.1, seam_epsilon: 1.0e-5,
            normal_flip_cos: 0.0,
        });
        let after = volume(&p, &out);
        assert!((after-before).abs() / before < 0.02, "volume ratio {} -> {}", before, after);
        assert!(out.len() <= tris.len());
    }

    fn volume(p: &[[f32;3]], t: &[[u32;3]]) -> f64 {
        let mut v = 0.0;
        for tri in t {
            let a = p[tri[0] as usize]; let b = p[tri[1] as usize]; let c = p[tri[2] as usize];
            let cross = face_normal([0.0;3], b, c);
            v += (a[0] as f64*cross[0] + a[1] as f64*cross[1] + a[2] as f64*cross[2]) / 6.0;
        }
        v.abs()
    }
}
