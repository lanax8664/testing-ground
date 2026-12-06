//! PC check of the typed decoding on real data: Goodsprings 5x5 decoded for drawing, every
//! model and land texture looked up in the archives, terrain edges compared between
//! neighbours, and the centre cell's references written as JSON for a parity check.
//! Usage: scene <Data dir> <out.json> <plugin>...

use nvv_esm::typed::{self, LAND_SIDE};
use nvv_esm::{SceneCell, Store};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::time::Instant;

const WASTELAND_NV: u32 = 0x000D_A726;
const CENTRE: (i32, i32) = (-18, 0);

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("usage: scene <Data dir> <out.json> <plugin>...");
        std::process::exit(2);
    }
    let data = std::path::Path::new(&args[1]);
    let plugins: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();
    let store = Store::open(data, &plugins, 8 << 20).expect("open store");

    // Decode the 5x5 block.
    let t = Instant::now();
    let mut cells: HashMap<(i32, i32), SceneCell> = HashMap::new();
    for dy in -2..=2 {
        for dx in -2..=2 {
            let (x, y) = (CENTRE.0 + dx, CENTRE.1 + dy);
            if let Some(c) = store.exterior_cell(WASTELAND_NV, x, y) {
                cells.insert((x, y), store.load_scene_cell(c).expect("scene cell"));
            }
        }
    }
    let decode_ms = t.elapsed().as_secs_f64() * 1000.0;
    let placements: usize = cells.values().map(|c| c.placements.len()).sum();
    let heap: usize = cells.values().map(|c| c.heap_bytes()).sum();
    println!(
        "decoded {} cells in {decode_ms:.1} ms: {placements} placements, {} with land | decoded size {:.2} MiB ({} B per placement)",
        cells.len(),
        cells.values().filter(|c| c.land.is_some()).count(),
        heap as f64 / 1048576.0,
        std::mem::size_of::<typed::Placement>()
    );

    // Base objects: types and models.
    let t = Instant::now();
    let mut base_types: BTreeMap<String, usize> = BTreeMap::new();
    let mut models: BTreeSet<String> = BTreeSet::new();
    let mut no_model = 0usize;
    let mut model_cache: HashMap<u32, Option<String>> = HashMap::new();
    for c in cells.values() {
        for p in &c.placements {
            let sig = store.locate(p.base).map_or("????".into(), |l| String::from_utf8_lossy(&l.sig).into_owned());
            *base_types.entry(sig).or_default() += 1;
            let m = model_cache.entry(p.base).or_insert_with(|| store.model_of(p.base).ok().flatten());
            match m {
                Some(path) => {
                    models.insert(path.clone());
                }
                None => no_model += 1,
            }
        }
    }
    println!(
        "bases: {} unique, {} unique models, {no_model} placements without a model, resolved in {:.1} ms | by type {base_types:?}",
        model_cache.len(),
        models.len(),
        t.elapsed().as_secs_f64() * 1000.0
    );

    // Look every model and land texture up in the archives that are present.
    let mut archives: Vec<fnv_bsa::Archive> = std::fs::read_dir(data)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bsa")))
        .filter_map(|p| fnv_bsa::Archive::open(&p).ok())
        .collect();
    let exists = |archives: &mut Vec<fnv_bsa::Archive>, path: &str| archives.iter().any(|a| a.find(path).is_some());
    let missing: Vec<&String> = models.iter().filter(|m| !exists(&mut archives, m)).collect();
    println!("models in archives: {}/{} found; missing: {:?}", models.len() - missing.len(), models.len(), &missing[..missing.len().min(8)]);

    let mut ltex: BTreeSet<u32> = BTreeSet::new();
    for c in cells.values() {
        if let Some(l) = &c.land {
            ltex.extend(l.base.iter().copied().filter(|&t| t != 0));
            ltex.extend(l.layers.iter().map(|l| l.texture));
        }
    }
    let mut tex_found = 0;
    let mut tex_missing = Vec::new();
    for &id in &ltex {
        let Some(rec) = store.get(id).ok().flatten() else { continue };
        let Some(txst) = typed::ltex_texture_set(&rec, &store.remapper(rec.plugin)) else { continue };
        let Some(set) = store.get(txst).ok().flatten() else { continue };
        if let Some(path) = typed::texture_set_diffuse(&set) {
            if exists(&mut archives, &path) {
                tex_found += 1;
            } else {
                tex_missing.push(path);
            }
        }
    }
    println!("land textures: {} LTEX, {tex_found} diffuse textures found, missing {:?}", ltex.len(), tex_missing);

    // Terrain: shared edges between neighbours must be identical (spec-notes/world.md §3).
    let (mut same, mut pairs) = (0, 0);
    for (&(x, y), c) in &cells {
        let Some(h) = c.land.as_ref().and_then(|l| l.heights.as_ref()) else { continue };
        if let Some(e) = cells.get(&(x + 1, y)).and_then(|n| n.land.as_ref()).and_then(|l| l.heights.as_ref()) {
            pairs += 1;
            if (0..LAND_SIDE).all(|row| h[row * LAND_SIDE + LAND_SIDE - 1] == e[row * LAND_SIDE]) {
                same += 1;
            }
        }
        if let Some(n) = cells.get(&(x, y + 1)).and_then(|n| n.land.as_ref()).and_then(|l| l.heights.as_ref()) {
            pairs += 1;
            if (0..LAND_SIDE).all(|col| h[(LAND_SIDE - 1) * LAND_SIDE + col] == n[col]) {
                same += 1;
            }
        }
    }
    let centre = &cells[&CENTRE];
    let hs = centre.land.as_ref().and_then(|l| l.heights.as_ref()).unwrap();
    let (lo, hi) = hs.iter().fold((f32::MAX, f32::MIN), |(a, b), &v| (a.min(v), b.max(v)));
    println!(
        "terrain: {same}/{pairs} neighbour edges identical | centre {:?} heights {lo:.0}..{hi:.0}, {} layers, water {:?}, lighting {}",
        centre.info.edid,
        centre.land.as_ref().map_or(0, |l| l.layers.len()),
        centre.info.water_height,
        centre.info.lighting.is_some()
    );

    // Centre cell references as JSON for the parity check against fnvtool.
    let mut out = std::fs::File::create(&args[2]).unwrap();
    writeln!(out, "[").unwrap();
    for (i, p) in centre.placements.iter().enumerate() {
        let model = model_cache.get(&p.base).cloned().flatten().map_or("null".into(), |m| format!("{:?}", m));
        writeln!(
            out,
            "{{\"formid\":\"0x{:08X}\",\"type\":\"{}\",\"base\":\"0x{:08X}\",\"model\":{},\"position\":[{:?},{:?},{:?}],\"rotation\":[{:?},{:?},{:?}],\"scale\":{:?},\"flags\":{},\"enable_parent\":{}}}{}",
            p.form_id,
            String::from_utf8_lossy(&p.sig),
            p.base,
            model,
            p.pos[0], p.pos[1], p.pos[2],
            p.rot[0], p.rot[1], p.rot[2],
            p.scale,
            p.flags,
            if p.enable_parent == 0 { "null".into() } else { format!("\"0x{:08X}\"", p.enable_parent) },
            if i + 1 < centre.placements.len() { "," } else { "" }
        )
        .unwrap();
    }
    writeln!(out, "]").unwrap();
    println!("centre cell: {} references written to {}", centre.placements.len(), args[2]);
}
