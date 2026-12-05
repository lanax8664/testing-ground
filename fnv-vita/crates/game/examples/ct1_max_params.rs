//! c-298 probe over the exe command table (logs/bake/cmdtable.ct1):
//!   ct1_max_params [ct1] [name-substring]  → largest parameter count, or opcodes/params of matching commands.
fn main() {
    let path = std::env::args().nth(1).unwrap_or("../logs/bake/cmdtable.ct1".into());
    let filter = std::env::args().nth(2);
    let bytes = std::fs::read(&path).expect("ct1");
    let table = game::params::CommandTable::parse(&bytes).expect("parse");
    let (mut max, mut name, mut i) = (0usize, String::new(), 0usize);
    while let Some(c) = table.command_at(i) {
        if let Some(f) = &filter { if c.name.contains(f.as_str()) { println!("{:#06x} {} params={} ref={} cond={}", c.opcode, c.name, c.params.len(), c.needs_reference, c.is_condition); } }
        if c.params.len() > max { max = c.params.len(); name = c.name.to_owned(); }
        i += 1;
    }
    if filter.is_none() { println!("commands={i} max_params={max} ({name}) size_of Param={}", std::mem::size_of::<game::params::Param<'static>>()); }
}
