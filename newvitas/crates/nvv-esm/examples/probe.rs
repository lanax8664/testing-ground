//! PC probe of the store with real data: scan time, index size, a 5x5 cell load and the cache.
//! Usage: probe <Data dir> <world FormID hex> <x> <y> <plugin>...

use nvv_esm::Store;
use std::collections::BTreeMap;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 6 {
        eprintln!("usage: probe <Data dir> <world FormID hex> <x> <y> <plugin>...");
        std::process::exit(2);
    }
    let data = &args[1];
    let world = u32::from_str_radix(args[2].trim_start_matches("0x"), 16).expect("world FormID");
    let (cx, cy): (i32, i32) = (args[3].parse().unwrap(), args[4].parse().unwrap());
    let plugins: Vec<&str> = args[5..].iter().map(|s| s.as_str()).collect();

    // NVV_CHUNKS=4096,65536,...: compare read sizes of the indexing pass, then exit.
    if let Ok(list) = std::env::var("NVV_CHUNKS") {
        for chunk in list.split(',').filter_map(|c| c.trim().parse::<usize>().ok()) {
            let t = Instant::now();
            let st = Store::open_with_chunk(data, &plugins, 1 << 20, chunk).expect("open store");
            println!(
                "chunk {:>8} B: read {:7.1} MiB in {:7} reads, {:5.0} ms",
                chunk,
                st.scan_stats.bytes_read as f64 / 1048576.0,
                st.scan_stats.reads,
                t.elapsed().as_secs_f64() * 1000.0
            );
        }
        return;
    }

    // NVV_INDEX=<file>: use (or write) the saved index.
    let t = Instant::now();
    let store = match std::env::var("NVV_INDEX") {
        Ok(path) => {
            let (store, cached) = Store::open_cached(data, &plugins, 8 << 20, &path).expect("open store");
            println!("index file {path}: {}", if cached { "loaded" } else { "built and saved" });
            store
        }
        Err(_) => Store::open(data, &plugins, 8 << 20).expect("open store"),
    };
    let scan_ms = t.elapsed().as_secs_f64() * 1000.0;
    let s = &store.scan_stats;
    println!(
        "scan: {} plugins in {scan_ms:.0} ms | records seen {} | indexed (winners) {} | cells {} | persistent refs {} | groups skipped {} ({:.1} MiB never read) | read {:.1} MiB",
        plugins.len(),
        s.records_seen,
        store.record_count(),
        store.cells.len(),
        s.persistent_refs,
        s.groups_skipped,
        s.bytes_skipped as f64 / 1048576.0,
        s.bytes_read as f64 / 1048576.0
    );
    println!("index: {:.2} MiB (Loc is {} bytes)", store.index_bytes() as f64 / 1048576.0, std::mem::size_of::<nvv_esm::Loc>());

    // Types in the index.
    let mut by_type: BTreeMap<String, usize> = BTreeMap::new();
    for sig in [b"NPC_", b"WEAP", b"QUST", b"INFO", b"DIAL", b"SCPT", b"STAT", b"REFR", b"ACHR", b"GMST"] {
        by_type.insert(String::from_utf8_lossy(sig).into_owned(), store.of_type(sig).count());
    }
    println!("by type: {by_type:?}");

    // 5x5 cells around (cx, cy).
    let t = Instant::now();
    let mut total_records = 0usize;
    let mut total_payload = 0usize;
    let mut bytes_read = 0u64;
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut found = 0;
    for dy in -2..=2 {
        for dx in -2..=2 {
            let Some(cell) = store.exterior_cell(world, cx + dx, cy + dy) else { continue };
            found += 1;
            let c = store.load_cell(cell).expect("load cell");
            bytes_read += c.bytes_read;
            total_records += c.records.len();
            for r in &c.records {
                total_payload += r.payload.len();
                *kinds.entry(String::from_utf8_lossy(&r.header.sig).into_owned()).or_default() += 1;
            }
        }
    }
    println!(
        "5x5 around ({cx},{cy}): {found} cells, {total_records} records, {:.2} MiB read, {:.2} MiB decompressed, {:.0} ms | {kinds:?}",
        bytes_read as f64 / 1048576.0,
        total_payload as f64 / 1048576.0,
        t.elapsed().as_secs_f64() * 1000.0
    );
    if let Some(cell) = store.exterior_cell(world, cx, cy) {
        let rec = store.read(&cell.record).expect("cell record");
        println!("centre cell {:08X} EDID {:?}, {} children spans", cell.form_id, rec.edid(), cell.children.len());
    }

    // Cache: every NPC_ twice.
    let npcs: Vec<u32> = store.of_type(b"NPC_").map(|l| l.form_id).collect();
    let t = Instant::now();
    for pass in 0..2 {
        for &id in &npcs {
            store.get(id).expect("read").expect("present");
        }
        let st = store.cache_stats();
        println!(
            "cache pass {pass}: {} NPC_ | entries {} | {:.2}/{:.0} MiB | hits {} misses {} evictions {} | {:.0} ms",
            npcs.len(),
            st.entries,
            st.bytes as f64 / 1048576.0,
            st.budget as f64 / 1048576.0,
            st.hits,
            st.misses,
            st.evictions,
            t.elapsed().as_secs_f64() * 1000.0
        );
    }
    if let Some(&first) = npcs.first() {
        let r = store.get(first).unwrap().unwrap();
        println!("first NPC_ {first:08X}: EDID {:?}", r.edid());
    }
}
