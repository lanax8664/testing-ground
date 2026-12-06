//! The image space modifiers (IMAD) as the Vita plays them: each record's duration, its
//! Animatable flag and the key lists of what the Vita can show (NVForever's notes,
//! docs/spec-notes/image-modifiers.md, from xEdit's IMAD): the cinematic multiply/add
//! pairs (0x11 saturation, 0x12 contrast average luminance, 0x13 contrast, 0x14
//! brightness), the tint colour (TNAM), the fade colour (NAM3), the blur radius (BNAM) and
//! the double vision strength (VNAM).
//!
//! `ui/imads.txt`: `imad <ID> <duration> <animatable 0|1> <editor id>`, then a line a
//! track `k <name> <values>` (a key is (time, value) or (time, r, g, b, a), times 0 to 1
//! of the duration).

use fnv_esm::LoadOrder;

fn cstr(d: &[u8]) -> String {
    d.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect()
}

pub fn cook(lo: &LoadOrder) -> String {
    let mut text = String::new();
    let mut ids: Vec<u32> = lo.index.keys().copied().collect();
    ids.sort();
    for g in ids {
        let Some(d) = lo.index.get(&g).and_then(|v| v.last()) else { continue };
        let r = lo.records[d.plugin as usize][d.ordinal as usize];
        if &r.header.sig != b"IMAD" {
            continue;
        }
        let Ok(subs) = r.subrecords() else { continue };
        let edid = subs.iter().find(|s| &s.sig == b"EDID").map(|s| cstr(&s.data)).unwrap_or_default();
        let Some(dnam) = subs.iter().find(|s| &s.sig == b"DNAM").map(|s| s.data.clone()) else { continue };
        if dnam.len() < 8 {
            continue;
        }
        let animatable = u32::from_le_bytes([dnam[0], dnam[1], dnam[2], dnam[3]]) != 0;
        let duration = f32::from_le_bytes([dnam[4], dnam[5], dnam[6], dnam[7]]);
        text += &format!("imad {g:08X} {duration} {} {edid}\n", animatable as u8);
        let floats = |d: &[u8]| d.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).map(|v| format!("{v}")).collect::<Vec<_>>().join(" ");
        let tracks: [(&str, [u8; 4]); 12] = [
            ("sat_m", [0x11, b'I', b'A', b'D']),
            ("sat_a", [0x51, b'I', b'A', b'D']),
            ("avg_m", [0x12, b'I', b'A', b'D']),
            ("avg_a", [0x52, b'I', b'A', b'D']),
            ("con_m", [0x13, b'I', b'A', b'D']),
            ("con_a", [0x53, b'I', b'A', b'D']),
            ("bri_m", [0x14, b'I', b'A', b'D']),
            ("bri_a", [0x54, b'I', b'A', b'D']),
            ("tint", *b"TNAM"),
            ("fade", *b"NAM3"),
            ("blur", *b"BNAM"),
            ("dv", *b"VNAM"),
        ];
        for (name, sig) in tracks {
            if let Some(s) = subs.iter().find(|s| s.sig == sig).filter(|s| s.data.len() >= 8) {
                text += &format!("k {name} {}\n", floats(&s.data));
            }
        }
    }
    text
}

/// `ui/screenblood.txt` (the `fBloodSplatter*` and `iBloodSplatterMaxCount` settings of
/// the load order, `<name> <value>` a line) and `ui/screenblood.nvi` (`NVI1`, width,
/// height, RGBA): the splats' atlas, the colour of `textures\gore\screenbloodcolor01opt.dds`
/// with the alpha of `screenbloodalpha01opt.dds`, 2 x 2 cells [observed by NVForever,
/// docs/spec-notes/screen-splatter.md §3; the combination its hypothesis].
pub fn cook_screen_blood(lo: &LoadOrder, vfs: &mut nvv_cook::Vfs, ui: &std::path::Path) -> String {
    let mut settings = String::new();
    for (&g, defs) in &lo.index {
        let _ = g;
        let Some(d) = defs.last() else { continue };
        let r = lo.records[d.plugin as usize][d.ordinal as usize];
        if &r.header.sig != b"GMST" {
            continue;
        }
        let Ok(subs) = r.subrecords() else { continue };
        let edid = subs.iter().find(|s| &s.sig == b"EDID").map(|s| cstr(&s.data)).unwrap_or_default();
        if !(edid.starts_with("fBloodSplatter") || edid == "iBloodSplatterMaxCount") {
            continue;
        }
        let Some(v) = subs.iter().find(|s| &s.sig == b"DATA").and_then(|s| s.data.get(0..4)).map(|b| [b[0], b[1], b[2], b[3]]) else { continue };
        let value = if edid.starts_with('i') { i32::from_le_bytes(v) as f32 } else { f32::from_le_bytes(v) };
        settings += &format!("{edid} {value}\n");
    }
    std::fs::write(ui.join("screenblood.txt"), &settings).expect("screenblood.txt");
    let mut decode = |path: &str| -> Option<(u32, u32, Vec<u8>)> {
        let bytes = vfs.read(path)?;
        let h = fnv_dds::DdsHeader::parse(&bytes).ok()?;
        let (w, hh) = h.level_dims(0);
        let f = h.format().ok()?;
        let data = &bytes[h.data_offset()..];
        let rgba = fnv_dds::decode_blocks(f, w, hh, data).or_else(|| fnv_dds::to_rgba8(f, &data[..f.level_size(w, hh).min(data.len())]))?;
        Some((w, hh, rgba))
    };
    let col = decode(r"textures\gore\screenbloodcolor01opt.dds");
    let alp = decode(r"textures\gore\screenbloodalpha01opt.dds");
    let (Some((w, h, colour)), Some((wa, ha, alpha))) = (col, alp) else {
        return format!("screen blood: {} settings; the textures are missing", settings.lines().count());
    };
    if (w, h) != (wa, ha) {
        return format!("screen blood: the two textures differ in size ({w}x{h}, {wa}x{ha})");
    }
    let mut out = b"NVI1".to_vec();
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    for (c, a) in colour.chunks_exact(4).zip(alpha.chunks_exact(4)) {
        out.extend_from_slice(&[c[0], c[1], c[2], a[3]]);
    }
    std::fs::write(ui.join("screenblood.nvi"), &out).expect("screenblood.nvi");
    format!("screen blood: {} settings, a {w}x{h} atlas", settings.lines().count())
}
