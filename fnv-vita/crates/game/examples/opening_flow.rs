//! c-294: the opening on the PC like vita-house: New Game starts sCharGenQuest (VCG00), quest ticks at
//! 30 Hz, script SayTo lines picked from the speaker's DLG1 (Begin result at once, End after 1 s),
//! script menu requests as 1-s stand-in menus (RaceSexMenu = 1036). Prints stages + errors.
//!   cargo run --release -p game --example opening_flow -- <bake_dir> [seconds]
use game::conditions::World;
struct W<'a>(&'a game::quests::QuestLog);
impl World for W<'_> {
    fn quest_stage(&self, q: u32) -> u8 { self.0.get_stage(q).min(255) as u8 }
    fn quest_var(&self, q: u32, v: u32) -> f32 { self.0.get(q).map(|q| q.get_var(v as usize)).unwrap_or(0.0) } // c-356: as the app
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
    if std::env::var("GREETINGS").is_ok() { let tid = std::env::var("TOPIC").ok().and_then(|s| u32::from_str_radix(&s, 16).ok()).unwrap_or(0xC8); if let Some(t) = doc.find_topic_index(tid) { let tp = doc.topics[t]; for i in tp.info_start as usize..(tp.info_start + tp.info_count) as usize { let n = doc.infos[i]; println!("greeting info {:08X} quest {:08X} flags {:#x} ctda {}", n.form_id, n.quest_form_id, n.flags, n.ctda_count); } } return; }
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
    // c-356: TALK=1 → from VCG01 80 (Doc sat down) the player talks to Doc: first offered topic each turn
    // (PICK=2,0,1 picks menu slots in order), Begin+End results run, until the conversation ends.
    struct Said(Vec<u32>);
    impl game::dialogue::DialogueHooks for Said { fn on_info_said(&mut self, info: u32) { self.0.push(info); } }
    let talk = std::env::var("TALK").is_ok();
    let acti: Vec<(u32, u32)> = std::fs::read_to_string(dir.join("GSDocMitchellHouse.acti")).unwrap_or_default().lines().filter(|l| !l.starts_with('#')).filter_map(|l| { let mut p = l.split(' '); Some((u32::from_str_radix(p.next()?, 16).ok()?, u32::from_str_radix(p.next()?, 16).ok()?)) }).collect();
    let pkg_bytes = std::fs::read(dir.join("packages.pk1")).unwrap_or_default();
    let pkgs = game::packages::PackageTable::parse(&pkg_bytes).ok();
    let mut last_doc_pkg = 0u32;
    let mut last_dialogue_pkg = 0u32;
    let picks: Vec<usize> = std::env::var("PICK").unwrap_or_default().split(',').filter_map(|s| s.parse().ok()).collect();
    let mut pick_i = 0usize;
    let mut session = game::dialogue::DialogueSession::new();
    let mut talk_at: Option<f64> = None;
    let mut turns = 0usize;
    let mut seated = false;
    let mut exit_at: Option<f64> = None;
    let dt = 1.0 / 30.0;
    let (mut t, mut line_end, mut menu_end) = (0.0f64, None::<(f64, u32, u32)>, None::<f64>);
    while t < seconds {
        if let Err(e) = state.tick(dt) { println!("t={t:.1} tick error {e:?}"); }
        let stage = state.quest(0x0010_4C1C).map_or(0, |q| q.current_stage);
        if stage >= 55 && walk_at.is_none() { walk_at = Some(t); }
        let player = match walk_at { Some(start) => walk[(((t - start) / 3.0) as usize).min(walk.len() - 1)], None => [1300.0, 1600.0, 7400.0] };
        events.clear();
        // c-356: from 80 Doc sits in his exam chair (package + furniture: SIT=0 skips) and the player on the couch.
        let sit = (80..110).contains(&stage) && std::env::var("SIT").as_deref() != Ok("0");
        // c-359: from 110 (Doc walks to the exit) the player stands up and walks into GSDocMitchellExitTrigger (00107236, 2303,1605,7500).
        if stage >= 110 && seated { seated = false; let none = game::host::FurnitureState { sitting_state: 0, marker_id: 0, furniture_ref_id: 0, furniture_obj_id: 0 }; state.set_furniture_state(0x14, none); exit_at = Some(t); println!("t={t:.1} player stands up, walks to the exit"); }
        let player = match exit_at { Some(s) => { let k = ((t - s) / 4.0).min(1.0) as f32; [1295.9 + (2303.0 - 1295.9) * k, 1877.4 + (1605.0 - 1877.4) * k, 7426.5 + (7480.0 - 7426.5) * k] } None => player };
        if sit && !seated { seated = true;
            let fs = |r: u32, b: u32| game::host::FurnitureState { sitting_state: 3, marker_id: 11, furniture_ref_id: r, furniture_obj_id: b };
            state.set_furniture_state(0x0010_4C0F, fs(0x0010_55B8, 0x0006_B55D));
            state.set_furniture_state(0x14, fs(0x0010_3E55, 0x0012_429A));
            println!("t={t:.1} sit: Doc in DocMitchellChairREF, player on DocMitchellCouchREF");
        }
        let player = if sit { [1295.9, 1877.4, 7426.5] } else { player };
        let actors: Vec<(u32, [f32; 3], f32)> = if sit { vec![(0x14, player, 64.0), (0x0010_4C0F, [1185.3, 1945.0, 7426.4], 64.0)] } else { vec![(0x14, player, 128.0)] };
        triggers.update(&actors, &mut events);
        // c-359: script Activate requests → the reference's OnActivate (scripted activators from the cell's .acti sidecar).
        for (r, action, _) in std::mem::take(&mut state.activation_requests) {
            match acti.iter().find(|(ar, _)| *ar == r) {
                Some(&(_, sid)) => { println!("t={t:.1} activate {r:08X} (script {sid:08X}) by {action:08X}"); if let Err(e) = ref_scripts.run_event(&mut state, &pack, r, sid, game::object_scripts::EVENT_ON_ACTIVATE, Some(action)) { println!("t={t:.1} {e}"); } }
                None => println!("t={t:.1} activate {r:08X}: no scripted activator"),
            }
        }
        // c-359: message boxes: the harness presses BUTTON (default 0) for each ShowMessage (app: MessageMenu, to do).
        while let Some(m) = state.pop_hud_message() { if m.kind == game::host::MessageKind::ShowMessage { let b: i32 = std::env::var("BUTTON").ok().and_then(|s| s.parse().ok()).unwrap_or(0); println!("t={t:.1} message {:08X} -> button {b}", m.form_id); state.press_message_button(b); } }
        for &(r, sid) in &acti { if let Err(e) = ref_scripts.run_event(&mut state, &pack, r, sid, game::object_scripts::EVENT_GAME_MODE, None) { println!("t={t:.1} {e}"); } }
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

        if talk && stage >= 80 && line_end.is_none() && menu_end.is_none() && turns < 400 {
            if !session.active && talk_at.is_none() { if let Some(m) = state.pop_conversation_message() { println!("t={t:.1} conversation request {:?}", m.kind); talk_at = Some(t); } }
            if std::env::var("DOCPKG").is_ok() { let w = W(&state.quests); if let Some(p) = pkgs.as_ref().and_then(|p| p.active_package_for_ref(doc.npc_form_id, 0x0010_4C0F, 8.0, 0, &w)) { if last_doc_pkg != p.form_id { last_doc_pkg = p.form_id; println!("t={t:.1} doc package {:?}", pkgs.as_ref().unwrap().details(p.form_id)); } } }
            // c-359: Doc's Dialogue package (PKDT type 15, target = player) starts the conversation as in the app's npc_runtime.
            if !session.active && talk_at.is_none() { let w = W(&state.quests); if let Some(p) = pkgs.as_ref().and_then(|p| p.active_package_for_ref(doc.npc_form_id, 0x0010_4C0F, 8.0, 0, &w)) { if p.package_type == 15 && last_dialogue_pkg != p.form_id { last_dialogue_pkg = p.form_id; println!("t={t:.1} dialogue package {:08X}", p.form_id); talk_at = Some(t); } } }
            if talk_at.is_some_and(|at| t >= at) {
                let mut hooks = Said(Vec::new());
                let world = W(&state.quests);
                let progressed = if !session.active {
                    session.start_conversation(&doc, &world, &mut hooks, 0x14, doc.npc_form_id)
                } else if session.available_topic_count > 0 && !session.ended {
                    for s in 0..session.available_topic_count { println!("    menu {s}: {}", session.menu_label(&doc, s)); }
                    let slot = picks.get(pick_i).copied().unwrap_or(0).min(session.available_topic_count - 1);
                    pick_i += 1;
                    println!("t={t:.1} choose slot {slot}/{}: {}", session.available_topic_count, session.menu_label(&doc, slot));
                    session.choose_menu_slot(&doc, slot, &world, &mut hooks, 0x14, doc.npc_form_id)
                } else { false };
                for info in hooks.0 {
                    println!("t={t:.1} talk info {info:08X}");
                    if let Err(e) = game::info_run::run_info_result_script(&mut state, &pack, info, true, Some(0x0010_4C0F)) { println!("t={t:.1} BEGIN {e}"); }
                    if let Err(e) = game::info_run::run_info_result_script(&mut state, &pack, info, false, Some(0x0010_4C0F)) { println!("t={t:.1} END {e}"); }
                }
                // c-359: TCFU follow-ups play at once after the End script (DialogMenu / FindFollowupTopicInfo).
                loop {
                    let mut fh = Said(Vec::new());
                    if !session.follow_up(&doc, &W(&state.quests), &mut fh, 0x14, doc.npc_form_id) { break; }
                    for info in fh.0 {
                        println!("t={t:.1} follow-up info {info:08X}");
                        if let Err(e) = game::info_run::run_info_result_script(&mut state, &pack, info, true, Some(0x0010_4C0F)) { println!("t={t:.1} BEGIN {e}"); }
                        if let Err(e) = game::info_run::run_info_result_script(&mut state, &pack, info, false, Some(0x0010_4C0F)) { println!("t={t:.1} END {e}"); }
                    }
                }
                turns += 1;
                if !progressed || session.ended || session.available_topic_count == 0 {
                    println!("t={t:.1} conversation ends (progressed={progressed} ended={} topics={})", session.ended, session.available_topic_count);
                    { let old = std::mem::replace(&mut session, game::dialogue::DialogueSession::new()); session.carry_said_from(&old); }
                    talk_at = None;
                } else { talk_at = Some(t + 0.5); }
            }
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
        if std::env::var("LOCALS").is_ok() && ((t * 30.0) as u64) % 90 == 0 && stage >= 80 { println!("t={t:.1} couch {:?} chair {:?} doc_furn {:?} player_furn {:?}", ref_scripts.locals_of(0x0010_55B9), ref_scripts.locals_of(0x0010_5BCE), state.furniture_state(0x0010_4C0F).furniture_ref_id, state.furniture_state(0x14).furniture_ref_id); }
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
