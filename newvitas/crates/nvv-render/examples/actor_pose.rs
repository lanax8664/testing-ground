//! Where a cooked actor's vertices land: bounds in the bind pose and posed by frame 0 of its
//! idle clip (the runtime's pose rule, skinned on the CPU), and the clip's root bones.
//! Usage: actor_pose <cooked dir> <actor name in actors.txt>
use glam::{Affine3A, Quat, Vec3};
use nvv_cooked::actors::{self as fmt, AnimFile, ModelFile, Pose, SkeletonFile};

fn affine(p: &Pose) -> Affine3A {
    Affine3A::from_scale_rotation_translation(Vec3::splat(p.s), Quat::from_xyzw(p.q[1], p.q[2], p.q[3], p.q[0]).normalize(), Vec3::from(p.t))
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::Path::new(&a[1]).join(fmt::ACTOR_DIR);
    let placed = fmt::read_placed(&std::fs::read_to_string(dir.join("actors.txt")).unwrap());
    let p = placed.iter().find(|p| p.name == a[2] || p.name.starts_with(&a[2])).expect("actor");
    println!("{} at {:?} rot {:?} scale {}", p.name, p.pos, p.rot, p.scale);
    let sk = SkeletonFile::from_bytes(&std::fs::read(dir.join("skeletons").join(&p.skeleton)).unwrap()).unwrap();
    let m = ModelFile::from_bytes(&std::fs::read(dir.join("models").join(&p.model)).unwrap()).unwrap();
    let anim = p.anim.as_ref().map(|n| AnimFile::from_bytes(&std::fs::read(dir.join("anims").join(n)).unwrap()).unwrap());
    let compose = |local: &[Affine3A]| {
        let mut w: Vec<Affine3A> = Vec::new();
        for (i, l) in local.iter().enumerate() {
            let x = match sk.bones[i].parent {
                Some(par) if (par as usize) < i => w[par as usize] * *l,
                _ => *l,
            };
            w.push(x);
        }
        w
    };
    let bind_local: Vec<Affine3A> = sk.bones.iter().map(|b| affine(&b.bind)).collect();
    let bind = compose(&bind_local);
    for (i, b) in sk.bones.iter().enumerate().take(6) {
        println!("bone {i} {:24} parent {:?} bind world t {:?}", b.name, b.parent, bind[i].translation);
    }
    let mut local = bind_local.clone();
    if let Some(an) = &anim {
        println!("clip: {} frames at {} fps, {} bones", an.frames.len(), an.fps, an.bones.len());
        for (k, &b) in an.bones.iter().enumerate() {
            local[b as usize] = affine(&an.frames[0][k]);
            if k < 4 || b < 3 {
                println!("  track {} {:?} frame0 t {:?} (bind local t {:?})", b, sk.bones[b as usize].name, an.frames[0][k].t, sk.bones[b as usize].bind.t);
            }
        }
    }
    let posed = compose(&local);
    let pal: Vec<Affine3A> = m.palette.iter().map(|&b| posed[b as usize] * bind[b as usize].inverse()).collect();
    let (mut bz, mut pz) = ([f32::MAX, f32::MIN], [f32::MAX, f32::MIN]);
    for b in &m.batches {
        for v in b.vertices.chunks(fmt::VERTEX_BYTES) {
            let f = |o: usize| f32::from_le_bytes([v[o], v[o + 1], v[o + 2], v[o + 3]]);
            let pos = Vec3::new(f(0), f(4), f(8));
            let mut q = Vec3::ZERO;
            for k in 0..4 {
                let w = v[32 + k] as f32 / 255.0;
                q += w * pal[v[28 + k] as usize].transform_point3(pos);
            }
            bz = [bz[0].min(pos.z), bz[1].max(pos.z)];
            pz = [pz[0].min(q.z), pz[1].max(q.z)];
        }
    }
    println!("bind pose z {:.1}..{:.1}; posed z {:.1}..{:.1}", bz[0], bz[1], pz[0], pz[1]);
    for (i, b) in sk.bones.iter().enumerate() {
        let n = b.name.to_lowercase();
        if n.ends_with("head") || n.ends_with("tail") || n.contains("tail1") || n == "bip01 pelvis" {
            println!("  posed {:20} at {:?}", b.name, posed[i].translation);
        }
    }
}
