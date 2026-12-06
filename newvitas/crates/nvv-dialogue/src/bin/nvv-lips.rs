//! nvv-lips: the lip sync of the dialogue voices for the Vita. For every voice file
//! `nvv-voices` cooks (every response of every line of the chosen plugins, in every voice
//! type that has a file for it), its `.lip` beside it in the archives (NVForever
//! docs/spec-notes/lipsync.md §1), read by NVForever's `fnv_voice::lip` and kept as
//! `nvv_cooked::lips` keeps it, keyed by the voice's own name (the FNV-1a hash of its
//! lower-case archive path), in `lips/lips.idx` and `lips/lips.000`, ...
//!
//! Usage: nvv-lips <Data dir> <cooked dir> [--only plugin,plugin] <plugin>...

use fnv_esm::{LoadOrder, Plugin};
use std::collections::HashMap;
use std::time::Instant;

fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let only: Option<Vec<String>> = args.iter().position(|a| a == "--only").map(|i| {
        let v = args.remove(i + 1);
        args.remove(i);
        v.split(',').map(|s| s.to_ascii_lowercase()).collect()
    });
    if args.len() < 3 {
        eprintln!("usage: nvv-lips <Data dir> <cooked dir> [--only plugin,...] <plugin>...");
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
    let mut infos: Vec<u32> = index.lines.keys().copied().collect();
    infos.sort_unstable();
    let mut cooked: HashMap<u64, Vec<u8>> = HashMap::new();
    let (mut voices, mut no_lip, mut bad, mut raw_bytes) = (0usize, 0usize, 0usize, 0u64);
    for info in infos {
        let Some(plugin) = index.plugin_of(info).map(str::to_ascii_lowercase) else { continue };
        if only.as_ref().is_some_and(|o| !o.contains(&plugin)) {
            continue;
        }
        for r in 0..index.lines[&info].responses.len() {
            for &vt in index.voice_types.keys() {
                let Some(path) = index.paths(info, r, vt).into_iter().find(|p| vfs.exists(p)) else { continue };
                voices += 1;
                let key = hash(&path.to_lowercase());
                if cooked.contains_key(&key) {
                    continue;
                }
                let Some(Ok(bytes)) = vfs.read(&fnv_voice::lip::lip_path(&path)) else {
                    no_lip += 1;
                    continue;
                };
                raw_bytes += bytes.len() as u64;
                match fnv_voice::lip::Lip::parse(&bytes) {
                    Ok(lip) => {
                        cooked.insert(key, nvv_cooked::lips::LipAnim::encode(lip.start_frame, &lip.frames));
                    }
                    Err(_) => bad += 1,
                }
            }
        }
    }
    let total: u64 = cooked.values().map(|b| b.len() as u64).sum();
    let n = cooked.len();
    let parts = nvv_cooked::lips::write_pack(&out_dir, cooked.into_iter().collect()).expect("lip pack");
    println!(
        "{voices} voice files: {n} lip animations ({:.1} MiB of .lip -> {:.1} MiB in {parts} parts), {no_lip} without a .lip, {bad} unreadable; {:.1} s",
        raw_bytes as f64 / 1048576.0,
        total as f64 / 1048576.0,
        t.elapsed().as_secs_f32()
    );
}
