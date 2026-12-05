//! Main-menu highlight cost (c-287). FNV_BAKE=logs/bake cargo test --release -p ui --test start_menu_bench -- --ignored --nocapture
use std::path::PathBuf;
use std::time::Instant;
use ui::gmst::{GmstMenuEnvironment, GmstView};
use ui::menu_eval::{MenuInstance, MenuValue};

fn read(root: &PathBuf, requested: &str) -> Option<(Vec<u8>, String)> {
    let n = requested.replace('\\', "/");
    let p = root.join(n.get(6..)?);
    Some((std::fs::read(&p).ok()?, p.display().to_string()))
}

#[test]
#[ignore]
fn start_menu_highlight_is_incremental() {
    let bake = PathBuf::from(std::env::var("FNV_BAKE").unwrap_or_else(|_| "../../../logs/bake".into()));
    let gmst_bytes = std::fs::read(bake.join("gmst.gms1")).expect("gmst.gms1");
    let env = GmstMenuEnvironment { gmst: GmstView::parse(&gmst_bytes).unwrap() };
    let root = bake.join("ui").join("menus");
    let mut m = MenuInstance::load("menus\\options\\start_menu.xml", 960.0 * 960.0 / 544.0, 960.0, |r| read(&root, r), &env).unwrap();
    let t = Instant::now();
    let tiles = m.evaluate(&env).to_vec();
    println!("tiles={} full={} us passes={}", tiles.len(), t.elapsed().as_micros(), m.passes());
    let c = tiles.iter().position(|t| t.path.rsplit('/').next().map_or(false, |n| n.eq_ignore_ascii_case("main_container"))).expect("main_container");
    for row in 0..6 {
        let _ = m.set_trait_index(c, "_enabled", MenuValue::Number(1.0));
        let _ = m.set_trait_index(c, "_highlight_y", MenuValue::Number(row as f64 * 30.0));
        let _ = m.set_trait_index(c, "_selected_height", MenuValue::Number(30.0));
        let t = Instant::now();
        m.evaluate_incremental(&env);
        println!("row {row}: {} us affected={} passes={}", t.elapsed().as_micros(), m.last_evaluated_indices().len(), m.passes());
    }
    let mut full = MenuInstance::load("menus\\options\\start_menu.xml", 960.0 * 960.0 / 544.0, 960.0, |r| read(&root, r), &env).unwrap();
    let _ = full.set_trait_index(c, "_enabled", MenuValue::Number(1.0));
    let _ = full.set_trait_index(c, "_highlight_y", MenuValue::Number(150.0));
    let _ = full.set_trait_index(c, "_selected_height", MenuValue::Number(30.0));
    let f = full.evaluate(&env).to_vec();
    let snap = |t: &[ui::menu_eval::EvaluatedTile]| t.iter().map(|t| format!("{} {:?} {:?} {:?} {:?} {:?} {:?}", t.path, t.x, t.y, t.width, t.height, t.visible, t.alpha)).collect::<Vec<_>>();
    assert_eq!(snap(m.evaluated_tiles()), snap(&f));
}
