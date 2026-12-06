//! Prints each worldspace's world map fields: ONAM (scale, x offset, y offset), NAM0/NAM9
//! bounds, PNAM (parent use flags). Usage: world_map <Data dir> <plugin>...
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let plugins: Vec<&str> = args[1..].iter().map(|s| s.as_str()).collect();
    let store = nvv_esm::Store::open(&args[0], &plugins, 16 << 20).expect("store");
    let f = |b: &[u8], o: usize| f32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    for w in [0x000D_A726u32, 0x0010_BEEA, 0x0012_D94D, 0x0012_D94E, 0x0013_B308, 0x0016_D714, 0x0011_0628, 0x0014_8C05, 0x0014_C723, 0x0013_C0B6, 0x0012_A914] {
        let Some(r) = store.get(w).ok().flatten() else { continue };
        let onam = r.find(b"ONAM").filter(|b| b.len() >= 12).map(|b| (f(&b, 0), f(&b, 4), f(&b, 8)));
        let nam0 = r.find(b"NAM0").filter(|b| b.len() >= 8).map(|b| (f(&b, 0), f(&b, 4)));
        let nam9 = r.find(b"NAM9").filter(|b| b.len() >= 8).map(|b| (f(&b, 0), f(&b, 4)));
        let pnam = r.find(b"PNAM").map(|b| b.to_vec());
        println!("{w:08X} {:24} ONAM {:?} NAM0 {:?} NAM9 {:?} PNAM {:?}", r.edid().unwrap_or_default(), onam, nam0, nam9, pnam);
    }
}
