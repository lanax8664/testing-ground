//! c-243 real-data probe: FNV_BAKE=$PWD/../logs/bake cargo test --release -p ui --test gmst_probe -- --ignored --nocapture
use ui::gmst::GmstView;
#[test]
#[ignore]
fn probe_inventory_strings() {
    let bake = std::path::PathBuf::from(std::env::var("FNV_BAKE").unwrap());
    let bytes = std::fs::read(bake.join("gmst.gms1")).unwrap();
    let view = GmstView::parse(&bytes).unwrap();
    for name in ["sInventoryWeight", "sInventoryRepair", "sPCMenuHintE", "sTakeAll", "sCancel", "sInventoryDrop"] {
        println!("{name}: string={:?} f32={:?}", view.get_string(name), view.get_f32(name));
    }
}
