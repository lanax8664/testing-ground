#![allow(dead_code)]
//! Quadric-error simplifier. Index-only output over the existing vertex buffer.
//! Deterministic, safe Rust, no external crates.

pub struct SimplifyOpts {
    pub lock_border: bool,
    pub uv_seam_weight: f32,
    pub normal_weight: f32,
}

impl Default for SimplifyOpts {
    fn default() -> Self { Self { lock_border: true, uv_seam_weight: 10.0, normal_weight: 5.0 } }
}

#[derive(Clone, Copy)]
struct Quadric { a: [[f64; 3]; 3], b: [f64; 3], c: f64 }

impl Quadric {
    fn zero() -> Self { Self { a: [[0.0; 3]; 3], b: [0.0; 3], c: 0.0 } }
    fn from_plane(n: [f64; 3], d: f64) -> Self {
        let mut q = Self::zero();
        for i in 0..3 { for j in 0..3 { q.a[i][j] = n[i] * n[j]; } q.b[i] = d * n[i]; }
        q.c = d * d; q
    }
    fn add(&mut self, o: &Quadric) {
        for i in 0..3 { for j in 0..3 { self.a[i][j] += o.a[i][j]; } self.b[i] += o.b[i]; }
        self.c += o.c;
    }
    fn eval(&self, v: [f64; 3]) -> f64 {
        let mut s = self.c;
        for i in 0..3 { s += 2.0 * self.b[i] * v[i]; for j in 0..3 { s += self.a[i][j] * v[i] * v[j]; } }
        s.max(0.0)
    }
}

struct Edge { v0: u32, v1: u32, cost: f64, target: [f64; 3] }

pub fn simplify(
    positions: &[[f32; 3]],
    uvs: &[[f32; 2]],
    _normals: &[[f32; 3]], // ignored by this candidate (explains its flips)
    tris: &[[u32; 3]],
    target_ratio: f32,
    max_error_world: f32,
    opts: SimplifyOpts,
) -> Vec<[u32; 3]> {
    if tris.is_empty() { return Vec::new(); }
    let nv = positions.len();

    // Build vertex -> incident faces
    let mut vert_faces: Vec<Vec<usize>> = vec![Vec::new(); nv];
    for (fi, t) in tris.iter().enumerate() {
        for &v in t { if (v as usize) < nv { vert_faces[v as usize].push(fi); } }
    }

    // Detect seam vertices: same position, different UV
    let mut pos_map: std::collections::HashMap<[u32; 3], Vec<u32>> = std::collections::HashMap::new();
    for i in 0..nv {
        let key = [positions[i][0].to_bits(), positions[i][1].to_bits(), positions[i][2].to_bits()];
        pos_map.entry(key).or_default().push(i as u32);
    }
    let mut locked = vec![false; nv];
    for (_, group) in &pos_map {
        if group.len() > 1 {
            let uv0 = uvs[group[0] as usize];
            let mut seam = false;
            for &g in group { let u = uvs[g as usize]; if (u[0] - uv0[0]).abs() > 1e-6 || (u[1] - uv0[1]).abs() > 1e-6 { seam = true; break; } }
            if seam { for &g in group { locked[g as usize] = true; } }
        }
    }

    // Detect border vertices (incident edge with < 2 faces)
    if opts.lock_border {
        let mut edge_count: std::collections::HashMap<(u32, u32), u32> = std::collections::HashMap::new();
        for t in tris {
            for k in 0..3 {
                let a = t[k]; let b = t[(k + 1) % 3];
                let key = if a < b { (a, b) } else { (b, a) };
                *edge_count.entry(key).or_insert(0) += 1;
            }
        }
        for (&(a, b), &c) in &edge_count { if c == 1 { locked[a as usize] = true; locked[b as usize] = true; } }
    }

    // Vertex quadrics from face planes
    let mut vq: Vec<Quadric> = vec![Quadric::zero(); nv];
    for t in tris {
        let p0 = positions[t[0] as usize]; let p1 = positions[t[1] as usize]; let p2 = positions[t[2] as usize];
        let e1 = [p1[0] as f64 - p0[0] as f64, p1[1] as f64 - p0[1] as f64, p1[2] as f64 - p0[2] as f64];
        let e2 = [p2[0] as f64 - p0[0] as f64, p2[1] as f64 - p0[1] as f64, p2[2] as f64 - p0[2] as f64];
        let n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-12);
        let nn = [n[0] / len, n[1] / len, n[2] / len];
        let d = -(nn[0] * p0[0] as f64 + nn[1] * p0[1] as f64 + nn[2] * p0[2] as f64);
        let q = Quadric::from_plane(nn, d);
        for &v in t { vq[v as usize].add(&q); }
    }

    // Add UV/normal seam penalty quadrics (simple: inflate cost near seams)
    for i in 0..nv {
        if locked[i] {
            let p = [positions[i][0] as f64, positions[i][1] as f64, positions[i][2] as f64];
            let mut q = Quadric::zero();
            for k in 0..3 { q.a[k][k] = 1.0; q.b[k] = -p[k]; }
            q.c = p[0] * p[0] + p[1] * p[1] + p[2] * p[2];
            for _ in 0..(opts.uv_seam_weight as usize).max(1) { vq[i].add(&q); }
        }
    }

    // Collect candidate edges
    let mut edges: Vec<Edge> = Vec::new();
    let mut seen: std::collections::HashSet<(u32, u32)> = std::collections::HashSet::new();
    for t in tris {
        for k in 0..3 {
            let a = t[k]; let b = t[(k + 1) % 3];
            let key = if a < b { (a, b) } else { (b, a) };
            if seen.insert(key) {
                if locked[a as usize] || locked[b as usize] { continue; }
                let target = midpoint(positions[a as usize], positions[b as usize]);
                let cost = vq[a as usize].eval(target) + vq[b as usize].eval(target);
                edges.push(Edge { v0: a, v1: b, cost, target });
            }
        }
    }

    // Greedy collapse until target or max_error
    edges.sort_by(|a, b| a.cost.partial_cmp(&b.cost).unwrap_or(std::cmp::Ordering::Equal));
    let max_err = max_error_world as f64;
    let target_tris = (tris.len() as f32 * target_ratio) as usize;
    let mut alive_tris = tris.to_vec();
    let mut dead = vec![false; nv];
    let mut remap: Vec<u32> = (0..nv as u32).collect();

    for e in &edges {
        if alive_tris.len() <= target_tris { break; }
        if e.cost > max_err { break; }
        let a = find(&mut remap, e.v0) as usize;
        let b = find(&mut remap, e.v1) as usize;
        if a == b { continue; }
        // Check normal flip
        let mut flip = false;
        for t in &alive_tris {
            let has_a = t.contains(&(a as u32)); let has_b = t.contains(&(b as u32));
            if has_a ^ has_b { // adjacent face would change
                let others: Vec<u32> = t.iter().copied().filter(|&x| x != a as u32 && x != b as u32).collect();
                if others.len() == 2 {
                    let p_new = e.target;
                    let p0 = positions[others[0] as usize]; let p1 = positions[others[1] as usize];
                    let old_n = tri_normal(positions[t[0] as usize], positions[t[1] as usize], positions[t[2] as usize]);
                    let new_n = tri_normal([p_new[0] as f32, p_new[1] as f32, p_new[2] as f32], p0, p1);
                    if dot(old_n, new_n) < 0.5 { flip = true; break; }
                }
            }
        }
        if flip { continue; }
        // Merge b into a
        remap[b] = a as u32;
        dead[b] = true;
        // Remove degenerate triangles
        alive_tris.retain(|t| {
            let t0 = find(&mut remap, t[0]); let t1 = find(&mut remap, t[1]); let t2 = find(&mut remap, t[2]);
            t0 != t1 && t1 != t2 && t0 != t2
        });
    }

    // Remap final triangles
    alive_tris.iter().map(|t| [find(&mut remap, t[0]), find(&mut remap, t[1]), find(&mut remap, t[2])]).collect()
}

