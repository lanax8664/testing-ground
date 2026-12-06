//! Writes an archive file to a local path (reading the game's menu files, for reference).
//! Usage: cat_archive <Data dir> <archive path> <out file> <plugin>...
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let data = std::path::PathBuf::from(&a[1]);
    let names: Vec<&str> = a[4..].iter().map(|s| s.as_str()).collect();
    let mut vfs = nvv_cook::Vfs::open(&data, &names);
    match vfs.read(&a[2].to_ascii_lowercase().replace('/', "\\")) {
        Some(b) => {
            std::fs::write(&a[3], &b).expect("write");
            println!("{} bytes", b.len());
        }
        None => {
            eprintln!("not found: {}", a[2]);
            std::process::exit(1);
        }
    }
}
