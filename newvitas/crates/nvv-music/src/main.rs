//! nvv-music: cooks what music plays where, from NVForever's reading of the records
//! (`fnv_world::audio`, NVForever docs/spec-notes/audio.md §3–4):
//!
//! - audio markers (REFR with MMRK): a place, a radius and a media location controller;
//! - the controller (ALOC): the day's and the night's start, and its location sets;
//! - location sets (MSET): six stems (day outer, middle, inner; night outer, middle, inner),
//!   their levels (dB), boundaries (percent of the radius) and the layer crossfade time;
//! - the worldspace's music type (WRLD ZNAM) where no marker reaches, and the cooked
//!   interiors' own music types (CELL XCMO).
//!
//! - battle sets (MSET of the battle kind): the loop, its level, fade-out and recovery
//!   times, the intro and outro sounds (SOUN, a folder of takes); a controller's battle
//!   list, and the desert region's (`AudioExtDesertDefault`) for where no marker has one
//!   (NVForever audio.md §13).
//!
//! The MP3 files named are copied from `Data\Music` to `<cooked>/music/<hash>.mp3`, the
//! intro and outro takes from the sound archives to `<cooked>/sound/<hash>.<ext>`.
//! Dungeon and incidental music are not cooked yet.
//!
//! Usage: nvv-music <Data dir> <ESM schema dir> <cooked dir> <plugin>...
//!
//! `music/music.txt`, one line each:
//! - `set <MSET> <crossfade s> then 6 × <file|-> <dB> <boundary %>` (disabled slots `-`)
//! - `ctrl <ALOC> <day start h> <night start h> <MSET,...>`
//! - `marker <W|I><cell> <x> <y> <z> <radius> <ALOC> <use controller values 0/1> <layer 2 %>
//!   <layer 3 %> <initially disabled 0/1>`
//! - `type <W|I><cell or world> <dB> <file,...>`: a music type heard where no marker is.
//! - `bset <MSET> <loop file> <dB> <fade-out s> <recovery s> <intro file,...|-> <outro file,...|->`
//! - `battle <ALOC|default> <MSET,...>`

use fnv_esm::{LoadOrder, Plugin, Schema};
use fnv_world::audio::{self, AudioForms, MediaSetKind};
use fnv_world::WorldIndex;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

/// The main world of the game being cooked (set from the plugin list in `main`; @GP01).
fn world() -> u32 { nvv_cooked::game_profile::current().main_world() }

fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

struct Out {
    data: PathBuf,
    dir: PathBuf,
    copied: HashMap<String, Option<String>>,
    bytes: u64,
}

impl Out {
    /// A record's music file (relative to `music\`), copied; a folder gives all its MP3s.
    fn files(&mut self, file: &str) -> Vec<String> {
        let rel = file.trim_start_matches(['\\', '/']).replace('/', "\\").to_ascii_lowercase();
        let disk = self.data.join("Music").join(rel.replace('\\', std::path::MAIN_SEPARATOR_STR));
        if rel.ends_with('\\') || disk.is_dir() {
            let Ok(rd) = std::fs::read_dir(&disk) else { return Vec::new() };
            let mut names: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().to_string()).filter(|n| n.to_ascii_lowercase().ends_with(".mp3")).collect();
            names.sort();
            let base = rel.trim_end_matches('\\').to_string();
            return names.iter().filter_map(|n| self.copy(&format!("{base}\\{n}"))).collect();
        }
        self.copy(&rel).into_iter().collect()
    }

    fn copy(&mut self, rel: &str) -> Option<String> {
        let rel = rel.to_ascii_lowercase();
        if let Some(c) = self.copied.get(&rel) {
            return c.clone();
        }
        let src = self.data.join("Music").join(rel.replace('\\', std::path::MAIN_SEPARATOR_STR));
        let out = std::fs::read(&src).ok().map(|bytes| {
            let name = format!("{:016x}.mp3", hash(&rel));
            std::fs::write(self.dir.join(&name), &bytes).expect("music file");
            self.bytes += bytes.len() as u64;
            name
        });
        if out.is_none() {
            eprintln!("missing: music\\{rel}");
        }
        self.copied.insert(rel, out.clone());
        out
    }
}

