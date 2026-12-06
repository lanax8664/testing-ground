//! Lists archive textures under a prefix with their DDS size and format.
//! Usage: dds_sizes <Data dir> <prefix> <plugin>...
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let plugins: Vec<&str> = args[2..].iter().map(|s| s.as_str()).collect();
    let mut vfs = nvv_cook::Vfs::open(std::path::Path::new(&args[0]), &plugins);
    for p in vfs.list(&args[1].to_ascii_lowercase()) {
        if !p.ends_with(".dds") {
            continue;
        }
        let Some(b) = vfs.read(&p) else { continue };
        if b.len() < 128 {
            continue;
        }
        let h = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
        let w = u32::from_le_bytes([b[16], b[17], b[18], b[19]]);
        let mips = u32::from_le_bytes([b[28], b[29], b[30], b[31]]);
        println!("{p}: {w}x{h} mips {mips} {}", String::from_utf8_lossy(&b[84..88]));
    }
}
