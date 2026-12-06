//! nvv-barterprobe: plays a conversation with a merchant on the PC, as the Vita does
//! (`src/gametalk.rs`), and says whether choosing a choice made a barter request
//! (ShowBarterMenu, `Game::barter_requests`): the cooked `game.snap` and a save slot's
//! `nvf.json` (only read).
//!
//! Usage: nvv-barterprobe <cooked dir> <save slot dir> <actor ref hex> [choice text]
//! Without the choice text it lists the choices offered; with it, it picks the first whose
//! text holds it (case ignored) and reports the request.

type State = (fnv_sim::FormStore, fnv_sim::RefTable, fnv_game::GameData);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(cooked), Some(slot), Some(actor)) = (args.first(), args.get(1), args.get(2).and_then(|a| u32::from_str_radix(a.trim_start_matches("0x"), 16).ok())) else {
        eprintln!("usage: nvv-barterprobe <cooked dir> <save slot dir> <actor ref hex> [choice text]");
        std::process::exit(2);
    };
    let want = args.get(3).map(|s| s.to_lowercase());
    let cooked = std::path::Path::new(cooked);
    nvv_cooked::text::from_cooked(cooked);
    let file = std::fs::File::open(cooked.join("game.snap")).expect("game.snap");
    let state: &'static State = Box::leak(Box::new(fnv_snap::from_reader::<State>(file).expect("game.snap reads")));
    let cfg = fnv_game::GameConfig { frame_seconds: 1.0 / 30.0, package_interval: Some(10.0), quest_scripts_per_frame: Some(16), ..Default::default() };
    // `-`: a new game, as the Vita starts one (src/gamelayer.rs).
    let mut g = if slot == "-" {
        let world = fnv_sim::World::new(&state.0, &state.1, fnv_sim::SimConfig { seed: 1, player_level: 1, ..Default::default() });
        let mut g = fnv_game::Game::new(&state.2, world, cfg);
        g.new_game();
        g
    } else {
        let bytes = std::fs::read(std::path::Path::new(slot).join("nvf.json")).expect("nvf.json");
        let snap: fnv_game::game::GameSnapshot = serde_json::from_slice(&bytes).expect("nvf.json parses");
        let world = fnv_sim::World::restore(&state.0, &state.1, &snap.sim).expect("world restores");
        fnv_game::Game::restore(&state.2, world, cfg, &snap).expect("game restores")
    };
    let who = fnv_sim::FormId(actor);
    let edid = g.data.name(who);
    println!("{:08X}: {edid}", actor);
    // The player beside the actor, as on the Vita when talking.
    let ctx = fnv_game::game::RunCtx { self_ref: Some(fnv_sim::FormId::PLAYER_REF), action_ref: None, quest: None };
    println!("player.moveto {edid}: {:?}", g.run_source(&format!("player.moveto {edid}"), ctx));
    for _ in 0..5 {
        g.tick();
    }
    g.events.clear();
    match g.start_dialogue(who, None) {
        Ok(t) => println!("conversation started (topic {:08X})", t.0),
        Err(e) => {
            println!("conversation refused: {e}");
            return;
        }
    }
    for e in &g.events {
        println!("start: {}", format!("{:?}", e.kind).chars().take(300).collect::<String>());
    }
    println!("player {:?}, {} {:?}", g.world.peek(fnv_sim::FormId::PLAYER_REF).map(|s| s.pos), g.data.name(who), g.world.peek(who).map(|s| s.pos));
    let mut chosen = false;
    for frame in 0..900 {
        g.events.clear();
        g.tick();
        for e in &g.events {
            let t = format!("{:?}", e.kind);
            if ["Dialogue", "Line", "Choice", "Barter", "Menu"].iter().any(|k| t.starts_with(k)) {
                println!("frame {frame}: {}", t.chars().take(300).collect::<String>());
            }
        }
        if !g.barter_requests.is_empty() {
            for r in &g.barter_requests {
                println!("frame {frame}: BARTER REQUEST merchant {:08X} discount {} (menu {:?}, talking {})", r.merchant.0, r.discount, g.menu, g.dialogue.is_some());
            }
            // Left there, as when the engine is slow to take it: does it stay?
            for k in 1..=60 {
                g.events.clear();
                g.tick();
                if k % 10 == 0 || g.barter_requests.is_empty() {
                    println!("  +{k}: requests {}, menu {:?}, talking {}, choices {}", g.barter_requests.len(), g.menu, g.dialogue.is_some(), g.dialogue_choices().len());
                }
                if g.barter_requests.is_empty() {
                    break;
                }
            }
            return;
        }
        let Some(d) = g.dialogue.as_ref() else {
            println!("frame {frame}: the conversation ended");
            break;
        };
        if let Some(l) = &d.line {
            println!("frame {frame}: says info {:08X} response {}", l.info.0, l.response);
            g.skip_response();
            continue;
        }
        let choices: Vec<String> = g.dialogue_choices().iter().map(|c| g.shown_choice_text(c)).collect();
        if choices.is_empty() || chosen {
            continue;
        }
        for (i, c) in choices.iter().enumerate() {
            println!("  [{i}] {c}");
        }
        let Some(w) = &want else { return };
        match choices.iter().position(|c| c.to_lowercase().contains(w.as_str())) {
            Some(i) => {
                println!("choosing [{i}]: {:?}", g.choose(i));
                chosen = true;
            }
            None => {
                println!("no choice holds {w:?}");
                return;
            }
        }
    }
    println!("no barter request; menus asked: {:?}", g.ui);
}
