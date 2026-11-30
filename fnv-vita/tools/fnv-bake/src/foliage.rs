//! c-058 (round 21, GPT-6 adopted): alpha-card foliage thinning — keep whole quads by area, deterministic.
#![allow(dead_code)]
use std::collections::BTreeMap;

pub type Tri = [u32; 3];

#[derive(Clone, Copy, Debug)]
struct Candidate {
    a: usize,
    b: usize,
    area: f64,
}

fn tri_area2(p: &[[f32; 3]], t: Tri) -> f64 {
    let a = p[t[0] as usize];
    let b = p[t[1] as usize];
    let c = p[t[2] as usize];
    let ab = [b[0]-a[0], b[1]-a[1], b[2]-a[2]];
    let ac = [c[0]-a[0], c[1]-a[1], c[2]-a[2]];
    let x = ab[1] as f64 * ac[2] as f64 - ab[2] as f64 * ac[1] as f64;
    let y = ab[2] as f64 * ac[0] as f64 - ab[0] as f64 * ac[2] as f64;
    let z = ab[0] as f64 * ac[1] as f64 - ab[1] as f64 * ac[0] as f64;
    (x*x + y*y + z*z).sqrt() // twice the triangle area
}

/// Thin complete two-triangle alpha cards. Unrecognized triangles are retained.
/// `ratio` is the fraction of recognized cards to retain (0..=1).
pub fn thin_alpha_cards(
    positions: &[[f32; 3]],
    uvs: &[[f32; 2]],
    tris: &[Tri],
    ratio: f32,
) -> Vec<Tri> {
    assert!(ratio.is_finite() && (0.0..=1.0).contains(&ratio));
    assert!(positions.iter().all(|p| p.iter().all(|v| v.is_finite())));
    assert!(uvs.iter().all(|uv| uv.iter().all(|v| v.is_finite())));
    assert!(tris.iter().flatten().all(|&i| (i as usize) < positions.len()));
    assert!(tris.iter().flatten().all(|&i| (i as usize) < uvs.len()));

    // Edge -> triangle indices. BTreeMap makes enumeration deterministic.
    let mut edges: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
    for (ti, t) in tris.iter().enumerate() {
        for (x, y) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            let key = if x < y { (x, y) } else { (y, x) };
            edges.entry(key).or_default().push(ti);
        }
    }

    let mut candidates = Vec::new();
    for incident in edges.values() {
        if incident.len() != 2 { continue; } // non-manifold/ambiguous edge
        let (a, b) = (incident[0], incident[1]);
        let mut ids = vec![tris[a][0], tris[a][1], tris[a][2],
                           tris[b][0], tris[b][1], tris[b][2]];
        ids.sort_unstable();
        ids.dedup();
        if ids.len() != 4 { continue; }
        let area = tri_area2(positions, tris[a]) + tri_area2(positions, tris[b]);
        if area > 0.0 && area.is_finite() {
            candidates.push(Candidate { a, b, area });
        }
    }

    // Prefer larger cards. Ties resolve by source triangle indices.
    candidates.sort_by(|x, y| y.area.total_cmp(&x.area)
        .then_with(|| x.a.cmp(&y.a)).then_with(|| x.b.cmp(&y.b)));
    let mut used = vec![false; tris.len()];
    let mut cards = Vec::new();
    for c in candidates {
        if !used[c.a] && !used[c.b] {
            used[c.a] = true;
            used[c.b] = true;
            cards.push(c);
        }
    }

    let keep_cards = ((cards.len() as f64) * ratio as f64).ceil() as usize;
    let mut keep = vec![true; tris.len()]; // preserve every unpaired triangle
    for c in cards.iter().skip(keep_cards) {
        keep[c.a] = false;
        keep[c.b] = false;
    }
    tris.iter().enumerate().filter_map(|(i, t)| keep[i].then_some(*t)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn uv(n: usize) -> Vec<[f32; 2]> { (0..n).map(|i| [i as f32, 0.0]).collect() }

    #[test]
    fn keeps_or_drops_a_whole_card() {
        let p = [[0.,0.,0.], [2.,0.,0.], [2.,2.,0.], [0.,2.,0.]];
        let t = [[0,1,2], [0,2,3]];
        assert_eq!(thin_alpha_cards(&p, &uv(4), &t, 1.0).len(), 2);
        assert_eq!(thin_alpha_cards(&p, &uv(4), &t, 0.0).len(), 0);
    }

    #[test]
    fn keeps_largest_card_and_is_deterministic() {
        let p = [
            [0.,0.,0.], [1.,0.,0.], [1.,1.,0.], [0.,1.,0.], // area 1
            [4.,0.,0.], [8.,0.,0.], [8.,4.,0.], [4.,4.,0.], // area 16
        ];
        let t = [[0,1,2], [0,2,3], [4,5,6], [4,6,7]];
        let a = thin_alpha_cards(&p, &uv(8), &t, 0.5);
        let b = thin_alpha_cards(&p, &uv(8), &t, 0.5);
        assert_eq!(a, b);
        assert_eq!(a, vec![[4,5,6], [4,6,7]]);
    }

    #[test]
    fn preserves_non_card_triangles() {
        let p = [[0.,0.,0.], [1.,0.,0.], [0.,1.,0.], [3.,0.,0.], [4.,0.,0.], [3.,1.,0.]];
        let t = [[0,1,2], [3,4,5]]; // no shared edge: neither is a card
        assert_eq!(thin_alpha_cards(&p, &uv(6), &t, 0.0), t);
    }

    #[test]
    fn rejects_non_manifold_shared_edge_as_card() {
        let p = [[0.,0.,0.], [1.,0.,0.], [0.,1.,0.], [0.,-1.,0.], [0.,0.,1.]];
        let t = [[0,1,2], [1,0,3], [0,1,4]];
        assert_eq!(thin_alpha_cards(&p, &uv(5), &t, 0.0), t);
    }
}
