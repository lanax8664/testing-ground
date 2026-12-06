//! Subrecords of one record, bytes and f32 view. Usage: record_dump <Data dir> <FormID hex> <plugin>...
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let id = u32::from_str_radix(args[2].trim_start_matches("0x"), 16).unwrap();
    let plugins: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();
    let store = nvv_esm::Store::open(&args[1], &plugins, 16 << 20).unwrap();
    let r = store.get(id).unwrap().expect("record");
    println!("{} {:?}", String::from_utf8_lossy(&r.header.sig), r.edid());
    r.visit(|s, d| {
        println!("{} {} bytes", String::from_utf8_lossy(s), d.len());
        if d.len() > 16 {
            for (i, c) in d.chunks(4).enumerate() {
                let f = if c.len() == 4 { f32::from_le_bytes(c.try_into().unwrap()) } else { 0.0 };
                println!("  {:3}: {:?} f32 {f}", i * 4, c);
            }
        } else {
            println!("  {:?} {:?}", d, String::from_utf8_lossy(d));
        }
    })
    .unwrap();
}
