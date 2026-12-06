//! nvv-cook: bakes a block of exterior cells for the Vita.
//!
//! Usage: nvv-cook <Data dir> <nif schema dir> <out dir> [--world HEX] [--center X,Y] [--radius N]
//!                 [--skip-mips N] [--lod] [--sky] [--water] [--interiors N] <plugin>...
//! Defaults: WastelandNV (000DA726), Goodsprings (-18,0), radius 2, skip 2 mips.
//! Output: <out>/cells/*.nvc and <out>/tex/*.dds; copy the folder to ux0:data/newvitas/cooked.

use nvv_cook::{Cooker, Vfs};
use std::time::Instant;

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let game = nvv_cook::game_profile::Game::from_plugins(&args);
    let mut opt = |name: &str| -> Option<String> {
        let i = args.iter().position(|a| a == name)?;
        let v = args.get(i + 1).cloned();
        args.drain(i..(i + 2).min(args.len()));
        v
    };
    let world = opt("--world").and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok()).unwrap_or_else(|| game.main_world());
    let center = opt("--center")
        .and_then(|s| {
            let v: Vec<i32> = s.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (v.len() == 2).then(|| (v[0], v[1]))
        })
        .unwrap_or((-18, 0));
    let radius: i32 = opt("--radius").and_then(|s| s.parse().ok()).unwrap_or(2);
    let cells_opt = opt("--cells");
    let skip_mips: u32 = opt("--skip-mips").and_then(|s| s.parse().ok()).unwrap_or(2);
    let lod = args.iter().position(|a| a == "--lod").map(|i| args.remove(i)).is_some();
    // --all: every exterior cell of the worldspace's grid (-64..63), instead of a block.
    let all = args.iter().position(|a| a == "--all").map(|i| args.remove(i)).is_some();
    let places = args.iter().position(|a| a == "--places").map(|i| args.remove(i)).is_some();
    let map = args.iter().position(|a| a == "--map").map(|i| args.remove(i)).is_some();
    let ui = args.iter().position(|a| a == "--ui").map(|i| args.remove(i)).is_some();
    // --sounds: the player's sounds (nvv_cook::PLAYER_SOUNDS).
    let sounds = args.iter().position(|a| a == "--sounds").map(|i| args.remove(i)).is_some();
    // --collision: collision files for the cells cooked here and for the cooked interiors.
    let collision = args.iter().position(|a| a == "--collision").map(|i| args.remove(i)).is_some();
    let only_collision = args.iter().position(|a| a == "--only-collision").map(|i| args.remove(i)).is_some();
    let sky = args.iter().position(|a| a == "--sky").map(|i| args.remove(i)).is_some();
    let water = args.iter().position(|a| a == "--water").map(|i| args.remove(i)).is_some();
    // --worlds: the worldspaces the Mojave's doors lead to (Freeside, The Strip, ...): their
    // cells and collision, and `worlds.txt`.
    let other_worlds = args.iter().position(|a| a == "--worlds").map(|i| args.remove(i)).is_some();
    // --worlds-meta: only `worlds.txt` and their map markers (the cells are cooked).
    let worlds_meta = args.iter().position(|a| a == "--worlds-meta").map(|i| args.remove(i)).is_some();
    let other_worlds = other_worlds || worlds_meta;
    // --dlc: with --worlds, the add-ons' worldspaces too (their cells not cooked yet).
    let dlc = args.iter().position(|a| a == "--dlc").map(|i| args.remove(i)).is_some();
    // --toggled: cook again the exterior cells of every cooked worldspace that hold a
    // reference following an enable parent (now drawn as a loose object, out of the bake).
    let toggled = args.iter().position(|a| a == "--toggled").map(|i| args.remove(i)).is_some();
    // --animated: cook again the exterior cells and interiors that hold a reference moving in
    // place (`actors/objects.txt`, `nvv-actors --objects`: now drawn on its own).
    let animated = args.iter().position(|a| a == "--animated").map(|i| args.remove(i)).is_some();
    // --lights: the interiors' lamps for the detection light (`interiors/lights.txt`).
    let lamps = args.iter().position(|a| a == "--lights").map(|i| args.remove(i)).is_some();
    let interiors: Option<usize> = opt_interiors(&mut args);
    if args.len() < 4 {
        eprintln!("usage: nvv-cook <Data dir> <nif schema dir> <out dir> [--world HEX] [--center X,Y] [--radius N] [--skip-mips N] <plugin>...");
        std::process::exit(2);
    }
    let data = std::path::PathBuf::from(&args[0]);
    let schema_dir = std::path::PathBuf::from(&args[1]);
    let out = std::path::PathBuf::from(&args[2]);
    let plugins: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();

    let t = Instant::now();
    let store = nvv_esm::Store::open(&data, &plugins, 16 << 20).expect("record store");
    let schema = fnv_nif::schema::Schema::load_dir(&schema_dir).expect("nif schema");
    let vfs = Vfs::open(&data, &plugins);
    let mut cooker = Cooker::new(&store, vfs, schema, out.clone(), skip_mips);
    cooker.prepare_dirs().expect("output folders");

    let (center, radius) = if all { ((0, 0), 64) } else { (center, radius) };
    // --cells "x,y;x,y;...": those cells only (the ones a change touches).
    let list: Option<Vec<(i32, i32)>> = cells_opt.as_ref().map(|t| {
        t.split(';').filter_map(|c| {
            let v: Vec<i32> = c.split(',').filter_map(|x| x.trim().parse().ok()).collect();
            (v.len() == 2).then(|| (v[0], v[1]))
        }).collect()
    });
    let grid: Vec<(i32, i32)> = match &list {
        Some(l) => l.clone(),
        None => (-radius..=radius).flat_map(|dy| (-radius..=radius).map(move |dx| (center.0 + dx, center.1 + dy))).collect(),
    };
    {
        for (x, y) in grid {
            let Some(cell) = store.exterior_cell(world, x, y) else { continue };
            let scene = store.load_scene_cell(cell).expect("cell");
            if !only_collision {
                cooker.cook_cell(world, &scene).expect("cook cell");
            }
            if collision || only_collision {
                cooker.cook_collision_cell(world, &scene).expect("cook collision");
            }
        }
    }
    let cells_done = cooker.stats.clone();
    if lod {
        // The game's level-4 distant LOD over WastelandNV's whole grid (cells -64..63).
        let t = Instant::now();
        let mut squares = 0;
        for y in (-64..64).step_by(4) {
            for x in (-64..64).step_by(4) {
                if cooker.cook_lod_square(world, game.main_world_lod_name(), x, y).expect("cook LOD square") {
                    squares += 1;
                }
            }
        }
        let s = &cooker.stats;
        println!(
            "LOD: {squares} squares in {:.1} s -> {} batches, {} triangles, {:.1} MiB",
            t.elapsed().as_secs_f32(),
            s.batches - cells_done.batches,
            s.triangles - cells_done.triangles,
            (s.cell_bytes - cells_done.cell_bytes) as f32 / 1048576.0
        );
    }
    if sky {
        let t = Instant::now();
        let st = cooker.cook_sky(world).expect("cook sky");
        println!(
            "sky: {} weathers, {} adapters, {} cloud textures, dome + clouds {} batches / {} triangles in {:.0} ms",
            st.weathers,
            st.adapters,
            st.cloud_textures,
            st.mesh_batches,
            st.mesh_triangles,
            t.elapsed().as_secs_f32() * 1000.0
        );
    }
    if collision || only_collision {
        let ids: Vec<u32> = std::fs::read_to_string(out.join("interiors").join("interiors.txt"))
            .ok()
            .and_then(|t| nvv_cooked::interiors::InteriorData::read(&t).ok())
            .map(|d| d.interiors.iter().map(|i| i.cell).collect())
            .unwrap_or_default();
        for id in ids {
            cooker.cook_collision_interior(id).expect("cook interior collision");
        }
        let c = &cooker.collision_stats;
        println!(
            "collision: {} files, {} triangles, {:.1} MiB, {} models with collision, in {:.1} s",
            c.files,
            c.triangles,
            c.bytes as f32 / 1048576.0,
            c.models_with_collision,
            t.elapsed().as_secs_f32()
        );
    }
    if ui {
        // The game's own font list: `sFontFile_<n>` in Fallout_default.ini next to Data.
        let ini = std::fs::read_to_string(data.join("..").join("Fallout_default.ini")).unwrap_or_default();
        let fonts: Vec<(u32, String)> = ini
            .lines()
            .filter_map(|l| {
                let (k, v) = l.split_once('=')?;
                let n: u32 = k.trim().strip_prefix("sFontFile_")?.parse().ok()?;
                Some((n, v.trim().to_string()))
            })
            .collect();
        let n = cooker.cook_ui(world, &fonts).expect("cook ui");
        println!("ui: {n} fonts, strings written");
    }
    if sounds {
        let n = cooker.cook_player_sounds().expect("cook sounds");
        println!("sounds: {n} of {} player sounds", nvv_cook::PLAYER_SOUNDS.len());
    }
    if map {
        match cooker.cook_map(world) {
            Ok(m) => println!("map: {m}"),
            Err(e) => eprintln!("map: {e}"),
        }
    }
    if places {
        let n = cooker.cook_places(world).expect("cook places");
        println!("places: {n} map markers");
    }
    if toggled {
        let t = Instant::now();
        let mut worlds: Vec<u32> = nvv_cooked::worlds::load(&out).iter().map(|w| w.id).collect();
        if !worlds.contains(&world) {
            worlds.insert(0, world);
        }
        let (mut redone, mut refs) = (0usize, 0usize);
        for &w in &worlds {
            for (x, y) in cooker.world_cells(w).expect("world cells") {
                if !nvv_cooked::cell_path(&out, nvv_cooked::EXTERIOR_DIR, w, (x, y)).exists() {
                    continue;
                }
                let Some(cell) = store.exterior_cell(w, x, y) else { continue };
                let scene = store.load_scene_cell(cell).expect("cell");
                let n = scene.placements.iter().filter(|p| !p.initially_disabled() && !p.primitive && cooker.is_toggled(p)).count();
                if n == 0 {
                    continue;
                }
                refs += n;
                redone += 1;
                cooker.cook_cell(w, &scene).expect("cook cell");
                cooker.cook_collision_cell(w, &scene).expect("cook collision");
            }
        }
        println!("toggled: {redone} exterior cells cooked again without the {refs} references that follow an enable parent, in {:.1} s", t.elapsed().as_secs_f32());
    }
    if lamps {
        let n = cooker.cook_interior_lamps().expect("lamps");
        println!("lamps: {n} interior lights");
    }
    if animated {
        let t = Instant::now();
        let mut worlds: Vec<u32> = nvv_cooked::worlds::load(&out).iter().map(|w| w.id).collect();
        if !worlds.contains(&world) {
            worlds.insert(0, world);
        }
        let (mut cells, mut rooms) = (0usize, 0usize);
        for &w in &worlds {
            for (x, y) in cooker.world_cells(w).expect("world cells") {
                if !nvv_cooked::cell_path(&out, nvv_cooked::EXTERIOR_DIR, w, (x, y)).exists() {
                    continue;
                }
                let Some(cell) = store.exterior_cell(w, x, y) else { continue };
                let scene = store.load_scene_cell(cell).expect("cell");
                let here = scene.placements.iter().any(|p| cooker.animated.contains(&p.form_id) || (!p.initially_disabled() && !p.primitive && cooker.is_toggled(p)));
                let held: Vec<nvv_esm::typed::Placement> = cooker.persistent_at(w, (x, y)).expect("persistent").to_vec();
                let persistent = held.iter().any(|p| cooker.animated.contains(&p.form_id) || (!p.initially_disabled() && !p.primitive && cooker.is_toggled(p)));
                if !here && !persistent {
                    continue;
                }
                cells += 1;
                cooker.cook_cell(w, &scene).expect("cook cell");
                cooker.cook_collision_cell(w, &scene).expect("cook collision");
            }
        }
        let ids: Vec<u32> = std::fs::read_to_string(out.join("interiors").join("interiors.txt"))
            .ok()
            .and_then(|t| nvv_cooked::interiors::InteriorData::read(&t).ok())
            .map(|d| d.interiors.iter().map(|i| i.cell).collect())
            .unwrap_or_default();
        let mut stats = nvv_cook::InteriorStats::default();
        for id in ids {
            let Some(cell) = store.cell(id) else { continue };
            let scene = store.load_scene_cell(cell).expect("interior");
            if !scene.placements.iter().any(|p| cooker.animated.contains(&p.form_id) || (!p.initially_disabled() && !p.primitive && cooker.is_toggled(p))) {
                continue;
            }
            rooms += 1;
            cooker.bake_interior(id, cell, &scene, &mut stats).expect("bake interior");
            cooker.cook_collision_interior(id).expect("interior collision");
        }
        println!("animated: {} references moving in place; {cells} exterior cells and {rooms} interiors cooked again without them, in {:.1} s", cooker.animated.len(), t.elapsed().as_secs_f32());
    }
    if other_worlds {
        let t = Instant::now();
        let found = cooker.reachable_worlds(world, dlc).expect("worlds");
        let mut infos = vec![cooker.world_info(world)];
        for &w in &found {
            let info = cooker.world_info(w);
            let cells = if worlds_meta { Vec::new() } else { cooker.world_cells(w).expect("world cells") };
            let before = cooker.stats.clone();
            for &(x, y) in &cells {
                // Cooked before: kept (the add-ons' run leaves the Vegas worlds as they are).
                if nvv_cooked::cell_path(&out, nvv_cooked::EXTERIOR_DIR, w, (x, y)).exists() {
                    continue;
                }
                let Some(cell) = store.exterior_cell(w, x, y) else { continue };
                let scene = store.load_scene_cell(cell).expect("cell");
                cooker.cook_cell(w, &scene).expect("cook cell");
                cooker.cook_collision_cell(w, &scene).expect("cook collision");
            }
            println!(
                "world {w:08X} {} ({}): {} cells, {} batches, {:.1} MiB",
                info.edid,
                info.name,
                cells.len(),
                cooker.stats.batches - before.batches,
                (cooker.stats.cell_bytes - before.cell_bytes) as f32 / 1048576.0
            );
            infos.push(info);
        }
        std::fs::write(out.join(nvv_cooked::worlds::FILE), nvv_cooked::worlds::write(&infos)).expect("worlds.txt");
        let n = cooker.cook_world_places(&found).expect("world places");
        println!("map markers in those worldspaces: {n}");
        let mut climate_worlds = vec![world];
        climate_worlds.extend(&found);
        let n = cooker.cook_world_climates(&climate_worlds).expect("world climates");
        println!("worldspace climates: {n}");
        // Roots drawn on one picture are one map (Dead Money's seven worldspaces all show the
        // Villa's map): the first of them stands for the rest.
        let mut by_icon: std::collections::BTreeMap<String, u32> = std::collections::BTreeMap::new();
        let mut canonical: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
        let mut all_roots: Vec<u32> = infos.iter().map(|i| i.root).collect();
        all_roots.sort_unstable();
        all_roots.dedup();
        for r in all_roots {
            let icon = cooker.world_icon(r).unwrap_or_else(|| format!("{r:08X}"));
            let c = *by_icon.entry(icon).or_insert(r);
            canonical.insert(r, c);
        }
        for i in infos.iter_mut() {
            i.root = canonical.get(&i.root).copied().unwrap_or(i.root);
        }
        std::fs::write(out.join(nvv_cooked::worlds::FILE), nvv_cooked::worlds::write(&infos)).expect("worlds.txt");
        // The other map roots' pictures (the add-ons' maps).
        let roots: std::collections::BTreeSet<u32> = infos.iter().map(|i| i.root).filter(|&r| r != world).collect();
        for r in roots {
            match cooker.cook_root_map(r) {
                Ok(l) => println!("map of {r:08X}: {l}"),
                Err(e) => println!("map of {r:08X}: none ({e})"),
            }
        }
        println!("worlds: {} besides the Mojave, in {:.1} s", found.len(), t.elapsed().as_secs_f32());
    }
    if let Some(limit) = interiors {
        let t = Instant::now();
        let mut worlds: Vec<u32> = nvv_cooked::worlds::load(&out).iter().map(|w| w.id).collect();
        if !worlds.contains(&world) {
            worlds.insert(0, world);
        }
        let st = cooker.cook_interiors(&worlds, limit).expect("cook interiors");
        println!(
            "interiors: {} cells ({:.1} MiB, {} instances out of range, {} lights baked), {} doors, in {:.1} s",
            st.interiors,
            st.bytes as f32 / 1048576.0,
            st.out_of_range,
            st.lights,
            st.doors,
            t.elapsed().as_secs_f32()
        );
    }
    if water {
        let t = Instant::now();
        let st = cooker.cook_water(world).expect("cook water");
        println!(
            "water: {} cells with water, {} above their land written, {} types, in {:.1} s",
            st.cells_with_water,
            st.cells_written,
            st.types,
            t.elapsed().as_secs_f32()
        );
    }
    if !cooker.stats.markers_skipped.is_empty() {
        println!("editor markers left out: {:?}", cooker.stats.markers_skipped);
    }
    let s = &cooker.stats;
    println!(
        "cooked {} cells in {:.1} s: {} instances of {} models ({} failed, {} SpeedTree skipped, {} trees as billboards, {} out of range) -> {} batches, {} vertices, {} triangles, {:.1} MiB of cells",
        s.cells,
        t.elapsed().as_secs_f32(),
        s.instances,
        s.models,
        s.models_failed,
        s.speedtrees_skipped,
        s.tree_billboards,
        s.out_of_range_instances,
        s.batches,
        s.vertices,
        s.triangles,
        s.cell_bytes as f32 / 1048576.0
    );
    println!(
        "textures: {} cooked ({} missing), {:.1} MiB -> {:.1} MiB with {skip_mips} mips dropped | output {}",
        s.textures,
        s.textures_missing,
        s.texture_bytes_in as f32 / 1048576.0,
        s.texture_bytes_out as f32 / 1048576.0,
        out.display()
    );
}

/// `--interiors N`: cook up to N interiors reached through doors from the cooked cells.
fn opt_interiors(args: &mut Vec<String>) -> Option<usize> {
    let i = args.iter().position(|a| a == "--interiors")?;
    let n = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(60);
    args.drain(i..(i + 2).min(args.len()));
    Some(n)
}
