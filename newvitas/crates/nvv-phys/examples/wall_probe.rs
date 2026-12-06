//! Horizontal rays against an interior's cooked collision: where a wall stops them.
//! Usage: wall_probe <cooked dir> <interior cell, hex> <x> <y0> <y1> <x step count> <z>...
use glam::Vec3;
use nvv_phys::{CollisionWorld, Space};
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let n = |i: usize| a[i].parse::<f32>().expect("number");
    let cell = u32::from_str_radix(&a[1], 16).expect("cell");
    let (x, y0, y1, count) = (n(2), n(3), n(4), n(5) as i32);
    let mut w = CollisionWorld::new(std::path::Path::new(&a[0]), Space::Interior(cell));
    let spawn = |job: Box<dyn FnOnce() + Send>| job();
    w.update(Vec3::new(x, y0, 7400.0), &spawn);
    w.update(Vec3::new(x, y0, 7400.0), &spawn);
    for z in a[6..].iter().map(|s| s.parse::<f32>().unwrap()) {
        let mut row = format!("z {z:5.0}:");
        for k in 0..count {
            let xx = x + k as f32 * 16.0;
            let hit = w.segment_first(Vec3::new(xx, y0, z), Vec3::new(xx, y1, z));
            row += &match hit { Some((t, _)) => format!(" {:.0}", y0 + (y1 - y0) * t), None => " -".into() };
        }
        println!("{row}");
    }
}
