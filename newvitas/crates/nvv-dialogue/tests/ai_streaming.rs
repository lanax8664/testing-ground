//! Exercise the Vita AI adapter on the host without linking Vita system calls.
fn now_us() -> u64 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    START.get_or_init(std::time::Instant::now).elapsed().as_micros() as u64
}

#[path = "../../../src/gameai.rs"]
mod gameai;

use fnv_sim::FormId;
use std::path::{Path, PathBuf};

#[test]
#[ignore = "requires NVV_COOKED pointing to the cooked game and navmesh"]
fn sunny_walks_to_the_gecko_lookout() {
    let cooked = PathBuf::from(std::env::var_os("NVV_COOKED").expect("cooked data"));
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        fnv_snap::from_reader(std::fs::File::open(cooked.join("game.snap")).unwrap()).unwrap();
    let forms = Box::leak(Box::new(forms));
    let refs = Box::leak(Box::new(refs));
    let data = Box::leak(Box::new(data));
    for blocked in [false, true] {
        check_sunny_route(&cooked, forms, refs, data, blocked);
    }
}

fn check_sunny_route(
    cooked: &Path,
    forms: &'static fnv_sim::FormStore,
    refs: &'static fnv_sim::RefTable,
    data: &'static fnv_game::GameData,
    blocked: bool,
) {
    let world = fnv_sim::World::new(forms, refs, Default::default());
    let cfg = fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, package_interval: Some(10.0), quest_scripts_per_frame: Some(16), ..Default::default() };
    let mut game = fnv_game::Game::new(data, world, cfg);
    let sunny = refs.by_edid("SunnyRef").unwrap();
    let quest = data.by_edid("VCG02").unwrap();
    let marker = |edid| refs.get(refs.by_edid(edid).unwrap()).unwrap();
    let bottles = marker("VCG02SunnyOutsideMarkerREF");
    let well = marker("VCG02SunnyWellMarker1");
    let lookout = marker("VCG02SunnySneakMarkerREF");
    let worldspace = refs.cell_world[&bottles.cell.unwrap()];
    game.new_game();
    game.set_stage(data.by_edid("VCG01").unwrap(), 200);
    game.run_info(FormId(0x0010_4e7e), Some(sunny), false).unwrap();
    game.run_info(FormId(0x0010_a1e4), Some(sunny), false).unwrap();
    game.run_info(FormId(0x0010_a1e6), Some(sunny), false).unwrap();
    game.set_actor_place(sunny, bottles.cell, bottles.pos, 0.0).unwrap();
    let player = FormId::PLAYER_REF;
    game.set_actor_place(player, bottles.cell, bottles.pos, 0.0).unwrap();
    game.player_entered(bottles.cell);
    game.close_all_menus();
    game.run_info(FormId(0x0010_a1e5), Some(sunny), false).unwrap();
    if blocked {
        let to_well = FormId(0x0010_a21b);
        assert_eq!(game.evaluate_package(sunny), Some(to_well));
        game.block_package(sunny, to_well, 1.0);
    }

    let mut ai = gameai::GameAi::load(cooked).expect("Vita navmesh");
    let player_cell = |p: [f32; 3]| fnv_world::cell_of(p[0], p[1]);
    let (cx, cy) = player_cell(bottles.pos);
    let area = gameai::Area::Ext(worldspace.0, cx, cy);
    let start = std::time::Instant::now();
    while !ai.want(area) {
        assert!(start.elapsed() < std::time::Duration::from_secs(10), "Vita nav area did not load");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let mut roster = [(sunny.0, bottles.pos, false)];
    eprintln!("blocked package in starting state: {blocked}. {}", ai.enter(&mut game, &roster, false).unwrap());
    let mut followed = false;
    let mut saw_greeting = false;
    let mut sneaked = false;
    let mut last = (None, 0);
    for _ in 0..30 * 160 {
        if game.menu == Some(fnv_game::game::menus::MESSAGE) {
            game.close_menu();
        }
        game.tick();
        let stage = game.quest(quest).stages_done.iter().copied().max().unwrap_or(0);
        if stage == 30 && !followed {
            game.set_actor_place(player, well.cell, well.pos, 0.0).unwrap();
            game.player_entered(well.cell);
            followed = true;
        }
        if let Some(talk) = &game.dialogue {
            saw_greeting |= talk.actor == sunny && talk.line.as_ref().is_some_and(|line| line.info == FormId(0x0010_a1ed));
        } else {
            let p = game.world.peek(player).unwrap().pos;
            let (px, py) = player_cell(p);
            if ai.want(gameai::Area::Ext(worldspace.0, px, py)) {
                roster[0].1 = ai.feet(sunny.0).unwrap().0;
                eprintln!("{}", ai.enter(&mut game, &roster, false).unwrap());
            }
            ai.step(&mut game, 1.0 / 30.0);
        }
        sneaked |= stage == 35 && game.sneaks(sunny);
        let pkg = game.extra.get(&sunny).and_then(|e| e.current_package);
        if (pkg, stage) != last {
            last = (pkg, stage);
            eprintln!("{:.1}s stage {stage}: {:?}, {:?}", game.time, pkg.map(|p| data.name(p)), ai.feet(sunny.0));
        }
        if stage >= 40 {
            break;
        }
        game.events.clear();
    }
    assert!(saw_greeting, "Sunny should explain how to approach the geckos");
    assert!(sneaked, "Sunny should use the original sneaking package after the greeting");
    assert!(game.quest(quest).objectives[&20].completed, "the original arrival script should complete the objective");
    let feet = ai.feet(sunny.0).unwrap().0;
    assert!(fnv_ai::goal::dist(feet, lookout.pos) < 128.0, "Sunny must reach the lookout: {feet:?}");
}
