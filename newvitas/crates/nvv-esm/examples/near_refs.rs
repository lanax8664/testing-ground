//! References of a cell within a distance of a point, with base type and model.
//! Usage: near_refs <Data dir> <cell FormID hex> <x> <y> <z> <dist> <plugin>...
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let id = u32::from_str_radix(&a[2], 16).unwrap();
    let p: Vec<f32> = a[3..7].iter().map(|s| s.parse().unwrap()).collect();
    let plugins: Vec<&str> = a[7..].iter().map(|s| s.as_str()).collect();
    let store = nvv_esm::Store::open(&a[1], &plugins, 16 << 20).unwrap();
    let cell = store.cell(id).expect("cell");
    let sc = store.load_scene_cell(cell).unwrap();
    for r in &sc.placements {
        let d = ((r.pos[0] - p[0]).powi(2) + (r.pos[1] - p[1]).powi(2) + (r.pos[2] - p[2]).powi(2)).sqrt();
        if d < p[3] {
            let b = store.get(r.base).ok().flatten();
            let sig = b.as_ref().map(|b| String::from_utf8_lossy(&b.header.sig).to_string()).unwrap_or("?".into());
            let ed = b.as_ref().and_then(|b| b.edid());
            let m = store.model_of(r.base).ok().flatten();
            println!("{:08X} {:5.0} {} {:?} {:?} prim {} disabled {}", r.form_id, d, sig, ed, m, r.primitive, r.initially_disabled());
        }
    }
}
