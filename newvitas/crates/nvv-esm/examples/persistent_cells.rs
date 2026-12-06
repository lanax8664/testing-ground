//! Cells by kind, and where the persistent references with XTEL (doors) live.
//! Usage: persistent_cells <Data dir> <plugin>...
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let plugins: Vec<&str> = args[2..].iter().map(|s| s.as_str()).collect();
    let store = nvv_esm::Store::open(&args[1], &plugins, 16 << 20).unwrap();
    let no_grid: Vec<_> = store.cells.iter().filter(|c| c.world != 0 && c.grid.is_none()).collect();
    println!("cells with a world but no grid: {}", no_grid.len());
    for c in no_grid.iter().take(5) {
        println!("  {:08X} world {:08X} spans {}", c.form_id, c.world, c.children.len());
    }
    // Exterior cell whose children hold XTEL references, for WastelandNV.
    let mut with_doors = 0;
    let mut sample = Vec::new();
    for c in store.cells.iter().filter(|c| c.world == 0x000D_A726) {
        let contents = store.load_cell(c).unwrap();
        let n = contents.records.iter().filter(|r| r.find(b"XTEL").is_some()).count();
        if n > 0 {
            with_doors += 1;
            if sample.len() < 6 {
                sample.push((c.form_id, c.grid, n, contents.records.len()));
            }
        }
    }
    println!("WastelandNV cells holding XTEL references: {with_doors}; e.g. {:?}", sample);
}
