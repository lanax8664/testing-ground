//! The player's hotkeys 1-8 (`OtherState::hotkeys`, SetHotkeyItem's table) are kept by
//! the game's snapshot (`GameSnapshot::hotkeys`): a save and load gives them back, an
//! older save without them reads as all empty, and empty ones are left out of the JSON.

use fnv_esm::raw::{write_subrecords, Subrecord};
use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_game::game::{Game, GameConfig, GameSnapshot, RunCtx};
use fnv_game::GameData;
use fnv_script::vm::XVal;
use fnv_script::FunctionTable;
use fnv_sim::{FormId, FormStore, RefTable, SimConfig, World};
use std::path::PathBuf;

fn sub(sig: &[u8; 4], data: Vec<u8>) -> Subrecord {
    Subrecord { sig: *sig, data, extended: false }
}

fn z(s: &str) -> Vec<u8> {
    let mut v = s.as_bytes().to_vec();
    v.push(0);
    v
}

fn record(sig: &[u8; 4], flags: u32, fid: u32, subs: &[Subrecord]) -> Vec<u8> {
    let payload = write_subrecords(subs);
    [sig.as_slice(), &(payload.len() as u32).to_le_bytes(), &flags.to_le_bytes(), &fid.to_le_bytes(), &[0; 4], &15u16.to_le_bytes(), &[0; 2], &payload].concat()
}

fn group(label: [u8; 4], gtype: i32, body: &[u8]) -> Vec<u8> {
    [b"GRUP".as_slice(), &((24 + body.len()) as u32).to_le_bytes(), &label, &gtype.to_le_bytes(), &[0; 8], body].concat()
}

const CELL: u32 = 0x2001;

struct Fixture {
    forms: FormStore,
    refs: RefTable,
    data: GameData,
}

impl Fixture {
    fn build() -> Self {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas/fnv");
        let schema = Schema::load_dir(&dir).expect("load schemas");
        let hedr = [1.34f32.to_le_bytes(), 0i32.to_le_bytes(), 0x800u32.to_le_bytes()].concat();
        let tes4 = record(b"TES4", 1, 0, &[sub(b"HEDR", hedr)]);
        let cell = record(b"CELL", 0, CELL, &[sub(b"EDID", z("SynHotkeyCell")), sub(b"DATA", vec![1])]);
        let cells = group(*b"CELL", 0, &group(0i32.to_le_bytes(), 2, &group(0i32.to_le_bytes(), 3, &cell)));
        let bytes = [tes4, cells].concat();
        let plugins = [Plugin::parse(&bytes, "SynHotkeys.esm".into()).expect("parse plugin")];
        let lo = LoadOrder::new(&plugins).expect("load order");
        let fn_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas/script/functions.json");
        let fn_json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&fn_path).unwrap()).unwrap();
        let table = FunctionTable::load(&fn_path).expect("load functions.json");
        let forms = FormStore::build(&lo, &schema);
        let refs = RefTable::build(&lo, &schema);
        let data = GameData::build(&lo, &schema, table, &fn_json, &refs);
        Self { forms, refs, data }
    }

    fn game(&self) -> Game<'_> {
        let world = World::new(&self.forms, &self.refs, SimConfig::default());
        let mut g = Game::new(&self.data, world, GameConfig::default());
        g.player_entered(Some(FormId(CELL)));
        g
    }

    fn restore(&self, s: &GameSnapshot) -> Game<'_> {
        let world = World::new(&self.forms, &self.refs, SimConfig::default());
        Game::restore(&self.data, world, GameConfig::default(), s).expect("restore")
    }
}

fn hotkey_item(g: &mut Game<'_>, key: u32) -> u32 {
    let src = format!("Begin Function {{ }}\nSetFunctionValue (GetHotkeyItem {key})\nEnd\n");
    match g.run_query(&src, RunCtx::default()).unwrap() {
        XVal::Ref(r) => r,
        XVal::Num(x) => x as u32,
        other => panic!("unexpected result: {other:?}"),
    }
}

#[test]
fn hotkeys_come_back_after_a_save_and_load() {
    let fx = Fixture::build();
    let mut g = fx.game();
    g.other.hotkeys[0] = Some(FormId(0x0000_0CA0));
    g.other.hotkeys[7] = Some(FormId(0x0001_5169));
    let text = serde_json::to_string(&g.snapshot()).unwrap();
    let back: GameSnapshot = serde_json::from_str(&text).unwrap();
    let mut h = fx.restore(&back);
    assert_eq!(h.other.hotkeys[0], Some(FormId(0x0000_0CA0)));
    assert_eq!(h.other.hotkeys[7], Some(FormId(0x0001_5169)));
    assert!(h.other.hotkeys[1..7].iter().all(Option::is_none));
    // Scripts read the restored table (GetHotkeyItem's keys are 1-8).
    assert_eq!(hotkey_item(&mut h, 1), 0x0000_0CA0);
    assert_eq!(hotkey_item(&mut h, 8), 0x0001_5169);
}

#[test]
fn empty_hotkeys_are_left_out_and_older_saves_read_as_empty() {
    let fx = Fixture::build();
    let g = fx.game();
    let mut json = serde_json::to_value(g.snapshot()).unwrap();
    let obj = json.as_object_mut().unwrap();
    assert!(!obj.contains_key("hotkeys"), "all empty: not written");
    // A save written before the field: no `hotkeys` key at all.
    obj.remove("hotkeys");
    let back: GameSnapshot = serde_json::from_value(json).unwrap();
    assert!(back.hotkeys.iter().all(Option::is_none));
    assert!(fx.restore(&back).other.hotkeys.iter().all(Option::is_none));
}
