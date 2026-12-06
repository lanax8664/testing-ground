//! Prints LIGH records whose Editor ID contains a word. Usage: find_light <Data dir> <word> <plugin>...
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let word = args[2].to_ascii_lowercase();
    let plugins: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();
    let store = nvv_esm::Store::open(&args[1], &plugins, 16 << 20).unwrap();
    for loc in store.of_type(b"LIGH").collect::<Vec<_>>() {
        let Ok(r) = store.read(&loc) else { continue };
        let edid = r.edid().unwrap_or_default();
        if !edid.to_ascii_lowercase().contains(&word) {
            continue;
        }
        if let Some(l) = nvv_esm::typed::light(&r) {
            println!("{:08X} {edid}: radius {} colour {:?} flags {:#x} fade {}", r.header.form_id, l.radius, l.color, l.flags, l.fade);
        }
    }
}
