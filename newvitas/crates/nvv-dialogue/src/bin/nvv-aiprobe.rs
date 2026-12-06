//! nvv-aiprobe (from nvv-gamemem): how much heap NVForever's game layer holds after each step of starting a new
//! game (plugins read, load order, schemas, forms, references, game data, world, game), by a
//! counting allocator: what bringing the game layer to the Vita (381 MiB in all) has to fit.
//!
//! Usage: nvv-gamemem <Data dir> <ESM schema dir> <plugin>...

#[path = "../../../../src/gameai.rs"]
mod gameai;

fn now_us() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_micros() as u64
}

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
        eprintln!("usage: nvv-aiprobe <Data dir> <ESM schema dir> <plugin>...");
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
    // Kept for the run, as the Vita keeps them (the game borrows them for 'static).
    let forms: &'static fnv_sim::FormStore = Box::leak(Box::new(forms));
    let refs: &'static fnv_sim::RefTable = Box::leak(Box::new(refs));
    let gd: &'static fnv_game::GameData = Box::leak(Box::new(gd));
    let ix = fnv_world::WorldIndex::build(&lo, &schema);
    step("WorldIndex");
    let recs = fnv_nav::NavRecords::read(&lo);
    step("NavRecords");
    let nav = fnv_nav::NavGraph::build(&lo, &schema, &ix, &recs);
    step("NavGraph built");
    drop(recs);
    drop(ix);
    drop(lo);
    drop(plugins);
    drop(schema);
    drop(fjson);
    step("records, index, plugins dropped (nav graph kept)");
    let world = fnv_sim::World::new(forms, refs, fnv_sim::SimConfig { seed: 1, player_level: 1, ..Default::default() });
    let mut g = fnv_game::Game::new(gd, world, fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, package_interval: Some(10.0), ..Default::default() });
    g.new_game();
    if std::env::var("NVV_OPENING").is_ok() {
        // As the Vita's New Game: the opening in Doc Mitchell's house with the AI walking
        // its actors on the cooked navmesh pieces; each second's state, and any frame that
        // takes long (looking for the hang seen on the Vita 2026-11-28).
        use fnv_sim::FormId;
        let ctx = fnv_game::game::RunCtx { self_ref: Some(FormId::PLAYER_REF), action_ref: None, quest: None };
        println!("  moveto {:?}", g.run_source("player.moveto VCG01PlayerStartMarkerREF", ctx));
        let vcg00 = gd.quests.iter().find(|(_, d)| d.edid.as_deref() == Some("VCG00")).map(|(id, _)| *id).expect("VCG00");
        println!("  VCG00 {}", g.start_chargen_quest(vcg00));
        for _ in 0..10 {
            g.tick();
        }
        let cell = FormId(0x00103DF9);
        g.player_entered(Some(cell));
        let feet = g.world.peek(FormId::PLAYER_REF).map(|p| p.pos).unwrap_or([0.0; 3]);
        let list: Vec<(u32, [f32; 3], bool)> = refs.refs.values().filter(|p| p.cell == Some(cell)).filter(|p| fnv_game::ai::is_actor_base(forms, p.base)).map(|p| (p.id.0, p.pos, false)).collect();
        println!("  actors in the house: {:?}", list.iter().map(|(id, _, _)| gd.name(FormId(*id))).collect::<Vec<_>>());
        let mut gai = gameai::GameAi::load(std::path::Path::new("cooked")).expect("pieces");
        gai.want(gameai::Area::Int(cell.0));
        let mut entered = false;
        let q = |e: &str| gd.quests.iter().find(|(_, d)| d.edid.as_deref() == Some(e)).map(|(id, _)| *id);
        for f in 0..30 * 120 {
            let t = Instant::now();
            if !entered {
                std::thread::sleep(std::time::Duration::from_millis(5));
                // As the Vita each frame: the area asked for until its graph is ready.
                gai.want(gameai::Area::Int(cell.0));
                if let Some(l) = gai.enter(&mut g, &list, false) {
                    println!("  {l}");
                    entered = true;
                }
            }
            if let Ok(p) = g.world.get(FormId::PLAYER_REF) {
                p.pos = feet;
                p.cell = Some(cell);
            }
            if g.menu.is_some() && g.menu != Some(fnv_game::game::menus::DIALOGUE) {
                g.close_menu();
            }
            g.tick();
            gai.step(&mut g, 1.0 / 30.0);
            g.events.clear();
            let ms = t.elapsed().as_secs_f32() * 1000.0;
            if ms > 200.0 {
                println!("  frame {f}: {ms:.0} ms");
            }
            // NVV_OPENING_SEAT=1: at 10 s the opening is sent to stage 80 (Doc heads for his
            // chair for the psych test): where his AI takes him and whether it seats him.
            if std::env::var("NVV_OPENING_SEAT").is_ok() && f == 300 {
                println!("  SetStage VCG01 80: {:?}", g.run_source("SetStage VCG01 80", ctx));
            }
            if f % 30 == 0 {
                let st = q("VCG01").and_then(|id| g.quests.get(&id)).map(|s| s.stages_done.iter().copied().collect::<Vec<_>>());
                println!("  t {}: VCG01 {:?} menu {:?} imods {:?} dialogue {}", f / 30, st, g.menu, g.image_modifiers.iter().map(|m| gd.name(m.modifier)).collect::<Vec<_>>(), g.dialogue.is_some());
                if let Some(doc) = g.world.placed.by_edid("DocMitchellREF") {
                    let a = gai.ai.agents.get(&doc);
                    println!(
                        "    Doc: package {:?} using {:?} feet {:?} sitting-for-the-game {:?}",
                        g.extra.get(&doc).and_then(|e| e.current_package).map(|p| gd.name(p)),
                        a.and_then(|a| a.using).map(|u| format!("{:08X}", u.0)),
                        a.map(|a| a.walker.feet.map(|v| v.round())),
                        g.furniture_use(doc).map(|u| format!("{:08X}", u.reference.0))
                    );
                }
            }
        }
        return;
    }
    if let Some(q) = gd.quests.iter().find(|(_, d)| d.edid.as_deref() == Some("VCG01")).map(|(id, _)| *id) {
        g.set_stage(q, 200);
    }
    step("game, new game, VCG01 200");
    // Goodsprings: the 5 x 5 cells around (-18, 0) of WastelandNV.
    let wasteland = fnv_sim::FormId(0x000DA726);
    let (cx, cy) = (-18i32, 0i32);
    let center = [cx as f32 * 4096.0 + 2048.0, cy as f32 * 4096.0 + 2048.0, 0.0];
    let mut cells = std::collections::BTreeSet::new();
    for dx in -2..=2 {
        for dy in -2..=2 {
            cells.insert((cx + dx, cy + dy));
        }
    }
    let actors: Vec<fnv_sim::FormId> = refs
        .refs
        .values()
        .filter(|p| p.cell.and_then(|c| refs.cell_world.get(&c)) == Some(&wasteland))
        .filter(|p| cells.contains(&fnv_world::cell_of(p.pos[0], p.pos[1])))
        .filter(|p| fnv_game::ai::is_actor_base(&forms, p.base))
        .map(|p| p.id)
        .collect();
    if std::env::var("NVV_PIECES").is_ok() {
        // As the Vita: the area's graph from the cooked pieces (`crate::gameai`).
        if let Ok(p) = g.world.get(fnv_sim::FormId::PLAYER_REF) {
            p.pos = center;
        }
        let mut gai = gameai::GameAi::load(std::path::Path::new("cooked")).expect("pieces");
        let list: Vec<(u32, [f32; 3], bool)> = actors.iter().filter_map(|a| refs.get(*a).map(|p| (a.0, p.pos, false))).collect();
        gai.want(gameai::Area::Ext(wasteland.0, cx, cy));
        let mut entered = None;
        for _ in 0..600 {
            entered = gai.enter(&mut g, &list, false);
            if entered.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        println!("  {entered:?}");
        let start: std::collections::BTreeMap<_, _> = gai.ai.agents.iter().map(|(a, ag)| (*a, ag.walker.feet)).collect();
        let t = Instant::now();
        for _ in 0..30 * 120 {
            g.tick();
            let _ = g.world.advance_hours(1.0 / 30.0 * 30.0 / 3600.0);
            gai.step(&mut g, 1.0 / 30.0);
        }
        let moved = gai.ai.agents.iter().filter(|(a, ag)| start.get(a).is_some_and(|s| ((s[0] - ag.walker.feet[0]).powi(2) + (s[1] - ag.walker.feet[1]).powi(2)).sqrt() > 64.0)).count();
        println!("  pieces: {:.2} ms a frame; {moved} of {} actors moved more than 64 units", t.elapsed().as_secs_f32() * 1000.0 / 3600.0, gai.ai.agents.len());
        return;
    }
    let mut ai = fnv_ai::Ai::new(fnv_ai::AiConfig::default());
    ai.set_loaded(Some(fnv_ai::LoadedArea { space: fnv_nav::Space::World(wasteland.0), cells: cells.clone() }));
    let mut added = 0;
    for &a in &actors {
        if ai.add(&g, a).is_ok() {
            added += 1;
        }
    }
    if let Ok(p) = g.world.get(fnv_sim::FormId::PLAYER_REF) {
        p.pos = center;
    }
    step("AI with the Goodsprings actors");
    println!("  {} actors placed in the 25 cells, {added} given to the AI", actors.len());
    let start: std::collections::BTreeMap<_, _> = ai.agents.iter().map(|(a, ag)| (*a, ag.walker.feet)).collect();
    let mut worst = 0f32;
    let mut total = 0f32;
    let frames = 30 * 120;
    for f in 0..frames {
        let t = Instant::now();
        g.tick();
        let _ = g.world.advance_hours(1.0 / 30.0 * 30.0 / 3600.0);
        ai.update(&mut g, &nav, 1.0 / 30.0);
        g.events.clear();
        ai.events.clear();
        let ms = t.elapsed().as_secs_f32() * 1000.0;
        if f > 30 {
            worst = worst.max(ms);
        }
        total += ms;
    }
    step("120 s of game with the AI");
    let moved = ai.agents.iter().filter(|(a, ag)| start.get(a).is_some_and(|s| ((s[0] - ag.walker.feet[0]).powi(2) + (s[1] - ag.walker.feet[1]).powi(2)).sqrt() > 64.0)).count();
    println!("  {:.2} ms a frame on average, worst {:.1} ms; {moved} of {} actors moved more than 64 units", total / frames as f32, worst, ai.agents.len());
    for (a, ag) in ai.agents.iter().take(12) {
        let pkg = g.extra.get(a).and_then(|e| e.current_package).map(|p| gd.name(p));
        println!("    {:<28} {:?} feet {:?} package {:?}", gd.name(*a), ag.activity, ag.walker.feet.map(|v| v.round()), pkg);
    }
}