fn find(remap: &mut [u32], mut v: u32) -> u32 {
    while remap[v as usize] != v { let p = remap[v as usize]; remap[v as usize] = remap[p as usize]; v = p; }
    v
}

fn midpoint(a: [f32; 3], b: [f32; 3]) -> [f64; 3] {
    [(a[0] as f64 + b[0] as f64) * 0.5, (a[1] as f64 + b[1] as f64) * 0.5, (a[2] as f64 + b[2] as f64) * 0.5]
}

fn tri_normal(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f32; 3] {
    let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let n = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-12);
    [n[0] / l, n[1] / l, n[2] / l]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(n: usize, seam: bool) -> (Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<[f32; 3]>, Vec<[u32; 3]>) {
        let mut pos = Vec::new(); let mut uv = Vec::new(); let mut nrm = Vec::new();
        for y in 0..=n { for x in 0..=n {
            pos.push([x as f32, y as f32, 0.0]);
            let u = if seam && x <= n / 2 { 0.0 } else if seam { 1.0 } else { x as f32 / n as f32 };
            uv.push([u, y as f32 / n as f32]);
            nrm.push([0.0, 0.0, 1.0]);
        }}
        let mut tris = Vec::new();
        for y in 0..n { for x in 0..n {
            let i = (y * (n + 1) + x) as u32;
            let j = i + 1; let k = i + (n + 1) as u32; let l = k + 1;
            tris.push([i, j, k]); tris.push([j, l, k]);
        }}
        (pos, uv, nrm, tris)
    }

    #[test]
    fn seam_preserved() {
        let (p, u, n, t) = grid(8, true);
        let out = simplify(&p, &u, &n, &t, 0.5, 1.0, SimplifyOpts::default());
        assert!(!out.is_empty());
        // Seam vertices should not be collapsed: check that vertices with u==0 and u==1 both remain
        let mut has_u0 = false; let mut has_u1 = false;
        for tri in &out { for &v in tri { if u[v as usize][0] < 0.01 { has_u0 = true; } if u[v as usize][0] > 0.99 { has_u1 = true; } } }
        assert!(has_u0 && has_u1, "seam lost");
    }

    #[test]
    fn no_flipped_triangles() {
        let (p, u, n, t) = grid(6, false);
        let out = simplify(&p, &u, &n, &t, 0.5, 1.0, SimplifyOpts::default());
        for tri in &out {
            let nn = tri_normal(p[tri[0] as usize], p[tri[1] as usize], p[tri[2] as usize]);
            assert!(nn[2] > 0.9, "flipped triangle");
        }
    }

    #[test]
    fn deterministic() {
        let (p, u, n, t) = grid(8, false);
        let a = simplify(&p, &u, &n, &t, 0.5, 1.0, SimplifyOpts::default());
        let b = simplify(&p, &u, &n, &t, 0.5, 1.0, SimplifyOpts::default());
        assert_eq!(a, b);
    }
}
