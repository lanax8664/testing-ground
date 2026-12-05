//! c-284: pack a worldspace's baked exterior cells into `<out>/<World>.vca` (VCA1, LZ4 per file).
//!   vca-pack <bake_dir> <World> [out_dir]
//! Only the runtime files of non-empty cells (vpak > 4 KiB) are packed; PC-only files are skipped.
use std::path::Path;

const EXT: [&str; 14] = ["vpak", "vcol", "spawn", "doors", "items", "npcs", "act1", "anm1", "idm1", "nav", "dyn", "containers", "pick", "rpt1"];

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 { eprintln!("usage: vca-pack <bake_dir> <World> [out_dir]"); std::process::exit(2); }
    let (src, world) = (Path::new(&args[1]), args[2].as_str());
    let out = Path::new(args.get(3).map(String::as_str).unwrap_or(&args[1]));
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
    let mut files = names.into_iter().map(|name| { let bytes = std::fs::read(src.join(&name)).expect("read cell file"); (name, bytes) });
    let path = out.join(format!("{world}.{}", cells::archive::EXTENSION));
    let (count, raw, stored) = cells::archive::write_archive(&path, &mut files).expect("write archive");
    println!("{}: {} cells, {count} files, {} MB raw -> {} MB stored ({:.0}%)",
        path.display(), cells.len(), raw >> 20, stored >> 20, stored as f64 * 100.0 / raw.max(1) as f64);
}
