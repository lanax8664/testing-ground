//! c-285: quest-tick cost on the PC with the baked quest pack, set up like vita-house.
//!   cargo run --release -p game --example quest_tick_bench -- <bake_dir> [seconds]
use std::time::Instant;
fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or("../logs/bake".into()));
    let seconds: f64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(60.0);
    let qpk = std::fs::read(dir.join("quests.qpk")).unwrap();
    let ct1 = std::fs::read(dir.join("cmdtable.ct1")).unwrap();
    let pack = game::qpack::Qpack::parse(&qpk).unwrap();
    let table = game::params::CommandTable::parse(&ct1).unwrap();
    let mut evaluator = game::operands::ScriptOperandEvaluator;
    let mut state = Box::new(game::host::GameState::with_capacity(table, 0x14, &mut evaluator, game::host::GameCapacity::whole_game()));
    game::qpack::install_quest_runtime(&mut state, &pack, &table).unwrap();
    if let Some(save) = std::env::args().nth(3) {
        let bytes = std::fs::read(&save).unwrap();
        let extra = game::save::load(&bytes, &mut state).unwrap();
        println!("save: cell {} level {} play {} s", extra.current_cell_name, extra.player_level, extra.play_time_seconds);
    }
    state.quest_script_profile = Some(Vec::new());
    let (dt, frames) = (1.0 / 30.0, (seconds * 30.0) as usize);
    let mut frame_us: Vec<u128> = Vec::with_capacity(frames);
    for _ in 0..frames {
        let started = Instant::now();
        state.tick(dt).unwrap();
        frame_us.push(started.elapsed().as_micros());
    }
    frame_us.sort();
    let pct = |p: f64| frame_us[((frame_us.len() - 1) as f64 * p) as usize];
    println!("frames={frames} tick µs p50={} p90={} p99={} max={}", pct(0.5), pct(0.9), pct(0.99), pct(1.0));
    let mut profile = state.quest_script_profile.take().unwrap();
    profile.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    let total: u64 = profile.iter().map(|e| e.1).sum();
    let delay = |id: u32| (0..pack.quest_count()).filter_map(|i| pack.quest(i)).find(|q| q.quest_id == id).map_or(-1.0, |q| q.processing_delay);
    println!("scripts run: {} quests, {} µs total", profile.len(), total);
    for (id, micros, runs) in profile.iter().take(15) {
        println!("{:>8} µs {:>5} runs {:>6.1} µs/run delay={:<5} {:08X} {}", micros, runs, *micros as f64 / *runs as f64, delay(*id), id, pack.quest_name(*id).unwrap_or("?"));
    }
}
