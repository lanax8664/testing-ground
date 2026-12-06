//! Lists every worldspace of the load order: Editor ID, FULL name, FormID, its exterior
//! cells' count and grid bounds, and its parent (WNAM) when it has one.
//! Usage: worlds <Data dir> <plugin>...
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let plugins: Vec<&str> = args[1..].iter().map(|s| s.as_str()).collect();
    let store = nvv_esm::Store::open(&args[0], &plugins, 16 << 20).expect("store");
    let mut by_world: std::collections::BTreeMap<u32, (usize, i32, i32, i32, i32)> = Default::default();
    for c in &store.cells {
        let Some((x, y)) = c.grid else { continue };
        if c.world == 0 {
            continue;
        }
        let e = by_world.entry(c.world).or_insert((0, i32::MAX, i32::MIN, i32::MAX, i32::MIN));
        e.0 += 1;
        e.1 = e.1.min(x);
        e.2 = e.2.max(x);
        e.3 = e.3.min(y);
        e.4 = e.4.max(y);
    }
    for (w, (n, x0, x1, y0, y1)) in by_world {
        let r = store.get(w).ok().flatten();
        let edid = r.as_ref().and_then(|r| r.edid()).unwrap_or_default();
        let full = r.as_ref().and_then(|r| r.find(b"FULL")).map(|b| String::from_utf8_lossy(&b).trim_end_matches('\0').to_string()).unwrap_or_default();
        let parent = r.as_ref().and_then(|r| r.find(b"WNAM")).filter(|b| b.len() >= 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
        println!("{w:08X} {edid:28} {full:30} cells {n:5}  x {x0}..{x1} y {y0}..{y1}  parent {:?}", parent.map(|p| format!("{p:08X}")));
    }
}
