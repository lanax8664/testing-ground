//! Lists an interior's cooked collision triangles in a box, with their unit normals.
//! Usage: tri_dump <cooked dir> <interior cell, hex> <x0> <y0> <z0> <x1> <y1> <z1>

use glam::Vec3;
use nvv_phys::{CollisionWorld, Space};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let n = |i: usize| a[i].parse::<f32>().expect("number");
    let cell = u32::from_str_radix(&a[1], 16).expect("cell");
    let (lo, hi) = (Vec3::new(n(2), n(3), n(4)), Vec3::new(n(5), n(6), n(7)));
    let mut w = CollisionWorld::new(std::path::Path::new(&a[0]), Space::Interior(cell));
    let spawn = |job: Box<dyn FnOnce() + Send>| job();
    w.update(lo, &spawn);
    w.update(lo, &spawn);
    let tris = w.triangles_in(lo, hi);
    println!("{} triangles", tris.len());
    for t in tris {
        let nrm = (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero();
        let f = |p: Vec3| format!("({:.1}, {:.1}, {:.1})", p.x, p.y, p.z);
        println!("{} {} {}  n ({:.2}, {:.2}, {:.2})", f(t[0]), f(t[1]), f(t[2]), nrm.x, nrm.y, nrm.z);
    }
}
