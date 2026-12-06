//! nvv-navpieces: NVForever's navmeshes cut into pieces for the Vita, where the whole nav
//! graph (77 MiB on the PC) does not fit: one piece per exterior cell and one per interior,
//! each the navmesh records of that cell (`fnv_nav::NavMeshRecord`, without what the graph
//! does not read), plus the door facts the graph's door links need (teleports, where the
//! doors stand, their locks, those disabled as placed). The Vita assembles the graph of the
//! loaded area from its pieces (`fnv_nav::NavGraph::assemble`, `join_doors`) for NVForever's
//! AI (`fnv_ai`).
//!
//! Usage: nvv-navpieces <Data dir> <ESM schema dir> <cooked dir> <plugin>...
//! Writes <cooked dir>/nav/nvf.idx (index and door facts) and <cooked dir>/nav/nvf.bin
//! (the pieces), both `fnv-snap`.

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_nav::{NavMeshRecord, Space};
use std::collections::BTreeMap;
use std::time::Instant;

/// A piece: (world, grid x, grid y, interior cell); an exterior's has interior 0, an
/// interior's has world 0.
type Key = (u32, i32, i32, u32);
type Piece = Vec<(NavMeshRecord, Option<u32>, Option<Space>)>;
type Doors = (Vec<(u32, u32, [f32; 3], f32, Space)>, Vec<(u32, [f32; 3])>, Vec<(u32, fnv_nav::graph::DoorLock)>, Vec<u32>);
type Index = (Vec<(Key, u64, u32)>, Doors);

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 4 {
        eprintln!("usage: nvv-navpieces <Data dir> <ESM schema dir> <cooked dir> <plugin>...");
        std::process::exit(2);
    }
    let t = Instant::now();
    let data = std::path::PathBuf::from(&args[0]);
    let schema = Schema::load_dir(std::path::Path::new(&args[1])).expect("schema");
    let out = std::path::PathBuf::from(&args[2]).join("nav");
    let names: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();
    nvv_cooked::game_profile::set(nvv_cooked::game_profile::Game::from_plugins(&names));
    let plugins: Vec<Plugin> = names.iter().map(|n| Plugin::open(data.join(n)).expect("plugin")).collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let ix = fnv_world::WorldIndex::build(&lo, &schema);
    let recs = fnv_nav::NavRecords::read(&lo);
    let full = fnv_nav::NavGraph::build(&lo, &schema, &ix, &recs);
    println!("{} navmeshes, {} triangles, {} doors joined, read in {:.1} s", recs.navmeshes.len(), full.tris.len(), full.stats.doors, t.elapsed().as_secs_f32());

    let mut pieces: BTreeMap<Key, Piece> = BTreeMap::new();
    let mut doors_seen: std::collections::BTreeSet<u32> = Default::default();
    for m in recs.navmeshes.values() {
        let cell = m.cell.or_else(|| recs.stored_in.get(&m.form_id).copied());
        let Some(c) = cell.and_then(|c| ix.cells.get(&c)) else { continue };
        let (key, space) = match (c.world, c.grid) {
            (Some(w), Some((x, y))) => ((w, x, y, 0), Space::World(w)),
            (Some(_), None) => continue,
            (None, _) => ((0, 0, 0, c.form_id), Space::Interior(c.form_id)),
        };
        doors_seen.extend(m.door_links.iter().map(|d| d.door));
        let mut r = m.clone();
        r.edid = None;
        r.grid = None;
        r.issues = Vec::new();
        pieces.entry(key).or_default().push((r, cell, Some(space)));
    }
    // The door facts, for every door a navmesh links.
    let space_of = |cell: u32| -> Option<Space> {
        let c = ix.cells.get(&cell)?;
        Some(match c.world {
            Some(w) => Space::World(w),
            None => Space::Interior(c.form_id),
        })
    };
    let mut teleports = Vec::new();
    let mut positions = Vec::new();
    for &d in &doors_seen {
        if let Some((to, arrival, heading)) = fnv_nav::graph::door_teleport(&lo, &schema, d) {
            if let Some(space) = ix.refs.get(&to).and_then(|r| space_of(r.cell)) {
                teleports.push((d, to, arrival, heading, space));
            }
        }
        if let Some(p) = fnv_world::placed::placement(&lo, &schema, d) {
            positions.push((d, p.position));
        }
    }
    let locks: Vec<(u32, fnv_nav::graph::DoorLock)> = full.door_locks.iter().map(|(d, l)| (*d, *l)).collect();
    let disabled: Vec<u32> = full.disabled_doors.iter().copied().collect();

    std::fs::create_dir_all(&out).expect("nav folder");
    let mut bin: Vec<u8> = Vec::new();
    let mut entries: Vec<(Key, u64, u32)> = Vec::new();
    let mut biggest = (0usize, (0, 0, 0, 0));
    for (key, piece) in &pieces {
        let bytes = fnv_snap::to_vec(piece);
        if bytes.len() > biggest.0 {
            biggest = (bytes.len(), *key);
        }
        entries.push((*key, bin.len() as u64, bytes.len() as u32));
        bin.extend_from_slice(&bytes);
    }
    let index: Index = (entries, (teleports, positions, locks, disabled));
    let idx = fnv_snap::to_vec(&index);
    std::fs::write(out.join("nvf.bin"), &bin).expect("nvf.bin");
    std::fs::write(out.join("nvf.idx"), &idx).expect("nvf.idx");
    println!(
        "{} pieces ({} exterior cells, {} interiors): nvf.bin {:.1} MiB (largest {:.0} KiB, {:?}), nvf.idx {:.0} KiB with {} teleports; {:.1} s",
        pieces.len(),
        pieces.keys().filter(|k| k.3 == 0).count(),
        pieces.keys().filter(|k| k.3 != 0).count(),
        bin.len() as f64 / 1048576.0,
        biggest.0 as f64 / 1024.0,
        biggest.1,
        idx.len() as f64 / 1024.0,
        index.1 .0.len(),
        t.elapsed().as_secs_f32()
    );
    // A check: the Goodsprings area (5 x 5 cells) assembled from its pieces as the Vita will.
    let mut input: Vec<(&NavMeshRecord, Option<u32>, Option<Space>)> = Vec::new();
    let gp = nvv_cooked::game_profile::current();
    let (sx, sy) = gp.start_cell();
    for dx in -2..=2 {
        for dy in -2..=2 {
            if let Some(p) = pieces.get(&(gp.main_world(), sx + dx, sy + dy, 0)) {
                input.extend(p.iter().map(|(r, c, s)| (r, *c, *s)));
            }
        }
    }
    let t = Instant::now();
    let tele: std::collections::HashMap<u32, (u32, [f32; 3], f32, Space)> = index.1 .0.iter().map(|&(d, to, a, h, s)| (d, (to, a, h, s))).collect();
    let mut g = fnv_nav::NavGraph::assemble(&input);
    g.join_doors(&input, |d| tele.get(&d).copied());
    println!("{}'s 25 cells: {} navmeshes, {} triangles, {} doors, assembled in {:.1} ms", gp.start_place_name(), input.len(), g.tris.len(), g.stats.doors, t.elapsed().as_secs_f32() * 1000.0);
}
