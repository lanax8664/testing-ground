//! Check the mission data and representative transitions in a locally cooked game.snap.

use fnv_game::game::{menus, GameConfig};
use fnv_game::trace::EventKind;

#[path = "../../../src/gamequestevents.rs"]
mod gamequestevents;

#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
fn fort_consoles_read_the_button_while_the_vita_menu_is_open() {
    use fnv_game::game::ActMode;
    use fnv_sim::FormId;

    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    for (script, cancel) in [(0x0012_5219, true), (0x0012_5219, false), (0x0012_af29, false)] {
        let world = fnv_sim::World::new(&forms, &refs, Default::default());
        let cfg = GameConfig { frame_seconds: 1.0 / 30.0, quest_scripts_per_frame: Some(16), ..Default::default() };
        let mut game = fnv_game::Game::new(&data, world, cfg);
        let console = refs.refs.values().find(|p| game.ref_script(p.id) == Some(FormId(script))).expect("placed console");
        let house = data.by_edid("VMQHouse2").unwrap();
        let upgraded = data.by_edid("VStoryEventSecuritronsFort").unwrap();
        let chip = data.by_edid("VPlatinumChip").unwrap();
        game.world.add_item(FormId::PLAYER_REF, chip, 1).unwrap();
        game.start_quest(house);
        game.set_objective(house, 30, Some(true), None);
        gamequestevents::player_pose(&mut game, console.pos, 0.0, console.cell, true);
        game.activate(FormId::PLAYER_REF, console.id, ActMode::Hand).unwrap();
        assert_eq!(game.menu, Some(menus::MESSAGE));
        let front = game.boxes[0];
        let mut pending = Some(gamequestevents::MenuAnswer::queue(&mut game, menus::MESSAGE, usize::from(!cancel)).unwrap());
        assert_eq!(game.boxes.first(), Some(&front));
        assert!(!game.quest(house).objectives[&30].completed);
        let now = game.time;
        gamequestevents::frame(&mut game, false, false, &mut pending);
        assert_eq!(game.time, now, "only MenuMode ran for the answer");
        assert!(!game.boxes.contains(&front));
        assert!(pending.is_none());
        if script == 0x0012_5219 {
            assert_eq!(game.quest(house).objectives[&30].completed, !cancel);
            assert_eq!(game.quest(house).objectives.get(&31).is_some_and(|o| o.displayed), !cancel);
        } else {
            assert_eq!(game.world.global(upgraded).unwrap(), 1.0);
            assert!(game.quest(house).objectives[&36].displayed);
        }
    }
}

#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
fn cell_arrival_and_credits_follow_the_original_script_events() {
    use fnv_game::runner::{apply_now, Action, Applier};
    use fnv_sim::FormId;

    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    let world = fnv_sim::World::new(&forms, &refs, Default::default());
    let cfg = GameConfig { frame_seconds: 1.0 / 30.0, quest_scripts_per_frame: Some(16), ..Default::default() };
    let mut game = fnv_game::Game::new(&data, world, cfg);
    let bunker = *refs.cell_edids.get("hiddenvalleybunker2").expect("Hidden Valley bunker");
    let ranger = refs.refs.values().find(|p| p.cell == Some(bunker) && game.ref_script(p.id) == Some(FormId(0x000a_cd54))).expect("Hidden Valley ranger");
    game.world.set_enabled(ranger.id, true).unwrap();
    let action: Action = serde_json::from_value(serde_json::json!({
        "op": "set_ref_var", "ref": format!("{}", ranger.id), "var": "FoughtBrotherhood", "value": 2
    })).unwrap();
    apply_now(&mut game, &mut Applier::default(), &action).unwrap();
    assert!(game.present(ranger.id));
    // OnLoad would disable the ranger if it still saw the player's previous cell.
    gamequestevents::player_pose(&mut game, ranger.pos, 0.0, Some(bunker), true);
    assert_eq!(game.world.peek(FormId::PLAYER_REF).unwrap().cell, Some(bunker));
    assert!(game.present(ranger.id), "OnLoad must see the player already in the bunker");

    let fade = data.by_edid("FadeToCreditsTimer").unwrap();
    game.close_all_menus();
    assert!(game.start_quest(fade));
    assert!(!gamequestevents::take_exit_game(&mut game));
    game.frames(400);
    assert!(gamequestevents::take_exit_game(&mut game), "the original ending script requested ExitGame");
    assert!(!gamequestevents::take_exit_game(&mut game), "the Vita consumes ExitGame once");
}

