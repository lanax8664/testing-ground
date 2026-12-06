//! Which models carry the triangles of a block: per model, instances × triangles, top 20.
//! Usage: heavy_models <Data dir> <nif schema dir> <radius> <plugin>...

use std::collections::HashMap;

const WASTELAND_NV: u32 = 0x000D_A726;
const CENTRE: (i32, i32) = (-18, 0);

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let data = std::path::PathBuf::from(&args[1]);
    let schema = fnv_nif::schema::Schema::load_dir(std::path::Path::new(&args[2])).unwrap();
    let radius: i32 = args[3].parse().unwrap();
    let plugins: Vec<&str> = args[4..].iter().map(|s| s.as_str()).collect();
    let store = nvv_esm::Store::open(&data, &plugins, 16 << 20).unwrap();
    let mut vfs = nvv_cook::Vfs::open(&data, &plugins);

    let mut per_model: HashMap<String, (usize, usize, f32)> = HashMap::new(); // instances, tris, radius
    let mut tri_cache: HashMap<String, (usize, f32)> = HashMap::new();
    let mut total = 0usize;
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let Some(cell) = store.exterior_cell(WASTELAND_NV, CENTRE.0 + dx, CENTRE.1 + dy) else { continue };
            let sc = store.load_scene_cell(cell).unwrap();
            for p in &sc.placements {
                let Some(path) = store.model_of(p.base).ok().flatten() else { continue };
                if path.ends_with(".spt") {
                    continue;
                }
                let (tris, r) = *tri_cache.entry(path.clone()).or_insert_with(|| {
                    let m = vfs.read(&path).and_then(|b| nvv_mesh::extract(&b, &schema).ok());
                    m.map_or((0, 0.0), |m| {
                        let d = [m.max[0] - m.min[0], m.max[1] - m.min[1], m.max[2] - m.min[2]];
                        (m.triangle_count(), (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() * 0.5)
                    })
                });
                let e = per_model.entry(path).or_insert((0, tris, r * p.scale));
                e.0 += 1;
                total += tris;
            }
        }
    }
    let mut rows: Vec<_> = per_model.into_iter().collect();
    rows.sort_by_key(|(_, (n, t, _))| std::cmp::Reverse(n * t));
    println!("total placed triangles in the block: {total}");
    let mut acc = 0;
    for (path, (n, t, r)) in rows.iter().take(20) {
        acc += n * t;
        println!("{:>7} tris = {n:>4} x {t:>6}  radius {r:>6.0}  {:>5.1}% (cum {:>5.1}%)  {path}", n * t, 100.0 * (n * t) as f32 / total as f32, 100.0 * acc as f32 / total as f32);
    }
}
