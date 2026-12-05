//! Lists stats_menu.xml tiles with an id (c-289 probe). cargo test --release -p ui --test stats_ids_probe -- --ignored --nocapture
use std::path::PathBuf;
use ui::gmst::{GmstMenuEnvironment, GmstView};
use ui::menu_eval::MenuInstance;
fn read(root: &PathBuf, requested: &str) -> Option<(Vec<u8>, String)> {
    let n = requested.replace('\\', "/");
    let p = root.join(n.get(6..)?);
    Some((std::fs::read(&p).ok()?, p.display().to_string()))
}
#[test]
#[ignore]
fn stats_ids() {
    let bake = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../logs/bake"));
    let g = std::fs::read(bake.join("gmst.gms1")).unwrap();
    let env = GmstMenuEnvironment { gmst: GmstView::parse(&g).unwrap() };
    let root = bake.join("ui").join("menus");
    let mut m = MenuInstance::load(&std::env::var("MENU").unwrap_or("menus\\main\\stats_menu.xml".into()), 1694.0, 960.0, |r| read(&root, r), &env).unwrap();
    for (i, t) in m.evaluate(&env).iter().enumerate() {
        if let Some(id) = t.traits.get("id") { println!("{i} id={id:?} {}", t.path); }
    }
}
