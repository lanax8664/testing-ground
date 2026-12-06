//! nvv-navcook: cooks the navmeshes of the Mojave's exterior cells and of the cooked
//! interiors (`nvv_cooked::nav`) from NVForever's nav graph (`fnv_nav::NavGraph`: every
//! navmesh's triangles, edges resolved within a navmesh and across cell seams through the
//! NVEX links). Only walkable joins are kept (internal and portal edges); ledges and doors
//! are left out, as are deleted triangles and navmeshes disabled at the start.
//!
//! Usage: nvv-navcook <Data dir> <ESM schema dir> <cooked dir> <plugin>...

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_nav::graph::{EdgeKind, NONE as GNONE};
use fnv_nav::record::tri_flags;
use fnv_nav::{NavGraph, NavRecords};
use fnv_world::WorldIndex;
use nvv_cooked::nav::{exterior_path, interior_path, NavFile, NavTri, NONE};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// The main world of the game being cooked (set from the plugin list in `main`; @GP01).
fn world() -> u32 { nvv_cooked::game_profile::current().main_world() }

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Key {
    Ext(u32, i32, i32),
    Int(u32),
}

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 4 {
        eprintln!("usage: nvv-navcook <Data dir> <ESM schema dir> <cooked dir> <plugin>...");
        std::process::exit(2);
    }
    let t0 = Instant::now();
    let data = PathBuf::from(&args[0]);
    let schema = Schema::load_dir(Path::new(&args[1])).expect("ESM schema");
    let cooked = PathBuf::from(&args[2]);
    nvv_cooked::game_profile::set(nvv_cooked::game_profile::Game::from_plugins(&args[3..]));
    let plugins: Vec<Plugin> = args[3..].iter().map(|n| Plugin::open(data.join(n)).expect("plugin")).collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let ix = WorldIndex::build(&lo, &schema);
    let records = NavRecords::read(&lo);
    let g = NavGraph::build(&lo, &schema, &ix, &records);
    println!("nav graph: {} navmeshes, {} triangles, {} vertices in {:.1} s", g.meshes.len(), g.tris.len(), g.vertices.len(), t0.elapsed().as_secs_f32());

    let interiors: HashSet<u32> = std::fs::read_to_string(cooked.join("interiors").join("interiors.txt"))
        .ok()
        .and_then(|t| nvv_cooked::interiors::InteriorData::read(&t).ok())
        .map(|d| d.interiors.iter().map(|i| i.cell).collect())
        .unwrap_or_default();

    // The worldspaces cooked (the Mojave and those its doors lead to).
    let mut worlds: Vec<u32> = nvv_cooked::worlds::load(&cooked).iter().map(|w| w.id).collect();
    if !worlds.contains(&world()) {
        worlds.push(world());
    }
    // Which cell file each cooked triangle goes to.
    let mut key_of_tri: HashMap<u32, Key> = HashMap::new();
    for m in &g.meshes {
        if !m.initially_enabled {
            continue;
        }
        let Some(c) = m.cell.and_then(|c| ix.cells.get(&c)) else { continue };
        let key = match (c.world, c.grid) {
            (Some(w), Some((x, y))) if worlds.contains(&w) => Key::Ext(w, x, y),
            (None, _) if interiors.contains(&c.form_id) => Key::Int(c.form_id),
            _ => continue,
        };
        for t in m.first_tri..m.first_tri + m.tri_count {
            if !g.tris[t as usize].has(tri_flags::DELETED) {
                key_of_tri.insert(t, key);
            }
        }
    }
    let mut by_key: BTreeMap<Key, Vec<u32>> = BTreeMap::new();
    for (&t, &k) in &key_of_tri {
        by_key.entry(k).or_default().push(t);
    }
    let (mut bytes, mut tris, mut seams, mut too_big) = (0usize, 0usize, 0usize, 0usize);
    for (key, mut list) in by_key {
        list.sort();
        let mut file = NavFile::default();
        let mut local: HashMap<u32, u16> = HashMap::new();
        let mut ok = true;
        for &t in &list {
            let tri = &g.tris[t as usize];
            let mut v = [0u16; 3];
            for k in 0..3 {
                let gv = tri.v[k];
                let n = local.len();
                let l = *local.entry(gv).or_insert_with(|| {
                    file.vertices.push(g.vertices[gv as usize]);
                    n as u16
                });
                if n >= u16::MAX as usize {
                    ok = false;
                }
                v[k] = l;
            }
            let mut next = [NONE; 3];
            for k in 0..3 {
                let n = tri.next[k];
                let walk = matches!(tri.kind[k], EdgeKind::Internal | EdgeKind::Portal);
                if walk && n != GNONE && key_of_tri.contains_key(&n) {
                    next[k] = n;
                    if key_of_tri[&n] != key {
                        seams += 1;
                    }
                }
            }
            file.tris.push(NavTri { id: t, v, next, flags: tri.flags });
        }
        if !ok {
            too_big += 1;
            continue;
        }
        let rel = match key {
            Key::Ext(w, x, y) => exterior_path(w, x, y),
            Key::Int(c) => interior_path(c),
        };
        let path = cooked.join(&rel);
        std::fs::create_dir_all(path.parent().unwrap()).expect("nav folder");
        let b = file.to_packed();
        bytes += b.len();
        tris += file.tris.len();
        std::fs::write(&path, b).expect("nav file");
    }
    let exteriors = key_of_tri.values().filter(|k| matches!(k, Key::Ext(..))).count();
    println!(
        "cooked {tris} triangles ({exteriors} outside) with {seams} seam edges, {:.1} MiB packed{}, in {:.1} s",
        bytes as f32 / 1048576.0,
        if too_big > 0 { format!(", {too_big} cells over 65,535 vertices left out") } else { String::new() },
        t0.elapsed().as_secs_f32()
    );
}
