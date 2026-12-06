//! Cost of turning Goodsprings' models into meshes on the PC: schema load, archive reads,
//! NIF decode + flattening, and the resulting vertex/triangle/texture totals.
//! Usage: goodsprings_meshes <Data dir> <nif schema dir> <plugin>...

use nvv_esm::Store;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::Instant;

const WASTELAND_NV: u32 = 0x000D_A726;
const CENTRE: (i32, i32) = (-18, 0);

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let data = std::path::Path::new(&args[1]);
    let schema_dir = std::path::Path::new(&args[2]);
    let plugins: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();

    let t = Instant::now();
    let schema = fnv_nif::schema::Schema::load_dir(schema_dir).expect("nif schema");
    println!("nif schema loaded in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);

    let store = Store::open(data, &plugins, 8 << 20).expect("store");
    let mut bases = HashSet::new();
    let mut scene = Vec::new();
    for dy in -2..=2 {
        for dx in -2..=2 {
            if let Some(c) = store.exterior_cell(WASTELAND_NV, CENTRE.0 + dx, CENTRE.1 + dy) {
                let sc = store.load_scene_cell(c).unwrap();
                bases.extend(sc.placements.iter().map(|p| p.base));
                scene.push(sc);
            }
        }
    }
    let models: BTreeSet<String> = bases.iter().filter_map(|&b| store.model_of(b).ok().flatten()).filter(|m| m.ends_with(".nif")).collect();

    let mut archives: Vec<fnv_bsa::Archive> = std::fs::read_dir(data)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bsa")))
        .filter_map(|p| fnv_bsa::Archive::open(&p).ok())
        .collect();
    let mut read = |path: &str| -> Option<Vec<u8>> {
        for a in archives.iter_mut() {
            if let Some((fi, i)) = a.find(path) {
                let rec = a.folders[fi].files[i].clone();
                return a.extract(&rec).ok();
            }
        }
        None
    };

    let (mut read_ms, mut decode_ms) = (0.0, 0.0);
    let (mut nif_bytes, mut verts, mut tris, mut parts, mut failed) = (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut textures: BTreeSet<String> = BTreeSet::new();
    let mut alpha: BTreeMap<String, usize> = BTreeMap::new();
    let mut slowest = (0.0f64, String::new());
    for m in &models {
        let t = Instant::now();
        let Some(bytes) = read(m) else {
            failed += 1;
            continue;
        };
        read_ms += t.elapsed().as_secs_f64() * 1000.0;
        nif_bytes += bytes.len();
        let t = Instant::now();
        match nvv_mesh::extract(&bytes, &schema) {
            Ok(model) => {
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                decode_ms += ms;
                if ms > slowest.0 {
                    slowest = (ms, m.clone());
                }
                verts += model.vertex_count();
                tris += model.triangle_count();
                parts += model.parts.len();
                for p in &model.parts {
                    if let Some(t) = &p.texture {
                        textures.insert(t.clone());
                    }
                    *alpha.entry(format!("{:?}", p.alpha.map(|a| match a {
                        nvv_mesh::Alpha::Test(_) => "test",
                        nvv_mesh::Alpha::Blend => "blend",
                        nvv_mesh::Alpha::Add => "add",
                        nvv_mesh::Alpha::Opaque => "opaque",
                    }).unwrap_or("none"))).or_default() += 1;
                }
            }
            Err(e) => {
                failed += 1;
                eprintln!("{m}: {e}");
            }
        }
    }
    println!(
        "{} NIF models ({:.1} MiB): read {read_ms:.0} ms, decode+flatten {decode_ms:.0} ms (slowest {:.1} ms {}), {failed} failed",
        models.len(),
        nif_bytes as f64 / 1048576.0,
        slowest.0,
        slowest.1
    );
    println!(
        "meshes: {parts} parts, {verts} vertices, {tris} triangles; GPU size at 32 B/vertex + 2 B/index: {:.2} MiB | alpha {alpha:?}",
        (verts * 32 + tris * 3 * 2) as f64 / 1048576.0
    );
    let missing: Vec<&String> = textures.iter().filter(|t| read(t).is_none()).collect();
    println!("textures: {} unique, {} missing {:?}", textures.len(), missing.len(), &missing[..missing.len().min(5)]);

    // Terrain parts.
    let resolve = |ltex: u32| -> Option<String> {
        if ltex == 0 {
            return None;
        }
        let rec = store.get(ltex).ok().flatten()?;
        let txst = nvv_esm::typed::ltex_texture_set(&rec, &store.remapper(rec.plugin))?;
        let set = store.get(txst).ok().flatten()?;
        nvv_esm::typed::texture_set_diffuse(&set)
    };
    let t = Instant::now();
    let (mut tparts, mut tverts) = (0, 0);
    for sc in &scene {
        if let (Some(land), Some(grid)) = (&sc.land, sc.grid) {
            let p = nvv_mesh::terrain::cell_parts(land, grid, &resolve);
            tparts += p.len();
            tverts += p.iter().map(|x| x.positions.len()).sum::<usize>();
        }
    }
    println!("terrain: {tparts} parts, {tverts} vertices in {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
}
