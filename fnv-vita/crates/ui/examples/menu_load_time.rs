//! c-307: PC timing of the start-up menu loads (inventory / container) step by step.
//! cargo run --release -p ui --example menu_load_time -- <bake_dir>
use std::time::Instant;
use ui::menu_eval::MenuInstance;

fn main() {
    let root = std::path::PathBuf::from(std::env::args().nth(1).unwrap_or("../logs/bake".into()));
    let gmst_bytes = std::fs::read(root.join("gmst.gms1")).expect("gmst");
    let gmst = ui::gmst::GmstView::parse(&gmst_bytes).expect("gmst parse");
    let env = ui::gmst::GmstMenuEnvironment { gmst };
    let menus = root.join("ui").join("menus");
    let read = |req: &str| {
        let n = req.replace('/', "\\");
        let rel = n.get(6..)?.replace('\\', "/");
        let p = menus.join(&rel);
        std::fs::read(&p).ok().map(|b| (b, p.display().to_string()))
    };
    for file in [ui::inventory_driver::INVENTORY_MENU_FILE, "menus\\container_menu.xml"] {
        let t = Instant::now();
        let mut menu = MenuInstance::load(file, 1280.0, 720.0, read, &env).expect("load");
        let t_load = t.elapsed();
        let t = Instant::now();
        if file == ui::inventory_driver::INVENTORY_MENU_FILE {
            let (build, _) = ui::inventory_driver::create_inventory_menu(&mut menu, &env).expect("create");
            ui::inventory_driver::update_inventory_menu(&mut menu, &[], &build, 0, ui::inventory_driver::InventoryTab::Weapons);
        }
        let t_create = t.elapsed();
        let t = Instant::now();
        let retained = ui::menu_retained::RetainedMenu::new(menu, &env);
        let t_ret = t.elapsed();
        println!("{file}: load {t_load:?} create+update {t_create:?} retained {t_ret:?} items {}", retained.items().len());
    }
}
