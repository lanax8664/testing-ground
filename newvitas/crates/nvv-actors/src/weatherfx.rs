//! `--weatherfx`: what the weathers do besides their colours (NVForever
//! docs/spec-notes/world.md §6 "Weather sound, precipitation and lightning"): the Rainy
//! classification and its fade bytes, lightning (frequency, fades, colour) and the thunder
//! sounds, to `sky/weather_fx.txt`:
//! `wfx <WTHR> <rainy 0|1> <precip in> <precip out> <lightning 0|1> <frequency>
//! <lightning in> <lightning out> <r> <g> <b> <thunder SOUN,..|->`, only for weathers that
//! rain or flash. In the masters only Honest Hearts' two Zion storms are Rainy
//! [observed there]; no weather anywhere else rains. Their sounds' files go to
//! `sound/weather_sounds.txt` (the scripts' sound format).

use crate::Out;
use fnv_esm::LoadOrder;
use std::collections::{BTreeSet, HashMap};

pub fn cook(lo: &LoadOrder, schema: &fnv_esm::Schema, out: &mut Out) -> String {
    let mut text = String::new();
    let mut sounds: BTreeSet<u32> = BTreeSet::new();
    let (mut rainy, mut flashing) = (0, 0);
    for (pi, recs) in lo.records.iter().enumerate() {
        for r in recs.iter().filter(|r| &r.header.sig == b"WTHR") {
            let Some(id) = lo.to_global(pi, r.header.form_id) else { continue };
            // The winning record only.
            if lo.winner(id).is_none_or(|(_, w)| !std::ptr::eq(w, *r)) {
                continue;
            }
            let Some(w) = fnv_world::sky::weather(lo, schema, id) else { continue };
            let lightning = w.lightning();
            if !w.rainy && !lightning {
                continue;
            }
            let thunder: Vec<u32> = w.thunder().map(|s| s.sound).collect();
            sounds.extend(thunder.iter().copied());
            rainy += w.rainy as usize;
            flashing += lightning as usize;
            text += &format!(
                "wfx {id:08X} {} {} {} {} {} {} {} {} {} {} {} {}\n",
                w.rainy as u8,
                w.precipitation_fade.0,
                w.precipitation_fade.1,
                lightning as u8,
                w.lightning_frequency,
                w.lightning_fade.0,
                w.lightning_fade.1,
                w.lightning_color[0],
                w.lightning_color[1],
                w.lightning_color[2],
                if thunder.is_empty() { "-".to_string() } else { thunder.iter().map(|s| format!("{s:08X}")).collect::<Vec<_>>().join(",") },
                w.edid.as_deref().unwrap_or("-")
            );
        }
    }
    std::fs::create_dir_all(out.dir.join("sky")).expect("sky folder");
    std::fs::write(out.dir.join("sky").join("weather_fx.txt"), &text).expect("weather_fx.txt");
    let listing = out.vfs.list("sound\\");
    let mut cache: HashMap<u32, Option<String>> = HashMap::new();
    let mut st = String::new();
    for &s in &sounds {
        if let Some(line) = crate::sound_files(lo, out, s, &mut cache, &listing) {
            st.push_str(&format!("{s:08X} {line}\n"));
        }
    }
    std::fs::create_dir_all(out.dir.join("sound")).expect("sound folder");
    std::fs::write(out.dir.join("sound").join("weather_sounds.txt"), &st).expect("weather_sounds.txt");
    format!("weather fx: {rainy} rainy weathers, {flashing} with lightning, {} thunder sounds cooked", st.lines().count())
}
