//! Common harness for round-8 candidates: run visibility on the baked house and on a neutral synthetic scene.
use crate::visibility::{compute_visibility, grid_samples, VisInput, VisParams};
use std::time::Instant;

fn decode(bytes: &[u8]) -> Result<(Vec<[[f32; 3]; 3]>, Vec<bool>, Vec<bool>), String> {
    let pak = vpak::Pak::parse(bytes).map_err(|e| format!("{e:?}"))?;
    let (mut tris, mut see, mut two) = (Vec::new(), Vec::new(), Vec::new());
    for ch in &pak.chunks {
        let m = &pak.materials[ch.material as usize];
        let pos = |i: u16| -> [f32; 3] {
            let o = (ch.first_vertex as usize + i as usize) * 16;
            let q = |k: usize| i16::from_le_bytes([pak.vertices[o + k], pak.vertices[o + k + 1]]) as f32;
            [ch.quant_origin[0] + q(0) * ch.quant_scale, ch.quant_origin[1] + q(2) * ch.quant_scale, ch.quant_origin[2] + q(4) * ch.quant_scale]
        };
        for t in 0..(ch.index_count / 3) as usize {
            let ix = |k: usize| { let o = (ch.first_index as usize + t * 3 + k) * 2; u16::from_le_bytes([pak.indices[o], pak.indices[o + 1]]) };
            tris.push([pos(ix(0)), pos(ix(1)), pos(ix(2))]);
            see.push(m.flags & 0b11 != 0);
            two.push(m.flags & 0b100 != 0);
        }
    }
    Ok((tris, see, two))
}

/// Neutral scene: room 0..1000 x 0..1000 x 0..300 made of inward-facing walls (CW from inside),
/// plus a quad hidden behind the +X wall, plus an alpha quad in front of an opaque quad inside.
fn synthetic() -> (Vec<[[f32; 3]; 3]>, Vec<bool>, Vec<bool>, Vec<&'static str>) {
    let mut t = Vec::new(); let mut s = Vec::new(); let mut tw = Vec::new(); let mut tag = Vec::new();
    // two-sided everything so winding conventions can't decide the outcome; tests occlusion only
    let mut quad = |a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3], see: bool, name: &'static str| {
        t.push([a, b, c]); t.push([a, c, d]); s.push(see); s.push(see); tw.push(true); tw.push(true); tag.push(name); tag.push(name);
    };
    quad([0., 0., 0.], [1000., 0., 0.], [1000., 1000., 0.], [0., 1000., 0.], false, "floor");
    quad([1000., 0., 0.], [1000., 1000., 0.], [1000., 1000., 300.], [1000., 0., 300.], false, "wall+x");
    quad([1200., 400., 50.], [1200., 600., 50.], [1200., 600., 250.], [1200., 400., 250.], false, "HIDDEN behind wall");
    quad([500., 400., 50.], [500., 600., 50.], [500., 600., 250.], [500., 400., 250.], true, "alpha quad");
    quad([700., 400., 50.], [700., 600., 50.], [700., 600., 250.], [700., 400., 250.], false, "opaque behind alpha");
    (t, s, tw, tag)
}

