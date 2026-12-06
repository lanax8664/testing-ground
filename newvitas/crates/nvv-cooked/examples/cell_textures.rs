//! Prints how many textures a cooked cell or interior file names and their size on disk.
//! Usage: cell_textures <cooked dir> <cell file>...
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::Path::new(&args[0]);
    for f in &args[1..] {
        let bytes = std::fs::read(f).expect("cell file");
        let cell = nvv_cooked::CookedCell::from_bytes(&bytes).expect("cooked cell");
        let sizes: Vec<u64> = cell.textures.iter().map(|n| std::fs::metadata(nvv_cooked::texture_path(dir, n)).map_or(0, |m| m.len())).collect();
        let total: u64 = sizes.iter().sum();
        println!("{f}: {} KiB file, {} textures, {:.2} MiB, largest {} KiB", bytes.len() / 1024, sizes.len(), total as f64 / 1048576.0, sizes.iter().max().copied().unwrap_or(0) / 1024);
    }
}
