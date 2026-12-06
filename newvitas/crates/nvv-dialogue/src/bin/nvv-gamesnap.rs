//! nvv-gamesnap: builds NVForever's game data on the PC (forms, references, game data from
//! the logic plugins, `tools/esm_logic.py`) and writes it as one snapshot file
//! (`fnv_snap`, every field) for the Vita, which has not the memory to build it (a 568 MiB
//! peak on the PC). Then reads the file back into fresh structures, starts a new game on
//! each and checks they agree (every placed actor's hostility and equipped weapon, the
//! player's actor values), reporting the file's size, the load's time and its heap.
//!
//! Usage: nvv-gamesnap <logic Data dir> <ESM schema dir> <out file> <plugin>...

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_sim::FormId;
use serde_json::Value;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            let now = LIVE.fetch_add(l.size(), Ordering::Relaxed) + l.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        LIVE.fetch_sub(l.size(), Ordering::Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, new) };
        if !q.is_null() {
            if new > l.size() {
                let now = LIVE.fetch_add(new - l.size(), Ordering::Relaxed) + new - l.size();
                PEAK.fetch_max(now, Ordering::Relaxed);
            } else {
                LIVE.fetch_sub(l.size() - new, Ordering::Relaxed);
            }
        }
        q
    }
}

#[global_allocator]
static A: Counting = Counting;

fn mib(b: usize) -> f64 {
    b as f64 / 1048576.0
}

/// What the snapshot holds.
type State = (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData);

/// A new game's answers to compare: each placed actor's hostility to the player and
/// equipped weapon, and the player's actor values 0..77.
fn probe(forms: &fnv_sim::FormStore, refs: &fnv_sim::RefTable, gd: &fnv_game::GameData) -> Vec<String> {
    let world = fnv_sim::World::new(forms, refs, fnv_sim::SimConfig { seed: 1, player_level: 1, ..Default::default() });
    let mut g = fnv_game::Game::new(gd, world, fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, ..Default::default() });
    g.new_game();
    let mut out = Vec::new();
    let ids: Vec<FormId> = refs.refs.iter().filter(|(_, r)| &r.sig == b"ACHR" || &r.sig == b"ACRE").map(|(id, _)| *id).collect();
    for id in ids {
        let h = g.hostility_reason(id, FormId::PLAYER_REF).map(|w| format!("{w:?}"));
        let w = g.weapon_equipped(id);
        out.push(format!("{:08X} {h:?} {w:?}", id.0));
    }
    for code in 0u16..77 {
        out.push(format!("av {code} {:?}", g.base_actor_value(FormId::PLAYER_REF, code)));
    }
    for _ in 0..90 {
        g.tick();
    }
    out
}