#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
fn quest_scripts_survive_cooking_and_advance_the_opening() {
    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    let mut attached = 0;
    let mut stage_scripts = 0;
    for quest in data.quests.values() {
        if let Some(script) = quest.script {
            let compiled = data.script(script).unwrap_or_else(|| panic!("{} has no script {script}", quest.form));
            assert_eq!(compiled.raw, 0, "{}", compiled.key());
            attached += 1;
        }
        for entry in quest.stages.values().flatten() {
            if let Some(unit) = entry.unit {
                let compiled = data.unit(unit);
                assert_eq!(compiled.raw, 0, "{}", compiled.key());
                stage_scripts += 1;
            }
        }
    }
    eprintln!("{} quests, {attached} attached quest scripts, {stage_scripts} stage scripts", data.quests.len());

    let world = fnv_sim::World::new(&forms, &refs, Default::default());
    let cfg = GameConfig { frame_seconds: 1.0 / 30.0, quest_scripts_per_frame: Some(16), ..Default::default() };
    let mut game = fnv_game::Game::new(&data, world, cfg);
    game.new_game();
    let quest = |name: &str| data.quests.values().find(|q| q.edid.as_deref() == Some(name)).unwrap().form;
    let intro = quest("VCG01");
    assert!(game.set_stage(intro, 10));
    assert_eq!(game.open_menu_code(), Some(menus::NAME));
    assert!(game.events.iter().any(|e| matches!(&e.kind, EventKind::StageSet { quest, stage: 10, entries } if *quest == intro && !entries.is_empty())));
    game.close_menu();
    assert!(game.set_stage(intro, 200));
    assert!(game.quest(intro).completed);
    assert!(game.quest(quest("VMQ01")).objectives[&10].displayed);

    let before = game.time;
    game.loading = true;
    game.frames(30);
    assert_eq!(game.time, before, "loading must hold GameMode time");
    game.loading = false;
    assert!(game.events.iter().all(|e| !matches!(&e.kind, EventKind::ScriptError { .. } | EventKind::Unhandled { .. })));

    // The full path includes dialogue results and the timer that advances the next quest.
    let input = serde_json::from_str(include_str!("../../../../nvforever/crates/fnv-game/walkthrough/intro.actions.json")).unwrap();
    let trace = fnv_game::runner::run(&data, &forms, &refs, &input).unwrap();
    for step in trace["steps"].as_array().unwrap() {
        assert!(step["error"].is_null(), "{step}");
    }
    let observation = |label: &str| trace["observations"].as_array().unwrap().iter().find(|o| o["label"] == label).unwrap();
    assert_eq!(observation("VCG01 at the end")["stage"], 200);
    assert_eq!(observation("VCG02 after VCG01")["stage"], 5);
}