/// A SOUN's files (its FNAM under `sound\`: a file, or a folder of takes) copied to
/// `<cooked>/sound`; names relative to that folder.
fn sound_takes(lo: &LoadOrder, vfs: &mut nvv_cook::Vfs, listing: &[String], cooked: &Path, soun: u32) -> Vec<String> {
    let Some((_, rec)) = fnv_world::fields::winner(lo, soun) else { return Vec::new() };
    let Ok(subs) = rec.subrecords() else { return Vec::new() };
    let Some(f) = subs.iter().find(|s| &s.sig == b"FNAM") else { return Vec::new() };
    let name: String = f.data.split(|&b| b == 0).next().unwrap_or(&[]).iter().map(|&b| b as char).collect::<String>().to_ascii_lowercase().replace('/', "\\");
    let path = format!("sound\\{name}");
    let files: Vec<String> = if path.ends_with(".wav") || path.ends_with(".ogg") {
        vec![path]
    } else {
        let folder = if path.ends_with('\\') { path } else { path + "\\" };
        listing.iter().filter(|p| p.starts_with(&folder) && !p[folder.len()..].contains('\\')).cloned().collect()
    };
    let dir = cooked.join("sound");
    let _ = std::fs::create_dir_all(&dir);
    let mut out = Vec::new();
    for f in files.iter().take(8) {
        let Some(bytes) = vfs.read(f) else { continue };
        let ext = if f.ends_with(".ogg") { "ogg" } else { "wav" };
        let rel = format!("{}.{ext}", nvv_cook::hash_name(f).trim_end_matches(".dds"));
        if std::fs::write(dir.join(&rel), bytes).is_ok() {
            out.push(rel);
        }
    }
    out
}

