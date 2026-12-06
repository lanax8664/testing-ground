//! Check effects from a locally cooked snapshot without changing its data or a save.
use fnv_game::actor_values::HEALTH;
use fnv_sim::FormId;

#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
fn food_heals_when_the_simulation_advances() {
    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    for (name, doses, delayed) in [("Sunset Sarsaparilla", 2, true), ("Stimpak", 1, false)] {
        let player = FormId::PLAYER_REF;
        let food = data.ingestibles.keys().copied()
            .find(|&id| forms.get(id).and_then(|f| f.name.as_deref()) == Some(name))
            .unwrap_or_else(|| panic!("missing {name}"));
        let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig::default());
        let mut game = fnv_game::Game::new(&data, world, fnv_game::GameConfig {
            frame_seconds: 1.0 / 30.0, modal_message_boxes: false, answer_ok_boxes: true,
            ..Default::default()
        });
        game.new_game();
        for _ in 0..90 {
            game.tick();
        }
        game.world.add_item(player, food, doses).unwrap();
        game.hit(player, 110.0, Default::default());
        let start = game.actor_value_now(player, HEALTH);
        let mut duration = 0.0;
        let mut expected = 0.0;
        for n in 1..=doses {
            game.consume(player, food).unwrap();
            if delayed {
                let effect = game.effects.iter().find(|e| e.source == food && e.change.is_some_and(|c| c.code == HEALTH)).unwrap();
                if n == 1 {
                    duration = effect.duration;
                    expected = duration * effect.change.unwrap().amount;
                }
                assert_eq!(effect.duration, f64::from(n) * duration);
            }
        }
        assert_eq!(game.world.item_count(player, food).unwrap(), 0);
        let immediate = game.actor_value_now(player, HEALTH);
        for _ in 0..1_800 {
            game.tick();
        }
        let end = game.actor_value_now(player, HEALTH);
        eprintln!("{name} ({doses}): HP {start:.2} -> {immediate:.2} -> {end:.2}");
        if delayed {
            assert_eq!(immediate, start);
            assert!((end - start - f64::from(doses) * expected).abs() < 0.1, "the second dose should extend healing");
        } else {
            assert!(immediate > start && end == immediate);
        }
    }
}
