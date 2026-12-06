//! nvv-fosimport: an original game's save (`.fos`, from the player's own copy on the PC) as a
//! New Vitas save slot, to copy to the Vita (`ux0:data/newvitas/saves/<slot>`). The conversion
//! is `nvv_fos::import`, the same the Vita's main menu runs (IMPORT). The `.fos` is only read.
//!
//! Usage: nvv-fosimport <save.fos> <cooked dir> [--out <saves dir>] [--slot <n>] [--game <Fallout New Vegas dir>]
//!   --out   where the slot goes (default: <cooked dir>/../saves, as on the card)
//!   --slot  the manual save's number (default: the next free one)
//!   --game  the game's folder, for the plugins' sizes in the report (optional)

use std::path::PathBuf;

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("nvv-fosimport: {msg}");
    std::process::exit(1);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut pos = Vec::new();
    let (mut out, mut slot, mut game) = (None::<PathBuf>, None::<u32>, None::<PathBuf>);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--out" => out = it.next().map(PathBuf::from),
            "--slot" => slot = it.next().and_then(|s| s.parse().ok()),
            "--game" => game = it.next().map(PathBuf::from),
            _ => pos.push(a.clone()),
        }
    }
    if pos.len() != 2 {
        eprintln!("usage: nvv-fosimport <save.fos> <cooked dir> [--out <saves dir>] [--slot <n>] [--game <Fallout New Vegas dir>]");
        std::process::exit(2);
    }
    let (fos_path, cooked) = (PathBuf::from(&pos[0]), PathBuf::from(&pos[1]));
    let out = out.unwrap_or_else(|| cooked.join("..").join("saves"));
    let bytes = std::fs::read(&fos_path).unwrap_or_else(|e| fail(format!("{}: {e}", fos_path.display())));
    let cosave = std::fs::read(fos_path.with_extension("nvse")).ok();

    // The save's text (its player's name, the places) in the cook's code page.
    nvv_cooked::text::from_cooked(&cooked);
    let snap = cooked.join("game.snap");
    let t = std::time::Instant::now();
    let state: nvv_fos::State = fnv_snap::from_reader(std::fs::File::open(&snap).unwrap_or_else(|e| fail(format!("{}: {e} (cook the data first)", snap.display()))))
        .unwrap_or_else(|e| fail(format!("{}: {e:?}", snap.display())));
    println!("game data read in {:.1} s", t.elapsed().as_secs_f32());

    let size = |n: &str| game.as_ref().and_then(|g| std::fs::metadata(g.join("Data").join(n)).ok()).map_or(0, |m| m.len());
    let done = nvv_fos::import(&bytes, cosave.as_deref(), &state, &cooked, &out, slot, &size).unwrap_or_else(|e| fail(format!("{}: {e}", fos_path.display())));
    for l in &done.lines {
        println!("{l}");
    }
    println!("copy that folder to the Vita as ux0:data/newvitas/saves/{}", done.dir.file_name().and_then(|f| f.to_str()).unwrap_or("?"));
}
