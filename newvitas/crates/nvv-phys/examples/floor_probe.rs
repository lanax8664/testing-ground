//! Holes in an interior's floor: vertical rays over a rectangle against its cooked collision.
//! Usage: floor_probe <cooked dir> <interior cell, hex> <x0> <y0> <x1> <y1> <z top> <z bottom> [step]
//! Prints the height found under each point ('.' a floor near the expected one, '#' none).

use glam::Vec3;
use nvv_phys::{CollisionWorld, Space};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let n = |i: usize| a[i].parse::<f32>().expect("number");
    let cell = u32::from_str_radix(&a[1], 16).expect("cell");
    let (x0, y0, x1, y1, top, bottom) = (n(2), n(3), n(4), n(5), n(6), n(7));
    let step = a.get(8).map_or(16.0, |s| s.parse().unwrap());
    let mut w = CollisionWorld::new(std::path::Path::new(&a[0]), Space::Interior(cell));
    let spawn = |job: Box<dyn FnOnce() + Send>| job();
    w.update(Vec3::new(x0, y0, top), &spawn);
    w.update(Vec3::new(x0, y0, top), &spawn);
    println!("{} triangles", w.triangle_count());
    let mut holes = 0;
    let mut y = y1;
    while y >= y0 {
        let mut row = String::new();
        let mut x = x0;
        while x <= x1 {
            match w.segment_first(Vec3::new(x, y, top), Vec3::new(x, y, bottom)) {
                Some((_, p)) => row.push(if p.z < top - 40.0 { '.' } else { 'o' }),
                None => {
                    row.push('#');
                    holes += 1;
                }
            }
            x += step;
        }
        println!("{y:6.0} {row}");
        y -= step;
    }
    println!("{holes} holes (x {x0}..{x1} across, y {y1} down to {y0}; 'o' something within 40 of the top)");
}
