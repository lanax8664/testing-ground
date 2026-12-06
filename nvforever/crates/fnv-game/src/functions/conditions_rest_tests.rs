//! The vanilla condition functions of `conditions_rest.rs`, asked as a mod's CTDA asks
//! them (`Game::condition_value`) and by name from a script: before, each read 0 as an
//! unhandled function.
use crate::common::*;
use crate::cond::{self, ParamTypes};
use crate::game::{GameConfig, RunCtx};
use crate::trace::EventKind;
use crate::{Game, GameData};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_script::vm::XVal;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use serde_json::{json, Value as Json};

const NPC_EVIL: FormId = FormId(0x900);
const NPC_MIXED: FormId = FormId(0x901);
const CREATURE: FormId = FormId(0x902);
const FACTION_EVIL: FormId = FormId(0x910);
const FACTION_GOOD: FormId = FormId(0x911);
const RACE_PLAYABLE: FormId = FormId(0x920);
const RACE_OTHER: FormId = FormId(0x921);
const CLASS_A: FormId = FormId(0x930);
const CLASS_B: FormId = FormId(0x931);
const CHALLENGE_LOCKED: FormId = FormId(0x940);
const CHALLENGE_OPEN: FormId = FormId(0x941);
const WEATHER: FormId = FormId(0x950);

/// The ten: opcode, name, CTDA parameter types (catalogue `xedit_param_types`).
const NINE: [(u16, &str, &[&str]); 10] = [
    (0x1084, "GetPCInFaction", &["ptFaction"]),
    (0x1081, "GetPCIsClass", &["ptClass"]),
    (0x1085, "SameFactionAsPC", &[]),
    (0x1086, "SameRaceAsPC", &[]),
    (0x102B, "SameRace", &["ptActor"]),
    (0x1139, "IsActorEvil", &[]),
    (0x10FE, "GetIsPlayableRace", &[]),
    (0x125F, "ChallengeLocked", &["ptChallenge"]),
    (0x1093, "GetWindSpeed", &[]),
    (0x10AC, "GetTalkedToPCParam", &["ptActor"]),
];

struct Fixture {
    data: GameData,
    forms: FormStore,
    refs: RefTable,
    catalogue: Json,
}

fn fixture() -> Fixture {
    let edid = |sig: &[u8; 4], id: FormId, name: &str| record(sig, 0, id.0, &[sub(b"EDID", z(name))]);
    let bytes = [
        tes4(),
        top(b"FACT", &[edid(b"FACT", FACTION_EVIL, "EvilFaction"), edid(b"FACT", FACTION_GOOD, "GoodFaction")].concat()),
        top(b"RACE", &[edid(b"RACE", RACE_PLAYABLE, "PlayableRace"), edid(b"RACE", RACE_OTHER, "OtherRace")].concat()),
        top(b"CLAS", &[edid(b"CLAS", CLASS_A, "ClassA"), edid(b"CLAS", CLASS_B, "ClassB")].concat()),
        top(
            b"NPC_",
            &[
                edid(b"NPC_", FormId::PLAYER_BASE, "Player"),
                edid(b"NPC_", NPC_EVIL, "EvilOne"),
                edid(b"NPC_", NPC_MIXED, "MixedOne"),
            ]
            .concat(),
        ),
        top(b"CREA", &edid(b"CREA", CREATURE, "Beast")),
        top(b"WTHR", &edid(b"WTHR", WEATHER, "Windy")),
    ]
    .concat();
    let plugins = vec![Plugin::parse(&bytes, "ConditionsRest.esm".into()).unwrap()];
    let lo = LoadOrder::new(&plugins).unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schema = Schema::load_dir(root.join("fnv")).unwrap();
    let path = root.join("script/functions.json");
    let catalogue: Json = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    let forms = FormStore::build(&lo, &schema);
    let refs = RefTable::build(&lo, &schema);
    let mut data = GameData::build(&lo, &schema, FunctionTable::load(&path).unwrap(), &catalogue, &refs);
    // FACT DATA flags bit 1, Evil (`GameData::faction_flags`).
    data.faction_flags.insert(FACTION_EVIL, 2);
    data.faction_flags.insert(FACTION_GOOD, 0);
    let challenge = |form: FormId, flags: u32| crate::challenges::ChallengeDef {
        form,
        kind: 0,
        threshold: 1,
        flags,
        interval: 0,
        value1: 0,
        value2: 0,
        value3: 0,
        form1: None,
        form2: None,
        name: None,
        description: None,
    };
    data.challenge_defs.insert(CHALLENGE_LOCKED, challenge(CHALLENGE_LOCKED, crate::challenges::START_DISABLED));
    data.challenge_defs.insert(CHALLENGE_OPEN, challenge(CHALLENGE_OPEN, 0));
    Fixture { data, forms, refs, catalogue }
}

