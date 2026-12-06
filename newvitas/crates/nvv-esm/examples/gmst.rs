//! GMST string values whose Editor ID contains a word. Usage: gmst <Data dir> <word> <plugin>...
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let word = a[2].to_lowercase();
    let plugins: Vec<&str> = a[3..].iter().map(|s| s.as_str()).collect();
    let store = nvv_esm::Store::open(&a[1], &plugins, 16 << 20).unwrap();
    for loc in store.of_type(b"GMST").collect::<Vec<_>>() {
        let Ok(r) = store.read(&loc) else { continue };
        let Some(ed) = r.edid() else { continue };
        if !ed.to_lowercase().contains(&word) || !ed.starts_with('s') {
            continue;
        }
        let v = r.find(b"DATA").map(|d| d.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect::<String>()).unwrap_or_default();
        println!("{ed} = {v}");
    }
}
