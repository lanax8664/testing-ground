//! nvv-openingprobe: a new game on the PC as the Vita starts one (`src/gamelayer.rs`, the
//! chargen quest started), ticked for some seconds; prints the quests running, the stages
//! set (quest events) and whether the given references are enabled. For the FO3 opening.
//!
//! Usage: nvv-openingprobe <cooked dir> <chargen quest edid> <seconds> [ref edid ...]

type State = (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(cooked), Some(cg), Some(secs)) = (args.first(), args.get(1), args.get(2).and_then(|s| s.parse::<f32>().ok())) else {
        eprintln!("usage: nvv-openingprobe <cooked dir> <chargen quest edid> <seconds> [ref edid ...]");
        std::process::exit(2);
    };
    let cooked = std::path::Path::new(cooked);
    nvv_cooked::text::from_cooked(cooked);
    let file = std::fs::File::open(cooked.join("game.snap")).expect("game.snap");
    let state: &'static State = Box::leak(Box::new(fnv_snap::from_reader::<State>(file).expect("game.snap reads")));
    let cfg = fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, package_interval: Some(10.0), quest_scripts_per_frame: Some(16), ..Default::default() };
    let world = fnv_sim::World::new(&state.0, &state.1, fnv_sim::SimConfig { seed: 1, player_level: 1, ..Default::default() });
    let mut g = fnv_game::Game::new(&state.2, world, cfg);
    g.new_game();
    let q = state.2.quests.iter().find(|(_, d)| d.edid.as_deref() == Some(cg.as_str())).map(|(id, _)| *id).expect("chargen quest");
    println!("chargen started: {}", g.start_chargen_quest(q));
    let refs: Vec<(String, Option<fnv_sim::FormId>)> = args[3..].iter().map(|e| (e.clone(), state.1.by_edid(e).or_else(|| g.data.by_edid(e)))).collect();
    let show = |g: &fnv_game::Game, at: f32| {
        for (e, id) in &refs {
            let en = id.map(|id| g.world.is_enabled(id));
            println!("  t={at:.0}s {e} {id:?}: enabled {en:?}");
        }
    };
    let running = |g: &fnv_game::Game| g.quests.iter().filter(|(_, s)| s.running).map(|(id, _)| g.data.name(*id)).collect::<Vec<_>>();
    println!("running at start ({}): {:?}", running(&g).len(), running(&g));
    show(&g, 0.0);
    let ticks = (secs * 30.0) as usize;
    for f in 0..ticks {
        g.events.clear();
        g.tick();
        for e in &g.events {
            let s = format!("{:?}", e.kind);
            if s.contains("Stage") || s.contains("Quest") || s.contains("Message") || s.contains("Combat") {
                println!("t={:.1}s {}", f as f32 / 30.0, s.chars().take(200).collect::<String>());
            }
        }
        if f % 300 == 299 {
            show(&g, f as f32 / 30.0);
        }
    }
    println!("running at end ({}): {:?}", running(&g).len(), running(&g));
}
