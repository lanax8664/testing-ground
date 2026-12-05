//! c-318: parse real .egm (FaceGen morph) files and print the mode counts (expect 50 sym / 30 asym).
fn main() {
    for path in std::env::args().skip(1) {
        let bytes = std::fs::read(&path).expect("read");
        match nif::egm::Egm::parse(&bytes) {
            Ok(egm) => println!("{path}: ok {} bytes, sym {} asym {}", bytes.len(), egm.symmetric_mode_count(), egm.asymmetric_mode_count()),
            Err(e) => println!("{path}: ERROR {e}"),
        }
    }
}
