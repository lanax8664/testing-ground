//! nvv-voices: copies the game's dialogue voice files from the player's archives into the
//! cooked folder for the Vita, named as the Vita looks them up (`newvitas/src/gametalk.rs`):
//! `voice/xx/<FNV-1a of the lower-case archive path, 16 hex digits>.ogg` (`xx`: its low
//! byte), the file's bytes as they are. Every response of every line of the chosen plugins
//! in every voice type that has a file for it; files already there are kept.
//!
//! Usage: nvv-voices <Data dir> <cooked dir> [--dry] [--only plugin,plugin] <plugin>...
//! `--dry`: count and measure only. `--only`: just the lines of these plugins (default all).

use fnv_esm::{LoadOrder, Plugin};
use std::collections::BTreeMap;
use std::time::Instant;

fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let dry = if let Some(i) = args.iter().position(|a| a == "--dry") {
        args.remove(i);
        true
    } else {
        false
    };
    let only: Option<Vec<String>> = args.iter().position(|a| a == "--only").map(|i| {
        let v = args.remove(i + 1);
        args.remove(i);
        v.split(',').map(|s| s.to_ascii_lowercase()).collect()
    });
    if args.len() < 3 {
        eprintln!("usage: nvv-voices <Data dir> <cooked dir> [--dry] [--only plugin,...] <plugin>...");
        std::process::exit(2);
    }
    let t = Instant::now();
    let data = std::path::PathBuf::from(&args[0]);
    let out_dir = std::path::PathBuf::from(&args[1]);
    let names: Vec<&str> = args[2..].iter().map(|s| s.as_str()).collect();
    let plugins: Vec<Plugin> = names.iter().map(|n| Plugin::open(data.join(n)).expect("plugin")).collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let order = fnv_vfs::Vfs::archive_order(&data, &fnv_vfs::DEFAULT_ARCHIVE_LIST, &names);
    let vfs = fnv_vfs::Vfs::open(&data, &order).expect("archives");
    let index = fnv_voice::index::VoiceIndex::build(&lo);
    println!("{} lines, {} voice types, archives open in {:.1} s", index.lines.len(), index.voice_types.len(), t.elapsed().as_secs_f32());
    let mut per_plugin: BTreeMap<String, (usize, u64)> = BTreeMap::new();
    let (mut found, mut copied, mut bytes_new) = (0usize, 0usize, 0u64);
    let mut infos: Vec<u32> = index.lines.keys().copied().collect();
    infos.sort_unstable();
    for info in infos {
        let Some(plugin) = index.plugin_of(info).map(str::to_ascii_lowercase) else { continue };
        if only.as_ref().is_some_and(|o| !o.contains(&plugin)) {
            continue;
        }
        let n = index.lines[&info].responses.len();
        for r in 0..n {
            for &vt in index.voice_types.keys() {
                let Some(path) = index.paths(info, r, vt).into_iter().find(|p| vfs.exists(p)) else { continue };
                found += 1;
                let h = hash(&path.to_lowercase());
                let rel = format!("voice/{:02x}/{h:016x}.ogg", h & 0xFF);
                let dest = out_dir.join(&rel);
                let e = per_plugin.entry(plugin.clone()).or_default();
                e.0 += 1;
                if dest.exists() {
                    e.1 += dest.metadata().map_or(0, |m| m.len());
                    continue;
                }
                let Some(Ok(bytes)) = vfs.read(&path) else { continue };
                e.1 += bytes.len() as u64;
                bytes_new += bytes.len() as u64;
                copied += 1;
                if !dry {
                    std::fs::create_dir_all(dest.parent().unwrap()).expect("voice folder");
                    std::fs::write(&dest, &bytes).expect("voice file");
                }
            }
        }
    }
    for (p, (n, b)) in &per_plugin {
        println!("  {p:<28} {n:6} files {:8.1} MiB", *b as f64 / 1048576.0);
    }
    println!(
        "{found} voice files found; {copied} new ({:.1} MiB){}; {:.1} s",
        bytes_new as f64 / 1048576.0,
        if dry { " (dry run: nothing written)" } else { "" },
        t.elapsed().as_secs_f32()
    );
}
