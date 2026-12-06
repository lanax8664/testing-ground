//! Lists the archive paths that start with a prefix (any of the game's archives).
//! Usage: list_archive <Data dir> <prefix> [contains] <plugin>...
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let data = std::path::PathBuf::from(&a[1]);
    let prefix = a[2].to_ascii_lowercase().replace('/', "\\");
    let contains = a.get(3).filter(|s| !s.ends_with(".esm")).map(|s| s.to_ascii_lowercase());
    let skip = if contains.is_some() { 4 } else { 3 };
    let names: Vec<&str> = a[skip..].iter().map(|s| s.as_str()).collect();
    let vfs = nvv_cook::Vfs::open(&data, &names);
    for p in vfs.list(&prefix) {
        if contains.as_ref().is_none_or(|c| p.contains(c.as_str())) {
            println!("{p}");
        }
    }
}
