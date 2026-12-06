//! Exterior cells of a worldspace with a water surface above some of their land: CELL DATA
//! bit 1 ("has water"), XCLW (or WRLD DNAM's default water height), XCWT (or WRLD NAM2).
//! Usage: water_cells <Data dir> <world FormID hex> <plugin>...

use std::collections::BTreeMap;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let world = u32::from_str_radix(args[2].trim_start_matches("0x"), 16).unwrap();
    let plugins: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();
    let store = nvv_esm::Store::open(&args[1], &plugins, 16 << 20).unwrap();
    let w = store.get(world).unwrap().expect("world");
    let remap = store.remapper(w.plugin);
    let dnam = w.find(b"DNAM").unwrap_or_default();
    let default_water = if dnam.len() >= 8 { f32::from_le_bytes(dnam[4..8].try_into().unwrap()) } else { f32::NAN };
    let nam2 = w.find(b"NAM2").map(|d| remap(u32::from_le_bytes(d[..4].try_into().unwrap())));
    println!("world DNAM {:?} default water {default_water} NAM2 {:08X?}", dnam, nam2);
    let (mut has_water, mut real, mut visible) = (0, 0, 0);
    let mut by_height: BTreeMap<(i64, u32), Vec<(i32, i32)>> = BTreeMap::new();
    for y in -64..64 {
        for x in -64..64 {
            let Some(cell) = store.exterior_cell(world, x, y) else { continue };
            let rec = store.read(&cell.record).unwrap();
            let info = nvv_esm::typed::cell_info(&rec);
            if info.flags & 2 == 0 {
                continue;
            }
            has_water += 1;
            let h = info.water_height.filter(|h| *h < 1e30).unwrap_or(default_water);
            if info.water_height.is_some_and(|h| h < 1e30) {
                real += 1;
            }
            let xcwt = rec.find(b"XCWT").map(|d| store.remapper(rec.plugin)(u32::from_le_bytes(d[..4].try_into().unwrap())));
            let ty = xcwt.or(nam2).unwrap_or(0);
            let sc = store.load_scene_cell(cell).unwrap();
            let min = sc.land.as_ref().and_then(|l| l.heights.as_ref()).map(|hs| hs.iter().copied().fold(f32::MAX, f32::min));
            if min.is_none_or(|m| m < h) {
                visible += 1;
                by_height.entry((h as i64, ty)).or_default().push((x, y));
            }
        }
    }
    println!("{has_water} cells with water, {real} with their own height, {visible} with water above some land");
    for ((h, ty), cells) in &by_height {
        let ed = store.get(*ty).ok().flatten().and_then(|r| r.edid());
        let xs: Vec<i32> = cells.iter().map(|c| c.0).collect();
        let ys: Vec<i32> = cells.iter().map(|c| c.1).collect();
        println!(
            "height {h:>6} type {ty:08X} {:<22} {:>4} cells, x {}..{}, y {}..{}",
            ed.unwrap_or_default(),
            cells.len(),
            xs.iter().min().unwrap(),
            xs.iter().max().unwrap(),
            ys.iter().min().unwrap(),
            ys.iter().max().unwrap()
        );
    }
}
