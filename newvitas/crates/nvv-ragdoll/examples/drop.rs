//! Drops a cooked skeleton's ragdoll from its bind pose onto flat ground and reports the
//! step times, the joints' stretch and where the bodies came to rest.
//! Usage: drop <cooked dir> <skeleton file (.nvb)> [copies] [scale]
use glam::{Mat4, Quat, Vec3};
use nvv_ragdoll::{RagdollDef, RagdollWorld};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::PathBuf::from(&a[1]);
    let skel = &a[2];
    let copies: u32 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(1);
    let scale: f32 = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(1.0);
    assert!(scale.is_finite() && scale > 0.0);
    let sk = nvv_cooked::actors::SkeletonFile::from_bytes(&std::fs::read(dir.join("actors/skeletons").join(skel)).expect("skeleton")).expect("nvb");
    let text = std::fs::read_to_string(dir.join("actors/ragdolls").join(skel.replace(".nvb", ".txt"))).expect("ragdoll");
    let def = RagdollDef::parse(&text);
    println!("{} bones, ragdoll {} bodies, {} joints", sk.bones.len(), def.bodies.len(), def.joints.len());
    let mut world: Vec<Mat4> = Vec::new();
    for b in &sk.bones {
        let q = b.bind.q;
        let l = Mat4::from_scale_rotation_translation(Vec3::splat(b.bind.s), Quat::from_xyzw(q[1], q[2], q[3], q[0]), Vec3::from(b.bind.t));
        let w = match b.parent {
            Some(p) if (p as usize) < world.len() => world[p as usize] * l,
            _ => l,
        };
        world.push(w);
    }
    if std::env::var("NVV_BONES").is_ok() {
        let with: Vec<usize> = def.bodies.iter().map(|b| b.bone).collect();
        for (k, b) in sk.bones.iter().enumerate() {
            let parent = b.parent.map_or("-".to_string(), |p| sk.bones[p as usize].name.clone());
            println!("{} {k} {} <- {parent}", if with.contains(&k) { "BODY" } else { "    " }, b.name);
        }
    }
    let g = 3000.0;
    let ground = [[Vec3::new(-g, -g, 0.0), Vec3::new(g, -g, 0.0), Vec3::new(g, g, 0.0)], [Vec3::new(-g, -g, 0.0), Vec3::new(g, g, 0.0), Vec3::new(-g, g, 0.0)]];
    let mut w = RagdollWorld::new();
    for c in 0..copies {
        let at = Mat4::from_scale_rotation_translation(Vec3::splat(scale), Quat::IDENTITY, Vec3::new(c as f32 * 200.0, 0.0, 20.0));
        let bones: Vec<Mat4> = world.iter().map(|m| at * *m).collect();
        let n = w.spawn(c, &def, &bones, Vec3::new(150.0, 0.0, 0.0), &ground);
        println!("copy {c}: {n} bodies");
    }
    let (mut worst, mut total, mut frames) = (0f32, 0f32, 0);
    let t0 = std::time::Instant::now();
    while w.moving() > 0 && frames < 400 {
        let t = std::time::Instant::now();
        w.update(1.0 / 30.0);
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        worst = worst.max(ms);
        total += ms;
        frames += 1;
    }
    println!("{frames} frames of 1/30 s until all frozen ({:.1} s), frame avg {:.2} ms max {:.2} ms (PC)", frames as f32 / 30.0, total / frames.max(1) as f32, worst);
    let _ = t0;
    let p = w.poses(0).expect("poses");
    for (bone, pose) in &p {
        let want = world[*bone].x_axis.truncate().length() * scale;
        assert!((pose.x_axis.truncate().length() - want).abs() < 0.001, "bone {bone} changed scale");
    }
    let zs: Vec<f32> = p.iter().map(|(_, m)| m.w_axis.z).collect();
    println!("rest heights of the bone origins: min {:.1} max {:.1}", zs.iter().cloned().fold(f32::MAX, f32::min), zs.iter().cloned().fold(f32::MIN, f32::max));
    // How far each joint's two bones drifted apart compared with the bind pose.
    let mut stretch = 0f32;
    for j in &def.joints {
        let (ba, bb) = (def.bodies[j.a].bone, def.bodies[j.b].bone);
        let bind = (world[ba].w_axis - world[bb].w_axis).truncate().length() * scale;
        let pa = p.iter().find(|x| x.0 == ba).map(|x| x.1.w_axis.truncate());
        let pb = p.iter().find(|x| x.0 == bb).map(|x| x.1.w_axis.truncate());
        if let (Some(a), Some(b)) = (pa, pb) {
            stretch = stretch.max(((a - b).length() - bind).abs());
        }
    }
    println!("largest change of a joined pair's distance: {stretch:.2} units");
}