pub fn run(vpak: &str) -> Result<(), String> {
    // synthetic
    let (t, s, tw, tag) = synthetic();
    let samples = vec![[200.0f32, 500.0, 150.0], [300.0, 300.0, 150.0]];
    let r = compute_visibility(&VisInput { tris: &t, see_through: &s, two_sided: &tw, samples: &samples }, &VisParams { face_res: 128, front_is_cw: true });
    let mut ok = true;
    for (i, name) in tag.iter().enumerate().step_by(2) {
        let want = !name.starts_with("HIDDEN");
        let got = r.visible[i] || r.visible[i + 1];
        println!("synthetic {name:22} visible={got} expected={want}");
        ok &= got == want;
    }
    println!("SYNTHETIC {}", if ok { "PASS" } else { "FAIL" });
    // house
    let bytes = std::fs::read(vpak).map_err(|e| e.to_string())?;
    let (tris, see, two) = decode(&bytes)?;
    let (mut mn, mut mx) = ([f32::MAX; 3], [f32::MIN; 3]);
    for tr in &tris { for v in tr { for k in 0..3 { mn[k] = mn[k].min(v[k]); mx[k] = mx[k].max(v[k]); } } }
    let floors: Vec<[[f32; 3]; 3]> = tris.iter().zip(&see).filter(|(tr, s)| {
        let (a, b, c) = (tr[0], tr[1], tr[2]);
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]]; let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        !**s && l > 1e-3 && (n[2] / l).abs() > 0.9 && a[2] < mn[2] + 0.3 * (mx[2] - mn[2])
    }).map(|(tr, _)| *tr).collect();
    let samples = grid_samples(mn, mx, &floors, 96.0, 110.0);
    let t0 = Instant::now();
    let r = compute_visibility(&VisInput { tris: &tris, see_through: &see, two_sided: &two, samples: &samples }, &VisParams { face_res: 128, front_is_cw: true });
    let vis = r.visible.iter().filter(|v| **v).count();
    println!("HOUSE tris={} floor_tris={} samples={} visible={} ({:.1}%) removed={} time={:.1}s (reported {} ms)",
        tris.len(), floors.len(), samples.len(), vis, 100.0 * vis as f64 / tris.len() as f64, tris.len() - vis, t0.elapsed().as_secs_f64(), r.millis);
    Ok(())
}

fn ray_hits(o: [f32; 3], d: [f32; 3], tmax: f32, t: &[[f32; 3]; 3]) -> bool {
    // Möller–Trumbore, both sides
    let e1 = [t[1][0] - t[0][0], t[1][1] - t[0][1], t[1][2] - t[0][2]];
    let e2 = [t[2][0] - t[0][0], t[2][1] - t[0][1], t[2][2] - t[0][2]];
    let p = [d[1] * e2[2] - d[2] * e2[1], d[2] * e2[0] - d[0] * e2[2], d[0] * e2[1] - d[1] * e2[0]];
    let det = e1[0] * p[0] + e1[1] * p[1] + e1[2] * p[2];
    if det.abs() < 1e-9 { return false; }
    let inv = 1.0 / det;
    let s = [o[0] - t[0][0], o[1] - t[0][1], o[2] - t[0][2]];
    let u = (s[0] * p[0] + s[1] * p[1] + s[2] * p[2]) * inv;
    if !(0.0..=1.0).contains(&u) { return false; }
    let q = [s[1] * e1[2] - s[2] * e1[1], s[2] * e1[0] - s[0] * e1[2], s[0] * e1[1] - s[1] * e1[0]];
    let v = (d[0] * q[0] + d[1] * q[1] + d[2] * q[2]) * inv;
    if v < 0.0 || u + v > 1.0 { return false; }
    let tt = (e2[0] * q[0] + e2[1] * q[1] + e2[2] * q[2]) * inv;
    tt > 1e-3 && tt < tmax
}

