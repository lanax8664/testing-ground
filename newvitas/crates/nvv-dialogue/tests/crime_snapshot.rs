//! Exercise the Vita's crime hooks on a cooked snapshot without modifying it.

#[path = "../../../src/gamecrime.rs"]
mod gamecrime;

use fnv_game::crime::{faction_flags, Kind, Note};
use fnv_game::detection::{Band, Settings, Situation};
use fnv_game::functions::{actor_value, reputation_hide, reputation_real, reputation_store};
use fnv_sim::FormId;

#[test]
#[ignore = "requires NVV_GAME_SNAPSHOT pointing to a cooked game.snap"]
fn ownership_witnesses_and_actual_reputation_changes() {
    let path = std::env::var_os("NVV_GAME_SNAPSHOT").expect("snapshot path");
    let (forms, refs, data): (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData) =
        fnv_snap::from_reader(std::fs::File::open(path).unwrap()).unwrap();
    let world = fnv_sim::World::new(&forms, &refs, Default::default());
    let mut game = fnv_game::Game::new(&data, world, Default::default());
    game.new_game();
    let player = FormId::PLAYER_REF;
    let karma = |g: &mut fnv_game::Game| actor_value(g, player, fnv_game::actor_values::KARMA).unwrap();
    let (&faction, &rep) = data.faction_reputations.iter().filter(|&(faction, rep)| {
        data.reputation_names.contains_key(rep) && data.reputations.get(rep).is_some_and(|&scale| scale > 1.0)
            && game.faction_flags(*faction) & (faction_flags::TRACK_CRIME | faction_flags::EVIL) == faction_flags::TRACK_CRIME
    }).min_by_key(|(&faction, _)| faction).expect("crime-tracking faction with a reputation");
    let item = data.ingestibles.keys().copied()
        .find(|&id| forms.get(id).is_some_and(|form| form.name.as_deref() == Some("Sunset Sarsaparilla")))
        .expect("Sunset Sarsaparilla");
    let container = refs.refs.values().find(|r| forms.sig(r.base).as_ref() == Some(b"CONT")).unwrap().base;
    let witness = refs.refs.values().find(|r| &r.sig == b"ACHR" && game.present(r.id) && !game.is_dead(r.id) && r.id != player).unwrap().id;
    let start_karma = karma(&mut game);
    let theft = game.crime_settings().stealing;
    let mut standing = gamecrime::Reputation::new(&game);

    let free = game.world.place(item, None, [0.0; 3], [0.0; 3], 1).unwrap();
    let owned = game.world.place(item, None, [0.0; 3], [0.0; 3], 1).unwrap();
    game.world.get(owned).unwrap().extra.owner = Some(faction);
    assert_eq!(gamecrime::activate(&mut game, free).unwrap()["result"], "picked_up");
    assert_eq!(karma(&mut game), start_karma);
    assert_eq!(gamecrime::activate(&mut game, owned).unwrap()["result"], "picked_up");
    assert_eq!(karma(&mut game), start_karma + theft);
    assert_eq!(reputation_real(&game, rep)[0], 0.0);

    let chest = game.world.place(container, None, [0.0; 3], [0.0; 3], 1).unwrap();
    game.world.get(chest).unwrap().extra.owner = Some(faction);
    game.world.add_item(chest, item, 2).unwrap();
    let stock = game.world.item_count(chest, item).unwrap();
    let settings = Settings::read(&game);
    let seen = game.detect(&settings, witness, player, &Situation { line_of_sight: true, in_view: true, light: 100.0, ..Default::default() }).0;
    assert_eq!(seen.band, Band::Detected);
    assert!(game.crime_witnesses().contains(&witness));
    assert_eq!(gamecrime::loot_move(&mut game, chest, player, item, stock), stock);
    assert_eq!(gamecrime::loot_move(&mut game, chest, player, item, stock), 0);
    assert_eq!(karma(&mut game), start_karma + theft * 2.0);
    let infamy = reputation_real(&game, rep)[0];
    assert!(infamy > 0.0);

    game.world.lock(chest, Some(0)).unwrap();
    let level = fnv_game::lockpick::Level::of(0);
    gamecrime::lock_opened(&mut game, chest, level, false);
    gamecrime::lock_opened(&mut game, chest, level, false);
    assert!(!game.world.lock_of(chest).unwrap().locked);
    assert_eq!(karma(&mut game), start_karma + theft * 3.0);
    assert!(game.crimes.take_notes().iter().any(|note| matches!(note, Note::Crime { kind: Kind::Lock, .. })));

    reputation_store(&mut game, rep, 1, 1.0);
    game.events.clear();
    let mut changes = Vec::new();
    standing.changes(&game, |id, axis, delta| changes.push((id, axis, delta)));
    assert_eq!(changes, [(rep, "infamy", infamy), (rep, "fame", 1.0)]);

    let before = game.player.reputation.clone();
    reputation_store(&mut game, rep, 1, 0.0);
    reputation_hide(&mut game, &before);
    standing.changes(&game, |_, _, _| panic!("disguise changed real reputation"));
    reputation_store(&mut game, rep, 0, 0.0);
    changes.clear();
    standing.changes(&game, |id, axis, delta| changes.push((id, axis, delta)));
    assert_eq!(changes, [(rep, "infamy", -infamy)]);

    let saved = game.snapshot();
    let world = fnv_sim::World::restore(&forms, &refs, &saved.sim).unwrap();
    let mut loaded = fnv_game::Game::restore(&data, world, Default::default(), &saved).unwrap();
    assert_eq!(karma(&mut loaded), start_karma + theft * 3.0);
    assert_eq!(reputation_real(&loaded, rep), [0.0, 1.0]);
    gamecrime::Reputation::new(&loaded).changes(&loaded, |_, _, _| panic!("loading produced a reputation notice"));
}
