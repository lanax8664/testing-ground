//! Lists archive paths under `meshes\characters\_male\` containing every word given:
//! vfs_find <Data dir> <word>...
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let plugins = ["FalloutNV.esm"];
    let vfs = nvv_cook::Vfs::open(std::path::Path::new(&a[1]), &plugins);
    for p in vfs.list("meshes\\characters\\_male\\") {
        if a[2..].iter().all(|w| p.contains(w.as_str())) {
            println!("{p}");
        }
    }
}