fn game(f: &Fixture) -> Game<'_> {
    Game::new(&f.data, World::new(&f.forms, &f.refs, SimConfig::default()), GameConfig::default())
}

/// A CTDA of `opcode` `== 1` with raw parameters, read as the game reads one.
fn ctda(types: &ParamTypes, opcode: u16, p1: u32) -> cond::Condition {
    let v = json!({"type": 0, "function": opcode - 0x1000, "comparison_value_raw": 1.0f32.to_bits(), "parameter1_raw": p1, "parameter2_raw": 0});
    cond::parse(&v, types, &|local| Some(local)).unwrap()
}

/// `opcode` as a condition on `subject`, with no unhandled or failed call traced.
fn ask(g: &mut Game, types: &ParamTypes, opcode: u16, p1: u32, subject: FormId) -> f64 {
    let before = g.events.len();
    let v = g.condition_value(&ctda(types, opcode, p1), Some(subject), "test");
    assert!(
        !g.events[before..].iter().any(|e| matches!(e.kind, EventKind::Unhandled { .. } | EventKind::CallFailed { .. } | EventKind::Stub { .. })),
        "0x{opcode:04X}: {:?}",
        &g.events[before..]
    );
    v
}

fn join(g: &mut Game, actor: FormId, faction: FormId) {
    g.extra.entry(actor).or_default().factions.insert(faction, 0);
}

#[test]
fn the_ten_are_registered_under_their_catalogue_opcodes_and_condition_types() {
    let f = fixture();
    let types = ParamTypes::from_catalogue(&f.catalogue);
    for (op, name, want) in NINE {
        assert!(matches!(crate::functions::lookup(op), Some(crate::functions::Kind::Impl(_))), "{name} is not registered");
        assert_eq!(f.data.table.by_name(name), Some(op), "{name}'s opcode in the function table");
        let got = types.0.get(&(op - 0x1000)).unwrap_or_else(|| panic!("{name}: no condition parameter types"));
        assert_eq!(got, &want.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "{name}");
    }
}

#[test]
fn faction_and_class_conditions_follow_the_player() {
    let f = fixture();
    let types = ParamTypes::from_catalogue(&f.catalogue);
    let mut g = game(&f);
    let player = FormId::PLAYER_REF;
    assert_eq!(ask(&mut g, &types, 0x1084, FACTION_GOOD.0, NPC_EVIL), 0.0);
    join(&mut g, player, FACTION_GOOD);
    assert_eq!(ask(&mut g, &types, 0x1084, FACTION_GOOD.0, NPC_EVIL), 1.0, "GetPCInFaction");
    assert_eq!(ask(&mut g, &types, 0x1084, FACTION_EVIL.0, NPC_EVIL), 0.0);

    // SameFactionAsPC: the caller shares one of the player's factions.
    join(&mut g, NPC_EVIL, FACTION_EVIL);
    assert_eq!(ask(&mut g, &types, 0x1085, 0, NPC_EVIL), 0.0);
    join(&mut g, NPC_MIXED, FACTION_GOOD);
    assert_eq!(ask(&mut g, &types, 0x1085, 0, NPC_MIXED), 1.0, "SameFactionAsPC");

    // GetPCIsClass: the player's class (a SetClass on the player's base).
    g.forms.classes.insert(FormId::PLAYER_BASE, CLASS_A);
    assert_eq!(ask(&mut g, &types, 0x1081, CLASS_A.0, NPC_EVIL), 1.0, "GetPCIsClass");
    assert_eq!(ask(&mut g, &types, 0x1081, CLASS_B.0, NPC_EVIL), 0.0);
}

