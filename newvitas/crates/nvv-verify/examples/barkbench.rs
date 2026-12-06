//! Times NVForever's choice of a Detection line (`Game::select_line`) for a few speakers,
//! on the PC with the cooked game.snap: the Vita's detection settle took up to 190 ms
//! when actors changed state (device log 2026-12-02).
//! Usage: cargo run --release -p nvv-verify --example barkbench -- cooked [speaker EDIDs…]

type State = (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData);

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().unwrap_or_else(|| "cooked".into()));
    let mut speakers: Vec<String> = args.collect();
    if speakers.is_empty() {
        speakers = ["VFreeformGoodspringsWell2Gecko1REF", "VERGSGecko1REF", "SunnyREF", "TrudyREF", "GSChetREF"].iter().map(|s| s.to_string()).collect();
    }
    let t = std::time::Instant::now();
    let state: State = fnv_snap::from_reader(std::fs::File::open(dir.join("game.snap")).expect("game.snap")).expect("read");
    let state: &'static State = Box::leak(Box::new(state));
    println!("snap read in {:.1} s", t.elapsed().as_secs_f32());
    let cfg = fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, package_interval: Some(10.0), quest_scripts_per_frame: Some(16), ..Default::default() };
    let world = fnv_sim::World::new(&state.0, &state.1, fnv_sim::SimConfig { seed: 1, player_level: 1, ..Default::default() });
    let mut g = fnv_game::Game::new(&state.2, world, cfg);
    g.new_game();
    let topics = ["NormalToAlert", "NormalToCombat", "AlertToCombat", "AlertToNormal", "CombatToNormal", "AlertIdle", "CombatToLost", "LostIdle"];
    for name in &speakers {
        let Some(speaker) = state.2.by_edid(name) else {
            println!("{name}: no such EDID");
            continue;
        };
        for topic in topics {
            let Some(tid) = state.2.by_edid(topic) else { continue };
            let lines = state.2.lines_tried(tid).len();
            let n = 20;
            let t = std::time::Instant::now();
            let mut said = None;
            for _ in 0..n {
                said = g.select_line(speaker, Some(fnv_sim::FormId::PLAYER_REF), tid);
            }
            let us = t.elapsed().as_secs_f64() * 1e6 / n as f64;
            println!("{name:40} {topic:15} {lines:5} lines  {us:9.0} us  -> {said:?}");
            if topic == "NormalToAlert" {
                let e = g.explain_topic(speaker, Some(fnv_sim::FormId::PLAYER_REF), tid);
                let mut why = std::collections::BTreeMap::<String, usize>::new();
                for l in &e.lines {
                    let k = match &l.verdict {
                        Ok(_) => "ok".to_string(),
                        Err(b) => format!("{b:?}").split(['(', ' ', '{']).next().unwrap_or("").to_string(),
                    };
                    *why.entry(k).or_default() += 1;
                }
                let quests: std::collections::BTreeSet<_> = e.lines.iter().filter_map(|l| l.quest).collect();
                println!("    why: {why:?}; {} quests", quests.len());
            }
        }
    }
}
