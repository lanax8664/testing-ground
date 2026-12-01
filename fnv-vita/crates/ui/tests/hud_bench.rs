//! Real-data HUD bench (round 62, 66A check). Needs the baked ui folder:
//! FNV_BAKE=logs/bake cargo test --release -p ui --test hud_bench -- --ignored --nocapture
use std::path::PathBuf;
use std::time::Instant;
use ui::gmst::{GmstMenuEnvironment, GmstView};
use ui::hud_driver::{create_hud, update_hud, update_hud_frame, HudEnv, HudFrame, HudInputs};
use ui::menu_eval::{EvaluatedTile, MenuInstance};

fn read(root: &PathBuf, requested: &str) -> Option<(Vec<u8>, String)> {
    let n = requested.replace('\\', "/");
    let rel = n.get(6..)?;
    let p = root.join(rel);
    Some((std::fs::read(&p).ok()?, p.display().to_string()))
}

fn snapshot(tiles: &[EvaluatedTile]) -> Vec<String> {
    tiles.iter().map(|t| format!("{} {:?} {:?} {:?} {:?} {:?} {:?}", t.path, t.x, t.y, t.visible, t.alpha, t.string, t.filename)).collect()
}

#[test]
#[ignore]
fn hud_incremental_matches_full_and_is_fast() {
    let bake = PathBuf::from(std::env::var("FNV_BAKE").unwrap_or_else(|_| "../logs/bake".into()));
    let gmst_bytes = std::fs::read(bake.join("gmst.gms1")).expect("gmst.gms1");
    let env = GmstMenuEnvironment { gmst: GmstView::parse(&gmst_bytes).unwrap() };
    let root = bake.join("ui").join("menus");
    let vh = 960.0f64;
    let vw = vh * 960.0 / 544.0;
    let load = || {
        let mut m = MenuInstance::load("menus\\main\\hud_main_menu.xml", vw, vh, |r| read(&root, r), &env).unwrap();
        create_hud(&mut m, &HudEnv::default());
        update_hud(&mut m, &HudInputs { health: 100.0, health_max: 100.0, action_points: 70.0, action_points_max: 70.0, action_points_player_vcall_22c: 0 });
        m.evaluate(&env);
        m
    };
    let mut inc = load();
    let mut full = load();
    println!("tiles={}", inc.evaluated_tiles().len());
    let (mut t_inc, mut t_full, mut evald, mut t_upd, mut t_ev) = (0u128, 0u128, 0usize, 0u128, 0u128);
    let frames = 600;
    for f in 0..frames {
        let frame = HudFrame { camera_yaw: f as f32 * 0.01, player_pos: [0.0; 3], markers: &[], messages: &[], landmark_range_squared: None, hud_opacity: 1.0, prompt: None };
        let s = Instant::now();
        update_hud_frame(&mut inc, &frame);
        t_upd += s.elapsed().as_nanos();
        let s2 = Instant::now();
        inc.evaluate_incremental(&env);
        t_ev += s2.elapsed().as_nanos();
        t_inc += s.elapsed().as_micros();
        evald += inc.last_evaluated_tile_count();
        let s = Instant::now();
        update_hud_frame(&mut full, &frame);
        full.evaluate(&env);
        t_full += s.elapsed().as_micros();
        if f % 100 == 99 {
            assert_eq!(snapshot(inc.evaluated_tiles()), snapshot(full.evaluated_tiles()), "frame {f}: incremental != full");
        }
    }
    println!("split per frame: update_hud_frame={:.1} us evaluate_incremental={:.1} us", t_upd as f64 / frames as f64 / 1000.0, t_ev as f64 / frames as f64 / 1000.0);
    println!("per frame: incremental={:.3} ms ({:.1} tiles)  full={:.3} ms", t_inc as f64 / frames as f64 / 1000.0, evald as f64 / frames as f64, t_full as f64 / frames as f64 / 1000.0);
}
