//! c-284: compare cell-file codecs on real data: size + single-thread decode speed (PC).
use std::time::Instant;
fn main() {
    let mut archive = cells::archive::Archive::open(std::path::Path::new(&std::env::args().nth(1).unwrap())).unwrap();
    let names = archive.names().to_vec();
    let files: Vec<Vec<u8>> = names.iter().map(|n| archive.read(n).unwrap()).collect();
    let raw: usize = files.iter().map(Vec::len).sum();
    let report = |label: &str, packed: Vec<Vec<u8>>, decode: &dyn Fn(&[u8], usize) -> Vec<u8>| {
        let size: usize = packed.iter().map(Vec::len).sum();
        let start = Instant::now();
        for (p, f) in packed.iter().zip(&files) { assert_eq!(decode(p, f.len()).len(), f.len()); }
        let secs = start.elapsed().as_secs_f64();
        println!("{label:12} {:5.1}% of raw   decode {:7.0} MB/s (PC)", size as f64 * 100.0 / raw as f64, raw as f64 / 1048576.0 / secs);
    };
    report("lz4", files.iter().map(|f| lz4_flex::block::compress(f)).collect(), &|p, n| lz4_flex::block::decompress(p, n).unwrap());
    for level in [1u8, 6, 9] {
        report(&format!("deflate-{level}"), files.iter().map(|f| miniz_oxide::deflate::compress_to_vec(f, level)).collect(), &|p, _| miniz_oxide::inflate::decompress_to_vec(p).unwrap());
    }
}
