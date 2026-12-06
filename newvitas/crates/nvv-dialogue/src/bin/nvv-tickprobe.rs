//! nvv-tickprobe: where NVForever's tick spends its time on a New Vitas save. Reads the cooked
//! `game.snap`, restores a save slot's `nvf.json` as the Vita does (`src/gamelayer.rs`), ticks
//! it and prints each section's share (`fnv_game::game::TICK_US`): the mean over all ticks
//! and the slow ticks one by one.
//!
//! Usage: nvv-tickprobe <cooked dir> <save slot dir> [ticks]

use fnv_game::game::TICK_US;
use std::sync::atomic::Ordering;
use std::time::Instant;

type State = (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData);

const NAMES: [(usize, &str); 10] = [
    (0, "before the quest scripts"),
    (1, "quest scripts"),
    (2, "references' scripts"),
    (5, "carried items' scripts"),
    (6, "side menu blocks"),
    (7, "loaded actors' effects"),
    (8, "effects, needs, speech"),
    (9, "dialogue"),
    (10, "packages"),
    (11, "image modifiers"),
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(cooked), Some(slot)) = (args.first(), args.get(1)) else {
        eprintln!("usage: nvv-tickprobe <cooked dir> <save slot dir> [ticks]");
        std::process::exit(2);
    };
    let ticks: usize = args.get(2).and_then(|t| t.parse().ok()).unwrap_or(900);
    let t = Instant::now();
    let file = std::fs::File::open(std::path::Path::new(cooked).join("game.snap")).expect("game.snap");
    let state: &'static State = Box::leak(Box::new(fnv_snap::from_reader::<State>(file).expect("game.snap reads")));
    println!("game.snap read in {:.1} s", t.elapsed().as_secs_f32());
    let bytes = std::fs::read(std::path::Path::new(slot).join("nvf.json")).expect("nvf.json");
    let snap: fnv_game::game::GameSnapshot = serde_json::from_slice(&bytes).expect("nvf.json parses");
    let cfg = fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, package_interval: Some(10.0), quest_scripts_per_frame: Some(16), ..Default::default() };
    let world = fnv_sim::World::restore(&state.0, &state.1, &snap.sim).expect("world restores");
    let mut g = fnv_game::Game::restore(&state.2, world, cfg, &snap).expect("game restores");
    println!("restored; {} quests running", g.quests.values().filter(|q| q.running).count());
    let mut sums = [0f64; 12];
    let mut slow = 0;
    let mut worst: Vec<(f32, usize, [u32; 12])> = Vec::new();
    let all = Instant::now();
    for f in 0..ticks {
        g.events.clear();
        let t0 = Instant::now();
        g.tick();
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        let v: [u32; 12] = std::array::from_fn(|k| TICK_US[k].load(Ordering::Relaxed));
        let mut prev = 0u32;
        for (k, _) in NAMES {
            let at = if v[k] == 0 { prev } else { v[k] };
            sums[k] += at.saturating_sub(prev) as f64;
            prev = at.max(prev);
        }
        if ms > 1.5 {
            slow += 1;
        }
        worst.push((ms, f, v));
    }
    println!("{ticks} ticks in {:.2} s ({:.2} ms a tick)", all.elapsed().as_secs_f32(), all.elapsed().as_secs_f32() * 1000.0 / ticks as f32);
    println!("mean per tick by section (ms):");
    for (k, n) in NAMES {
        println!("  {:>8.3}  {n}", sums[k] / ticks as f64 / 1000.0);
    }
    println!("ticks over 1.5 ms: {slow}");
    worst.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (ms, f, v) in worst.iter().take(12) {
        let mut prev = 0u32;
        let parts: Vec<String> = NAMES
            .iter()
            .filter_map(|(k, n)| {
                let at = if v[*k] == 0 { prev } else { v[*k] };
                let d = at.saturating_sub(prev);
                prev = at.max(prev);
                (d > 200).then(|| format!("{n} {:.1}", d as f32 / 1000.0))
            })
            .collect();
        println!("  tick {f}: {ms:.1} ms | {}", parts.join(", "));
    }
}