/// The Vita's load order has all ten plugins; a chain is written for the plugins it names
/// (most: FalloutNV.esm alone or with one add-on). The other plugins' "loaded" boxes (the
/// add-ons', the pre-order packs') then show mid-chain: they are answered as a player
/// would (OK), which a chain for the shorter load order never does.
/// Its FormIDs (`0xMMxxxxxx`, MM the plugin's index in the chain's own `plugins`) are moved to
/// the Vita's load order, as NVForever's `batch.py` does for another load order.
fn longer_load_order(mut input: serde_json::Value) -> serde_json::Value {
    const VITA: [&str; 10] = ["FalloutNV.esm", "DeadMoney.esm", "HonestHearts.esm", "OldWorldBlues.esm", "LonesomeRoad.esm",
        "GunRunnersArsenal.esm", "ClassicPack.esm", "MercenaryPack.esm", "TribalPack.esm", "CaravanPack.esm"];
    let own: Vec<String> = input["plugins"].as_array().map(|p| p.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .filter(|p: &Vec<String>| !p.is_empty()).unwrap_or_else(|| vec!["FalloutNV.esm".into()]);
    let map: Vec<Option<u32>> = own.iter().map(|name| VITA.iter().position(|v| v.eq_ignore_ascii_case(name)).map(|i| i as u32)).collect();
    fn walk(v: &mut serde_json::Value, map: &[Option<u32>]) {
        match v {
            // Anywhere in the text: `0x01010131`, `scripted:0x01010131#2`.
            serde_json::Value::String(s) => {
                let mut out = String::with_capacity(s.len());
                let mut rest = s.as_str();
                while let Some(at) = rest.find("0x") {
                    out.push_str(&rest[..at]);
                    let hex = &rest[at + 2..];
                    let digits = hex.bytes().take_while(u8::is_ascii_hexdigit).count();
                    match (digits == 8).then(|| u32::from_str_radix(&hex[..8], 16).ok()).flatten() {
                        Some(id) => {
                            let to = map.get((id >> 24) as usize).copied().flatten().unwrap_or(id >> 24);
                            out.push_str(&format!("0x{:08X}", (to << 24) | (id & 0x00FF_FFFF)));
                            rest = &hex[8..];
                        }
                        None => {
                            out.push_str("0x");
                            rest = hex;
                        }
                    }
                }
                out.push_str(rest);
                *s = out;
            }
            serde_json::Value::Array(a) => a.iter_mut().for_each(|x| walk(x, map)),
            serde_json::Value::Object(o) => o.iter_mut().for_each(|(_, x)| walk(x, map)),
            _ => {}
        }
    }
    walk(&mut input, &map);
    input["answer_ok_boxes"] = serde_json::Value::Bool(true);
    input
}

/// One walkthrough (`NVV_WALK`, its file name without `.actions.json`): the messages and menus
/// in its trace, in order, and its first failing steps, to see what holds it.
#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT and NVV_WALK"]
fn walkthrough_detail() {
    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    let walk = std::env::var("NVV_WALK").expect("walkthrough name");
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../nvforever/crates/fnv-game/walkthrough").join(format!("{walk}.actions.json"));
    let input = serde_json::from_value(longer_load_order(serde_json::from_reader(std::fs::File::open(file).unwrap()).unwrap())).unwrap();
    let trace = fnv_game::runner::run(&data, &forms, &refs, &input).unwrap();
    for event in trace["events"].as_array().unwrap() {
        if matches!(event["kind"].as_str(), Some("message_shown" | "menu_opened" | "menu_closed")) {
            eprintln!("event: {event}");
        }
    }
    for (i, step) in trace["steps"].as_array().unwrap().iter().enumerate() {
        if !step["error"].is_null() {
            eprintln!("step {i}: {}", step["error"]);
        }
    }
}

#[test]
/// Result 2026-12-01 (game.snap of 2026-11-30, ten plugins): 221 chains, 197 pass; each of the
/// other 24 fails the same steps in NVForever's own `fnvtool script run` over the same ten
/// plugins (Caesar's and Daniel's topics, terminal 0x0014B270 entry 2), gi-blues-kieran only
/// because this test has no voice lengths (fnvtool `--no-voice-lengths` fails it the same).
#[ignore = "runs every vanilla NVForever walkthrough against a locally cooked game.snap"]
fn mission_walkthrough_coverage() {
    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../nvforever/crates/fnv-game/walkthrough");
    let mut cases: Vec<_> = std::fs::read_dir(root).unwrap().map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(".actions.json")).collect();
    cases.sort();
    assert!(!cases.is_empty());
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let (results, stages, issues) = std::thread::scope(|pool| {
        let jobs: Vec<_> = (0..workers).map(|worker| {
            let (cases, data, forms, refs) = (&cases, &data, &forms, &refs);
            pool.spawn(move || {
                let mut failures = Vec::new();
                let mut stages = std::collections::BTreeSet::new();
                let mut issues = std::collections::BTreeSet::new();
                for path in cases.iter().skip(worker).step_by(workers) {
                    let input = serde_json::from_value(longer_load_order(serde_json::from_reader(std::fs::File::open(path).unwrap()).unwrap())).unwrap();
                    let name = path.file_name().unwrap().to_string_lossy();
                    match fnv_game::runner::run(data, forms, refs, &input) {
                        Ok(trace) => {
                            for step in trace["steps"].as_array().unwrap() {
                                if let Some(error) = step["error"].as_str() {
                                    failures.push(format!("{name}: {error}"));
                                }
                            }
                            for event in trace["events"].as_array().unwrap() {
                                match event["kind"].as_str() {
                                    Some("stage_set") => {
                                        stages.insert((event["quest"].to_string(), event["stage"].as_i64().unwrap()));
                                    }
                                    Some("script_error" | "unhandled" | "skipped") => {
                                        issues.insert(format!("{name}: {} {}", event["kind"], event["unit"]));
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Err(error) => failures.push(format!("{name}: {error}")),
                    }
                }
                (failures, stages, issues)
            })
        }).collect();
        let mut results = Vec::new();
        let mut stages = std::collections::BTreeSet::new();
        let mut issues = std::collections::BTreeSet::new();
        for job in jobs {
            let (failed, reached, vm_issues) = job.join().unwrap();
            results.extend(failed);
            stages.extend(reached);
            issues.extend(vm_issues);
        }
        (results, stages, issues)
    });
    eprintln!("{} walkthroughs, {} distinct stage transitions, {} script issues", cases.len(), stages.len(), issues.len());
    for issue in issues.iter().take(25) {
        eprintln!("{issue}");
    }
    assert!(results.is_empty(), "{} failing actions:\n{}", results.len(), results.join("\n"));
}
