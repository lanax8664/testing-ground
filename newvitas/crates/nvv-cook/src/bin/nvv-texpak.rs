//! nvv-texpak: packs the cooked textures (`cooked/textures/xx/<hash>.dds`) into
//! `cooked/textures/textures.000`, `.001`, ... and `textures.idx` (`nvv_cooked::texpak`), so
//! the Vita reads a cell's textures from a few open files instead of opening each one.
//! Also packs `actors/{models,anims,parts}` into `cooked/packs/`.
//! Existing pack entries are merged with any new/updated loose files; packed loose hash
//! files are deleted once verified unless `--keep-loose` is passed.
//!
//! Usage: nvv-texpak [--keep-loose] <cooked dir>

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let keep_loose = args.iter().any(|a| a == "--keep-loose");
    let Some(dir) = args.iter().find(|a| !a.starts_with('-')) else {
        eprintln!("usage: nvv-texpak [--keep-loose] <cooked dir>");
        std::process::exit(2);
    };
    let cooked = std::path::Path::new(dir);
    let clean_loose = !keep_loose;
    let t = std::time::Instant::now();
    match nvv_cooked::texpak::write_clean(cooked, clean_loose) {
        Ok(m) => println!(
            "textures: {} files, {:.1} MiB in {} parts of up to 32 MiB ({} written, {} loose cleaned), in {:.1} s",
            m.textures,
            m.bytes as f64 / 1048576.0,
            m.parts,
            m.written,
            m.cleaned,
            t.elapsed().as_secs_f32()
        ),
        Err(e) => {
            eprintln!("nvv-texpak: {e}");
            std::process::exit(1);
        }
    }
    // The actor folders of thousands of small files (`nvv_cooked::texpak::read_actor_file`).
    for sub in nvv_cooked::texpak::ACTOR_FOLDERS {
        let t = std::time::Instant::now();
        let src = cooked.join(nvv_cooked::actors::ACTOR_DIR).join(sub);
        let out = cooked.join(nvv_cooked::texpak::PACK_DIR);
        match nvv_cooked::texpak::write_folder_clean(&src, &out, sub, clean_loose) {
            Ok(m) => println!(
                "actors/{sub}: {} files, {:.1} MiB in {} parts ({} written, {} loose cleaned), in {:.1} s",
                m.textures,
                m.bytes as f64 / 1048576.0,
                m.parts,
                m.written,
                m.cleaned,
                t.elapsed().as_secs_f32()
            ),
            Err(e) => {
                eprintln!("nvv-texpak: actors/{sub}: {e}");
                std::process::exit(1);
            }
        }
    }
}