#[test]
fn race_conditions() {
    let f = fixture();
    let types = ParamTypes::from_catalogue(&f.catalogue);
    let mut g = game(&f);
    g.player.race = Some(RACE_PLAYABLE);
    g.extra.entry(NPC_EVIL).or_default().race = Some(RACE_PLAYABLE);
    g.extra.entry(NPC_MIXED).or_default().race = Some(RACE_OTHER);
    assert_eq!(ask(&mut g, &types, 0x1086, 0, NPC_EVIL), 1.0, "SameRaceAsPC");
    assert_eq!(ask(&mut g, &types, 0x1086, 0, NPC_MIXED), 0.0);
    assert_eq!(ask(&mut g, &types, 0x102B, NPC_EVIL.0, NPC_MIXED), 0.0, "SameRace");
    g.extra.entry(NPC_MIXED).or_default().race = Some(RACE_PLAYABLE);
    assert_eq!(ask(&mut g, &types, 0x102B, NPC_EVIL.0, NPC_MIXED), 1.0);
    // An actor with no race shares none.
    assert_eq!(ask(&mut g, &types, 0x102B, CREATURE.0, NPC_MIXED), 0.0);

    // GetIsPlayableRace: RACE DATA flags bit 0, a session SetRaceFlag included.
    assert_eq!(ask(&mut g, &types, 0x10FE, 0, NPC_EVIL), 0.0);
    g.field_overrides.insert((RACE_PLAYABLE, "DATA/flags".into()), XVal::Num(1.0));
    g.field_overrides.insert((RACE_OTHER, "DATA/flags".into()), XVal::Num(4.0));
    assert_eq!(ask(&mut g, &types, 0x10FE, 0, NPC_EVIL), 1.0, "GetIsPlayableRace");
    g.extra.entry(NPC_MIXED).or_default().race = Some(RACE_OTHER);
    assert_eq!(ask(&mut g, &types, 0x10FE, 0, NPC_MIXED), 0.0, "a child race's bit is not Playable");
}

#[test]
fn is_actor_evil_needs_only_evil_factions_and_a_person() {
    let f = fixture();
    let types = ParamTypes::from_catalogue(&f.catalogue);
    let mut g = game(&f);
    assert_eq!(ask(&mut g, &types, 0x1139, 0, NPC_EVIL), 0.0, "in no faction");
    join(&mut g, NPC_EVIL, FACTION_EVIL);
    assert_eq!(ask(&mut g, &types, 0x1139, 0, NPC_EVIL), 1.0, "IsActorEvil");
    join(&mut g, NPC_MIXED, FACTION_EVIL);
    join(&mut g, NPC_MIXED, FACTION_GOOD);
    assert_eq!(ask(&mut g, &types, 0x1139, 0, NPC_MIXED), 0.0, "one non-evil faction");
    join(&mut g, CREATURE, FACTION_EVIL);
    assert_eq!(ask(&mut g, &types, 0x1139, 0, CREATURE), 0.0, "creatures are never evil");
}

#[test]
fn challenge_locked_until_unlocked() {
    let f = fixture();
    let types = ParamTypes::from_catalogue(&f.catalogue);
    let mut g = game(&f);
    let p = FormId::PLAYER_REF;
    assert_eq!(ask(&mut g, &types, 0x125F, CHALLENGE_LOCKED.0, p), 1.0, "ChallengeLocked");
    assert_eq!(ask(&mut g, &types, 0x125F, CHALLENGE_OPEN.0, p), 0.0);
    g.player.challenges.entry(CHALLENGE_LOCKED).or_default().unlocked = true;
    assert_eq!(ask(&mut g, &types, 0x125F, CHALLENGE_LOCKED.0, p), 0.0);
}

