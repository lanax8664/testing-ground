//! c-041: fog defaults and the original weather colour tables.
//!
//! The legacy fog keys stay at the start of `<World>.fog`. The appended
//! SKYCOLORS section is a lossless, text sidecar for CLMT.TNAM/WLST and every
//! linked WTHR.NAM0 table (including New Vegas High Noon and Midnight).
use esm::{FormId, FourCC};
use std::fmt::Write as _;

fn u32_at(b: &[u8], n: usize) -> Option<u32> {
    b.get(n..n + 4)
        .map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn f32_at(b: &[u8], n: usize) -> Option<f32> {
    u32_at(b, n).map(f32::from_bits)
}

pub fn fog_text(plugin: &esm::Plugin, world_edid: &str) -> Result<String, String> {
    let wrld = plugin
        .find_by_editor_id(world_edid, Some(esm::sig::WRLD))
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no WRLD {world_edid}"))?;
    let wr = plugin.record(wrld).map_err(|e| e.to_string())?;
    let clmt_id = wr
        .get(FourCC::new(b"CNAM"))
        .and_then(|s| u32_at(&s.data, 0))
        .ok_or("WRLD has no CNAM (climate)")?;
    let clmt = plugin.get(FormId(clmt_id)).ok_or("climate not found")?;
    let cr = plugin.record(clmt).map_err(|e| e.to_string())?;
    let wl = cr.get(FourCC::new(b"WLST")).ok_or("CLMT has no WLST")?;

    // FNV WLST entries are weather FormID + signed chance + global FormID
    // (12 bytes). Retain the old 8-byte reader for four-field legacy records.
    let stride = if wl.data.len() % 12 == 0 {
        12
    } else if wl.data.len() % 8 == 0 {
        8
    } else {
        return Err(format!("CLMT WLST has invalid length {}", wl.data.len()));
    };
    let entry_count = wl.data.len() / stride;
    if entry_count == 0 {
        return Err("empty WLST".to_string());
    }

    let mut best: Option<(u32, i32)> = None;
    for entry in wl.data.chunks_exact(stride) {
        let weather_id = u32_at(entry, 0).unwrap_or(0);
        let chance = u32_at(entry, 4).unwrap_or(0) as i32;
        if best.map_or(true, |(_, best_chance)| chance > best_chance) {
            best = Some((weather_id, chance));
        }
    }
    let (wthr_id, chance) = best.ok_or("empty WLST")?;
    let wthr = plugin.get(FormId(wthr_id)).ok_or("weather not found")?;
    let wname = plugin.editor_id_of(wthr).ok().flatten().unwrap_or_default();
    let w = plugin.record(wthr).map_err(|e| e.to_string())?;
    let f = w.get(FourCC::new(b"FNAM")).ok_or("WTHR has no FNAM")?;
    let v: Vec<f32> = (0..f.data.len() / 4)
        .filter_map(|i| f32_at(&f.data, i * 4))
        .collect();
    if v.len() < 6 {
        return Err(format!("FNAM too short ({} B)", f.data.len()));
    }

    // Keep the existing fog colour choice: FNV type 1, High Noon slot 4;
    // the 4-time layout uses Day slot 1.
    let mut fog_rgb = [0.6f32, 0.6, 0.6];
    if let Some(n0) = w.get(FourCC::new(b"NAM0")) {
        let times = if n0.data.len() >= 10 * 6 * 4 { 6 } else { 4 };
        let time = if times == 6 { 4 } else { 1 };
        let at = (1 * times + time) * 4;
        if let Some(color) = n0.data.get(at..at + 3) {
            fog_rgb = [
                color[0] as f32 / 255.0,
                color[1] as f32 / 255.0,
                color[2] as f32 / 255.0,
            ];
        }
    }

    let mut text = format!(
        "# fog for {world_edid}: climate {clmt_id:08X}, weather {wthr_id:08X} {wname} (chance {chance}), FNAM {} floats\n\
         day_near {}\nday_far {}\nnight_near {}\nnight_far {}\nday_power {}\nnight_power {}\n\
         color {:.3} {:.3} {:.3}\n\
         # Vita tuning (not from the game): fog resistance for big chunks, darkening floor, cull margin\n\
         big_chunk_radius 1200\nbig_chunk_resist 0.6\ndark_floor 0.45\nenabled 0\n",
        v.len(), v[0], v[1], v[2], v[3], v[4], v[5],
        fog_rgb[0], fog_rgb[1], fog_rgb[2]
    );

    // Append the full climate data needed by the runtime. TNAM uses six bytes
    // in the FNV record; the first four are 10-minute time boundaries.
    let tnam = cr.get(FourCC::new(b"TNAM")).ok_or("CLMT has no TNAM")?;
    if tnam.data.len() < 6 {
        return Err(format!("CLMT TNAM too short ({} B)", tnam.data.len()));
    }
    writeln!(&mut text, "SKYCOLORS 1").unwrap();
    writeln!(&mut text, "CLIMATE {clmt_id:08X}").unwrap();
    write!(&mut text, "TNAM 6").unwrap();
    for value in &tnam.data[..6] {
        write!(&mut text, " {value}").unwrap();
    }
    text.push('\n');
    writeln!(&mut text, "WLST {entry_count}").unwrap();

    // Preserve every weather row in original list order, not only the most
    // likely one used for the old fog summary. Keep chance/global IDs verbatim.
    for entry in wl.data.chunks_exact(stride) {
        let weather_id = u32_at(entry, 0).unwrap_or(0);
        let weather_chance = u32_at(entry, 4).unwrap_or(0) as i32;
        let global_id = if stride == 12 {
            u32_at(entry, 8).unwrap_or(0)
        } else {
            0
        };

        if weather_id == 0 {
            writeln!(
                &mut text,
                "WEATHER {weather_id:08X} {weather_chance} {global_id:08X} 0 0"
            )
            .unwrap();
            text.push_str("ENDWEATHER\n");
            continue;
        }

        let weather_entry = plugin
            .get(FormId(weather_id))
            .ok_or_else(|| format!("WLST weather {weather_id:08X} not found"))?;
        let weather_record = plugin.record(weather_entry).map_err(|e| e.to_string())?;
        let transition_delta = weather_record
            .get(FourCC::new(b"DATA"))
            .and_then(|data| data.data.get(3).copied())
            .unwrap_or(0);
        let nam0 = weather_record
            .get(FourCC::new(b"NAM0"))
            .ok_or_else(|| format!("WTHR {weather_id:08X} has no NAM0"))?;
        let time_count = if nam0.data.len() >= 10 * 6 * 4 {
            6usize
        } else if nam0.data.len() >= 10 * 4 * 4 {
            4usize
        } else {
            return Err(format!(
                "WTHR {weather_id:08X} NAM0 too short ({} B)",
                nam0.data.len()
            ));
        };
        let required_bytes = 10 * time_count * 4;
        if nam0.data.len() < required_bytes {
            return Err(format!("WTHR {weather_id:08X} NAM0 truncated"));
        }

        writeln!(
            &mut text,
            "WEATHER {weather_id:08X} {weather_chance} {global_id:08X} {time_count} {transition_delta}"
        )
        .unwrap();

        // NAM0 is ten types, each containing all time slots as RGBA bytes.
        // Preserve every channel and both New Vegas-only time slots.
        for color_type in 0..10 {
            for time in 0..time_count {
                let at = (color_type * time_count + time) * 4;
                writeln!(
                    &mut text,
                    "C {color_type} {time} {} {} {} {}",
                    nam0.data[at],
                    nam0.data[at + 1],
                    nam0.data[at + 2],
                    nam0.data[at + 3]
                )
                .unwrap();
            }
        }
        text.push_str("ENDWEATHER\n");
    }
    text.push_str("ENDSKYCOLORS\n");
    Ok(text)
}
