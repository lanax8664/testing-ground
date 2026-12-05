//! c-294: print the baked flags of DLG1 INFOs.  cargo run -p game --example dlg_info_flags -- <file.dialogue> <hex>...
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let bytes = std::fs::read(&args[1]).unwrap();
    let mut table = game::dialogue::DialogueTable::new();
    table.parse_dlg1(&bytes).unwrap();
    for hex in &args[2..] {
        let id = u32::from_str_radix(hex, 16).unwrap();
        match table.infos[..table.info_count].iter().find(|i| i.form_id == id) {
            Some(info) => println!("{id:08X} flags={:#x} ctda={}", info.flags, info.ctda_count),
            None => println!("{id:08X} not in table"),
        }
    }
}
