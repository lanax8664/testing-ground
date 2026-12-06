//! Doors with teleports (XTEL) around a cell, and where the world's persistent references are.
//! Usage: doors <Data dir> <world FormID hex> <x> <y> <radius> <plugin>...

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let world = u32::from_str_radix(args[2].trim_start_matches("0x"), 16).unwrap();
    let (cx, cy, radius): (i32, i32, i32) = (args[3].parse().unwrap(), args[4].parse().unwrap(), args[5].parse().unwrap());
    let plugins: Vec<&str> = args[6..].iter().map(|s| s.as_str()).collect();
    let store = nvv_esm::Store::open(&args[1], &plugins, 16 << 20).unwrap();

    // Grid cells: doors among their references.
    let mut grid_doors = 0;
    for y in cy - radius..=cy + radius {
        for x in cx - radius..=cx + radius {
            let Some(cell) = store.exterior_cell(world, x, y) else { continue };
            let contents = store.load_cell(cell).unwrap();
            for r in &contents.records {
                if r.find(b"XTEL").is_some() {
                    grid_doors += 1;
                }
            }
        }
    }
    println!("grid cells {}x{} around ({cx},{cy}): {grid_doors} references with XTEL", 2 * radius + 1, 2 * radius + 1);

    // The world's cells without a grid: persistent cell(s).
    let lo = [(cx - radius) as f32 * 4096.0, (cy - radius) as f32 * 4096.0];
    let hi = [(cx + radius + 1) as f32 * 4096.0, (cy + radius + 1) as f32 * 4096.0];
    for c in store.cells.iter().filter(|c| c.world == world && c.grid.is_none()) {
        let sc = store.load_scene_cell(c).unwrap();
        let inside: Vec<_> = sc.placements.iter().filter(|p| p.pos[0] >= lo[0] && p.pos[0] < hi[0] && p.pos[1] >= lo[1] && p.pos[1] < hi[1]).collect();
        let contents = store.load_cell(c).unwrap();
        let mut doors = Vec::new();
        for r in &contents.records {
            if let Some(t) = r.find(b"XTEL") {
                let p = nvv_esm::typed::placement(r, &store.remapper(r.plugin));
                if let Some(p) = p.filter(|p| p.pos[0] >= lo[0] && p.pos[0] < hi[0] && p.pos[1] >= lo[1] && p.pos[1] < hi[1]) {
                    let dest = store.remapper(r.plugin)(u32::from_le_bytes(t[..4].try_into().unwrap()));
                    let f = |o: usize| f32::from_le_bytes(t[o..o + 4].try_into().unwrap());
                    let base_ed = store.get(p.base).ok().flatten().and_then(|b| b.edid());
                    doors.push((p.form_id, base_ed, p.pos, dest, [f(4), f(8), f(12)], t.len()));
                }
            }
        }
        let mut kinds: std::collections::BTreeMap<String, usize> = Default::default();
        for p in &inside {
            let s = store.get(p.base).ok().flatten().map(|b| String::from_utf8_lossy(&b.header.sig).to_string()).unwrap_or_default();
            *kinds.entry(s).or_default() += 1;
        }
        println!(
            "persistent cell {:08X}: {} references, {} inside the area: {:?}; {} doors with XTEL there",
            c.form_id,
            sc.placements.len(),
            inside.len(),
            kinds,
            doors.len()
        );
        for d in doors.iter().take(12) {
            println!("  door {:08X} {:?} at ({:.0},{:.0},{:.0}) -> ref {:08X} at ({:.0},{:.0},{:.0}) XTEL {} bytes", d.0, d.1, d.2[0], d.2[1], d.2[2], d.3, d.4[0], d.4[1], d.4[2], d.5);
        }
    }
    let interiors = store.cells.iter().filter(|c| c.world == 0).count();
    println!("interior cells: {interiors}");
}
