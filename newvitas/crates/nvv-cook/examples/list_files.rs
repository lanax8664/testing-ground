//! Lists archive entries whose path contains every given word. Usage: list_files <Data dir> <word>...
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let data = std::path::Path::new(&a[1]);
    let words: Vec<String> = a[2..].iter().map(|w| w.to_lowercase()).collect();
    for e in std::fs::read_dir(data).unwrap().flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("bsa")) {
            let Ok(arc) = fnv_bsa::Archive::open(&p) else { continue };
            for f in arc.entries() {
                let path = f.path().to_lowercase();
                if words.iter().all(|w| path.contains(w.as_str())) {
                    println!("{}: {path}", p.file_name().unwrap().to_string_lossy());
                }
            }
        }
    }
}
