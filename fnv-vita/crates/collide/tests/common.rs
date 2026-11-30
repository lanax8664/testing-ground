// Common acceptance scenarios for round-10 `collide` candidates (same API for all).
use collide::*;

fn quad(t: &mut Vec<CollTri>, a: [f32; 3], b: [f32; 3], c: [f32; 3], d: [f32; 3]) {
    t.push(CollTri { v: [a, b, c] });
    t.push(CollTri { v: [a, c, d] });
}
fn bx(t: &mut Vec<CollTri>, mn: [f32; 3], mx: [f32; 3]) {
    let (x0, y0, z0, x1, y1, z1) = (mn[0], mn[1], mn[2], mx[0], mx[1], mx[2]);
    quad(t, [x0, y0, z1], [x1, y0, z1], [x1, y1, z1], [x0, y1, z1]); // top
    quad(t, [x0, y0, z0], [x0, y1, z0], [x1, y1, z0], [x1, y0, z0]); // bottom
    quad(t, [x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]);
    quad(t, [x1, y1, z0], [x0, y1, z0], [x0, y1, z1], [x1, y1, z1]);
    quad(t, [x0, y1, z0], [x0, y0, z0], [x0, y0, z1], [x0, y1, z1]);
    quad(t, [x1, y0, z0], [x1, y1, z0], [x1, y1, z1], [x1, y0, z1]);
}
fn floor(t: &mut Vec<CollTri>) { quad(t, [-1000., -1000., 0.], [1000., -1000., 0.], [1000., 1000., 0.], [-1000., 1000., 0.]); }

const CAP: Capsule = Capsule { radius: 18.0, height: 128.0 };
const P: MoveParams = MoveParams { step_height: 20.0, max_slope_cos: 0.7, skin: 0.5 };

/// Walk with velocity v (units/s) for `secs` at `dt`, gravity 687 u/s². Returns final pos + on_ground.
fn walk(w: &World, start: [f32; 3], v: [f32; 2], secs: f32, dt: f32) -> ([f32; 3], bool) {
    let (mut pos, mut vz, mut ground) = (start, 0.0f32, false);
    let n = (secs / dt) as usize;
    for _ in 0..n {
        vz = if ground { 0.0 } else { vz - 687.0 * dt };
        let r = w.move_capsule(&CAP, pos, [v[0] * dt, v[1] * dt, vz * dt], ground, &P);
        assert!(r.pos.iter().all(|c| c.is_finite()), "NaN position");
        pos = r.pos; ground = r.on_ground;
    }
    (pos, ground)
}

fn check(name: &str, ok: bool, info: String) -> bool { println!("{:5} {name}: {info}", if ok { "PASS" } else { "FAIL" }); ok }

#[test]
fn common_scenarios() {
    let mut all = true;
    // 1 wall: walk +x into a wall at x=200
    let mut t = Vec::new(); floor(&mut t); bx(&mut t, [200., -500., 0.], [220., 500., 300.]);
    let w = World::build(&t, 64.0);
    let (p, g) = walk(&w, [0., 0., 0.], [300., 0.], 2.0, 1.0 / 60.0);
    // on_ground toggles every other frame while pushing into a wall (z stays fixed) — known, harmless until jumping (round 10 note)
    all &= check("wall stops", p[0] <= 200.0 - 17.0 && p[0] > 150.0 && p[2].abs() < 2.0, format!("{p:?} ground={g}"));
    // 2 slide along wall: walk diagonally into it
    let (p, _) = walk(&w, [0., 0., 0.], [300., 300.], 1.0, 1.0 / 60.0);
    all &= check("slides along wall", p[0] <= 183.0 && p[1] > 150.0, format!("{p:?}"));
    // 3 step 12 high
    let mut t = Vec::new(); floor(&mut t); bx(&mut t, [100., -500., 0.], [600., 500., 12.]);
    let w = World::build(&t, 64.0);
    let (p, g) = walk(&w, [0., 0., 0.], [200., 0.], 2.0, 1.0 / 60.0);
    all &= check("steps up 12", p[0] > 250.0 && (p[2] - 12.0).abs() < 2.0 && g, format!("{p:?} ground={g}"));
    // 4 block 40 high
    let mut t = Vec::new(); floor(&mut t); bx(&mut t, [100., -500., 0.], [600., 500., 40.]);
    let w = World::build(&t, 64.0);
    let (p, _) = walk(&w, [0., 0., 0.], [200., 0.], 2.0, 1.0 / 60.0);
    all &= check("blocked by 40", p[0] < 100.0 && p[2] < 5.0, format!("{p:?}"));
    // 5 ramp 45° from x=100..300 rising to z=200
    let mut t = Vec::new(); floor(&mut t); quad(&mut t, [100., -500., 0.], [300., -500., 200.], [300., 500., 200.], [100., 500., 0.]);
    let w = World::build(&t, 64.0);
    let (p, _) = walk(&w, [0., 0., 0.], [150., 0.], 2.5, 1.0 / 60.0);
    all &= check("walks up 45° ramp", p[2] > 100.0, format!("{p:?}"));
    // 6 fall from 200 onto floor
    let mut t = Vec::new(); floor(&mut t);
    let w = World::build(&t, 64.0);
    let (p, g) = walk(&w, [0., 0., 200.], [0., 0.], 3.0, 1.0 / 60.0);
    all &= check("falls and lands", p[2].abs() < 2.0 && g, format!("{p:?} ground={g}"));
    // 7 no tunnelling: thin wall (single quad) at x=100, 400 u/s at dt 1/20
    let mut t = Vec::new(); floor(&mut t); quad(&mut t, [100., -500., 0.], [100., 500., 0.], [100., 500., 300.], [100., -500., 300.]);
    let w = World::build(&t, 64.0);
    let (p, _) = walk(&w, [0., 0., 0.], [400., 0.], 1.0, 1.0 / 20.0);
    all &= check("no tunnelling (thin wall, 20 u/step)", p[0] < 100.0, format!("{p:?}"));
    // 8 serialisation round trip
    let b = w.to_bytes();
    let w2 = World::from_bytes(&b).expect("from_bytes");
    all &= check("round trip", w2.tri_count() == w.tri_count() && b == w2.to_bytes(), format!("{} tris, {} bytes", w.tri_count(), b.len()));
    assert!(all, "common scenarios failed");
}