/// Drops from the snapshot what only building the game data reads: each script's source
/// text and its compiled bytes. The game runs the decoded program (`Compiled::program`);
/// the source and the bytes are read only while `GameData::build` decodes them and
/// compiles mods' source (`source_compile`), and by the PC's report tools. On the Vita
/// they were 8 MiB of a heap the game filled (out of memory walking into Goodsprings,
/// 2026-12-02).
fn slim(state: &mut State) {
    let (mut texts, mut bytes) = (0usize, 0usize);
    for c in &mut state.2.units {
        texts += c.unit.source.take().map_or(0, |s| s.len());
        bytes += std::mem::take(&mut c.unit.bytes).len();
    }
    println!("slimmed for the Vita: {:.1} MiB of script source and {:.1} MiB of compiled bytes left out", mib(texts), mib(bytes));
}

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 4 {
        eprintln!("usage: nvv-gamesnap <logic Data dir> <ESM schema dir> <out file> <plugin>...");
        std::process::exit(2);
    }
    let (data, schema_dir, out) = (std::path::PathBuf::from(&args[0]), std::path::PathBuf::from(&args[1]), std::path::PathBuf::from(&args[2]));
    let names: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();
    let t = Instant::now();
    let mut state: State = {
        let plugins: Vec<Plugin> = names.iter().map(|n| Plugin::open(data.join(n)).expect("plugin")).collect();
        let lo = LoadOrder::new(&plugins).expect("load order");
        let schema = Schema::load_dir(&schema_dir).expect("schema");
        let tp = schema_dir.join("..").join("script").join("functions.json");
        let fjson: Value = serde_json::from_str(&std::fs::read_to_string(&tp).expect("functions.json")).expect("functions.json");
        let table = fnv_script::FunctionTable::load_for_schema(&tp, &schema_dir).expect("function table");
        let forms = fnv_sim::FormStore::build(&lo, &schema);
        let refs = fnv_sim::RefTable::build(&lo, &schema);
        let gd = fnv_game::GameData::build(&lo, &schema, table, &fjson, &refs);
        (forms, refs, gd)
    };
    println!("built in {:.1} s, live {:.1} MiB, peak {:.1} MiB", t.elapsed().as_secs_f32(), mib(LIVE.load(Ordering::Relaxed)), mib(PEAK.load(Ordering::Relaxed)));
    slim(&mut state);
    let t = Instant::now();
    let bytes = fnv_snap::to_vec(&state);
    std::fs::write(&out, &bytes).expect("write snapshot");
    println!("snapshot: {:.1} MiB written in {:.1} s to {}", mib(bytes.len()), t.elapsed().as_secs_f32(), out.display());
    let before = probe(&state.0, &state.1, &state.2);
    drop(bytes);
    drop(state);

    // Read back as the Vita will: the file, then the structures (the file freed after).
    let base = LIVE.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    let t = Instant::now();
    // Streamed from the file a piece at a time (the Vita's way: the file is never whole in
    // memory).
    let loaded: State = fnv_snap::from_reader(std::fs::File::open(&out).expect("open snapshot")).expect("snapshot reads back");
    let peak = PEAK.load(Ordering::Relaxed) - base;
    println!(
        "read back (streamed) in {:.2} s: live {:.1} MiB, peak {:.1} MiB while reading",
        t.elapsed().as_secs_f32(),
        mib(LIVE.load(Ordering::Relaxed) - base),
        mib(peak)
    );
    let after = probe(&loaded.0, &loaded.1, &loaded.2);
    let differ = before.iter().zip(&after).filter(|(a, b)| a != b).count();
    println!("new game on the built and on the read-back data: {} answers, {differ} differ{}", before.len(), if before.len() != after.len() { " (lengths differ)" } else { "" });
    for (a, b) in before.iter().zip(&after).filter(|(a, b)| a != b).take(5) {
        println!("  built {a} / read back {b}");
    }
    if differ > 0 || before.len() != after.len() {
        std::process::exit(1);
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT pointing to cooked game.snap"]
fn original_quest_and_challenge_award_achievements_in_a_saved_game() {
    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("NVV_GAME_SNAPSHOT");
    let (forms, refs, data): State = fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    let cfg = fnv_game::GameConfig::default;
    let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
    let mut game = fnv_game::Game::new(&data, world, cfg());
    game.new_game();
    assert!(!game.player.achievements.contains(&31));
    assert!(game.set_stage(FormId(0x0010_4c1c), 200));
    assert!(game.player.achievements.contains(&31), "VCG01 stage 200 awards A31");

    let crafted = fnv_game::misc_stats::ITEMS_CRAFTED;
    assert!(!game.player.achievements.contains(&6));
    game.count_stat(crafted, 19.0);
    game.tick();
    assert!(!game.player.achievements.contains(&6));
    game.count_stat(crafted, 1.0);
    game.tick();
    assert!(game.player.achievements.contains(&6), "Crafty's original reward awards A06");

    let mojave = FormId(0x000d_a726);
    let markers = refs.refs.values().filter(|placed| {
        placed.map_marker.is_some() && placed.cell.and_then(|cell| refs.world_of(cell)) == Some(mojave)
    });
    for marker in markers.take(50) {
        assert!(game.player.found_markers.insert(marker.id));
        game.challenge_marker_found(marker.id);
    }
    game.tick();
    assert!(game.player.achievements.contains(&8), "the original discovery challenge awards A08");
    assert!(!game.player.achievements.contains(&9));

    let save = serde_json::to_vec(&game.snapshot()).unwrap();
    let snap: fnv_game::game::GameSnapshot = serde_json::from_slice(&save).unwrap();
    let world = fnv_sim::World::restore(&forms, &refs, &snap.sim).unwrap();
    let restored = fnv_game::Game::restore(&data, world, cfg(), &snap).unwrap();
    assert_eq!(restored.player.achievements, game.player.achievements);
}
