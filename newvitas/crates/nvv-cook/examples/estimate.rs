//! Estimates cooking the whole worldspace: cooks every `step`-th cell in x and y into `out`
//! and scales the totals. Usage: estimate <Data dir> <schema dir> <out> <step> <plugin>...
use nvv_cook::{Cooker, Vfs};
use std::time::Instant;

const WORLD: u32 = 0x000D_A726;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (data, schema_dir, out) = (std::path::PathBuf::from(&a[1]), std::path::PathBuf::from(&a[2]), std::path::PathBuf::from(&a[3]));
    let step: i32 = a[4].parse().unwrap();
    let plugins: Vec<&str> = a[5..].iter().map(|s| s.as_str()).collect();
    let store = nvv_esm::Store::open(&data, &plugins, 16 << 20).unwrap();
    let schema = fnv_nif::schema::Schema::load_dir(&schema_dir).unwrap();
    let mut cooker = Cooker::new(&store, Vfs::open(&data, &plugins), schema, out, 2);
    cooker.prepare_dirs().unwrap();
    let (mut total, mut with_refs, mut sampled) = (0, 0, 0);
    let t = Instant::now();
    let mut sizes = Vec::new();
    for y in -64..64 {
        for x in -64..64 {
            let Some(cell) = store.exterior_cell(WORLD, x, y) else { continue };
            total += 1;
            if !cell.children.is_empty() {
                with_refs += 1;
            }
            if x.rem_euclid(step) != 0 || y.rem_euclid(step) != 0 {
                continue;
            }
            let before = cooker.stats.cell_bytes;
            let scene = store.load_scene_cell(cell).unwrap();
            let refs = scene.placements.len();
            cooker.cook_cell(WORLD, &scene).unwrap();
            sampled += 1;
            sizes.push((cooker.stats.cell_bytes - before, refs, (x, y)));
        }
    }
    let k = (step * step) as f64;
    let s = &cooker.stats;
    sizes.sort();
    let pct = |p: f64| sizes[((sizes.len() - 1) as f64 * p) as usize].0 as f64 / 1048576.0;
    println!("{total} cells in the grid, {with_refs} with children; sampled {sampled} (1/{k}) in {:.1} s", t.elapsed().as_secs_f32());
    println!(
        "estimate for all: cells {:.0} MiB, textures out {:.0} MiB (unique textures grow slower than this), cook time {:.0} s",
        s.cell_bytes as f64 * k / 1048576.0,
        s.texture_bytes_out as f64 / 1048576.0,
        t.elapsed().as_secs_f64() * k
    );
    println!("cell size MiB: median {:.2}, p90 {:.2}, p99 {:.2}, max {:.2} at {:?}", pct(0.5), pct(0.9), pct(0.99), pct(1.0), sizes.last().map(|v| v.2));
    let empty = sizes.iter().filter(|v| v.1 == 0).count();
    println!("sampled cells without references: {empty}; their mean size {:.2} MiB", sizes.iter().filter(|v| v.1 == 0).map(|v| v.0 as f64).sum::<f64>() / empty.max(1) as f64 / 1048576.0);
}