#[test]
fn wind_speed_of_the_shown_weather() {
    let f = fixture();
    let types = ParamTypes::from_catalogue(&f.catalogue);
    let mut g = game(&f);
    let p = FormId::PLAYER_REF;
    assert_eq!(ask(&mut g, &types, 0x1093, 0, p), 0.0, "no weather");
    g.weather.shown = Some(WEATHER);
    g.field_overrides.insert((WEATHER, "DATA/wind_speed".into()), XVal::Num(51.0));
    assert!((ask(&mut g, &types, 0x1093, 0, p) - 0.2).abs() < 1e-9, "GetWindSpeed");
}

#[test]
fn a_script_calls_them_by_name() {
    let f = fixture();
    let mut g = game(&f);
    join(&mut g, FormId::PLAYER_REF, FACTION_GOOD);
    let out = g.run_query("Begin Function {}\nSetFunctionValue (GetPCInFaction GoodFaction)\nEnd\n", RunCtx::default()).unwrap();
    assert_eq!(out, XVal::Num(1.0));
    let out = g.run_query("Begin Function {}\nSetFunctionValue (ChallengeLocked 0x940)\nEnd\n", RunCtx::default());
    assert!(out.is_ok(), "{out:?}");
}

#[test]
fn talked_to_pc_param_and_the_unused_torch() {
    let f = fixture();
    let types = ParamTypes::from_catalogue(&f.catalogue);
    let mut g = game(&f);
    let p = FormId::PLAYER_REF;
    assert_eq!(ask(&mut g, &types, 0x10AC, NPC_EVIL.0, p), 0.0);
    g.extra.entry(NPC_EVIL).or_default().talked_to_pc = true;
    assert_eq!(ask(&mut g, &types, 0x10AC, NPC_EVIL.0, p), 1.0, "GetTalkedToPCParam");
    assert!(matches!(crate::functions::lookup(0x1066), Some(crate::functions::Kind::NoOp(_))), "IsTorchOut");
    assert_eq!(ask(&mut g, &types, 0x1066, 0, NPC_EVIL), 0.0);
}

/// The second batch (2026-12-02): opcode, name, CTDA parameter types.
const SECOND: [(u16, &str, &[&str]); 4] = [
    (0x122D, "GetActorsInHigh", &[]),
    (0x1112, "GetArmorRatingUpperBody", &[]),
    (0x1096, "IsContinuingPackagePCNear", &[]),
    (0x11B4, "GetDialogueEmotionValue", &[]),
];

#[test]
fn the_second_batch_is_registered_and_reads_zero_with_nothing_there() {
    // Their states are tested where the fixtures for them are: the loaded actors in
    // `nvse_gaps_proc_level_tests.rs`, worn armour in `tests/armo_overrides.rs`, packages
    // in `tests/package_choice.rs`.
    let f = fixture();
    let types = ParamTypes::from_catalogue(&f.catalogue);
    for (op, name, want) in SECOND {
        assert!(crate::functions::lookup(op).is_some(), "{name} is not registered");
        assert_eq!(f.data.table.by_name(name), Some(op), "{name}'s opcode in the function table");
        let got = types.0.get(&(op - 0x1000)).unwrap_or_else(|| panic!("{name}: no condition parameter types"));
        assert_eq!(got, &want.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "{name}");
    }
    assert!(matches!(crate::functions::lookup(0x11B4), Some(crate::functions::Kind::NoOp(_))), "GetDialogueEmotionValue");
    let mut g = game(&f);
    for (op, _, _) in SECOND {
        assert_eq!(ask(&mut g, &types, op, 0, NPC_EVIL), 0.0, "0x{op:04X}");
    }
}
