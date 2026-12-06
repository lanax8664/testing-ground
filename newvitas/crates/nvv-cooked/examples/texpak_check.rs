//! Checks that every loose cooked texture reads back the same from the texture pack.
//! Usage: texpak_check <cooked dir>
fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).expect("cooked dir"));
    let pack = nvv_cooked::texpak::pack(&dir).expect("textures.idx");
    let (mut same, mut differ, mut missing) = (0, 0, 0);
    for shard in std::fs::read_dir(dir.join(nvv_cooked::TEXTURE_DIR)).unwrap().flatten().filter(|e| e.path().is_dir()) {
        for f in std::fs::read_dir(shard.path()).unwrap().flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            match pack.read(&name) {
                Some(b) if b == std::fs::read(f.path()).unwrap() => same += 1,
                Some(_) => differ += 1,
                None => missing += 1,
            }
        }
    }
    println!("{} textures in the pack: {same} the same, {differ} different, {missing} not in it", pack.len());
}
