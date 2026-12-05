//! c-294: the opening on the PC like vita-house: New Game starts sCharGenQuest (VCG00), quest ticks at
//! 30 Hz, script SayTo lines picked from the speaker's DLG1 (Begin result at once, End after 1 s),
//! script menu requests as 1-s stand-in menus (RaceSexMenu = 1036). Prints stages + errors.
//!   cargo run --release -p game --example opening_flow -- <bake_dir> [seconds]
use game::conditions::World;
struct W<'a>(&'a game::quests::QuestLog);
impl World for W<'_> {
    fn quest_stage(&self, q: u32) -> u8 { self.0.get_stage(q).min(255) as u8 }
    fn quest_var(&self, _: u32, _: u32) -> f32 { 0.0 }
    fn actor_value(&self, _: u32, _: u32) -> f32 { 0.0 }
    fn item_count(&self, _: u32, _: u32) -> i32 { 0 }
    fn is_sex(&self, _: u32) -> u8 { 0 }
    fn in_cell(&self, _: u32, _: u32) -> bool { true }
    fn is_dead(&self, _: u32) -> bool { false }
    fn is_in_faction(&self, _: u32, _: u32) -> bool { false }
    fn random_percent(&self) -> f32 { 0.0 }
}
fn main() {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or("../logs/bake".into()));
    let seconds: f64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(120.0);
    let qpk = std::fs::read(dir.join("quests.qpk")).unwrap();
    let ct1 = std::fs::read(dir.join("cmdtable.ct1")).unwrap();
    let pack = game::qpack::Qpack::parse(&qpk).unwrap();
    let table = game::params::CommandTable::parse(&ct1).unwrap();
    let mut doc = game::dialogue::DialogueTable::new();
    doc.parse_dlg1(&std::fs::read(dir.join("DocMitchell.dialogue")).unwrap()).unwrap();
    let mut evaluator = game::operands::ScriptOperandEvaluator;
    let mut state = Box::new(game::host::GameState::with_capacity(table, 0x14, &mut evaluator, game::host::GameCapacity::whole_game()));
    game::qpack::install_quest_runtime(&mut state, &pack, &table).unwrap();
    if let Ok(hex) = std::env::var("DUMP_INFO") { dump_info(&pack, u32::from_str_radix(&hex, 16).unwrap()); return; }
    let mut say = game::dialogue::DialogueSession::new();
    println!("start VCG00 -> {}", state.start_quest(0x0010_2037));
    state.set_menu_mode_open(true);
    for _ in 0..65 { let _ = state.tick(0.01); }
    state.set_menu_mode_open(false);
    // c-296: trigger volumes of Doc's house + reference scripts; WALK=x,y,z;... sets the player path after stage 55.
    let mut triggers = game::triggers::TriggerSet::parse(&std::fs::read_to_string(dir.join("triggers.txt")).unwrap_or_default());
    triggers.set_cells(&[0x0010_3DF9]);
    let mut ref_scripts = game::object_scripts::ReferenceScripts::new();
    let mut events = Vec::new();
    let walk: Vec<[f32; 3]> = std::env::var("WALK").unwrap_or("1888,1834,7400".into()).split(';').filter_map(|p| { let v: Vec<f32> = p.split(',').filter_map(|x| x.parse().ok()).collect(); (v.len() == 3).then(|| [v[0], v[1], v[2]]) }).collect();
    let mut walk_at: Option<f64> = None;
    let mut activated = false;
    let mut stage60_at: Option<f64> = None;
    let dt = 1.0 / 30.0;
    let (mut t, mut line_end, mut menu_end) = (0.0f64, None::<(f64, u32, u32)>, None::<f64>);
    while t < seconds {
        if let Err(e) = state.tick(dt) { println!("t={t:.1} tick error {e:?}"); }
        let stage = state.quest(0x0010_4C1C).map_or(0, |q| q.current_stage);
        if stage >= 55 && walk_at.is_none() { walk_at = Some(t); }
        let player = match walk_at { Some(start) => walk[(((t - start) / 3.0) as usize).min(walk.len() - 1)], None => [1300.0, 1600.0, 7400.0] };
        events.clear();
        triggers.update(&[(0x14, player, 128.0)], &mut events);
        for v in triggers.active().map(|v| (v.reference, v.script_id)).collect::<Vec<_>>() {
            if let Err(e) = ref_scripts.run_event(&mut state, &pack, v.0, v.1, game::object_scripts::EVENT_GAME_MODE, None) { println!("t={t:.1} {e}"); }
        }
        for ev in events.clone() {
            if ev.event_id != game::object_scripts::EVENT_ON_TRIGGER { println!("t={t:.1} trigger {:08X} event {:#04x} actor {:08X}", ev.reference, ev.event_id, ev.actor); }
            if let Err(e) = ref_scripts.run_event(&mut state, &pack, ev.reference, ev.script_id, ev.event_id, Some(ev.actor)) { println!("t={t:.1} {e}"); }
        }
        // c-298: the player uses the Vit-o-matic Vigor Tester (REF 00104C13, SCPT 00104C03) once VCG01 is at 60
        // (ACTIVATE=0 skips it). The app does the same through the crosshair (pick kind 5 + .acti rows).
        if stage == 60 && stage60_at.is_none() { stage60_at = Some(t); }
        if stage == 60 && !activated && stage60_at.map_or(false, |s| t >= s + 3.0) && std::env::var("ACTIVATE").as_deref() != Ok("0") {
            activated = true;
            println!("t={t:.1} activate 00104C13 (Vigor Tester)");
            if let Some(q) = state.quest(0x0010_4C1C) { let o: Vec<String> = q.objectives[..q.objective_count].iter().map(|o| format!("{}{}{}", o.objective_id, if o.displayed {"d"} else {""}, if o.completed {"c"} else {""})).collect(); println!("t={t:.1} VCG01 objectives {}", o.join(" ")); }
            if let Err(e) = ref_scripts.run_event(&mut state, &pack, 0x0010_4C13, 0x0010_4C03, game::object_scripts::EVENT_ON_ACTIVATE, Some(0x14)) { println!("t={t:.1} {e}"); }
        }
        if let Some((end, info, speaker)) = line_end { if t >= end {
            line_end = None;
            if let Err(e) = game::info_run::run_info_result_script(&mut state, &pack, info, false, Some(speaker)) { println!("t={t:.1} END {e}"); }
        } }
        if line_end.is_none() { if let Some(r) = state.pop_say_request() {
            let world = W(&state.quests);
            match say.pick_say_info(&doc, &world, 0x14, doc.npc_form_id, r.topic_id) {
                Some(i) => {
                    let info = doc.infos[i].form_id;
                    println!("t={t:.1} say {:08X} topic {:08X} info {info:08X}", r.speaker_id, r.topic_id);
                    if let Err(e) = game::info_run::run_info_result_script(&mut state, &pack, info, true, Some(r.speaker_id)) { println!("t={t:.1} BEGIN {e}"); }
                    line_end = Some((t + 1.0, info, r.speaker_id));
                }
                None => println!("t={t:.1} say: no line topic {:08X}", r.topic_id),
            }
        } }
        if let Some(end) = menu_end { if t >= end { menu_end = None; state.set_open_menu_type(0); state.set_menu_mode_open(false); } }
        if menu_end.is_none() { if let Some(r) = state.pop_menu_request() {
            let ty = match r { game::host::MenuRequest::Race => 1036, game::host::MenuRequest::LoveTester { .. } => game::host::MENU_CLASS_LOVE_TESTER, _ => 0 };
            println!("t={t:.1} menu {r:?} ({ty})");
            state.set_menu_mode_open(true); state.set_open_menu_type(ty); menu_end = Some(t + 1.0);
        } }
        for (q, s) in state.take_stage_changes() { println!("t={t:.1} stage {q:08X} -> {s}"); }
        while let Some(e) = state.pop_quest_script_error() { println!("t={t:.1} quest error {:08X} {:?}", e.quest_id, e.error); }
        t += dt;
    }
}
#[allow(dead_code)]
fn dump_info(pack: &game::qpack::Qpack<'_>, id: u32) {
    let info = pack.info_scripts(id).unwrap();
    for (name, s) in [("begin", info.begin_script()), ("end", info.end_script())] {
        if let Some(s) = s {
            let refs: Vec<String> = (0..s.reference_count()).map(|i| format!("{:?}", s.reference_at(i))).collect();
            println!("{name}: code {} bytes refs {refs:?}", s.code().len());
            let c = s.code(); let mut i = 0; while i + 4 <= c.len() { if c[i] == 0x10 && c[i + 1] == 0 { println!("  BEGIN at {i}: event {:#04x}", u16::from_le_bytes([c[i + 4], c[i + 5]])); } i += 1; }
        } else { println!("{name}: none"); }
    }
}
