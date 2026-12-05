//! c-322: print command-table names for opcodes (verify helper-provided opcode numbers).
fn main() {
    let ct1 = std::fs::read("../logs/bake/cmdtable.ct1").expect("cmdtable.ct1");
    let table = game::params::CommandTable::parse(&ct1).expect("parse");
    for arg in std::env::args().skip(1) {
        let op = u16::from_str_radix(arg.trim_start_matches("0x"), 16).expect("hex opcode");
        match table.lookup(op) { Some(info) => println!("{op:#06x} {:?}", info.name), None => println!("{op:#06x} (none)") }
    }
}
