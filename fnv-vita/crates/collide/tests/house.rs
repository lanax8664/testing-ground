// Walk the player around the real baked house (needs logs/bake/GSDocMitchellHouse.vcol + .spawn; skipped if absent).
use collide::*;
#[test]
fn house_walk() {
    let base = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../logs/bake/GSDocMitchellHouse");
    let (Ok(b), Ok(s)) = (std::fs::read(format!("{base}.vcol")), std::fs::read_to_string(format!("{base}.spawn"))) else { println!("SKIP: no baked house"); return; };
    let w = World::from_bytes(&b).expect("vcol");
    let sp: Vec<f32> = s.split_whitespace().map(|x| x.parse().unwrap()).collect();
    let cap = Capsule { radius: 18.0, height: 128.0 }; let p = MoveParams { step_height: 20.0, max_slope_cos: 0.7, skin: 0.5 };
    let (mut pos, mut vz, mut g) = ([sp[0], sp[1], sp[2]], 0.0f32, false);
    let t0 = std::time::Instant::now(); let mut calls = 0u32; let mut ground = 0u32;
    // settle, then walk 8 directions x 3 s each at run speed 308 u/s
    for dir in 0..9 { let a = dir as f32 * std::f32::consts::FRAC_PI_4; let v = if dir == 0 { [0.0, 0.0] } else { [308.0 * a.cos(), 308.0 * a.sin()] };
        for _ in 0..180 { let dt = 1.0 / 60.0; vz = if g { 0.0 } else { vz - 687.0 * dt };
            let r = w.move_capsule(&cap, pos, [v[0] * dt, v[1] * dt, vz * dt], g, &p); pos = r.pos; g = r.on_ground; calls += 1; if g { ground += 1; } } }
    let us = t0.elapsed().as_micros() as f64 / calls as f64;
    println!("house: tris={} spawn={sp:?} end={pos:?} on_ground {ground}/{calls} avg {us:.1} us/move (PC)", w.tri_count());
    assert!(pos.iter().all(|c| c.is_finite()));
    assert!(pos[2] > sp[2] - 50.0, "fell through the floor");
}

// c-036: the same walk through one long-lived Scratch: identical end state, and the buffers stop growing after warm-up.
#[test]
fn house_walk_scratch_no_growth() {
    let base = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../logs/bake/GSDocMitchellHouse");
    let (Ok(b), Ok(s)) = (std::fs::read(format!("{base}.vcol")), std::fs::read_to_string(format!("{base}.spawn"))) else { println!("SKIP: no baked house"); return; };
    let w = World::from_bytes(&b).expect("vcol");
    let sp: Vec<f32> = s.split_whitespace().map(|x| x.parse().unwrap()).collect();
    let cap = Capsule { radius: 18.0, height: 128.0 }; let p = MoveParams { step_height: 20.0, max_slope_cos: 0.7, skin: 0.5 };
    let mut scratch = Scratch::new();
    let (mut a, mut b2, mut ga, mut gb, mut vz) = ([sp[0], sp[1], sp[2]], [sp[0], sp[1], sp[2]], false, false, 0.0f32);
    let mut caps = (0, 0); let mut n = 0u32;
    for dir in 0..9 { let ang = dir as f32 * std::f32::consts::FRAC_PI_4; let v = if dir == 0 { [0.0, 0.0] } else { [308.0 * ang.cos(), 308.0 * ang.sin()] };
        for _ in 0..180 { let dt = 1.0 / 60.0; vz = if ga { 0.0 } else { vz - 687.0 * dt }; let d = [v[0] * dt, v[1] * dt, vz * dt];
            let ra = w.move_capsule(&cap, a, d, ga, &p); let rb = w.move_capsule_scratch(&cap, b2, d, gb, &p, &mut scratch);
            assert_eq!(ra.pos, rb.pos); assert_eq!(ra.on_ground, rb.on_ground);
            a = ra.pos; ga = ra.on_ground; b2 = rb.pos; gb = rb.on_ground; n += 1;
            if n == 200 { caps = (scratch.cand.capacity(), scratch.contacts.capacity()); }
            if n > 200 { assert!(scratch.cand.capacity() <= caps.0.max(1) * 2 && scratch.contacts.capacity() <= caps.1.max(1) * 2, "scratch keeps growing"); } } }
    println!("scratch: caps after 200 moves {caps:?}, at end ({}, {}); end={a:?}", scratch.cand.capacity(), scratch.contacts.capacity());
}
