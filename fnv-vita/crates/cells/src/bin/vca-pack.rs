//! c-284: pack a worldspace's baked exterior cells into `<out>/<World>.vca` (VCA1, LZ4 per file).
//!   vca-pack <bake_dir> <World> [out_dir]
//! Only the runtime files of non-empty cells (vpak > 4 KiB) are packed; PC-only files are skipped.
//! c-303: SPLIT (default) writes `<World>.<bx>_<by>.vca` parts of PART_CELLS² cells + `<World>.vcx`
//! (the part list); identical input gives identical part bytes, so a sync re-sends only changed parts.
//! `vca-pack <bake_dir> <World> [out_dir] single` writes the old one-file `<World>.vca`.
use std::path::Path;

const EXT: [&str; 18] = ["vpak", "vcol", "spawn", "doors", "items", "npcs", "act1", "anm1", "idm1", "nav", "dyn", "containers", "pick", "acti", "rpt1", "term", "furn", "refs"]; // c-361 furn

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 { eprintln!("usage: vca-pack <bake_dir> <World> [out_dir]"); std::process::exit(2); }
    let (src, world) = (Path::new(&args[1]), args[2].as_str());
    let out = Path::new(args.get(3).map(String::as_str).unwrap_or(&args[1]));
    // c-303: `vca-pack <bake_dir> --folder <name> [out_dir]` packs every file of <bake_dir>/<name> into
    // <out_dir>/<name>.vca (e.g. voice: 17k loose clips → one archive; the runtime reads voice/X through it).
    // c-304: `vca-pack <bake_dir> --interiors [out_dir]` packs interior cell files (not .fog: read loose) and
    // *.dialogue into `cells.<part>.vca` + `cells.vcx` (64 parts by name hash; one cell = one part).
    if world == "--interiors" {
        let out = Path::new(args.get(3).map(String::as_str).unwrap_or(&args[1]));
        let mut groups: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
        let mut names: Vec<String> = std::fs::read_dir(src).expect("read bake dir").flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| name.rsplit_once('.').map_or(false, |(_, ext)| ext == "dialogue" || EXT.contains(&ext)))
            .filter(|name| cells::archive::part_of(name).is_none())
            .collect();
        names.sort();
        for name in names { if let Some(part) = cells::archive::interior_part_of(&name) { groups.entry(part).or_default().push(name); } }
        let (mut raw_total, mut stored_total, mut files) = (0u64, 0u64, 0usize);
        for (part, members) in &groups {
            let path = out.join(format!("{}.{part}.{}", cells::archive::INTERIOR_BASE, cells::archive::EXTENSION));
            let (count, raw, stored) = cells::archive::write_archive(&path, &mut members.iter().cloned().map(|name| { let bytes = std::fs::read(src.join(&name)).expect("read file"); (name, bytes) })).expect("write part");
            raw_total += raw; stored_total += stored; files += count;
        }
        let list: String = groups.keys().map(|part| format!("{part}\n")).collect();
        std::fs::write(out.join(format!("{}.{}", cells::archive::INTERIOR_BASE, cells::archive::PART_LIST_EXTENSION)), list).expect("write part list");
        println!("interiors: {files} files in {} parts, {} MB raw -> {} MB stored", groups.len(), raw_total >> 20, stored_total >> 20);
        return;
    }
    if world == "--folder" {
        let name = args.get(3).expect("folder name");
        let out = Path::new(args.get(4).map(String::as_str).unwrap_or(&args[1]));
        let mut files: Vec<String> = std::fs::read_dir(src.join(name)).expect("read folder").flatten()
            .filter(|entry| entry.path().is_file()).filter_map(|entry| entry.file_name().into_string().ok()).collect();
        files.sort();
        let path = out.join(format!("{name}.{}", cells::archive::EXTENSION));
        let folder = src.join(name);
        let (count, raw, stored) = cells::archive::write_archive(&path, &mut files.into_iter().map(|f| { let bytes = std::fs::read(folder.join(&f)).expect("read file"); (f, bytes) })).expect("write archive");
        println!("{}: {count} files, {} MB raw -> {} MB stored", path.display(), raw >> 20, stored >> 20);
        return;
    }
    let mut cells: Vec<String> = std::fs::read_dir(src).expect("read bake dir").flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter_map(|name| name.strip_suffix(".vpak").map(str::to_owned))
        .filter(|base| cells::exterior_world(base) == Some(world))
        .filter(|base| std::fs::metadata(src.join(format!("{base}.vpak"))).map_or(false, |m| m.len() > 4096))
        .collect();
    cells.sort();
    let names: Vec<String> = cells.iter()
        .flat_map(|base| EXT.iter().map(move |ext| format!("{base}.{ext}")))
        .filter(|name| src.join(name).is_file())
        .collect();
    let read = |name: String| { let bytes = std::fs::read(src.join(&name)).expect("read cell file"); (name, bytes) };
    if args.get(4).map(String::as_str) != Some("single") {
        let mut groups: std::collections::BTreeMap<String, Vec<String>> = std::collections::BTreeMap::new();
        for name in names { groups.entry(cells::archive::part_of(&name).expect("cell file name")).or_default().push(name); }
        let (mut raw_total, mut stored_total) = (0u64, 0u64);
        for (part, members) in &groups {
            let path = out.join(format!("{world}.{part}.{}", cells::archive::EXTENSION));
            let (_, raw, stored) = cells::archive::write_archive(&path, &mut members.iter().cloned().map(read)).expect("write part");
            raw_total += raw; stored_total += stored;
        }
        let list: String = groups.keys().map(|part| format!("{part}\n")).collect();
        std::fs::write(out.join(format!("{world}.{}", cells::archive::PART_LIST_EXTENSION)), list).expect("write part list");
        println!("{world}: {} cells in {} parts, {} MB raw -> {} MB stored", cells.len(), groups.len(), raw_total >> 20, stored_total >> 20);
        return;
    }
    let mut files = names.into_iter().map(read);
    let path = out.join(format!("{world}.{}", cells::archive::EXTENSION));
    let (count, raw, stored) = cells::archive::write_archive(&path, &mut files).expect("write archive");
    println!("{}: {} cells, {count} files, {} MB raw -> {} MB stored ({:.0}%)",
        path.display(), cells.len(), raw >> 20, stored >> 20, stored as f64 * 100.0 / raw.max(1) as f64);
}
