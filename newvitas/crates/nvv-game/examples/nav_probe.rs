//! Loads the cooked navmesh around a point and finds paths from it to points around, timing
//! them. Usage: nav_probe <cooked dir> [x,y,z] [interior cell hex]
use glam::Vec3;
use nvv_cooked::interiors::Place;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let dir = std::path::Path::new(&a[1]);
    let at: Vec<f32> = a.get(2).map_or(vec![-71680.0, 300.0, 8400.0], |s| s.split(',').filter_map(|v| v.parse().ok()).collect());
    let place = a.get(3).and_then(|c| u32::from_str_radix(c, 16).ok()).map_or(Place::Exterior(0x000D_A726), Place::Interior);
    let mut nav = nvv_game::nav::NavWorld::new(dir);
    nav.sync = true;
    let t = std::time::Instant::now();
    let mut start = Vec3::new(at[0], at[1], at[2]);
    nav.update(place, start, &|_| {});
    println!("{} cells, {} triangles loaded in {:.1} ms", nav.cell_count(), nav.triangle_count(), t.elapsed().as_secs_f32() * 1000.0);
    // Put the start on the mesh (the given height may be a guess).
    for dz in [0.0, 100.0, 200.0, 400.0, -100.0, -200.0, 800.0, 1600.0] {
        if let Some(h) = nav.height_at(start + Vec3::Z * dz) {
            start.z = h;
            break;
        }
    }
    println!("start on the mesh: {start} (triangle {:?})", nav.tri_at(start));
    let mut worst = 0f32;
    for k in 0..12 {
        let ang = k as f32 * std::f32::consts::TAU / 12.0;
        let mut goal = start + Vec3::new(ang.cos(), ang.sin(), 0.0) * 2500.0;
        let Some(h) = [0.0, 200.0, -200.0, 500.0, -500.0, 1000.0].iter().find_map(|dz| nav.height_at(goal + Vec3::Z * *dz)) else {
            println!("{:>3}°: goal off the mesh", k * 30);
            continue;
        };
        goal.z = h;
        let t = std::time::Instant::now();
        let p = nav.path(start, goal);
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        worst = worst.max(ms);
        match p {
            Some(w) => {
                let len: f32 = std::iter::once(start).chain(w.iter().copied()).collect::<Vec<_>>().windows(2).map(|s| s[0].distance(s[1])).sum();
                println!("{:>3}°: {} waypoints, {len:.0} units (straight {:.0}), {ms:.2} ms", k * 30, w.len(), start.distance(goal));
            }
            None => println!("{:>3}°: no path ({ms:.2} ms)", k * 30),
        }
    }
    println!("slowest path: {worst:.2} ms (PC)");
}