/// Ground truth for disputed triangles: write this candidate's visible set (two-sided mode) to VISOUT;
/// if VISOTHER exists, take up to 120 triangles THIS candidate hides but OTHER shows, and ray-cast
/// from every sample to each triangle's centroid against all opaque triangles. A clear ray = provably visible.
pub fn proof(vpak: &str) -> Result<(), String> {
    let bytes = std::fs::read(vpak).map_err(|e| e.to_string())?;
    let (tris, see, _two) = decode(&bytes)?;
    let (mut mn, mut mx) = ([f32::MAX; 3], [f32::MIN; 3]);
    for tr in &tris { for v in tr { for k in 0..3 { mn[k] = mn[k].min(v[k]); mx[k] = mx[k].max(v[k]); } } }
    let floors: Vec<[[f32; 3]; 3]> = tris.iter().zip(&see).filter(|(tr, s)| {
        let (a, b, c) = (tr[0], tr[1], tr[2]);
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]]; let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        !**s && l > 1e-3 && (n[2] / l).abs() > 0.9 && a[2] < mn[2] + 0.3 * (mx[2] - mn[2])
    }).map(|(tr, _)| *tr).collect();
    // fixed, implementation-independent samples: 96-unit grid at 110 above floor-triangle centroids
    let mut samples: Vec<[f32; 3]> = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for f in &floors { let c = [(f[0][0]+f[1][0]+f[2][0])/3.0, (f[0][1]+f[1][1]+f[2][1])/3.0, (f[0][2]+f[1][2]+f[2][2])/3.0];
        let key = ((c[0] / 96.0) as i32, (c[1] / 96.0) as i32); if seen.insert(key) { samples.push([c[0], c[1], c[2] + 110.0]); } }
    let all_two = vec![true; tris.len()];
    let r = compute_visibility(&VisInput { tris: &tris, see_through: &see, two_sided: &all_two, samples: &samples }, &VisParams { face_res: 128, front_is_cw: true });
    let out = std::env::var("VISOUT").map_err(|_| "set VISOUT")?;
    std::fs::write(&out, r.visible.iter().map(|v| *v as u8).collect::<Vec<u8>>()).map_err(|e| e.to_string())?;
    println!("samples={} visible={} written {out}", samples.len(), r.visible.iter().filter(|v| **v).count());
    if let Ok(other) = std::env::var("VISOTHER") {
        let o = std::fs::read(&other).map_err(|e| e.to_string())?;
        let disputed: Vec<usize> = (0..tris.len()).filter(|&i| !r.visible[i] && o.get(i) == Some(&1)).collect();
        let step = (disputed.len() / 120).max(1);
        let pick: Vec<usize> = disputed.iter().step_by(step).copied().take(120).collect();
        let opaque: Vec<usize> = (0..tris.len()).filter(|&i| !see[i]).collect();
        let proven = std::sync::atomic::AtomicUsize::new(0);
        std::thread::scope(|sc| { for part in pick.chunks((pick.len() / 12).max(1)) { let (tris, opaque, samples, proven) = (&tris, &opaque, &samples, &proven); sc.spawn(move || {
            for &ti in part { let t = tris[ti];
                let c = [(t[0][0]+t[1][0]+t[2][0])/3.0, (t[0][1]+t[1][1]+t[2][1])/3.0, (t[0][2]+t[1][2]+t[2][2])/3.0];
                'samp: for s in samples { let d = [c[0]-s[0], c[1]-s[1], c[2]-s[2]]; let len = (d[0]*d[0]+d[1]*d[1]+d[2]*d[2]).sqrt(); if len < 1.0 { continue; }
                    let dn = [d[0]/len, d[1]/len, d[2]/len];
                    for &oi in opaque { if oi != ti && ray_hits(*s, dn, len - 0.5, &tris[oi]) { continue 'samp; } }
                    proven.fetch_add(1, std::sync::atomic::Ordering::Relaxed); break; }
            } }); } });
        println!("disputed (this hides, other shows)={} checked={} PROVABLY VISIBLE={}", disputed.len(), pick.len(), proven.into_inner());
    }
    Ok(())
}

/// Walkable sample points used by the baker and by `proof`: 96-unit grid, 110 units above
/// upward-facing opaque floor triangles in the lowest 30 % of the cell height.
pub fn house_samples(tris: &[[[f32; 3]; 3]], see: &[bool]) -> Vec<[f32; 3]> {
    let (mut mn, mut mx) = ([f32::MAX; 3], [f32::MIN; 3]);
    for tr in tris { for v in tr { for k in 0..3 { mn[k] = mn[k].min(v[k]); mx[k] = mx[k].max(v[k]); } } }
    let mut out = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for (tr, s) in tris.iter().zip(see) {
        let (a, b, c) = (tr[0], tr[1], tr[2]);
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]]; let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
        let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if *s || l <= 1e-3 || (n[2] / l).abs() <= 0.9 || a[2] >= mn[2] + 0.3 * (mx[2] - mn[2]) { continue; }
        let ce = [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0, (a[2] + b[2] + c[2]) / 3.0];
        if seen.insert(((ce[0] / 96.0) as i32, (ce[1] / 96.0) as i32)) { out.push([ce[0], ce[1], ce[2] + 110.0]); }
    }
    out
}
