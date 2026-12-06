//! Lists the image space modifiers (IMAD) and settings about the player being hurt (PC
//! aid, run by hand with --ignored).
#[test]
#[ignore]
fn list_hurt_imads() {
    let data = std::path::PathBuf::from(std::env::var_os("NVV_GAME_DATA").expect("set NVV_GAME_DATA to your game Data directory"));
    let p = fnv_esm::Plugin::open(data.join("FalloutNV.esm")).unwrap();
    let plugins = vec![p];
    let lo = fnv_esm::LoadOrder::new(&plugins).unwrap();
    for (&g, defs) in &lo.index {
        let Some(d) = defs.last() else { continue };
        let r = lo.records[d.plugin as usize][d.ordinal as usize];
        let sig = String::from_utf8_lossy(&r.header.sig).to_string();
        if sig != "IMAD" && sig != "GMST" {
            continue;
        }
        let Ok(subs) = r.subrecords() else { continue };
        let edid = subs.iter().find(|s| &s.sig == b"EDID").map(|s| String::from_utf8_lossy(&s.data).trim_end_matches('\0').to_string()).unwrap_or_default();
        let l = edid.to_ascii_lowercase();
        if sig == "GMST" && ["hit", "shake", "blur", "pain", "hurt", "imod", "imagespace", "injur", "concuss"].iter().any(|k| l.contains(k)) {
            println!("{sig} {g:08X} {edid}");
        }
    }
}
