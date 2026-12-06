//! nvv-gamemem: how much heap NVForever's game layer holds after each step of starting a new
//! game (plugins read, load order, schemas, forms, references, game data, world, game), by a
//! counting allocator: what bringing the game layer to the Vita (381 MiB in all) has to fit.
//!
//! Usage: nvv-gamemem <Data dir> <ESM schema dir> <plugin>...

use fnv_esm::{LoadOrder, Plugin, Schema};
use serde_json::Value;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            let now = LIVE.fetch_add(l.size(), Ordering::Relaxed) + l.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        LIVE.fetch_sub(l.size(), Ordering::Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, new) };
        if !q.is_null() {
            if new > l.size() {
                let now = LIVE.fetch_add(new - l.size(), Ordering::Relaxed) + new - l.size();
                PEAK.fetch_max(now, Ordering::Relaxed);
            } else {
                LIVE.fetch_sub(l.size() - new, Ordering::Relaxed);
            }
        }
        q
    }
}

#[global_allocator]
static A: Counting = Counting;

fn mib(b: usize) -> f64 {
    b as f64 / 1048576.0
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("usage: nvv-gamemem <Data dir> <ESM schema dir> <plugin>...");
        std::process::exit(2);
    }
    let t = Instant::now();
    let mut last = 0usize;
    let mut step = |name: &str| {
        let live = LIVE.load(Ordering::Relaxed);
        println!(
            "{name:<34} live {:7.1} MiB  (+{:7.1})  peak {:7.1} MiB  at {:5.2} s",
            mib(live),
            mib(live) - mib(last),
            mib(PEAK.load(Ordering::Relaxed)),
            t.elapsed().as_secs_f32()
        );
        last = live;
    };
    let data = std::path::PathBuf::from(&args[0]);
    let schema_dir = std::path::PathBuf::from(&args[1]);
    let names: Vec<&str> = args[2..].iter().map(|s| s.as_str()).collect();
    let plugins: Vec<Plugin> = names.iter().map(|n| Plugin::open(data.join(n)).expect("plugin")).collect();
    step("plugins read");
    let lo = LoadOrder::new(&plugins).expect("load order");
    step("load order");
    let schema = Schema::load_dir(&schema_dir).expect("schema");
    step("ESM schema");
    let tp = schema_dir.join("..").join("script").join("functions.json");
    let fjson: Value = serde_json::from_str(&std::fs::read_to_string(&tp).expect("functions.json")).expect("functions.json");
    let table = fnv_script::FunctionTable::load_for_schema(&tp, &schema_dir).expect("function table");
    step("script function table");
    let forms = fnv_sim::FormStore::build(&lo, &schema);
    step("FormStore");
    let refs = fnv_sim::RefTable::build(&lo, &schema);
    step("RefTable");
    println!(
        "  {} references, PlacedRef {} bytes each in place ({:.1} MiB of the BTreeMap's values); {} by cell lists, {} Editor IDs",
        refs.refs.len(),
        std::mem::size_of::<fnv_sim::refs::PlacedRef>(),
        mib(refs.refs.len() * std::mem::size_of::<fnv_sim::refs::PlacedRef>()),
        refs.by_cell.len(),
        refs.edids.len()
    );
    fn lap(step: &str) {
        static LAST: AtomicUsize = AtomicUsize::new(0);
        let live = LIVE.load(Ordering::Relaxed);
        let before = LAST.swap(live, Ordering::Relaxed);
        println!("    GameData step {step:<48} live {:7.1} MiB (+{:6.1})", mib(live), mib(live) - mib(before));
    }
    let _ = fnv_game::data::BUILD_LAP_HOOK.set(lap);
    let gd = fnv_game::GameData::build(&lo, &schema, table, &fjson, &refs);
    step("GameData");
    println!(
        "  {} compiled script units, {} quests, {} dialogue lines (InfoDef {} bytes), {} topics, {} packages, {} messages, {} form overrides ({:.1} MiB raw)",
        gd.units.len(),
        gd.quests.len(),
        gd.infos.len(),
        std::mem::size_of::<fnv_game::data::InfoDef>(),
        gd.topic_defs.len(),
        gd.package_defs.len(),
        gd.messages.len(),
        gd.form_overrides.len(),
        mib(gd.form_overrides.values().map(|v| v.len()).sum::<usize>())
    );
    {
        let src: usize = gd.units.iter().map(|c| c.unit.source.as_ref().map_or(0, |t| t.capacity())).sum();
        let bytes: usize = gd.units.iter().map(|c| c.unit.bytes.capacity()).sum();
        let vars: usize = gd.units.iter().map(|c| c.unit.variables.len()).sum();
        let refs_n: usize = gd.units.iter().map(|c| c.unit.refs.len()).sum();
        let blocks: usize = gd.units.iter().map(|c| c.program.blocks.len()).sum();
        let top: usize = gd.units.iter().map(|c| c.program.top.len()).sum();
        let with_bytes = gd.units.iter().filter(|c| !c.unit.bytes.is_empty()).count();
        println!(
            "  units: source text {:.1} MiB, bytecode {:.1} MiB ({with_bytes} with bytecode), {vars} variables, {refs_n} reference slots, {blocks} blocks, {top} top statements; Compiled {} bytes, Stmt {} bytes",
            mib(src),
            mib(bytes),
            std::mem::size_of::<fnv_game::data::Compiled>(),
            std::mem::size_of::<fnv_script::ir::Stmt>()
        );
    }
    // The game runs on what was built: the plugins, their index, the schemas and the
    // functions' JSON go.
    drop(lo);
    drop(plugins);
    drop(schema);
    drop(fjson);
    step("plugins, index and schemas dropped");
    let world = fnv_sim::World::new(&forms, &refs, fnv_sim::SimConfig { seed: 1, player_level: 1, ..Default::default() });
    step("World");
    let mut g = fnv_game::Game::new(&gd, world, fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, ..Default::default() });
    step("Game");
    g.new_game();
    step("new game");
    let running: Vec<String> = g.quests.iter().filter(|(_, q)| q.running).map(|(id, q)| {
        let d = gd.quests.get(id);
        let shown = q.objectives.values().filter(|o| o.displayed).count();
        format!("{} ({:?}, {shown} objectives shown)", d.and_then(|d| d.name.clone()).unwrap_or_default(), d.and_then(|d| d.edid.clone()))
    }).collect();
    println!("  {} quests running after the new game: {:?}", running.len(), running.iter().take(12).collect::<Vec<_>>());
    if std::env::var("NVV_SKIP_CHARGEN").is_ok() {
        // Where New Vitas starts: VCG01's stage 200 (leaving Doc Mitchell's house).
        let vcg01 = gd.quests.iter().find(|(_, d)| d.edid.as_deref() == Some("VCG01")).map(|(id, _)| *id);
        if let Some(q) = vcg01 {
            let ok = g.set_stage(q, 200);
            for _ in 0..30 {
                g.tick();
            }
            println!("  VCG01 stage 200: {ok}");
        }
        for (id, st) in g.quests.iter().filter(|(_, s)| s.running || s.completed) {
            let shown: Vec<String> = st.objectives.iter().filter(|(_, o)| o.displayed).map(|(k, o)| format!("{k}{}", if o.completed { " done" } else { "" })).collect();
            if !shown.is_empty() {
                let d = gd.quests.get(id);
                println!("  quest {:?} {:?}: objectives shown {:?}", d.and_then(|d| d.edid.clone()), d.and_then(|d| d.name.clone()), shown);
            }
        }
    }
    if std::env::var("NVV_OPENING_PROBE").is_ok() {
        // As the Vita's New Game: the player at the opening's marker, VCG00 started, then
        // the opening played through with the first choice each time and the character
        // menus answered as the Vita's defaults would be.
        use fnv_game::chargen::{SpecialSheet, TagSheet, TraitSheet};
        use fnv_game::game::menus;
        use fnv_sim::FormId;
        let ctx = fnv_game::game::RunCtx { self_ref: Some(FormId::PLAYER_REF), action_ref: None, quest: None };
        println!("  moveto: {:?}", g.run_source("player.moveto VCG01PlayerStartMarkerREF", ctx));
        let q = |e: &str| gd.quests.iter().find(|(_, d)| d.edid.as_deref() == Some(e)).map(|(id, _)| *id);
        let vcg00 = q("VCG00").expect("VCG00");
        println!("  VCG00 started: {}", g.start_chargen_quest(vcg00));
        let cell = g.world.peek(FormId::PLAYER_REF).and_then(|p| p.cell);
        g.player_entered(cell);
        let stages = |g: &fnv_game::Game, e: &str| q(e).and_then(|id| g.quests.get(&id)).map(|s| (s.running, s.stages_done.iter().copied().collect::<Vec<_>>()));
        let mut last = String::new();
        let mut used = false;
        let mut race_frames = 0;
        let (mut sat, mut in_couch) = (false, false);
        for f in 0..30 * 400 {
            g.events.clear();
            g.tick();
            // The player walks to the Vit-o-matic once Doc asks (stage 55): into its trigger,
            // then uses it.
            if !used && stages(&g, "VCG01").is_some_and(|s| s.1.contains(&55)) && g.menu.is_none() && g.dialogue.is_none() {
                used = true;
                if let Ok(p) = g.world.get(FormId::PLAYER_REF) {
                    p.pos = [1888.0, 1835.0, 7400.0];
                }
                let t = FormId(0x00104C16);
                println!("  t {:.0}: into the Vigor Tester trigger: {}", f as f32 / 30.0, g.ref_event(t, fnv_game::game::event::ON_TRIGGER_ENTER, Some(fnv_script::vm::Value::Ref(FormId::PLAYER_REF.0)), Some(FormId::PLAYER_REF)));
                for _ in 0..30 {
                    g.tick();
                }
            }
            // Then uses the machine every 5 s until it answers (Doc shows its objective after
            // his line).
            if used && f % 150 == 0 && g.menu.is_none() && g.dialogue.is_none() && stages(&g, "VCG01").is_some_and(|s| s.1.contains(&60) && !s.1.contains(&65)) {
                println!("  t {:.0}: use the Vit-o-matic: {:?}", f as f32 / 30.0, g.activate(FormId::PLAYER_REF, FormId(0x00104C13), fnv_game::game::ActMode::Hand).map(|v| v.to_string().chars().take(80).collect::<String>()));
            }
            // After the S.P.E.C.I.A.L., the player walks about the house to where Doc waits:
            // near Doc for the rest.
            if f % 300 == 0 && stages(&g, "VCG01").is_some_and(|s| s.1.contains(&65)) && g.dialogue.is_none() && g.menu.is_none() {
                let doc = g.world.placed.by_edid("DocMitchellREF");
                if let Some(at) = doc.and_then(|d| g.world.peek(d)).map(|s| s.pos) {
                    if let Ok(p) = g.world.get(FormId::PLAYER_REF) {
                        p.pos = [at[0] + 60.0, at[1], at[2]];
                    }
                }
            }
            // "Have a seat on the couch" (stage 80, objective 40): as the Vita does it, the
            // player sits on the couch (GetSitting, IsCurrentFurnitureRef) inside its trigger,
            // and Doc, whose AI package takes him to his chair, is told seated there inside
            // the chair's trigger; both triggers' OnTrigger blocks run every frame.
            if stages(&g, "VCG01").is_some_and(|s| s.1.contains(&80)) && !stages(&g, "VCG01").is_some_and(|s| s.1.contains(&110)) {
                use fnv_game::game::{event, FurnitureUse};
                let doc = g.world.placed.by_edid("DocMitchellREF");
                if !sat {
                    sat = true;
                    if let Ok(p) = g.world.get(FormId::PLAYER_REF) {
                        p.pos = [1258.0, 1926.0, 7362.0];
                    }
                    g.set_furniture_use(FormId::PLAYER_REF, Some(FurnitureUse { reference: FormId(0x00103E55), marker_id: 14, state: 3 }));
                    if let Some(d) = doc {
                        if let Ok(s) = g.world.get(d) {
                            s.pos = [1212.0, 1923.0, 7361.0];
                        }
                        g.set_furniture_use(d, Some(FurnitureUse { reference: FormId(0x001055B8), marker_id: 0, state: 3 }));
                    }
                    println!("  t {:.0}: the player sits on the couch, Doc in his chair", f as f32 / 30.0);
                }
                let (couch, chair) = (FormId(0x001055B9), FormId(0x00105BCE));
                let ev = if f == 0 || !in_couch { event::ON_TRIGGER_ENTER } else { event::ON_TRIGGER };
                in_couch = true;
                g.trigger_frame(couch);
                let _ = g.ref_event(couch, ev, Some(fnv_script::vm::Value::Ref(FormId::PLAYER_REF.0)), Some(FormId::PLAYER_REF));
                if let Some(d) = doc {
                    g.trigger_frame(chair);
                    let _ = g.ref_event(chair, ev, Some(fnv_script::vm::Value::Ref(d.0)), Some(d));
                }
            }
            match g.menu {
                Some(menus::NAME) => {
                    fnv_game::chargen::apply_name(&mut g, "Courier");
                    println!("  t {:.0}: name menu answered", f as f32 / 30.0);
                    g.close_menu();
                }
                Some(menus::LOVE_TESTER) => {
                    let mut s = SpecialSheet::for_menu(&mut g);
                    for i in 0..7 {
                        while s.remaining() > 0 && s.raise(i) {}
                    }
                    s.apply(&mut g);
                    println!("  t {:.0}: S.P.E.C.I.A.L. {:?}", f as f32 / 30.0, s.values);
                    g.close_menu();
                }
                Some(menus::TAG_SKILLS) => {
                    let mut s = TagSheet::for_menu(&mut g);
                    for c in s.skills.clone().into_iter().take(3) {
                        s.toggle(c);
                    }
                    s.apply(&mut g);
                    println!("  t {:.0}: tag skills {:?}", f as f32 / 30.0, s.tagged);
                    g.close_menu();
                }
                Some(menus::TRAITS) => {
                    TraitSheet::of_player(&g).apply(&mut g);
                    println!("  t {:.0}: traits menu answered", f as f32 / 30.0);
                    g.close_menu();
                }
                Some(menus::RACE) => {
                    race_frames += 1;
                    if race_frames > 15 {
                        println!("  t {:.0}: race menu closed", f as f32 / 30.0);
                        g.close_menu();
                    }
                }
                Some(menus::MESSAGE) => {
                    if let Some(&front) = g.boxes.first() {
                        let asks = g.message_box.as_ref().is_some_and(|mb| mb.message == front && mb.buttons > 0);
                        println!("  t {:.0}: box {}", f as f32 / 30.0, g.data.name(front));
                        if asks {
                            let _ = g.press_button(0);
                        } else {
                            g.close_menu();
                        }
                    }
                }
                Some(m) if m != fnv_game::game::menus::DIALOGUE => {
                    println!("  t {:.0}: menu {m} closed", f as f32 / 30.0);
                    g.close_menu();
                }
                _ => {}
            }
            if let Some(d) = g.dialogue.as_ref() {
                if !d.choices.is_empty() && d.line.is_none() {
                    let texts: Vec<String> = g.dialogue_choices().iter().map(|ch| g.shown_choice_text(ch)).collect();
                    let card = FormId(0x001084B0);
                    println!("  t {:.0}: {} choices {:?} | card present {} swaps {:?} | Doc looks {:?}", f as f32 / 30.0, g.data.name(d.actor), texts.iter().take(4).collect::<Vec<_>>(), g.present(card), g.texture_swaps.by_ref.get(&card), g.world.placed.by_edid("DocMitchellREF").and_then(|doc| g.script_look(doc)).map(|l| l.target));
                    let _ = g.choose(0);
                }
            }
            if f % 900 == 0 {
                println!("  t {:.0}: GameHour {:?}", f as f32 / 30.0, g.world.forms.global_by_edid("GameHour").map(|x| x.1));
            }
            let now = format!("cell {:?} VCG00 {:?} VCG01 {:?} menu {:?} talking {}", g.world.peek(FormId::PLAYER_REF).and_then(|p| p.cell), stages(&g, "VCG00"), stages(&g, "VCG01"), g.menu, g.dialogue.is_some());
            if now != last {
                println!("  t {:.1}: {now}", f as f32 / 30.0);
                last = now;
            }
        }
        println!("  player name {:?}, VMQ01 {:?}", g.player.name, stages(&g, "VMQ01"));
        if let Ok(dir) = std::env::var("NVV_SCRIPT_DUMP") {
            let _ = std::fs::create_dir_all(&dir);
            for c in gd.units.iter() {
                // NVV_SCRIPT_GREP=a,b: the scripts naming any of these (any case) instead.
                let terms: Vec<String> = std::env::var("NVV_SCRIPT_GREP").ok().map(|v| v.split(',').map(|t| t.trim().to_ascii_lowercase()).filter(|t| !t.is_empty()).collect()).unwrap_or_default();
                let wanted = |s: &String| {
                    if terms.is_empty() {
                        s.contains("ShowLoveTesterMenu") || s.contains("VCG01") || s.to_ascii_lowercase().contains("vigortester")
                    } else {
                        let l = s.to_ascii_lowercase();
                        terms.iter().any(|t| l.contains(t.as_str()))
                    }
                };
                if let Some(src) = c.unit.source.as_ref().filter(|s| wanted(s)) {
                    let name = format!("{:?}", c.key()).chars().filter(|ch| ch.is_ascii_alphanumeric()).collect::<String>();
                    let _ = std::fs::write(format!("{dir}/{name}.txt"), src);
                }
            }
        }
    }
    if std::env::var("NVV_TALK_PROBE").is_ok() {
        use fnv_sim::FormId;
        println!("  menu after the new game: {:?}, in_menu {}", g.menu, g.in_menu());
        // As on the Vita: the player enters Goodsprings' cells and walks about.
        for (k, cell) in [0x000DAEBBu32, 0x000DAEB9, 0x000DAEBB].iter().enumerate() {
            g.player_entered(Some(FormId(*cell)));
            for f in 0..30 * 8 {
                g.tick();
                if g.menu.is_some() && f % 30 == 0 {
                    println!("  cell {cell:08X} pass {k}: menu {:?}, box {:?}, tutorial {:?}", g.menu, g.message_box.as_ref().map(|m| (g.data.name(m.message), m.buttons)), g.tutorial.iter().map(|t| g.data.name(*t)).collect::<Vec<_>>());
                }
            }
        }
        println!("  menu after walking: {:?}", g.menu);
        // Press OK on each box, as the Vita does, and count what comes back.
        let mut seen: std::collections::BTreeMap<String, u32> = Default::default();
        let mut errors: std::collections::BTreeMap<String, u32> = Default::default();
        for _ in 0..30 * 30 {
            if g.menu == Some(1001) {
                if let Some(&front) = g.boxes.first() {
                    *seen.entry(g.data.name(front)).or_default() += 1;
                    let asks = g.message_box.as_ref().is_some_and(|mb| mb.message == front && mb.buttons > 0);
                    if asks {
                        let _ = g.press_button(0);
                    } else {
                        g.close_menu();
                    }
                }
            }
            g.events.clear();
            g.tick();
            for e in &g.events {
                if let fnv_game::trace::EventKind::ScriptError { unit, error } = &e.kind {
                    *errors.entry(format!("{unit}: {error}")).or_default() += 1;
                }
            }
        }
        for (e, n) in errors.iter().take(12) {
            println!("  script error x{n}: {}", e.chars().take(300).collect::<String>());
        }
        println!("  OWB quest stage 10 done: {:?}", gd.quests.iter().find(|(_, d)| d.edid.as_deref() == Some("NVDLC03MQ00")).and_then(|(id, _)| g.quests.get(id)).map(|q| q.stages_done.clone()));
        println!("  boxes pressed in 30 s: {:?}; menu now {:?}", seen, g.menu);
        // The scripts that show the OWB box.
        if let Some(m) = g.data.messages.keys().copied().find(|m| g.data.name(*m) == "NVDLC03LoadMessage02") {
            let edid = g.data.name(m);
            println!("  message {edid}");
            for c in gd.units.iter() {
                if let Some(src) = c.unit.source.as_ref().filter(|s| s.contains(&edid)) {
                    let flat: String = src.lines().map(|l| l.trim()).filter(|l| !l.is_empty() && !l.starts_with(';')).collect::<Vec<_>>().join(" | ");
                    println!("  script {:?}: {} chars", c.key(), flat.len());
                    let _ = std::fs::write(std::env::var("NVV_SCRIPT_OUT").unwrap_or_else(|_| "script.txt".into()), src);
                }
            }
        }
        let pete = refs.refs.values().find(|r| r.edid.as_deref() == Some("EasyPeteRef")).map(|r| r.id).expect("pete");
        let at = g.world.peek(pete).map(|s| s.pos);
        if let (Ok(p), Some(at)) = (g.world.get(FormId::PLAYER_REF), at) {
            p.pos = at;
        }
        println!("  start: {:?}", g.start_dialogue(pete, None));
        for f in 0..30 * 20 {
            g.tick();
            if f % 30 == 0 {
                let c = g.dialogue.as_ref();
                println!("  t {:2} s: menu {:?}, line {:?}, choices {}", f / 30, g.menu, c.and_then(|c| c.line.as_ref()).map(|l| (l.response, (l.remaining * 10.0).round() / 10.0)), c.map_or(0, |c| c.choices.len()));
                if c.is_some_and(|c| !c.choices.is_empty()) {
                    let texts: Vec<String> = g.dialogue_choices().iter().map(|ch| g.shown_choice_text(ch)).collect();
                    println!("    choices: {:?}", texts);
                    println!("    choose 0: {:?}", g.choose(0));
                }
            }
        }
    }
    if std::env::var("NVV_PHASE_PROBE").is_ok() {
        use fnv_sim::FormId;
        let by_name = |n: &str| refs.refs.values().filter(|r| &r.sig == b"ACHR" || &r.sig == b"ACRE").find(|r| g.world.forms.get(r.base).and_then(|f| f.name.as_deref()) == Some(n)).map(|r| r.id);
        for n in ["Cheyenne", "Sunny Smiles", "Chet", "Trudy"] {
            if let Some(r) = by_name(n) {
                println!("  {n} {r}: would attack the player {}", g.would_attack(r, FormId::PLAYER_REF));
            }
        }
        let vendors = std::fs::read_to_string("cooked/actors/vendors.txt").unwrap_or_default();
        if let Some(chet) = by_name("Chet") {
            let c = vendors.lines().find_map(|l| { let (a, c) = l.split_once(' ')?; (u32::from_str_radix(a, 16).ok()? == chet.0).then(|| u32::from_str_radix(c.trim(), 16).ok()).flatten() });
            println!("  Chet's container: {:?}", c.map(|c| format!("{c:08X}")));
            if let Some(c) = c {
                let forms = g.world.forms;
                let items: Vec<String> = g.world.inventory_mut(FormId(c)).map(|i| i.iter().take(12).map(|(id, n)| format!("{}x{n}", forms.get(id).and_then(|f| f.name.clone()).unwrap_or_default())).collect()).unwrap_or_default();
                println!("  Chet sells: {:?}", items);
            }
        }
        println!("  barter skill {}, buy base {}, sell base {}", g.actor_value_now(FormId::PLAYER_REF, fnv_game::actor_values::BARTER), g.setting_number("fBarterBuyBase", -1.0), g.setting_number("fBarterSellBase", -1.0));
        let terms = std::fs::read_to_string("cooked/actors/terminals.txt").unwrap_or_default();
        for l in terms.lines().take(6) {
            let Some(r) = l.split_whitespace().next().and_then(|h| u32::from_str_radix(h, 16).ok()) else { continue };
            let base = g.world.get(FormId(r)).map(|s| s.base);
            if let Ok(base) = base {
                let sci = fnv_game::terminal::science(&mut g);
                let o = fnv_game::terminal::opening(&mut g, FormId(r), base, sci);
                let n = fnv_game::terminal::items(&mut g, FormId(r), base).len();
                println!("  terminal {}: {:?}, {n} items", l.split_whitespace().last().unwrap_or(""), o.map(|o| format!("{o:?}")));
            }
        }
    }
    if std::env::var("NVV_ITEMS_PROBE").is_ok() {
        use fnv_sim::FormId;
        let p = FormId::PLAYER_REF;
        let show = |g: &fnv_game::Game, label: &str| {
            let inv = g.world.peek(p).and_then(|s| s.inventory.as_ref());
            let eq = inv.map(|i| i.equipped()).unwrap_or_default();
            let items: Vec<String> = inv.map(|i| i.iter().map(|(id, n)| format!("{}x{n}{}", g.world.forms.get(id).and_then(|f| f.name.clone()).unwrap_or_else(|| g.data.name(id)), if eq.contains(&id) { "*" } else { "" })).collect()).unwrap_or_default();
            println!("  {label}: {} items: {:?}", items.len(), items);
        };
        show(&g, "player inventory after VCG01 200");
        let stim = FormId(0x0001_5169);
        let _ = g.world.add_item(p, stim, 2);
        let rifle = g.world.forms.by_edid("VarmintRifle").or_else(|| g.world.forms.by_edid("WeapNVVarmintRifle"));
        println!("  varmint rifle form: {:?}", rifle);
        if let Some(r) = rifle {
            let _ = g.world.add_item(p, r, 1);
            let edid = g.world.forms.get(r).and_then(|f| f.edid.clone()).unwrap_or_default();
            let ctx = fnv_game::game::RunCtx { self_ref: Some(p), action_ref: None, quest: None };
            println!("  EquipItem {edid}: {:?}", g.run_source(&format!("player.EquipItem {edid}"), ctx));
        }
        let before = g.health_of(p);
        g.hit(p, 40.0, fnv_game::combat::HitInfo::default());
        let hurt = g.health_of(p);
        println!("  consume stimpak: {:?}", g.consume(p, stim));
        for _ in 0..300 {
            g.tick();
        }
        println!("  player health: before {:?}, hit -40 {:?}, 10 s after a Stimpak {:?}", before, hurt, g.health_of(p));
        show(&g, "after equip and stimpak");
        // A hit that kills a Goodsprings gecko-like actor: XP.
        let target = refs.refs.values().find(|r| r.edid.as_deref() == Some("GSPG01Ref")).map(|r| r.id);
        if let Some(t) = target {
            let r = g.hit(t, 500.0, fnv_game::combat::HitInfo { attacker: Some(p), ..Default::default() });
            println!("  hit {:?}: died {}, xp {}, health {}", g.data.name(t), r.died, r.xp, r.health);
        }
        g.player.xp += 300.0;
        let s = fnv_game::experience::standing(&g);
        println!("  standing {:?}, due {}", s, fnv_game::experience::level_up_due(&g));
        if fnv_game::experience::level_up_due(&g) {
            let level = fnv_game::experience::level_up(&mut g);
            let mut sk = fnv_game::levelup::SkillSheet::of_player(&mut g, level);
            while sk.remaining() > 0 && sk.raise(0) {}
            let perks = fnv_game::levelup::perk_due(&g, level).then(|| fnv_game::levelup::PerkSheet::of_player(&mut g, level));
            println!("  level {level}: {} points, skill 0 {} -> {}, perks offered {:?}", sk.points, sk.start[0], sk.value(0), perks.as_ref().map(|p| p.perks.len()));
            sk.apply(&mut g);
            println!("  menu closed: {:?}, max health {}", g.close_menu(), g.max_health(p));
        }
        // A container near Goodsprings: take all.
        let chest = refs.refs.values().find(|r| &r.sig == b"REFR" && g.world.forms.sig(r.base) == Some(*b"CONT") && r.cell.is_some()).map(|r| r.id);
        if let Some(c) = chest {
            let items: Vec<(FormId, i32)> = g.world.inventory_mut(c).map(|i| i.iter().collect()).unwrap_or_default();
            println!("  container {:?}: {:?}", g.data.name(c), items.iter().map(|(id, n)| format!("{}x{n}", g.data.name(*id))).collect::<Vec<_>>());
        }
    }
    // NVV_WAIT_PROBE: the Vita's Sleep / Wait menu as the game layer runs it (`gameterm`
    // wait_menu, rest_begin, pass_hour, rest_end): 8 hours, the calendar before and after.
    if std::env::var("NVV_WAIT_PROBE").is_ok() {
        let before = g.world.calendar().expect("calendar");
        g.open_menu(fnv_game::game::menus::SLEEP_WAIT);
        g.rest.begin(true, 8);
        let t = Instant::now();
        for h in 1..=8 {
            let c = g.world.advance_hours(1.0).expect("advance");
            g.choose_packages_now();
            g.tick();
            println!("  sleep hour {h}: GameHour {:.2}, GameDaysPassed {:.2}, day {} month {}", c.hour, c.days_passed, c.day, c.month);
        }
        let per_hour = t.elapsed().as_secs_f32() * 1000.0 / 8.0;
        g.rest.end();
        g.close_menu();
        g.tick();
        let after = g.world.calendar().expect("calendar");
        println!("wait probe: GameHour {:.2} -> {:.2}, GameDaysPassed {:.3} -> {:.3}, {per_hour:.1} ms an hour on the PC", before.hour, after.hour, before.days_passed, after.days_passed);
        assert!(((after.days_passed - before.days_passed) - 8.0 / 24.0).abs() < 0.01, "eight hours passed");
    }
    // NVV_CRAFT_PROBE: the recipe menu's data as the Vita's `gamecraft` reads it: the
    // campfire's recipes (category and conditions), what the player lacks for each, and
    // one recipe made after its ingredients are given.
    // NVV_ATTACK_PROBE: what the Vita's per-frame NPC status costs: `present`, `culled` and
    // `would_attack` (factions, crimes) over every placed actor, timed on the PC.
    if std::env::var("NVV_ATTACK_PROBE").is_ok() {
        let list = std::fs::read_to_string("cooked/actors/actors.txt").unwrap_or_default();
        let actors: Vec<fnv_sim::FormId> = list.lines().filter_map(|l| l.split_whitespace().next().and_then(|r| u32::from_str_radix(r, 16).ok())).map(fnv_sim::FormId).collect();
        let t = Instant::now();
        let present: Vec<fnv_sim::FormId> = actors.iter().copied().filter(|&id| g.present(id) && !g.culled(id)).collect();
        let t_present = t.elapsed().as_secs_f64() * 1e6 / actors.len().max(1) as f64;
        let t = Instant::now();
        let mut hostile = 0;
        for &id in &present {
            hostile += usize::from(g.would_attack(id, fnv_sim::FormId::PLAYER_REF));
        }
        let t_attack = t.elapsed().as_secs_f64() * 1e6 / present.len().max(1) as f64;
        println!("attack probe: {} actors, {} present ({t_present:.2} us each), would_attack {t_attack:.2} us each on the PC, {hostile} would attack", actors.len(), present.len());
    }
    if std::env::var("NVV_CRAFT_PROBE").is_ok() {
        use fnv_game::crafting;
        let player = fnv_sim::FormId::PLAYER_REF;
        let cats: Vec<(fnv_sim::FormId, String, bool)> = g.data.recipe_categories.iter().map(|(id, c)| (*id, c.name.clone(), c.subcategory)).collect();
        println!("craft probe: {} recipes, categories {:?}", g.data.recipes.len(), cats.iter().map(|c| format!("{}{}", c.1, if c.2 { " (sub)" } else { "" })).collect::<Vec<_>>());
        let campfire = cats.iter().find(|c| c.1 == "Campfire").map(|c| c.0).expect("a Campfire category");
        let mut recipes: Vec<crafting::RecipeDef> = g.data.recipes.values().filter(|r| r.listed_under(campfire)).cloned().collect();
        let before = recipes.len();
        recipes.retain(|r| g.recipe_conditions_pass(r.form) && (r.conditions.is_empty() || g.conditions_pass(&r.conditions, Some(player), None, "recipe")));
        recipes.sort_by(|a, b| a.name.cmp(&b.name));
        println!("  campfire: {before} recipes, {} shown: {:?}", recipes.len(), recipes.iter().take(6).map(|r| if r.made() > 1 { format!("{} ({})", r.name, r.made()) } else { r.name.clone() }).collect::<Vec<_>>());
        let r = recipes.first().expect("a campfire recipe").clone();
        let have = |g: &mut fnv_game::Game, id: fnv_sim::FormId| g.world.inventory_mut(player).map(|i| i64::from(i.count(id))).unwrap_or(0);
        let skill = r.skill.map_or(0.0, |(av, _)| g.actor_value_now(player, av));
        let counts: Vec<i64> = r.ingredients.iter().map(|&(id, _)| have(&mut g, id)).collect();
        let missing = crafting::missing(&r, 1, |_| skill, |id| r.ingredients.iter().position(|i| i.0 == id).map_or(0, |k| counts[k]));
        println!("  {}: skill {:?} (player {skill}), ingredients {:?}, missing {missing:?}", r.name, r.skill, r.ingredients.iter().map(|&(id, n)| format!("{} x{n}", g.data.name(id))).collect::<Vec<_>>());
        for &(id, n) in &r.ingredients {
            g.world.add_item(player, id, crafting::recipe_count(n) as i32).expect("give an ingredient");
        }
        let out = r.outputs.first().expect("an output").0;
        let out_before = have(&mut g, out);
        for &(id, n) in &r.ingredients {
            g.world.remove_item(player, id, crafting::recipe_count(n) as i32).expect("take an ingredient");
        }
        for &(id, n) in &r.outputs {
            g.world.add_item(player, id, crafting::recipe_count(n) as i32).expect("give an output");
        }
        g.count_stat(fnv_game::misc_stats::ITEMS_CRAFTED, 1.0);
        let out_after = have(&mut g, out);
        println!("  made {}: {} {out_before} -> {out_after}; Items Crafted {}", r.name, g.data.name(out), g.misc_stat(fnv_game::misc_stats::ITEMS_CRAFTED));
        assert_eq!(out_after - out_before, i64::from(r.made()), "the recipe's output came in");
    }
    if std::env::var("NVV_SAVE_PROBE").is_ok() {
        let t = Instant::now();
        let snap = g.snapshot();
        let t_snap = t.elapsed().as_secs_f32() * 1000.0;
        let t = Instant::now();
        let json = serde_json::to_vec(&snap).expect("save json");
        let t_json = t.elapsed().as_secs_f32() * 1000.0;
        let t = Instant::now();
        let back: fnv_game::game::GameSnapshot = serde_json::from_slice(&json).expect("save reads");
        let t_read = t.elapsed().as_secs_f32() * 1000.0;
        let t = Instant::now();
        let world2 = fnv_sim::World::restore(&forms, &refs, &back.sim).expect("world restores");
        let g2 = fnv_game::Game::restore(&gd, world2, fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, ..Default::default() }, &back);
        let t_restore = t.elapsed().as_secs_f32() * 1000.0;
        let same = g2.as_ref().map(|g2| g2.quests.iter().filter(|(_, q)| q.running).count() == g.quests.iter().filter(|(_, q)| q.running).count());
        println!("  save: snapshot {t_snap:.0} ms, JSON {:.2} MiB in {t_json:.0} ms, read back {t_read:.0} ms, restored {t_restore:.0} ms ({:?}); same running quests: {same:?}", json.len() as f64 / 1048576.0, g2.as_ref().err());
        // What a save must keep, compared field by field, then again after both run on.
        if let Ok(mut g2) = g2 {
            let p = fnv_sim::FormId::PLAYER_REF;
            let state = |g: &mut fnv_game::Game| {
                let quests: Vec<(u32, bool, bool, Vec<i32>)> = {
                    let mut v: Vec<_> = g.quests.iter().map(|(id, q)| (id.0, q.running, q.completed, q.stages_done.iter().copied().collect())).collect();
                    v.sort();
                    v
                };
                let mut inv: Vec<(u32, i32)> = g.world.inventory_mut(p).map(|i| i.iter().map(|(id, n)| (id.0, n)).collect()).unwrap_or_default();
                inv.sort();
                let place = g.world.peek(p).map(|s| (s.cell.map(|c| c.0), s.pos.map(|v| v.round() as i32)));
                let hour = g.world.forms.global_by_edid("GameHour").and_then(|(id, _)| g.world.global(id).ok()).map(|v| (v * 100.0).round() as i64);
                let health = g.health_of(p);
                (quests, inv, place, hour, (health.0.round() as i64, health.1.round() as i64))
            };
            let (a, b) = (state(&mut g), state(&mut g2));
            println!(
                "  save round trip: quests {}, inventory {} ({} kinds), place {} {:?}, hour {} {:?}, health {} {:?}",
                if a.0 == b.0 { "same" } else { "DIFFER" },
                if a.1 == b.1 { "same" } else { "DIFFERS" },
                a.1.len(),
                if a.2 == b.2 { "same" } else { "DIFFERS" },
                a.2,
                if a.3 == b.3 { "same" } else { "DIFFERS" },
                a.3,
                if a.4 == b.4 { "same" } else { "DIFFERS" },
                a.4
            );
            let only = |x: &[(u32, i32)], y: &[(u32, i32)]| x.iter().filter(|e| !y.contains(e)).take(8).map(|(id, n)| format!("{id:08X}x{n}")).collect::<Vec<_>>();
            println!("    inventory only before: {:?}; only after: {:?}", only(&a.1, &b.1), only(&b.1, &a.1));
            println!("    place {:?} vs {:?}; hour {:?} vs {:?}", a.2, b.2, a.3, b.3);
            for _ in 0..300 {
                g.tick();
                g2.tick();
            }
            let (a, b) = (state(&mut g), state(&mut g2));
            let diff: Vec<String> = a.0.iter().zip(&b.0).filter(|(x, y)| x != y).map(|(x, y)| format!("{:08X} {:?} vs {:?}", x.0, x.3, y.3)).take(5).collect();
            println!("  after 300 frames each: quests {} {diff:?}, inventory {}, place {}, hour {}", if a.0 == b.0 { "same" } else { "DIFFER" }, if a.1 == b.1 { "same" } else { "DIFFERS" }, if a.2 == b.2 { "same" } else { "DIFFERS" }, if a.3 == b.3 { "same" } else { "DIFFERS" });
        }
    }
    if let Ok(prefix) = std::env::var("NVV_QUEST_PROBE") {
        for (id, d) in gd.quests.iter().filter(|(_, d)| d.edid.as_deref().is_some_and(|e| e.starts_with(prefix.as_str()))) {
            let st = g.quests.get(id);
            println!("QUEST {:08X} {:?} {:?} running {:?} done {:?} next {:?}", id.0, d.edid, d.name, st.map(|s| s.running), st.map(|s| s.stages_done.clone()), d.next_quest);
            for (stage, entries) in &d.stages {
                for e in entries {
                    let src = e.unit.and_then(|u| gd.units.get(u)).and_then(|c| c.unit.source.clone()).unwrap_or_default();
                    let src: String = src.split_whitespace().collect::<Vec<_>>().join(" ");
                    println!("  stage {stage}: {}", &src.chars().take(160).collect::<String>());
                }
            }
            for (k, o) in &d.objectives {
                println!("  objective {k}: {:?}", o.text);
            }
        }
    }
    for _ in 0..300 {
        g.tick();
    }
    step("300 frames (10 s) run");
}
