//! c-308: parse the real terminals.trm1 (L1 bake) with the L2 reader.
fn main() {
    let path = std::env::args().nth(1).unwrap_or("../logs/bake/terminals.trm1".into());
    let bytes = std::fs::read(&path).expect("read");
    match game::terminals::TerminalPack::parse(&bytes) {
        Ok(pack) => { let t = pack.terminal(0x0004D847); println!("parsed OK; 0004D847: items={:?} difficulty={:?} header_len={:?}", t.as_ref().map(|t| t.items().count()), t.as_ref().map(|t| t.difficulty()), t.as_ref().and_then(|t| t.header()).map(str::len)); }
        Err(error) => println!("parse FAILED: {error}"),
    }
}
