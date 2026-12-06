//! How many drawn references depend on being enabled: initially disabled, or with an enable
//! parent (XESP). Usage: toggled_refs <Data dir> <plugin>...
use std::collections::HashMap;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let data = std::path::PathBuf::from(&args[1]);
    let plugins: Vec<&str> = args[2..].iter().map(|s| s.as_str()).collect();
    let store = nvv_esm::Store::open(&data, &plugins, 64 << 20).unwrap();
    // Every placement's flags first (parents may sit in other cells).
    let mut all: Vec<nvv_esm::typed::Placement> = Vec::new();
    for c in &store.cells {
        if let Ok(sc) = store.load_scene_cell(c) {
            all.extend(sc.placements);
        }
    }
    let by: HashMap<u32, &nvv_esm::typed::Placement> = all.iter().map(|p| (p.form_id, p)).collect();
    let mut sigs: HashMap<String, [usize; 4]> = HashMap::new();
    let (mut own, mut child, mut child_off_now, mut child_opp) = (0, 0, 0, 0);
    for p in &all {
        if p.primitive || &p.sig == b"ACHR" || &p.sig == b"ACRE" {
            continue;
        }
        let Some(m) = store.model_of(p.base).ok().flatten() else { continue };
        if nvv_cook::is_marker_model(&m) {
            continue;
        }
        let e = sigs.entry(String::from_utf8_lossy(&store.get(p.base).ok().flatten().map(|r| r.header.sig).unwrap_or(*b"????")).to_string()).or_default();
        if p.initially_disabled() {
            own += 1;
            e[0] += 1;
        } else if p.enable_parent != 0 {
            child += 1;
            e[1] += 1;
            let parent_off = by.get(&p.enable_parent).is_some_and(|q| q.initially_disabled());
            if parent_off != p.enable_opposite {
                child_off_now += 1;
                e[2] += 1;
            }
            if p.enable_opposite {
                child_opp += 1;
            }
        }
    }
    println!("{} placements; drawn ones: {own} initially disabled; {child} with an enable parent ({child_off_now} hidden at the start, {child_opp} opposite)", all.len());
    let mut v: Vec<_> = sigs.into_iter().collect();
    v.sort_by(|a, b| (b.1[0] + b.1[1]).cmp(&(a.1[0] + a.1[1])));
    for (s, c) in v.iter().take(12) {
        println!("  {s}: {} disabled, {} children ({} hidden at start)", c[0], c[1], c[2]);
    }
}
