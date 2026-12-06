//! Lists archive entries under the sky folders and dumps the parts of the sky models.
//! Usage: sky_files <Data dir> <schema dir>
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let data = std::path::Path::new(&args[1]);
    for name in ["Fallout - Meshes.bsa", "Fallout - Textures.bsa", "Fallout - Textures2.bsa"] {
        let Ok(a) = fnv_bsa::Archive::open(data.join(name)) else { continue };
        for e in a.entries() {
            let p = e.path().to_lowercase();
            if p.starts_with(r"meshes\sky") || p.starts_with(r"textures\sky") {
                println!("{name}: {p}");
            }
        }
    }
    let schema = fnv_nif::schema::Schema::load_dir(std::path::Path::new(&args[2])).unwrap();
    let mut vfs = nvv_cook::Vfs::open(data, &["FalloutNV.esm"]);
    for m in [r"meshes\sky\atmosphere.nif", r"meshes\sky\clouds.nif", r"meshes\sky\stars.nif"] {
        let Some(bytes) = vfs.read(m) else { println!("{m}: missing"); continue };
        match nvv_mesh::extract(&bytes, &schema) {
            Ok(model) => {
                println!("{m}: {} parts, bounds {:?}..{:?}", model.parts.len(), model.min, model.max);
                for p in &model.parts {
                    let c0 = p.colors.first().copied();
                    let cmax = p.colors.iter().fold([0u8; 4], |a, c| [a[0].max(c[0]), a[1].max(c[1]), a[2].max(c[2]), a[3].max(c[3])]);
                    println!("  part {} verts {} tris tex {:?} alpha {:?} colour[0] {:?} max {:?}", p.positions.len(), p.indices.len() / 3, p.texture, p.alpha, c0, cmax);
                }
            }
            Err(e) => println!("{m}: {e}"),
        }
    }
}
