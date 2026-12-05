//! c-292: the New Game quest flow on the PC, set up like vita-house: start sCharGenQuest (VCG00),
//! one MenuMode tick (loading screen), then GameMode ticks; prints every stage change.
//!   cargo run --release -p game --example new_game_flow -- <bake_dir> [seconds]
fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or("../logs/bake".into()));
    let seconds: f64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(30.0);
    let qpk = std::fs::read(dir.join("quests.qpk")).unwrap();
    let ct1 = std::fs::read(dir.join("cmdtable.ct1")).unwrap();
    let pack = game::qpack::Qpack::parse(&qpk).unwrap();
    let table = game::params::CommandTable::parse(&ct1).unwrap();
    let mut evaluator = game::operands::ScriptOperandEvaluator;
    let mut state = Box::new(game::host::GameState::with_capacity(table, 0x14, &mut evaluator, game::host::GameCapacity::whole_game()));
    game::qpack::install_quest_runtime(&mut state, &pack, &table).unwrap();
    let quest = 0x0010_2037;
    println!("start {quest:08X} -> {} timing={:?}", state.start_quest(quest), state.quest_script_timing(quest));
    state.quest_script_profile = Some(Vec::new());
    state.set_menu_mode_open(true);
    let delay = state.quest_script_timing(quest).map_or(0.0, |(_, d)| d);
    println!("menu tick({delay}) -> {:?}", state.tick(delay));
    for _ in 0..64 { let _ = state.tick(0.0); }
    println!("ran in menu tick: {:?}", state.quest_script_profile.take().unwrap().iter().map(|e| format!("{:08X}", e.0)).collect::<Vec<_>>());
    state.set_menu_mode_open(false);
    for (q, s) in state.take_stage_changes() { println!("stage {q:08X} -> {s}"); }
    while let Some(e) = state.pop_quest_script_error() { println!("script error {e:?}"); }
    state.quest_script_profile = Some(Vec::new());
    let dt = 1.0 / 30.0;
    let mut t = 0.0;
    while t < seconds {
        if let Err(error) = state.tick(dt) { println!("t={t:.1} tick error {error:?}"); }
        for (q, s) in state.take_stage_changes() { println!("t={t:.1} stage {q:08X} -> {s}"); }
        while let Some(e) = state.pop_quest_script_error() { println!("t={t:.1} script error {e:?}"); }
        t += dt;
    }
    println!("VCG00 runs in game mode: {:?}", state.quest_script_profile.as_ref().unwrap().iter().find(|e| e.0 == quest));
    // c-294: RaceSexMenu stand-in check: VCG01 at 36, menu 1036 open for 1 s -> MenuMode 1036 sets 40.
    if std::env::var_os("RACE").is_some() {
        state.quests.get_or_create(0x0010_4C1C).unwrap().current_stage = 36;
        state.set_menu_mode_open(true);
        state.set_open_menu_type(1036);
        for _ in 0..30 { let _ = state.tick(dt); }
        state.set_open_menu_type(0);
        state.set_menu_mode_open(false);
        for (q, s) in state.take_stage_changes() { println!("race: stage {q:08X} -> {s}"); }
        while let Some(e) = state.pop_quest_script_error() { println!("race: script error {e:?}"); }
    }
    println!("VCG00 stage={:?} VCG01 stage={:?}", state.quest(0x0010_2037).map(|q| q.current_stage), state.quest(0x0010_4C1C).map(|q| q.current_stage));
}
