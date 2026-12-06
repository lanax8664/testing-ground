//! The embedded controller sequences of models: per track, the node, controller and
//! whether it moves the node. Usage: seq_info <Data dir> <NIF schema dir> <model path>...
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let data = std::path::PathBuf::from(&args[1]);
    let schema = fnv_nif::schema::Schema::load_dir(std::path::Path::new(&args[2])).unwrap();
    let plugins = ["FalloutNV.esm", "DeadMoney.esm", "HonestHearts.esm", "OldWorldBlues.esm", "LonesomeRoad.esm", "GunRunnersArsenal.esm"];
    let mut vfs = nvv_cook::Vfs::open(&data, &plugins);
    for path in &args[3..] {
        let Some(bytes) = vfs.read(path) else {
            println!("{path}: not found");
            continue;
        };
        let file = fnv_nif::file::NifFile::parse(&bytes, Some(&schema)).unwrap();
        let dec = fnv_nif::scene::Decoded::new(&file, &bytes, &schema);
        let objs = fnv_nif::scene::scene_objects(&file, &dec);
        let anim = fnv_collide::anim::ModelAnim::new(&file, &dec);
        let shapes = objs.iter().filter(|o| !o.is_node).count();
        let moved = objs.iter().filter(|o| !o.is_node && anim.moves_block(o.block)).count();
        println!("{path}: {} nodes, {shapes} shapes ({moved} moved by a sequence)", objs.iter().filter(|o| o.is_node).count());
        for s in fnv_nif::anim::sequences(&file, &dec) {
            println!("  {:?} cycle {} {:.2}-{:.2} keys {:?}", s.name, s.cycle_type, s.start_time, s.stop_time, s.text_keys);
            for t in &s.tracks {
                let kind = match &t.data {
                    fnv_nif::anim::TrackData::Transform(_) => "transform".to_string(),
                    fnv_nif::anim::TrackData::Other(o) => o.clone(),
                    fnv_nif::anim::TrackData::None => "none".into(),
                };
                println!("    {:?} {:?} {kind} bools {:?}", t.node_name, t.controller_type, t.bools.as_ref().map(|b| b.keys.len()));
            }
        }
    }
}
