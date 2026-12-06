//! nvv-snapsize: how much heap each part of NVForever's game data (`cooked/game.snap`) holds
//! once read, as the Vita reads it (`src/gamelayer.rs`). Counts every allocation, reads the
//! snapshot, then empties one field at a time and prints what each one gave back, largest first.
//! On this 64-bit PC pointers and lengths are twice the Vita's, so the sizes run high there.
//!
//! Usage: nvv-snapsize <cooked dir>

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static COUNT: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            COUNT.fetch_add(1, Ordering::Relaxed);
            let now = LIVE.fetch_add(l.size(), Ordering::Relaxed) + l.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) };
        LIVE.fetch_sub(l.size(), Ordering::Relaxed);
        COUNT.fetch_sub(1, Ordering::Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, new) };
        if !q.is_null() {
            let now = LIVE.fetch_add(new, Ordering::Relaxed) + new;
            PEAK.fetch_max(now, Ordering::Relaxed);
            LIVE.fetch_sub(l.size(), Ordering::Relaxed);
        }
        q
    }
}

#[global_allocator]
static A: Counting = Counting;

type State = (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData);

fn mib(b: usize) -> f64 {
    b as f64 / 1048576.0
}

fn main() {
    let Some(cooked) = std::env::args().nth(1) else {
        eprintln!("usage: nvv-snapsize <cooked dir>");
        std::process::exit(2);
    };
    let file = std::fs::File::open(std::path::Path::new(&cooked).join("game.snap")).expect("game.snap");
    let before = LIVE.load(Ordering::Relaxed);
    PEAK.store(before, Ordering::Relaxed);
    let mut s: State = fnv_snap::from_reader(std::io::BufReader::new(file)).expect("game.snap reads");
    let whole = LIVE.load(Ordering::Relaxed) - before;
    let peak = PEAK.load(Ordering::Relaxed) - before;
    println!("game.snap held: {:.1} MiB in {} blocks (peak while reading {:.1} MiB)", mib(whole), COUNT.load(Ordering::Relaxed), mib(peak));
    // With a save slot: what the running game adds on top (as `src/gamelayer.rs` restores it).
    if let Some(slot) = std::env::args().nth(2) {
        let st: &'static State = Box::leak(Box::new(s));
        let bytes = std::fs::read(std::path::Path::new(&slot).join("nvf.json")).expect("nvf.json");
        let snap: fnv_game::game::GameSnapshot = serde_json::from_slice(&bytes).expect("nvf.json parses");
        drop(bytes);
        let b = LIVE.load(Ordering::Relaxed);
        let world = fnv_sim::World::restore(&st.0, &st.1, &snap.sim).expect("world restores");
        let w = LIVE.load(Ordering::Relaxed) - b;
        let cfg = fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, ..Default::default() };
        let mut g = fnv_game::Game::restore(&st.2, world, cfg, &snap).expect("game restores");
        let after = LIVE.load(Ordering::Relaxed) - b;
        for _ in 0..300 {
            g.events.clear();
            g.tick();
        }
        let ticked = LIVE.load(Ordering::Relaxed) - b;
        println!("running game: world {:.1} MiB, world + game {:.1} MiB, after 300 ticks {:.1} MiB", mib(w), mib(after), mib(ticked));
        return;
    }

    // Inside the script units: the source text, the compiled bytes, the decoded program.
    {
        let units = &mut s.2.units;
        let (mut src, mut bytes, mut n_src) = (0usize, 0usize, 0usize);
        let b = LIVE.load(Ordering::Relaxed);
        for u in units.iter_mut() {
            if let Some(t) = u.unit.source.take() {
                src += t.capacity();
                n_src += 1;
            }
        }
        let freed_src = b - LIVE.load(Ordering::Relaxed);
        let b = LIVE.load(Ordering::Relaxed);
        for u in units.iter_mut() {
            bytes += u.unit.bytes.capacity();
            u.unit.bytes = Vec::new();
        }
        let freed_bytes = b - LIVE.load(Ordering::Relaxed);
        let b = LIVE.load(Ordering::Relaxed);
        for u in units.iter_mut() {
            u.program = Default::default();
        }
        let freed_prog = b - LIVE.load(Ordering::Relaxed);
        println!(
            "  units: {} | source text {:.2} MiB in {n_src} ({:.2} freed) | compiled bytes {:.2} MiB ({:.2} freed) | decoded programs {:.2} MiB",
            units.len(),
            mib(src),
            mib(freed_src),
            mib(bytes),
            mib(freed_bytes),
            mib(freed_prog)
        );
        println!(
            "  size_of: PlacedRef {} B, Compiled {} B, ScriptUnit {} B; refs {}",
            std::mem::size_of::<fnv_sim::refs::PlacedRef>(),
            std::mem::size_of::<fnv_game::data::Compiled>(),
            std::mem::size_of::<fnv_script::ScriptUnit>(),
            s.1.refs.len()
        );
    }
    let mut parts: Vec<(String, usize, usize)> = Vec::new();
    macro_rules! part {
        ($name:expr, $e:expr) => {{
            let b = LIVE.load(Ordering::Relaxed);
            let c = COUNT.load(Ordering::Relaxed);
            drop(std::mem::take(&mut $e));
            parts.push(($name.to_string(), b.saturating_sub(LIVE.load(Ordering::Relaxed)), c.saturating_sub(COUNT.load(Ordering::Relaxed))));
        }};
    }
    // Inside the forms: each base form's data, keyed by kind.
    {
        let mut by_sig: std::collections::HashMap<[u8; 4], (usize, usize)> = std::collections::HashMap::new();
        let sigs = s.0.sigs.clone();
        let ids: Vec<_> = s.0.bases.keys().copied().collect();
        for id in ids {
            let b = LIVE.load(Ordering::Relaxed);
            drop(s.0.bases.remove(&id));
            let e = by_sig.entry(sigs.get(&id).copied().unwrap_or(*b"????")).or_default();
            e.0 += b - LIVE.load(Ordering::Relaxed);
            e.1 += 1;
        }
        let mut v: Vec<_> = by_sig.into_iter().collect();
        v.sort_by(|a, b| b.1 .0.cmp(&a.1 .0));
        for (sig, (bytes, n)) in v.iter().take(12) {
            println!("  forms.bases {}: {:.2} MiB in {n}", String::from_utf8_lossy(sig), mib(*bytes));
        }
        drop(sigs);
    }
    part!("forms.bases (rest)", s.0.bases);
    part!("forms.sigs", s.0.sigs);
    part!("forms.edids", s.0.edids);
    part!("forms.globals", s.0.globals);
    part!("forms.settings", s.0.settings);
    part!("forms.setting_names", s.0.setting_names);
    part!("forms.zones", s.0.zones);
    part!("forms.issues", s.0.issues);
    part!("refs.refs", s.1.refs);
    part!("refs.edids", s.1.edids);
    part!("refs.by_cell", s.1.by_cell);
    part!("refs.cell_edids", s.1.cell_edids);
    part!("refs.cell_world", s.1.cell_world);
    part!("refs.world_grid", s.1.world_grid);
    part!("refs.world_persistent", s.1.world_persistent);
    part!("refs.world_parents", s.1.world_parents);
    part!("refs.merchant_containers", s.1.merchant_containers);
    part!("refs.activate_children", s.1.activate_children);
    part!("refs.cell_zones", s.1.cell_zones);
    part!("refs.world_zones", s.1.world_zones);
    part!("refs.deleted", s.1.deleted);
    part!("refs.issues", s.1.issues);
    let g = &mut s.2;
    gd_parts!(part, g;
        table param_types load_order form_overrides plugin_versions plugin_texts units unit_by_key scripts quests
        infos topics shared_lines linked_from follow_up_targets topic_defs top_level packages
        patrol_scripts package_defs messages terminals notes form_lists repair_lists menu_icons actors combat_styles
        leveled_actors form_script edids edid_of form_flags item_order actor_order object_bounds full_names sigs
        ini_texts scripted_by_cell template_scripted_by_cell reputations reputation_names challenges
        challenge_thresholds challenge_defs regions magic_effects effect_items ingestibles spell_types spell_flags
        race_spells voices_without_default armor_enchantments enchantment_types child_races race_older race_younger
        faction_reactions faction_modifiers faction_flags faction_reputations cells hnvse_merge_region_lists
        merged_cell_regions owner_ranks destructibles weapon_skills weapon_anim_types furniture idle_markers idles
        idle_children image_modifiers station_flags talking_voices perks perk_ability_spells actor_value_infos recipes
        camera_paths camera_shots recipe_categories casinos caravan_cards caravan_decks need_stages water_effects
        drink_waters radio_receivers default_objects water_damage radiation_markers class_services issues read_issues
        source_units
    );
    let rest = LIVE.load(Ordering::Relaxed) - before;
    parts.push(("(left: fields not emptied, the boxes)".into(), rest, COUNT.load(Ordering::Relaxed)));
    parts.sort_by(|a, b| b.1.cmp(&a.1));
    let mut sum = 0;
    let mut n = 0;
    for (name, b, c) in &parts {
        sum += b;
        n += c;
        // On the Vita newlib's malloc adds about 8 bytes to each block and rounds it to 8.
        if *b >= 256 * 1024 {
            println!("{:>8.2} MiB {:>9} blocks (+{:.2} MiB of headers on the Vita)  {name}", mib(*b), c, mib(c * 8));
        }
    }
    println!("blocks {n}");
    println!("sum {:.1} MiB", mib(sum));
}

macro_rules! gd_parts {
    ($part:ident, $g:ident; $($f:ident)*) => {
        $( $part!(concat!("game.", stringify!($f)), $g.$f); )*
    };
}
use gd_parts;