fn main() {
    // The game's text in the cook's code page (nvv-cooker sets NVF_CODE_PAGE).
    nvv_cooked::text::from_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let data = PathBuf::from(&args[0]);
    let schema = Schema::load_dir(Path::new(&args[1])).expect("ESM schema");
    let cooked = PathBuf::from(&args[2]);
    nvv_cooked::game_profile::set(nvv_cooked::game_profile::Game::from_plugins(&args[3..]));
    let plugins: Vec<Plugin> = args[3..].iter().map(|n| Plugin::open(data.join(n)).expect("plugin")).collect();
    let lo = LoadOrder::new(&plugins).expect("load order");
    let ix = WorldIndex::build(&lo, &schema);
    let forms = AudioForms::build(&lo, &schema);
    let dir = cooked.join("music");
    std::fs::create_dir_all(&dir).expect("music folder");
    let mut out = Out { data: data.clone(), dir: dir.clone(), copied: HashMap::new(), bytes: 0 };

    // The places: the worldspace's cells and the cooked interiors.
    let interiors: Vec<u32> = std::fs::read_to_string(cooked.join("interiors").join("interiors.txt"))
        .ok()
        .and_then(|t| nvv_cooked::interiors::InteriorData::read(&t).ok())
        .map(|d| d.interiors.iter().map(|i| i.cell).collect())
        .unwrap_or_default();
    // The worldspaces cooked: the Mojave and those its doors lead to (`worlds.txt`).
    let mut worlds: Vec<u32> = nvv_cooked::worlds::load(&cooked).iter().map(|w| w.id).collect();
    if !worlds.contains(&world()) {
        worlds.insert(0, world());
    }
    let mut world_of: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
    let mut cells: Vec<u32> = Vec::new();
    for &wid in &worlds {
        let Some(w) = ix.worldspaces.get(&wid) else { continue };
        for c in w.grid.values().copied().chain(w.persistent_cell) {
            world_of.insert(c, wid);
            cells.push(c);
        }
    }
    cells.extend(&interiors);
    let (markers, _) = audio::markers(&lo, &schema, &ix, cells.iter().copied());
    let place = |cell: u32| if interiors.contains(&cell) { format!("I{cell:08X}") } else { format!("W{:08X}", world_of.get(&cell).copied().unwrap_or(world())) };

    let mut text = String::new();
    let mut ctrls: BTreeSet<u32> = BTreeSet::new();
    let mut marker_lines = 0;
    for m in &markers {
        let Some(c) = m.controller else { continue };
        if m.radius <= 0.0 {
            continue;
        }
        ctrls.insert(c);
        text += &format!(
            "marker {} {:.0} {:.0} {:.0} {:.0} {c:08X} {} {:.3} {:.3} {}\n",
            place(m.cell),
            m.position[0],
            m.position[1],
            m.position[2],
            m.radius,
            m.use_controller_values as u8,
            m.layer2_percent,
            m.layer3_percent,
            m.initially_disabled as u8
        );
        marker_lines += 1;
    }
    let mut sets: BTreeSet<u32> = BTreeSet::new();
    let mut ctrl_lines = String::new();
    for c in &ctrls {
        let Some(ctrl) = forms.controllers.get(c) else { continue };
        let location: Vec<u32> = ctrl.sets().iter().copied().filter(|s| forms.sets.get(s).is_some_and(|x| x.kind == MediaSetKind::Location)).collect();
        sets.extend(&location);
        ctrl_lines += &format!("ctrl {c:08X} {:.2} {:.2} {}\n", ctrl.day_start_hour, ctrl.night_start_hour, location.iter().map(|s| format!("{s:08X}")).collect::<Vec<_>>().join(","));
    }
    let mut set_lines = String::new();
    for s in &sets {
        let set = &forms.sets[s];
        let mut line = format!("set {s:08X} {:.1}", set.times[2]);
        for k in 0..6 {
            let file = set.track(k).and_then(|t| out.files(t).into_iter().next()).unwrap_or_else(|| "-".into());
            line += &format!(" {file} {:.1} {:.1}", set.db[k], set.boundary_percent[k]);
        }
        set_lines += &line;
        set_lines += "\n";
    }
    // Music types where no marker reaches.
    let mut type_lines = String::new();
    let mut add_type = |key: String, music: Option<u32>, out: &mut Out| {
        let Some(t) = music.and_then(|m| forms.music.get(&m)) else { return };
        let Some(file) = t.file.as_deref() else { return };
        let files = out.files(file);
        if !files.is_empty() {
            type_lines += &format!("type {key} {:.1} {}\n", t.db, files.join(","));
        }
    };
    for &wid in &worlds {
        add_type(format!("W{wid:08X}"), audio::world_music(&lo, &schema, wid), &mut out);
    }
    for &cell in &interiors {
        add_type(format!("I{cell:08X}"), audio::cell_audio(&lo, &schema, cell).music, &mut out);
    }
    // Battle music: the controllers' battle lists, the desert region's, their sets.
    let names: Vec<&str> = args[3..].iter().map(|s| s.as_str()).collect();
    let mut vfs = nvv_cook::Vfs::open(&data, &names);
    let listing = vfs.list("sound\\fx\\mus\\");
    let is_battle = |s: &u32| forms.sets.get(s).is_some_and(|x| x.kind == MediaSetKind::Battle);
    let mut battle_lines = String::new();
    let mut battle_sets: BTreeSet<u32> = BTreeSet::new();
    for c in &ctrls {
        let Some(ctrl) = forms.controllers.get(c) else { continue };
        let list: Vec<u32> = ctrl.battle.iter().copied().filter(is_battle).collect();
        if !list.is_empty() {
            battle_sets.extend(&list);
            battle_lines += &format!("battle {c:08X} {}\n", list.iter().map(|s| format!("{s:08X}")).collect::<Vec<_>>().join(","));
        }
    }
    if let Some(r) = forms.regions.values().find(|r| r.edid.as_deref().is_some_and(|e| e.eq_ignore_ascii_case("AudioExtDesertDefault"))) {
        let list: Vec<u32> = r.battle.iter().copied().filter(is_battle).collect();
        battle_sets.extend(&list);
        battle_lines += &format!("battle default {}\n", list.iter().map(|s| format!("{s:08X}")).collect::<Vec<_>>().join(","));
    }
    let mut takes: HashMap<u32, String> = HashMap::new();
    let mut bset_lines = String::new();
    for s in &battle_sets {
        let set = &forms.sets[s];
        // The loop is the first track; the enable flags are a location set's (not read).
        let Some(file) = set.tracks[0].as_deref().and_then(|t| out.files(t).into_iter().next()) else { continue };
        let mut sound = |id: Option<u32>| -> String {
            let Some(id) = id else { return "-".into() };
            takes.entry(id).or_insert_with(|| {
                let t = sound_takes(&lo, &mut vfs, &listing, &cooked, id);
                if t.is_empty() { "-".into() } else { t.join(",") }
            }).clone()
        };
        let (intro, outro) = (sound(set.intro), sound(set.outro));
        bset_lines += &format!("bset {s:08X} {file} {:.1} {:.1} {:.1} {intro} {outro}\n", set.db[0], set.times[1], set.times[2]);
    }
    // Script music (PlayMusic): every music type, `script <MUSC> <dB> <files|->` (a type
    // without a file, 1NoMusic, stops the script's music).
    let mut script_lines = String::new();
    let mut ids: Vec<u32> = forms.music.keys().copied().collect();
    ids.sort();
    for id in ids {
        let t = &forms.music[&id];
        let files = t.file.as_deref().map(|f| out.files(f)).unwrap_or_default();
        script_lines += &format!("script {id:08X} {:.1} {}\n", t.db, if files.is_empty() { "-".to_string() } else { files.join(",") });
    }
    // The weather regions of the worldspace (`sky/regions.txt`, `nvv_game::weather`): their
    // areas, priority, flags and weather lists (NVForever `fnv_world::sky::region_weathers`).
    {
        let mut t = String::new();
        let mut n = 0;
        for r in fnv_world::sky::region_weathers(&lo, &schema).iter().filter(|r| r.world == Some(world()) && !r.weathers.is_empty()) {
            t += &format!("region {:08X} {} {} {}\n", r.form_id, r.priority, r.flags, r.edid.as_deref().unwrap_or("-"));
            for a in &r.areas {
                t += "area";
                for p in a {
                    t += &format!(" {:.0} {:.0}", p[0], p[1]);
                }
                t += "\n";
            }
            for c in &r.weathers {
                t += &format!("choice {:08X} {} {:08X}\n", c.weather, c.chance, c.global.unwrap_or(0));
            }
            n += 1;
        }
        let sky = cooked.join("sky");
        std::fs::create_dir_all(&sky).expect("sky folder");
        std::fs::write(sky.join("regions.txt"), &t).expect("regions.txt");
        println!("weather regions: {n} with a weather list in WastelandNV");
    }
    let all = set_lines + &ctrl_lines + &text + &type_lines + &bset_lines + &battle_lines + &script_lines;
    std::fs::write(dir.join("music.txt"), &all).expect("music.txt");
    println!("battle: {} lists, {} battle sets ({} cooked), {} intro/outro sounds", battle_lines.lines().count(), battle_sets.len(), bset_lines.lines().count(), takes.len());
    println!(
        "music: {marker_lines} markers, {} controllers, {} location sets, {} music types, {} files ({:.1} MiB)",
        ctrls.len(),
        sets.len(),
        all.lines().filter(|l| l.starts_with("type")).count(),
        out.copied.values().filter(|v| v.is_some()).count(),
        out.bytes as f32 / 1048576.0
    );
}
