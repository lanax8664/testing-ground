//! c-041: fog defaults from the game's own weather (round 16 S-6): WRLD.CNAM → CLMT.WLST (most likely weather) →
//! WTHR.FNAM (day near, day far, night near, night far, day power, night power) + NAM0 fog colour at noon.
//! Writes `<World>.fog` as `key value` lines; the runtime reads it at start (numbers stay tuneable on the card).
use esm::{FormId, FourCC};

fn u32_at(b: &[u8], n: usize) -> Option<u32> { b.get(n..n + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]])) }
fn f32_at(b: &[u8], n: usize) -> Option<f32> { u32_at(b, n).map(f32::from_bits) }

pub fn fog_text(plugin: &esm::Plugin, world_edid: &str) -> Result<String, String> {
    let wrld = plugin.find_by_editor_id(world_edid, Some(esm::sig::WRLD)).map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no WRLD {world_edid}"))?;
    let wr = plugin.record(wrld).map_err(|e| e.to_string())?;
    let clmt_id = wr.get(FourCC::new(b"CNAM")).and_then(|s| u32_at(&s.data, 0)).ok_or("WRLD has no CNAM (climate)")?;
    let clmt = plugin.get(FormId(clmt_id)).ok_or("climate not found")?;
    let cr = plugin.record(clmt).map_err(|e| e.to_string())?;
    let wl = cr.get(FourCC::new(b"WLST")).ok_or("CLMT has no WLST")?;
    // entry = weather u32 + chance i32 (+ global u32 in FNV): stride 12 if divisible, else 8
    let stride = if wl.data.len() % 12 == 0 { 12 } else { 8 };
    let mut best: Option<(u32, i32)> = None;
    for e in wl.data.chunks_exact(stride) {
        let (w, ch) = (u32_at(e, 0).unwrap_or(0), u32_at(e, 4).unwrap_or(0) as i32);
        if best.map_or(true, |(_, b)| ch > b) { best = Some((w, ch)); }
    }
    let (wthr_id, chance) = best.ok_or("empty WLST")?;
    let wthr = plugin.get(FormId(wthr_id)).ok_or("weather not found")?;
    let wname = plugin.editor_id_of(wthr).ok().flatten().unwrap_or_default();
    let w = plugin.record(wthr).map_err(|e| e.to_string())?;
    let f = w.get(FourCC::new(b"FNAM")).ok_or("WTHR has no FNAM")?;
    let v: Vec<f32> = (0..f.data.len() / 4).filter_map(|i| f32_at(&f.data, i * 4)).collect();
    if v.len() < 6 { return Err(format!("FNAM too short ({} B)", f.data.len())); }
    // NAM0: colour types (sky upper, fog, …) × times of day, 4 bytes RGBX each; FNV has 6 times (noon = 4), FO3 4 (day = 1)
    let mut fog_rgb = [0.6f32, 0.6, 0.6];
    if let Some(n0) = w.get(FourCC::new(b"NAM0")) {
        let times = if n0.data.len() >= 10 * 6 * 4 { 6 } else { 4 };
        let col = if times == 6 { 4 } else { 1 };
        let at = (1 * times + col) * 4; // type 1 = fog
        if let Some(c) = n0.data.get(at..at + 3) { fog_rgb = [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0]; }
    }
    Ok(format!(
        "# fog for {world_edid}: climate {clmt_id:08X}, weather {wthr_id:08X} {wname} (chance {chance}), FNAM {} floats\n\
         day_near {}\nday_far {}\nnight_near {}\nnight_far {}\nday_power {}\nnight_power {}\n\
         color {:.3} {:.3} {:.3}\n\
         # Vita tuning (not from the game): fog resistance for big chunks, darkening floor, cull margin\n\
         big_chunk_radius 1200\nbig_chunk_resist 0.6\ndark_floor 0.45\nenabled 0\n",
        v.len(), v[0], v[1], v[2], v[3], v[4], v[5], fog_rgb[0], fog_rgb[1], fog_rgb[2]))
}
