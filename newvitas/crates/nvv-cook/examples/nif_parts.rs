//! Prints each skinned shape of a NIF with its dismember partitions (part flag, body part)
//! and the skin partition sizes beside them: which shapes are caps, which mix caps in.
//! Usage: nif_parts <Data dir> <schema dir> <archive path> <plugin>...
use fnv_nif::value::Value;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let plugins: Vec<&str> = a[3..].iter().map(|s| s.as_str()).collect();
    let mut vfs = nvv_cook::Vfs::open(std::path::Path::new(&a[0]), &plugins);
    let schema = fnv_nif::schema::Schema::load_dir(std::path::Path::new(&a[1])).expect("schema");
    let data = vfs.read(&a[2].to_ascii_lowercase()).expect("file");
    let file = fnv_nif::file::NifFile::parse(&data, Some(&schema)).expect("parse");
    let dec = fnv_nif::scene::Decoded::new(&file, &data, &schema);
    for i in 0..file.header.num_blocks as usize {
        let ty = file.header.block_type_name(i).unwrap_or_default();
        if !ty.contains("TriShape") && !ty.contains("TriStrips") {
            continue;
        }
        let Some(s) = dec.get(i as i32) else { continue };
        let name = s.text("name").unwrap_or("");
        let tris = s.block_ref("data").and_then(|d| dec.get(d)).map(|d| fnv_nif::scene::mesh_data(d).triangles.len()).unwrap_or(0);
        println!("[{i}] {ty} {name}: {tris} triangles");
        // Its texture set's first texture.
        for &p in s.refs("properties").unwrap_or(&[]) {
            if let Some(ts) = dec.get(p).and_then(|ps| ps.block_ref("texture_set")).filter(|&r| r >= 0).and_then(|r| dec.get(r)) {
                match ts.get("textures") {
                    Some(Value::List(v)) => println!("    textures {:?}", v.iter().take(2).collect::<Vec<_>>()),
                    other => println!("    textures {other:?}"),
                }
            }
        }
        let Some(si) = s.block_ref("skin_instance").filter(|&r| r >= 0).and_then(|r| dec.get(r)) else { continue };
        let flags: Vec<String> = si
            .list("partitions")
            .unwrap_or(&[])
            .iter()
            .map(|p| match p {
                Value::Struct(p) => format!("flag {} part {}", p.int("part_flag").unwrap_or(-1), p.int("body_part").unwrap_or(-1)),
                _ => "?".into(),
            })
            .collect();
        let sp = si.block_ref("skin_partition").filter(|&r| r >= 0).and_then(|r| dec.get(r));
        let parts = sp.and_then(|sp| sp.list("partitions")).unwrap_or(&[]);
        for (k, f) in flags.iter().enumerate() {
            let size = match parts.get(k) {
                Some(Value::Struct(p)) => format!(
                    "{} vertices (map {}), {} triangles ({}), {} strips ({})",
                    p.int("num_vertices").unwrap_or(-1),
                    p.ints("vertex_map").map_or(0, |m| m.len()),
                    p.int("num_triangles").unwrap_or(-1),
                    p.ints("triangles").map_or(0, |t| t.len() / 3),
                    p.int("num_strips").unwrap_or(-1),
                    match p.get("strips") {
                        Some(Value::List(v)) => format!("list of {}", v.len()),
                        Some(Value::IntList(v)) => format!("flat {}", v.len()),
                        Some(other) => format!("{:?}", std::mem::discriminant(other)),
                        None => "none".into(),
                    }
                ),
                _ => "no skin partition".into(),
            };
            println!("    {k}: {f}: {size}");
            // The partition's UV and position ranges.
            if let (Some(Value::Struct(p)), Some(md)) = (parts.get(k), s.block_ref("data").and_then(|d| dec.get(d)).map(fnv_nif::scene::mesh_data)) {
                let uvs = md.uv_sets.first().cloned().unwrap_or_default();
                let (mut lo, mut hi) = ([f32::MAX; 5], [f32::MIN; 5]);
                for &v in p.ints("vertex_map").unwrap_or(&[]) {
                    let v = v as usize;
                    let (Some(uv), Some(pos)) = (uvs.get(v), md.positions.get(v)) else { continue };
                    let x = [uv[0], uv[1], pos[0], pos[1], pos[2]];
                    for c in 0..5 {
                        lo[c] = lo[c].min(x[c]);
                        hi[c] = hi[c].max(x[c]);
                    }
                }
                println!("       uv {:.2},{:.2} .. {:.2},{:.2}; pos {:.1?} .. {:.1?}", lo[0], lo[1], hi[0], hi[1], &lo[2..], &hi[2..]);
            }
        }
    }
}
