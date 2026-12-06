//! Prints every block of a NIF from the archives with its fields (scalars and short lists).
//! Usage: nif_props <Data dir> <schema dir> <archive path> <plugin>...
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let plugins: Vec<&str> = a[3..].iter().map(|s| s.as_str()).collect();
    let mut vfs = nvv_cook::Vfs::open(std::path::Path::new(&a[0]), &plugins);
    let schema = fnv_nif::schema::Schema::load_dir(std::path::Path::new(&a[1])).expect("schema");
    let data = vfs.read(&a[2].to_ascii_lowercase()).expect("file");
    let file = fnv_nif::file::NifFile::parse(&data, Some(&schema)).expect("parse");
    let dec = fnv_nif::scene::Decoded::new(&file, &data, &schema);
    for i in 0..file.header.num_blocks as usize {
        let ty = file.header.block_type_name(i).unwrap_or_default();
        println!("[{i}] {ty}");
        if let Some(s) = dec.get(i as i32) {
            for (k, v) in &s.fields {
                let t = format!("{v:?}");
                if t.len() < 160 {
                    println!("    {k} = {t}");
                }
            }
        }
    }
}
