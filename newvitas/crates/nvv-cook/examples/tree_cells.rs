//! Cells of a block with the most SpeedTree references, and one tree's position in each.
//! Usage: tree_cells <Data dir> <radius> <plugin>...

const WASTELAND_NV: u32 = 0x000D_A726;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let data = std::path::PathBuf::from(&args[1]);
    let radius: i32 = args[2].parse().unwrap();
    let plugins: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();
    let store = nvv_esm::Store::open(&data, &plugins, 16 << 20).unwrap();
    let mut rows = Vec::new();
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            let (x, y) = (-18 + dx, dy);
            let Some(cell) = store.exterior_cell(WASTELAND_NV, x, y) else { continue };
            let sc = store.load_scene_cell(cell).unwrap();
            let trees: Vec<_> = sc
                .placements
                .iter()
                .filter(|p| store.model_of(p.base).ok().flatten().is_some_and(|m| m.ends_with(".spt")))
                .collect();
            if let Some(first) = trees.first() {
                let model = store.model_of(first.base).ok().flatten().unwrap();
                rows.push((trees.len(), (x, y), first.pos, model));
            }
        }
    }
    rows.sort_by(|a, b| b.0.cmp(&a.0));
    for (n, g, pos, m) in rows.iter().take(6) {
        println!("{n:>4} trees in cell {g:?}, e.g. {m} at ({:.0}, {:.0}, {:.0})", pos[0], pos[1], pos[2]);
    }
}
