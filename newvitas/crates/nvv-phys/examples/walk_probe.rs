//! Walks the player's capsule into everything around a spot of an interior's cooked
//! collision and reports where it ends up below the floor it started on (a fall through).
//! Usage: walk_probe <cooked dir> <interior cell, hex> <x0> <y0> <x1> <y1> <z top> [step]
//! From each start on a grid over the rectangle (standing on the floor found under it), it
//! runs 32 ways for 3 s, walking and jumping, at 30 frames a second.

use glam::{Vec2, Vec3};
use nvv_phys::{Character, CollisionWorld, Space, RUN_SPEED};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let n = |i: usize| a[i].parse::<f32>().expect("number");
    let cell = u32::from_str_radix(&a[1], 16).expect("cell");
    let (x0, y0, x1, y1, top) = (n(2), n(3), n(4), n(5), n(6));
    let step = a.get(7).map_or(32.0, |s| s.parse().unwrap());
    let mut w = CollisionWorld::new(std::path::Path::new(&a[0]), Space::Interior(cell));
    let spawn = |job: Box<dyn FnOnce() + Send>| job();
    w.update(Vec3::new(x0, y0, top), &spawn);
    w.update(Vec3::new(x0, y0, top), &spawn);
    println!("{} triangles", w.triangle_count());
    let none = |_: f32, _: f32| None;
    let (mut runs, mut falls) = (0, 0);
    let mut y = y0;
    while y <= y1 {
        let mut x = x0;
        while x <= x1 {
            let Some((t, _)) = w.segment_first(Vec3::new(x, y, top), Vec3::new(x, y, top - 400.0)) else {
                x += step;
                continue;
            };
            let floor = top - 400.0 * t;
            // Not inside a wall (walls closer than the capsule's radius on both sides).
            let chest = Vec3::new(x, y, floor + 60.0);
            let r = nvv_phys::RADIUS + 1.0;
            let shut = |w: &mut CollisionWorld, d: Vec3| !w.segment_clear(chest, chest + d * r);
            if (shut(&mut w, Vec3::X) && shut(&mut w, -Vec3::X)) || (shut(&mut w, Vec3::Y) && shut(&mut w, -Vec3::Y)) {
                x += step;
                continue;
            }
            for jump in [false, true] {
                for k in 0..32 {
                    let ang = k as f32 * std::f32::consts::TAU / 32.0;
                    let want = Vec2::new(ang.cos(), ang.sin()) * RUN_SPEED;
                    let mut c = Character::new(Vec3::new(x, y, floor + 1.0));
                    // Settle first: a start inside furniture is not a walk.
                    for _ in 0..10 {
                        c.step(&mut w, &none, Vec2::ZERO, false, 1.0 / 30.0);
                    }
                    if !c.on_ground || (c.pos.z - floor).abs() > 40.0 {
                        continue;
                    }
                    let start = c.pos;
                    runs += 1;
                    let mut low = start;
                    let mut trail = Vec::new();
                    for f in 0..90 {
                        let before = c.pos;
                        if let Some((a, b)) = c.step(&mut w, &none, want, jump && f % 20 == 0, 1.0 / 30.0).walled {
                            println!("WALLED from ({:.0}, {:.0}, {:.0}) to ({:.0}, {:.0}, {:.0}), undone", a.x, a.y, a.z, b.x, b.y, b.z);
                        }
                        trail.push((f, before, c.pos));
                        if c.pos.z < low.z {
                            low = c.pos;
                        }
                    }
                    if low.z < floor - 60.0 {
                        falls += 1;
                        println!("FALL from ({:.0}, {:.0}, {:.0}) heading {:.0} deg{}: down to ({:.0}, {:.0}, {:.0})", start.x, start.y, start.z, ang.to_degrees(), if jump { " jumping" } else { "" }, low.x, low.y, low.z);
                        // The frames where it first went below the floor.
                        if let Some(i) = trail.iter().position(|(_, _, p)| p.z < floor - 10.0) {
                            for (f, b, p) in &trail[i.saturating_sub(3)..(i + 2).min(trail.len())] {
                                println!("    frame {f:2}: ({:.1}, {:.1}, {:.1}) -> ({:.1}, {:.1}, {:.1})", b.x, b.y, b.z, p.x, p.y, p.z);
                            }
                        }
                    }
                }
            }
            x += step;
        }
        y += step;
    }
    println!("{runs} runs, {falls} fell through");
}
