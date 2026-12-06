//! Climate and weathers of a worldspace: WRLD CNAM → CLMT (TNAM, WLST, FNAM sun) → WTHR
//! (NAM0 colours, FNAM fog, cloud textures).
//! Usage: sky_probe <Data dir> <world FormID hex> <plugin>...

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let world = u32::from_str_radix(args[2].trim_start_matches("0x"), 16).unwrap();
    let plugins: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();
    let store = nvv_esm::Store::open(&args[1], &plugins, 16 << 20).unwrap();
    let w = store.get(world).unwrap().expect("world");
    let remap = store.remapper(w.plugin);
    let cnam = w.find(b"CNAM").unwrap();
    let clmt_id = remap(u32::from_le_bytes(cnam[..4].try_into().unwrap()));
    let c = store.get(clmt_id).unwrap().expect("climate");
    println!("climate {:08X} {:?}", clmt_id, c.edid());
    c.visit(|s, d| println!("  {} {} bytes {:?}", String::from_utf8_lossy(s), d.len(), &d[..d.len().min(24)])).unwrap();
    let remap = store.remapper(c.plugin);
    let wlst = c.find(b"WLST").unwrap();
    for e in wlst.chunks(12) {
        let wid = remap(u32::from_le_bytes(e[..4].try_into().unwrap()));
        let chance = i32::from_le_bytes(e[4..8].try_into().unwrap());
        let g = u32::from_le_bytes(e[8..12].try_into().unwrap());
        let wr = store.get(wid).unwrap().expect("weather");
        println!("weather {:08X} {:?} chance {chance} global {:08X}", wid, wr.edid(), g);
        wr.visit(|s, d| {
            let tag = String::from_utf8_lossy(s);
            if s == b"NAM0" {
                let times = d.len() / 40;
                for t in 0..10 {
                    let cols: Vec<_> = (0..times).map(|k| { let o = (t * times + k) * 4; (d[o], d[o + 1], d[o + 2]) }).collect();
                    println!("  NAM0[{t}] {:?}", cols);
                }
            } else if s == b"FNAM" {
                let f: Vec<f32> = d.chunks(4).map(|b| f32::from_le_bytes(b.try_into().unwrap())).collect();
                println!("  FNAM fog {:?}", f);
            } else {
                println!("  {tag} {} bytes {:?}", d.len(), String::from_utf8_lossy(&d[..d.len().min(48)]));
            }
        }).unwrap();
    }
}
