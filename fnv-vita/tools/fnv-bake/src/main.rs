#![allow(dead_code)] // report-only fields kept for future use
//! fnv-bake — bake one interior cell into a Vita-ready .vpak (+ .glb + report).
//! std only + path crates esm, bsa, nif, vpak.

mod dialogue_gem;
mod talk;
mod quests;
mod items;
mod containers;
mod forms;
mod opcode_scan;
mod sound;
mod fonts;
mod cmdtable;
use ui::menus; // c-188: moved to crates/ui
use ui::menu_eval; // c-188
use ui::hud_driver; // c-188 (50-B)
mod gmst;
mod uibake; // c-152 (47-A)
mod questrun;
mod assetbake; // c-141 (45-A2)
mod voice;
mod sfx;
mod music; // c-225: PC-only MP3 music baker.
mod ui_sounds;
mod loadscreens; // c-234 (68-B1)
mod loadscreen_textures; // c-234 (68-B1 part 2)
mod loading_settings;
mod vis_harness;
mod visibility;
mod bake;
mod cell;
mod blend;
mod doors;
mod pick;
mod pick_bake;
mod foliage;
#[allow(dead_code)]
mod actors;
mod actor_instances; // 54-D part 2: separate ACT1 actor geometry
mod anim_bake;
mod idle_tree; // c-365 // ANM1 per-actor idle animation sidecar
mod anim_check; // ACT1 v4 versus ANM1 shared CPU skinning validator
mod packages_bake; // c-184 (52-A)
mod simplify_gpt;
mod simplify_ds;
mod fog;
mod exterior;
mod world;
mod navmesh_bake;
#[allow(dead_code)]
mod verify;
mod dxt;
mod tex_stats;
mod glb;
mod raster;
mod menu_shot;
mod mapmarkers; // c-276: fast travel / Pip-Boy map markers
mod actor_base_bake; // c-276: ABT1 actor base data
mod physics_scan;
mod terminals; // c-308 L1
use std::env;
use std::path::PathBuf;
use std::process;

fn main() {
    let mut data = PathBuf::from(
        "/mnt/internal-dsk/SteamLibrary/steamapps/common/Fallout New Vegas/Data",
    );
    let mut out = PathBuf::from("../logs/bake");
    let mut cap: u32 = 256; // owner 2026-11-28: 512 not visible at 960x544; halves the pack (28.5 -> 14.4 MB)
    let mut chunk: f32 = 512.0;
    let mut euler = "xyz".to_string();
    let mut cmd = String::new();
    let mut arg1 = String::new();
    let mut arg2 = String::new();
    let mut arg3 = String::new();
    let mut arg4 = String::new();
    let mut arg5 = String::new();
    let mut arg6 = String::new();
    let mut pick_args: Vec<String> = Vec::new(); // c-327 P2
    let mut w = 960u32;
    let mut h = 544u32;
    let mut detail = false;
    let mut args = env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--data" => data = PathBuf::from(args.next().unwrap_or_default()),
            "--out" => out = PathBuf::from(args.next().unwrap_or_default()),
            "--cap" => cap = args.next().unwrap_or_default().parse().unwrap_or(256),
            "--chunk" => chunk = args.next().unwrap_or_default().parse().unwrap_or(512.0),
            "--euler" => euler = args.next().unwrap_or_else(|| "xyz".into()),
            "--w" => w = args.next().unwrap_or_default().parse().unwrap_or(960),
            "--h" => h = args.next().unwrap_or_default().parse().unwrap_or(544),
            "--detail" => detail = true,
            "anim-check" => {
                cmd = a;
                arg1 = args.next().unwrap_or_default();
                break;
            }
            "menu-shot" => {
                cmd = a;
                arg1 = args.next().unwrap_or_default();
                arg2 = args.next().unwrap_or_default();
                arg3 = args.next().unwrap_or_default();
                break;
            }
            "bake" | "bake-ext" | "bake-world" | "verify" | "fog" | "simplify-test" | "tri-count" | "prop-scan" | "actors" | "dump-rec" | "dialogue" | "dialogue-gem" | "talk" | "quests" | "items" | "containers" | "forms" | "opcode-scan" | "sound-scan" | "cmdtable" | "menus" | "menu-eval" | "gmst-bake" | "ui-bake" | "font-bake" | "questrun" | "qpack" | "voice" | "sfx" | "music" | "av-names" | "list-interiors" | "actor-base" | "dialogue-generic" | "map-markers" | "music-markers" | "ui-sounds" | "chunk-stats" | "tex-stats" | "terminals" | "loadscreens" | "title-music" | "forms-split" | "card-test" | "kf-scan" | "nif-strings" | "packages" | "physics-scan" | "items-bake" | "navmesh" | "check" | "render" | "frame-cost" | "scan-scene" | "vis-selftest" | "vis-house" | "vis-proof" | "asset-bake" | "asset-inspect" | "asset-store" | "pick-rebake" | "chargen" | "msg-buttons" | "idle-pick" => {
                cmd = a;
                if cmd == "pick-rebake" { // c-327 P2
                    pick_args.extend(args.by_ref());
                    break;
                } else if cmd == "music-markers" {
                    // Coordinates may be negative; consume all three arguments verbatim (64-E3).
                    arg1 = args.next().unwrap_or_default();
                    arg2 = args.next().unwrap_or_default();
                    arg3 = args.next().unwrap_or_default();
                } else if cmd == "frame-cost" {
                    // The view may contain negative world coordinates; consume every field verbatim.
                    arg1 = args.next().unwrap_or_default();
                    arg2 = args.next().unwrap_or_default();
                    arg3 = args.next().unwrap_or_default();
                    arg4 = args.next().unwrap_or_default();
                    arg5 = args.next().unwrap_or_default();
                    arg6 = args.next().unwrap_or_default();
                    break;
                } else if let Some(v) = args.next() {
                    if v == "--detail" {
                        detail = true;
                        arg1 = args.next().unwrap_or_default();
                    } else if !v.starts_with('-') || v.contains(',') { // c-192: grid args like -17,0 are values, not options (from 54-C)
                        arg1 = v;
                    }
                }
            }
            other => {
                eprintln!("unknown arg {other}");
                process::exit(2);
            }
        }
    }
    if cmd.is_empty() {
        eprintln!("usage: fnv-bake [--data DIR] [--out DIR] [--cap N] [--chunk F] [--euler xyz|zyx] [--w N] [--h N] <bake|bake-ext|bake-world|check|render|frame-cost|scan-scene|physics-scan|asset-bake|asset-inspect|asset-store|music|music-markers|tex-stats|menu-shot|anim-check> [args]");
        process::exit(2);
    }
    let result = match cmd.as_str() {
        "bake" => {
            let eid = if arg1.is_empty() {
                "GSDocMitchellHouse".into()
            } else {
                arg1
            };
            bake::run_bake(&data, &out, &eid, cap, chunk, &euler, None)
        }
        // [M-18] exterior block: bake-ext; FNV_EXT_CELL="gx,gy" grid cell (default -18,0 = Doc Mitchell front door),
        // FNV_EXT_R radius in cells (default 0 = one cell). Pack name "WastelandNV_<gx>_<gy>" (doors.rs links interiors to it).
        "bake-ext" => {
            let g: Vec<i32> = std::env::var("FNV_EXT_CELL").unwrap_or("-18,0".into()).split(',').filter_map(|s| s.trim().parse().ok()).collect();
            let g = if g.len() == 2 { g } else { vec![-18, 0] };
            let name = format!("WastelandNV_{}_{}", g[0], g[1]);
            let at: Vec<f32> = format!("{},{}", g[0] as f32 * 4096.0 + 2048.0, g[1] as f32 * 4096.0 + 2048.0).split(',').filter_map(|s| s.trim().parse().ok()).collect();
            let r: i32 = std::env::var("FNV_EXT_R").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
            if at.len() != 2 { Err("bad FNV_EXT_CELL".to_string()) } else {
                bake::run_bake(&data, &out, &name, cap, chunk, &euler, Some(("WastelandNV", [at[0], at[1]], r)))
            }
        }
        "bake-world" => {
            let worldspace = if arg1.is_empty() { "WastelandNV" } else { arg1.as_str() };
            world::run_world(&data, &out, worldspace, cap, chunk, &euler) // c-184 (51-C2)
        }
        // round 14 (Gemini base + Claude): laptop cell verifier; FNV_SWEEP=1 adds the convention ranking
        "verify" => (|| -> Result<(), String> {
            let plugin = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            let arch = bake::ArchiveSet::open(&data, &["Update.bsa", "Fallout - Meshes.bsa", "Fallout - Misc.bsa"])?;
            let eid = if arg1.is_empty() { "GSDocMitchellHouse".to_string() } else { arg1.clone() };
            let (res, text) = verify::run_verify(&plugin, &arch, &eid, std::env::var("FNV_SWEEP").is_ok())?;
            print!("{text}");
            if res.iter().all(|r| r.passed) { Ok(()) } else { Err(format!("{eid}: {} check(s) FAILED", res.iter().filter(|r| !r.passed).count())) }
        })(),
        "simplify-test" => bake::run_simplify_test(&data),
        "tri-count" => bake::run_tri_count(&data, &arg1),
        "prop-scan" => bake::run_prop_scan(&data, &arg1),
        // c-072: structural record dump for helper rounds: `dump-rec EDID[,EDID..]` or `dump-rec npc-info:<NPC EDID>`
        // (INFOs whose CTDA GetIsID (72) names the NPC). Text subrecords (NAM1, SCTX, CNAM, DESC, NNAM) are length-only:
        // no game text leaves the machine.
        "dump-rec" => (|| -> Result<(), String> {
            let plugin = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            let text_only_len = [b"NAM1", b"SCTX", b"CNAM", b"DESC", b"NNAM", b"RNAM"];
            let dump = |ent: &esm::RecordEntry| {
                let Ok(rec) = plugin.record(ent) else { println!("  (unreadable)"); return };
                let eid = rec.editor_id().unwrap_or_default();
                println!("{} {:08X} flags={:08X} eid={eid} top={}", ent.header.kind, ent.header.form_id.0, ent.header.flags, ent.top_group);
                for s in &rec.subrecords {
                    let k = s.kind.0;
                    let txt = if std::env::var("FNV_DUMP_TEXT").is_ok() && &k == b"SCTX" { format!("\n{}", String::from_utf8_lossy(&s.data)) } else if text_only_len.iter().any(|t| **t == k) { format!("<text {} bytes>", s.data.len()) }
                        else if &k == b"CTDA" && s.data.len() >= 24 {
                            let u = |o: usize| u32::from_le_bytes([s.data[o], s.data[o + 1], s.data[o + 2], s.data[o + 3]]);
                            format!("type={:02X} comp={} func={} p1={:08X} p2={:08X} runon={}", s.data[0], f32::from_bits(u(4)), u(8) & 0xFFFF, u(12), u(16), if s.data.len() >= 24 { u(20) } else { 0 })
                        } else if s.data.len() > 1 && s.data[..s.data.len() - 1].iter().all(|&b| (32..127).contains(&b)) && *s.data.last().unwrap() == 0 {
                            let z = s.zstring(); format!("\"{}\"", &z[..z.len().min(48)])
                        } else { format!("{:02X?}", &s.data[..s.data.len().min(if std::env::var("FNV_DUMP_FULL").is_ok() { 4096 } else { 24 })]) };
                    println!("  {} {:>4} {txt}", s.kind, s.data.len());
                }
            };
            // c-356: "cond:FUNC:PARAM1" lists every INFO with that condition (e.g. cond:79:00104C1C).
            if let Some(spec) = arg1.strip_prefix("cond:") {
                let mut it = spec.split(':');
                let func: u32 = it.next().and_then(|s| s.parse().ok()).ok_or("cond:FUNC:PARAM1")?;
                let p1 = it.next().and_then(|s| u32::from_str_radix(s, 16).ok()).ok_or("cond:FUNC:PARAM1")?;
                for ent in plugin.records_of_type(esm::FourCC::new(b"INFO")) {
                    let Ok(rec) = plugin.record(ent) else { continue };
                    if rec.get_all(esm::FourCC::new(b"CTDA")).any(|s| s.data.len() >= 16 && u32::from_le_bytes([s.data[8], s.data[9], s.data[10], s.data[11]]) & 0xFFFF == func && u32::from_le_bytes([s.data[12], s.data[13], s.data[14], s.data[15]]) == p1) { dump(ent); }
                }
                return Ok(());
            }
            if let Some(npc) = arg1.strip_prefix("npc-info:") {
                let n = plugin.find_by_editor_id(npc, None).map_err(|e| e.to_string())?.ok_or("npc not found")?;
                let fid = n.header.form_id.0;
                let mut count = 0;
                for ent in plugin.records_of_type(esm::FourCC::new(b"INFO")) {
                    let Ok(rec) = plugin.record(ent) else { continue };
                    if rec.get_all(esm::FourCC::new(b"CTDA")).any(|s| s.data.len() >= 16 && u32::from_le_bytes([s.data[8], s.data[9], s.data[10], s.data[11]]) & 0xFFFF == 72
                        && u32::from_le_bytes([s.data[12], s.data[13], s.data[14], s.data[15]]) == fid) { dump(ent); count += 1; }
                }
                println!("# {count} INFO records with GetIsID {npc}");
            } else {
                // c-292: "sctx:XXXXXXXX" prints a script's source text LOCALLY (game text: never paste it into helper requests).
                if let Some(hex) = arg1.strip_prefix("sctx:") {
                    let fid = u32::from_str_radix(hex.trim_start_matches("0x"), 16).map_err(|e| e.to_string())?;
                    if let Some(ent) = plugin.records().iter().find(|e| e.header.form_id.0 == fid) {
                        if let Ok(rec) = plugin.record(ent) { if let Some(s) = rec.get(esm::FourCC::new(b"SCTX")) { println!("{}", String::from_utf8_lossy(&s.data)); } }
                    }
                    return Ok(());
                }
                // c-292: "rsctx:EDID" prints a record's embedded SCTX texts (quest stage results) LOCALLY with the preceding INDX.
                if let Some(edid) = arg1.strip_prefix("rsctx:") {
                    if let Some(ent) = plugin.find_by_editor_id(edid, None).map_err(|e| e.to_string())? {
                        let rec = plugin.record(ent).map_err(|e| e.to_string())?;
                        let mut index = 0u16;
                        for s in &rec.subrecords { if &s.kind.0 == b"INDX" && s.data.len() >= 2 { index = u16::from_le_bytes([s.data[0], s.data[1]]); } if &s.kind.0 == b"SCTX" { println!("--- stage {index}\n{}", String::from_utf8_lossy(&s.data)); } }
                    }
                    return Ok(());
                }
                // c-292: "refs-to:XXXXXXXX" lists every record whose SCRO (script reference) names that form.
                if let Some(hex) = arg1.strip_prefix("refs-to:") {
                    let fid = u32::from_str_radix(hex.trim_start_matches("0x"), 16).map_err(|e| e.to_string())?;
                    for ent in plugin.records() {
                        let Ok(rec) = plugin.record(ent) else { continue };
                        if rec.get_all(esm::FourCC::new(b"SCRO")).any(|s| s.data.len() >= 4 && u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]) == fid) {
                            println!("{} {:08X} eid={}", ent.header.kind, ent.header.form_id.0, rec.editor_id().unwrap_or_default());
                        }
                    }
                    return Ok(());
                }
                // c-296: "uses:XXXXXXXX" lists records whose SCRI (script) or NAME (placed base) is that form.
                if let Some(hex) = arg1.strip_prefix("uses:") {
                    let fid = u32::from_str_radix(hex.trim_start_matches("0x"), 16).map_err(|e| e.to_string())?;
                    let is = |s: &esm::Subrecord| s.data.len() >= 4 && u32::from_le_bytes([s.data[0], s.data[1], s.data[2], s.data[3]]) == fid;
                    for ent in plugin.records() {
                        let Ok(rec) = plugin.record(ent) else { continue };
                        if rec.get(esm::FourCC::new(b"SCRI")).map_or(false, |s| is(s)) || rec.get(esm::FourCC::new(b"NAME")).map_or(false, |s| is(s)) {
                            println!("{} {:08X} eid={} cell={:?}", ent.header.kind, ent.header.form_id.0, rec.editor_id().unwrap_or_default(), ent.cell.map(|c| format!("{:08X}", c.0)));
                        }
                    }
                    return Ok(());
                }
                // c-291: "fid:XXXXXXXX" looks a record up by form id.
                if let Some(hex) = arg1.strip_prefix("fid:") {
                    for h in hex.split(',') {
                        let fid = u32::from_str_radix(h.trim_start_matches("0x"), 16).map_err(|e| e.to_string())?;
                        match plugin.records().iter().find(|e| e.header.form_id.0 == fid) { Some(ent) => { if let Some(w) = ent.world { println!("# world {:08X}", w.0); } dump(ent) }, None => println!("# not found: {h}") }
                    }
                    return Ok(());
                }
                for e in arg1.split(',') {
                    match plugin.find_by_editor_id(e, None).map_err(|e| e.to_string())? { Some(ent) => dump(ent), None => println!("# not found: {e}") }
                }
            }
            Ok(())
        })(),
        // c-073 round 27 candidates: GPT (`dialogue`) vs Gemini (`dialogue-gem`), compared on the real ESM
        "dialogue" => (|| -> Result<(), String> {
            let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            crate::dialogue_gem::run_dialogue_summary(&p, &arg1)?;
            let b = crate::dialogue_gem::bake_dialogue(&p, &arg1)?;
            std::fs::write(out.join(format!("{arg1}.dialogue")), &b).map_err(|e| e.to_string())?;
            println!("wrote {} bytes", b.len());
            Ok(())
        })(),
        "anim-check" => anim_check::run(&out, &arg1),
        "navmesh" => navmesh_bake::run(&data, &out, &arg1), // c-192 (54-C)
        "talk" => (|| -> Result<(), String> { let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?; talk::run(&p, &arg1) })(),
        "items-bake" => (|| -> Result<(), String> {
            let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            let (b, counts) = items::bake_items_it1(&p)?;
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            std::fs::write(out.join("items.it1"), &b).map_err(|e| e.to_string())?;
            for (kind, count) in ["ALCH", "AMMO", "ARMO", "BOOK", "CCRD", "CHIP", "IMOD", "KEYM", "MISC", "NOTE", "WEAP"].iter().zip(counts) {
                println!("{kind}: {count}");
            }
            println!("items.it1: {} records, {} bytes", u32::from_le_bytes([b[8], b[9], b[10], b[11]]), b.len());
            Ok(())
        })(),
        "quests" => (|| -> Result<(), String> { let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?; let b = quests::bake_quests(&p)?; std::fs::write(out.join("quests.qst"), &b).map_err(|e| e.to_string())?; println!("quests.qst {} bytes", b.len()); let mut log = Box::new(game::quests::QuestLog::new()); log.load_qst1(&b).map_err(|e| e.to_string())?; println!("runtime QuestLog loaded {} quests", log.count); for q in &log.quests[..log.count] { println!("  quest {:08X}", q.quest_id); } Ok(()) })(),
        "items" => (|| -> Result<(), String> { let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?; let b = items::bake_cell_items(&p, &arg1)?; std::fs::write(out.join(format!("{arg1}.items")), &b).map_err(|e| e.to_string())?; println!("{arg1}.items {} bytes", b.len()); Ok(()) })(),
        "containers" => (|| -> Result<(), String> {
            let plugin = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            let cells: Vec<&str> = if arg1.eq_ignore_ascii_case("goodsprings") {
                vec!["GSDocMitchellHouse", "GSGeneralStore", "GSProspectorSaloonInterior", "WastelandNV_-18_0"]
            } else {
                vec![arg1.as_str()]
            };
            for cell in cells {
                let (bytes, counts) = containers::bake_cell_containers(&plugin, cell)?;
                std::fs::write(out.join(format!("{cell}.containers")), &bytes).map_err(|e| e.to_string())?;
                println!("{cell}.containers: {} containers, {} CNTO rows ({} resolved, {} unresolved), {} bytes",
                    counts.containers, counts.content_rows, counts.resolved_rows, counts.unresolved_rows, bytes.len());
            }
            Ok(())
        })(),
        "forms" => (|| -> Result<(), String> { let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?; let t = std::time::Instant::now(); let b = forms::bake_all_forms(&p)?; std::fs::write(out.join("forms.frm"), &b).map_err(|e| e.to_string())?; println!("forms.frm {} bytes in {} ms", b.len(), t.elapsed().as_millis()); let mut st = Box::new(game::forms::FormStore::new()); let n = st.load_frm1(&b, None).map_err(|e| e.to_string())?; println!("runtime FormStore loaded {n} forms"); if let Some(e) = st.find(0x00104C0C) { println!("  00104C0C -> kind {:?} eid {}", e.kind, st.editor_id(e)); } else { println!("  00104C0C not found"); } let races: Vec<String> = st.entries.iter().filter(|e| e.kind == game::forms::FormKind::Race && e.num_i32 & 1 != 0).map(|e| format!("{:08X} {}", e.form_id, st.full_name(e))).collect(); println!("playable races ({}): {}", races.len(), races.join(", ")); Ok(()) })(),
        "opcode-scan" => (|| -> Result<(), String> { let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?; opcode_scan::run(&p) })(),
        "cmdtable" => (|| -> Result<(), String> { cmdtable::run(&data, &out) })(),
        "menus" => (|| -> Result<(), String> { let arch = bake::ArchiveSet::open(&data, &["Update.bsa", "Fallout - Misc.bsa", "Fallout - Meshes.bsa", "Fallout - Textures.bsa"])?; let paths: Vec<String> = arch.archives.iter().flat_map(|(_, a)| a.files().iter().map(|f| f.path.clone())).filter(|p| p.starts_with("menus\\")).collect(); let dump = if arg1.is_empty() { None } else { Some(arg1.as_str()) }; let r = menus::build_report(&data, paths, |p| arch.read(p), dump)?; print!("{}", menus::format_report(&r)); Ok(()) })(),
        "menu-eval" => (|| -> Result<(), String> { let arch = bake::ArchiveSet::open(&data, &["Update.bsa", "Fallout - Misc.bsa"])?; let s = menu_eval::run_menu_eval(&arg1, |p| arch.read(p), &menu_eval::EmptyMenuEnvironment)?; print!("{s}"); Ok(()) })(),
        "menu-shot" => (|| -> Result<(), String> {
            if arg1.is_empty() || arg2.is_empty() || arg3.is_empty() {
                return Err("usage: fnv-bake --out DIR menu-shot <hud|inventory|dialog|dialog-topics|container|start> <baked-ui-dir> <file.png>".to_owned());
            }
            let requested = PathBuf::from(arg3.as_str());
            let destination = if requested.is_absolute() || requested.parent().is_some_and(|p| !p.as_os_str().is_empty()) { requested } else { out.join(requested) }; // c-256: a path with a directory is used as given
            menu_shot::run(&arg1, &PathBuf::from(arg2.as_str()), &destination)
        })(),
        "gmst-bake" => (|| -> Result<(), String> {
            let mut layers = Vec::<gmst::GmstTable>::new();
            let print_layer = |label: &str, table: &gmst::GmstTable| {
                let counts = table.counts();
                println!(
                    "GMST {label}: total={} strings={} floats={} ints={} bools={} raw={}",
                    table.entries.len(), counts.strings, counts.floats, counts.ints,
                    counts.bools, counts.raw
                );
            };
            let documented_defaults = gmst::read_defaults_toml(include_str!("../data/gmst_defaults.toml"))?;
            print_layer("documented defaults", &documented_defaults);
            layers.push(documented_defaults);
            let exe_path = std::env::var_os("FNV_GMST_EXE")
                .map(PathBuf::from)
                .or_else(|| {
                    data.parent()
                        .map(|directory| directory.join("FalloutNV.exe"))
                        .filter(|path| path.is_file())
                });
            let mut fnv_exe_fallback = None;
            if let Some(path) = exe_path {
                let exe = std::fs::read(&path)
                    .map_err(|error| format!("failed to read GMST executable {}: {error}", path.display()))?;
                match gmst::read_exe_defaults(&exe) {
                    Ok(table) => {
                        print_layer("exe", &table);
                        layers.push(table);
                    }
                    Err(error) if error == "no GameSetting table found" => {
                        // FalloutNV.exe stores these settings in C++ static
                        // initializers, not the Fallout 3 .data object table.
                        fnv_exe_fallback = Some(path);
                        println!("GMST exe: no legacy .data GameSetting table; trying FNV initializers");
                    }
                    Err(error) => return Err(format!("{}: {error}", path.display())),
                }
            }
            if let Some(path) = std::env::var_os("FNV_GMST_TSV") {
                let path = PathBuf::from(path);
                let text = std::fs::read_to_string(&path)
                    .map_err(|error| format!("failed to read GMST defaults TSV {}: {error}", path.display()))?;
                let table = gmst::read_defaults_tsv(&text)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                print_layer("tsv", &table);
                layers.push(table);
            }
            let settings_exe_path = std::env::var_os("FNV_SETTINGS_EXE")
                .map(PathBuf::from)
                .or(fnv_exe_fallback)
                .or_else(|| {
                    data.parent()
                        .map(|directory| directory.join("FalloutNV.exe"))
                        .filter(|path| path.is_file())
                });
            if let Some(path) = settings_exe_path {
                let exe = std::fs::read(&path)
                    .map_err(|error| format!("failed to read FNV settings executable {}: {error}", path.display()))?;
                // c-244: optional — the Steam exe keeps its setting objects in protected .data, so this usually finds nothing
                let scanned = match gmst::read_fnv_static_defaults(&exe) {
                    Ok(table) => table,
                    Err(error) => { eprintln!("warning: {}: {error} (FNV exe settings layer skipped)", path.display()); gmst::GmstTable { entries: Vec::new() } }
                };
                // The first layer is a documented fallback, not an executable or user override.
                let existing = gmst::merge(&layers[1..]);
                let additions = gmst::GmstTable {
                    entries: scanned.entries.into_iter()
                        .filter(|candidate| !existing.entries.iter().any(|entry| {
                            entry.name.eq_ignore_ascii_case(&candidate.name)
                        }))
                        .collect(),
                };
                let counts = additions.counts();
                println!(
                    "GMST FNV initializer additions: strings={} floats={} ints={}",
                    counts.strings, counts.floats, counts.ints
                );
                layers.push(additions);
            }
            let plugin = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            let esm_table = gmst::read_gmst(&plugin)?;
            print_layer("esm", &esm_table);
            layers.push(esm_table);
            let table = gmst::merge(&layers);
            for required in ["sTargetTypeTake", "sTargetTypeTalk", "sTargetTypeOpen"] {
                if !table.entries.iter().any(|entry| {
                    entry.name.eq_ignore_ascii_case(required)
                        && matches!(&entry.value, gmst::GmstValue::String(_))
                }) {
                    eprintln!("warning: GMST output is missing {required} (c-244: a warning, not an error; the exe scan cannot read the Steam exe's protected .data)");
                }
            }
            print_layer("merged", &table);
            let bytes = gmst::encode_gms1(&table);
            std::fs::create_dir_all(&out)
                .map_err(|e| format!("failed to create output directory {}: {e}", out.display()))?;
            let path = out.join("gmst.gms1");
            std::fs::write(&path, &bytes)
                .map_err(|e| format!("failed to write {}: {e}", path.display()))?;
            let counts = table.counts();
            println!(
                "Wrote {}: total={} strings={} floats={} ints={} bools={} raw={} bytes={}",
                path.display(), table.entries.len(), counts.strings, counts.floats,
                counts.ints, counts.bools, counts.raw, bytes.len()
            );
            Ok(())
        })(),
        "ui-bake" => (|| -> Result<(), String> {
            if std::env::var_os("FNV_HUD").is_some() {
                // c-176: real-data probe for 50-B hud_driver: create_hud + update_hud on the real HUD, print HP/AP tiles
                let arch = bake::ArchiveSet::open(&data, &["Update.bsa", "Fallout - Misc.bsa"])?;
                let mut m = menu_eval::MenuInstance::load(&arg1, 960.0, 544.0, |p| arch.read(p), &menu_eval::EmptyMenuEnvironment)?;
                let hud_env = hud_driver::HudEnv::default();
                for w in hud_driver::create_hud(&mut m, &hud_env) { println!("warn: {w}"); }
                hud_driver::update_hud(&mut m, &hud_driver::HudInputs { health: 75.0, health_max: 100.0, action_points: 40.0, action_points_max: 80.0, action_points_player_vcall_22c: 0 });
                for t in m.evaluate(&menu_eval::EmptyMenuEnvironment) {
                    if t.path.contains("HitPoints") || t.path.contains("ActionPoints") {
                        println!("{} {} x={:?} y={:?} w={:?} h={:?} vis={:?}", t.kind, t.path, t.x, t.y, t.width, t.height, t.visible);
                    }
                }
                return Ok(());
            }
            let s = uibake::run_ui_bake(&data, &out, &arg1)?; println!("{s}"); Ok(())
        })(), // c-152
        "font-bake" => (|| -> Result<(), String> { let s = fonts::run(&data, &out)?; println!("{s}"); Ok(()) })(),
        "qpack" => (|| -> Result<(), String> { let s = questrun::build_qpack(&data, &out)?; println!("{s}"); Ok(()) })(), // c-114
        "terminals" => terminals::run(&data, &out), // c-308 L1
        "questrun" => (|| -> Result<(), String> { let s = questrun::run_questrun(&data, &out, &arg1, std::env::var("FNV_QR_STEPS").ok().and_then(|v| v.parse().ok()).unwrap_or(5))?; print!("{s}"); Ok(()) })(),
        "asset-store" => (|| -> Result<(), String> {
            let selection = if arg1.is_empty() { "GSDocMitchellHouse" } else { arg1.as_str() };
            let specs = assetbake::parse_cell_specs(selection, cap)?;
            assetbake::run_asset_store(&data, &out, &specs)
        })(),
        "pick-rebake" => bake::run_pick_rebake(&data, &out, &euler, &pick_args),
        "asset-bake" => bake::run_asset_bake(&out),
        "asset-inspect" => {
            let requested = if arg1.is_empty() { PathBuf::from("assets.vast") } else { PathBuf::from(&arg1) };
            let path = if requested.is_absolute() || requested.exists() { requested } else { out.join(requested) };
            bake::run_asset_inspect(&path)
        }
        "tex-stats" => tex_stats::run(&arg1, &out),
        "voice" => (|| -> Result<(), String> { let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?; let arch = bake::ArchiveSet::open(&data, &["Update.bsa", "Fallout - Voices1.bsa"])?; voice::run(&p, &arch, &arg1, &out) })(),
        "sfx" => (|| -> Result<(), String> { let args: Vec<String> = if arg1.is_empty() { Vec::new() } else { vec!["--cell".to_string(), arg1.clone()] }; sfx::run_subcommand("sfx", &args, &data, &out).map(|_| ()) })(),
        "music" => (|| -> Result<(), String> { let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?; music::run(&p, &data, &out, &arg1) })(),
        "ui-sounds" => (|| -> Result<(), String> { let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?; let arch = bake::ArchiveSet::open(&data, &["Update.bsa", "Fallout - Sound.bsa", "Fallout - Misc.bsa"])?; ui_sounds::run(&p, &arch, &out, &arg1) })(), // c-234 (64-F3a)
        "loadscreens" => (|| -> Result<(), String> { loadscreens::run(&data, &out)?; loading_settings::run(&data, &out)?; loadscreen_textures::run(&data, &out) })(), // c-234 (68-B1)
        "title-music" => music::bake_title_track(&data, &out), // c-234 (68-B2)
        "list-interiors" => (|| -> Result<(), String> {
            // c-280: every interior CELL (DATA flag 0x01) with an editor id, one per line.
            let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            let cell = esm::types::FourCC::new(b"CELL");
            for entry in p.records().iter().filter(|e| e.header.kind == cell && e.world.is_none()) {
                let Ok(record) = p.record(entry) else { continue };
                let interior = record.get(esm::types::FourCC::new(b"DATA")).and_then(|s| s.data.first().copied()).is_some_and(|f| f & 1 != 0);
                if let (true, Some(edid)) = (interior, record.editor_id().filter(|e| !e.is_empty())) { println!("{edid}"); }
            }
            Ok(())
        })(),
        "av-names" => (|| -> Result<(), String> {
            // c-289: AV index -> AVIF (EditorID "AV" + script name) FULL name, ICON, ANAM abbreviation; one line per index.
            let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            let mut lines = String::new();
            for name in game::actor_values::ACTOR_VALUE_NAMES {
                let rec = p.find_by_editor_id(&format!("AV{name}"), None).map_err(|e| e.to_string())?.and_then(|ent| p.record(ent).ok());
                let field = |k: &[u8; 4]| rec.as_ref().and_then(|r| r.get(esm::types::FourCC::new(k)).map(|s| s.zstring().to_string())).unwrap_or_default();
                let full = field(b"FULL");
                lines.push_str(&format!("{}\t{}\t{}\n", if full.is_empty() { name.to_string() } else { full }, field(b"ICON"), field(b"ANAM")));
            }
            std::fs::write(out.join("avnames.txt"), &lines).map_err(|e| e.to_string())?;
            println!("av-names: {} actor values -> avnames.txt", game::actor_values::ACTOR_VALUE_NAMES.len());
            Ok(())
        })(),
        "actor-base" => (|| -> Result<(), String> {
            let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            let (actors, lists) = actor_base_bake::bake_actor_base(&p, &out)?;
            println!("actor-base: {actors} actors, {lists} form lists -> actor_base.abt1");
            Ok(())
        })(),
        "dialogue-generic" => (|| -> Result<(), String> {
            let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            let bytes = dialogue_gem::bake_dialogue(&p, dialogue_gem::GENERIC_DIALOGUE)?;
            std::fs::write(out.join("generic.dialogue"), &bytes).map_err(|e| e.to_string())?;
            let hist = dialogue_gem::generic_condition_histogram(&p)?;
            println!("dialogue-generic: {} bytes -> generic.dialogue; condition functions (id:count): {}", bytes.len(),
                hist.iter().map(|(f, n)| format!("{f}:{n}")).collect::<Vec<_>>().join(" "));
            Ok(())
        })(),
        "map-markers" => (|| -> Result<(), String> {
            let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            let n = mapmarkers::bake_map_markers(&p, &out)?;
            println!("map-markers: {n} markers -> {}", out.join("mapmarkers.txt").display());
            Ok(())
        })(),
        "music-markers" => (|| -> Result<(), String> {
            let x: f32 = arg2.parse().map_err(|_| format!("invalid x coordinate: {arg2:?}"))?;
            let y: f32 = arg3.parse().map_err(|_| format!("invalid y coordinate: {arg3:?}"))?;
            let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            music::run_marker_probe(&p, &arg1, x, y)
        })(),
        // c-355: tiny chargen file for the Vita (player name + race, playable races in ESM order) instead of the 12 MB global forms.
        // c-359: MESG message-box buttons (ITXT in slot order; DNAM flags bit 0 = message box) → msgbuttons.txt
        // "FORMID\tflags\tlabel\t..." for the app's MessageMenu (ui::message_driver). Button conditions (CTDA after ITXT) not yet applied.
        "idle-pick" => (|| -> Result<(), String> { // c-365: furniture loops the IDLE tree gives
            let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            let tree = idle_tree::IdleTree::load(&p);
            println!("{} IDLE records", tree.len());
            if let Ok(list) = std::env::var("FNV_KF_ROOT") {
                let arch = bake::ArchiveSet::open(&data, &["Update.bsa", "Fallout - Meshes.bsa", "Fallout - Misc.bsa"])?;
                for path in list.split(',') {
                    let Some((bytes, _)) = arch.read(&bake::norm_mesh(path)) else { println!("{path}: missing"); continue };
                    let Ok(kf) = nif::kf::parse(&bytes) else { println!("{path}: parse failed"); continue };
                    for t in kf.tracks.iter().filter(|t| t.bone_name == "Bip01" || t.bone_name == "Bip01 NonAccum" || t.bone_name == "Bip01 Pelvis") {
                        println!("{path} {}: first {:?} last {:?} keys {}", t.bone_name, t.translation.first().map(|k| k.value), t.translation.last().map(|k| k.value), t.translation.len());
                    }
                }
            }
            for (label, sitting, sleeping, marker) in [("chair 11", 1, 0, 11), ("chair 14", 1, 0, 14), ("stool 15", 1, 0, 15), ("bed 1", 0, 1, 1), ("bed 2", 0, 1, 2), ("floor bed 3", 0, 1, 3), ("sit-on 11", 2, 0, 11), ("sit-off 11", 4, 0, 11), ("seated 11", 3, 0, 11)] {
                for female in [false, true] {
                    let ctx = idle_tree::IdleContext { sitting, sleeping, marker_id: marker, female, ..Default::default() };
                    println!("{label:<12} female={female:<5} -> {:?}", tree.pick("FurnitureIdles", &ctx));
                }
            }
            Ok(())
        })(),
        "msg-buttons" => (|| -> Result<(), String> {
            let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            let mut s = String::from("# c-359 MESG buttons: form flags button... ; c-361 button = CTDAHEX;label (the button's CTDA rows after its ITXT, hex, may be empty)\n");
            let mut n = 0usize;
            for entry in p.records() {
                if entry.header.kind != esm::FourCC::new(b"MESG") { continue; }
                let rec = p.record(entry).map_err(|e| e.to_string())?;
                let flags = rec.get(esm::FourCC::new(b"DNAM")).and_then(|d| d.data.get(..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))).unwrap_or(0);
                let mut labels: Vec<String> = Vec::new();
                for sub in &rec.subrecords {
                    if sub.kind == esm::FourCC::new(b"ITXT") { labels.push(format!(";{}", sub.zstring().replace(['\t', '\n', '\r'], " "))); }
                    else if sub.kind == esm::FourCC::new(b"CTDA") && sub.data.len() >= 28 {
                        if let Some(last) = labels.last_mut() { let hex: String = sub.data[..28].iter().map(|b| format!("{b:02X}")).collect(); let at = last.find(';').unwrap_or(0); last.insert_str(at, &hex); }
                    }
                }
                if flags & 1 == 0 && labels.is_empty() { continue; }
                s.push_str(&format!("{:08X}\t{flags}", entry.header.form_id.0));
                for l in &labels { s.push('\t'); s.push_str(l); }
                s.push('\n');
                n += 1;
            }
            std::fs::write(out.join("msgbuttons.txt"), &s).map_err(|e| e.to_string())?;
            println!("msg-buttons: {n} message boxes -> msgbuttons.txt");
            Ok(())
        })(),
        "chargen" => (|| -> Result<(), String> { let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?; let b = forms::bake_all_forms(&p)?; let mut st = Box::new(game::forms::FormStore::new()); st.load_frm1(&b, None).map_err(|e| e.to_string())?; let mut s = String::new(); if let Some(e) = st.find(7) { s.push_str(&format!("player\t{:08X}\t{}\n", e.primary_ref, st.full_name(e))); } for e in st.entries.iter().filter(|e| e.kind == game::forms::FormKind::Race && e.num_i32 & 1 != 0) { s.push_str(&format!("race\t{:08X}\t{}\n", e.form_id, st.full_name(e))); } std::fs::write(out.join("chargen.txt"), &s).map_err(|e| e.to_string())?; print!("{s}"); Ok(()) })(),
        "forms-split" => (|| -> Result<(), String> { let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?; let o = out.join("forms"); std::fs::create_dir_all(&o).map_err(|e| e.to_string())?; forms::bake_forms_split(&p, &o) })(),
        "sound-scan" => (|| -> Result<(), String> {
            let plugin = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            let arch = bake::ArchiveSet::open(&data, &[
                "Update.bsa",
                "Fallout - Misc.bsa",
                "Fallout - Sound.bsa",
                "Fallout - Voices1.bsa",
            ])?;
            sound::run_sound_scan(&plugin, &arch)
        })(),
        "dialogue-gem" => (|| -> Result<(), String> {
            let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            dialogue_gem::run_dialogue_summary(&p, &arg1)?;
            let b = dialogue_gem::bake_dialogue(&p, &arg1)?;
            println!("gem: {} bytes", b.len());
            Ok(())
        })(),
        "actors" => (|| -> Result<(), String> {
            let plugin = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            let arch = bake::ArchiveSet::open(&data, &["Update.bsa", "Fallout - Meshes.bsa", "Fallout - Misc.bsa"])?;
            let eid = if arg1.is_empty() { "GSDocMitchellHouse".to_string() } else { arg1.clone() };
            let cell = cell::load_cell(&plugin, &eid)?;
            for a in actors::bake_actors(&plugin, cell.form_id, &arch)? {
                let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
                for t in &a.triangles { for k in 0..3 { lo[k] = lo[k].min(t.0[k]); hi[k] = hi[k].max(t.0[k]); } }
                println!("{:08X} {:<24} {:<20} verts {:>6} tris {:>5} pos {:?} size {:.0} x {:.0} x {:.0}", a.form_id.0, a.base_edid, a.name, a.triangles.len(), a.triangles.len() / 3, a.pos.map(|v| v.round()), hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]);
            }
            Ok(())
        })(),
        // c-136 (45-B): parse every .kf in the BSAs (+ mod overlay) with nif::kf; report failures by error kind
        // c-321: list a BSA file's printable strings (e.g. a head part's `Prn` parent node, skin blocks).
        "nif-strings" => (|| -> Result<(), String> {
            let arch = bake::ArchiveSet::open(&data, &["Update.bsa", "Fallout - Meshes.bsa"])?;
            if arg1.ends_with('/') || arg1.ends_with('\\') {
                let prefix = arg1.to_lowercase().replace('/', "\\");
                let mut paths: Vec<String> = arch.archives.iter().flat_map(|(_, a)| a.files().iter().map(|f| f.path.clone())).filter(|p| p.to_lowercase().replace('/', "\\").starts_with(&prefix)).collect();
                paths.sort(); paths.dedup();
                for p in paths { println!("{p}"); }
                return Ok(());
            }
            let (bytes, found) = arch.read(&arg1).ok_or_else(|| format!("{arg1}: not in the archives"))?;
            println!("{found} ({} bytes)", bytes.len());
            if let Ok(filter) = std::env::var("FNV_NODES") { // c-327: world transforms of nodes whose name contains FNV_NODES
                let header = nif::parse_header(&bytes).map_err(|e| format!("{e:?}"))?;
                let scene = nif::scene::parse_scene(&header, &bytes);
                let mut rows: Vec<_> = nif::scene::node_world_transforms(&scene).into_iter().filter(|(name, _)| name.contains(&filter)).collect();
                rows.sort_by(|a, b| a.0.cmp(&b.0));
                for (name, t) in rows { println!("  NODE {name}: t={:?} r={:?} s={}", t.translation, t.rotation, t.scale); }
                return Ok(());
            }
            let mut run = String::new();
            for &b in &bytes { if (0x20..0x7f).contains(&b) { run.push(b as char); } else { if run.len() >= 3 { println!("  {run}"); } run.clear(); } }
            Ok(())
        })(),
        "kf-scan" => (|| -> Result<(), String> {
            let arch = bake::ArchiveSet::open(&data, &["Update.bsa", "Fallout - Meshes.bsa", "Fallout - Misc.bsa", "Fallout - Textures.bsa", "Fallout - Textures2.bsa"])?;
            let mut paths: Vec<String> = arch.archives.iter().flat_map(|(_, a)| a.files().iter().map(|f| f.path.clone())).filter(|p| p.to_lowercase().ends_with(".kf")).collect();
            paths.sort(); paths.dedup();
            if std::env::var_os("FNV_SPT").is_some() { // c-151 (48-A): parse every SpeedTree file
                let mut sp: Vec<String> = arch.archives.iter().flat_map(|(_, a)| a.files().iter().map(|f| f.path.clone())).filter(|p| p.to_lowercase().ends_with(".spt")).collect();
                sp.sort(); sp.dedup();
                let (mut ok, mut tags) = (0usize, 0usize);
                for p in &sp {
                    let Some((b, _)) = arch.read(p) else { continue };
                    match nif::spt::SptTree::parse(&b) { Ok(t) => { ok += 1; tags += t.tags.len(); } Err(e) => println!("  FAIL {p}: {e:?}") }
                }
                println!("spt-scan: {} files, {ok} parsed, {tags} tags", sp.len());
                return Ok(());
            }
            if let Ok(rp) = std::env::var("FNV_RAW_DUMP") { // c-145: first bytes of any archive file (structure checks)
                let (b, src) = arch.read(&rp).ok_or("not found")?;
                println!("{rp} from {src}: {} bytes", b.len());
                if let Ok(o) = std::env::var("FNV_RAW_OUT") { std::fs::write(&o, &b).map_err(|e| e.to_string())?; println!("wrote {o}"); return Ok(()); } // c-163: whole file (prep only, never game text to helpers)
                for (i, c) in b[..b.len().min(512)].chunks(32).enumerate() { println!("{:04X}: {:02X?}", i * 32, c); }
                return Ok(());
            }
            if let Ok(dp) = std::env::var("FNV_KF_DUMP") { // structure only: block list + first bytes of spline blocks
                let (b, _) = arch.read(&dp).ok_or("not found")?;
                let n = nif::parse_header(&b).map_err(|e| format!("{e:?}"))?;
                for (i, bi) in n.blocks.iter().enumerate() {
                    let bb = nif::block_bytes(&n, &b, i);
                    let show = if bi.type_name.contains("BSpline") || bi.type_name.contains("ControllerSequence") { format!("{:02X?}", &bb[..bb.len().min(96)]) } else { String::new() };
                    println!("{i:4} {:40} {:6} {show}", bi.type_name, bb.len());
                }
                return Ok(());
            }
            let (mut ok, mut keys, mut tracks) = (0usize, 0usize, 0usize);
            let mut fails: std::collections::BTreeMap<String, (usize, String)> = Default::default();
            let mut skipped: std::collections::BTreeMap<String, usize> = Default::default();
            let mut big: Vec<(usize, String)> = Vec::new();
            for p in &paths {
                let Some((b, _)) = arch.read(p) else { continue };
                match nif::kf::parse(&b) {
                    Ok(a) => { ok += 1; let k = a.key_count(); keys += k; tracks += a.tracks.len(); big.push((k, p.clone())); for s in &a.skipped_interpolators { *skipped.entry(s.clone()).or_default() += 1; } }
                    Err(e) => { if std::env::var_os("FNV_KF_FAILS").is_some() { eprintln!("KFFAIL {p}"); } let kind = format!("{e}").chars().take(60).collect::<String>(); let f = fails.entry(kind).or_insert((0, p.clone())); f.0 += 1; }
                }
            }
            big.sort(); big.reverse();
            println!("kf-scan: {} files, {ok} parsed ({:.1} %), {} failed; {tracks} tracks, {keys} keys", paths.len(), ok as f64 * 100.0 / paths.len().max(1) as f64, paths.len() - ok);
            for (k, (n, ex)) in &fails { println!("  FAIL {n:5} {k}  e.g. {ex}"); }
            for (k, n) in &skipped { println!("  skipped interpolator {k}: {n}"); }
            for (k, p) in big.iter().take(10) { println!("  big {k:7} keys {p}"); }
            Ok(())
        })(),
        "card-test" => bake::run_card_test(&data),
        "check" => bake::run_check(&arg1),
        "chunk-stats" => bake::run_chunk_stats(&arg1, detail),
        "render" => raster::run_render(&arg1, &out, w, h),
        "frame-cost" => (|| -> Result<(), String> {
            let x: f32 = arg2.parse().map_err(|e| format!("bad x '{}': {e}", arg2))?;
            let y: f32 = arg3.parse().map_err(|e| format!("bad y '{}': {e}", arg3))?;
            let z: f32 = arg4.parse().map_err(|e| format!("bad z '{}': {e}", arg4))?;
            let yaw: f32 = arg5.parse().map_err(|e| format!("bad yaw '{}': {e}", arg5))?;
            let pitch: f32 = arg6.parse().map_err(|e| format!("bad pitch '{}': {e}", arg6))?;
            raster::run_frame_cost(&arg1, [x, y, z], yaw, pitch, w, h)
        })(),
        "scan-scene" => bake::run_scan_scene(&data),
        "physics-scan" => physics_scan::run(&data, &arg1, std::env::var("FNV_SCAN_WORLD_N").ok().and_then(|v| v.parse().ok())), // c-192 (53-A2)
        "vis-selftest" => visibility::self_test(),
        "vis-house" => vis_harness::run(&arg1),
        "fog" => (|| -> Result<(), String> {
            let plugin = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?;
            let w = if arg1.is_empty() { "WastelandNV".to_string() } else { arg1.clone() };
            let t = fog::fog_text(&plugin, &w)?;
            print!("{t}");
            std::fs::write(out.join(format!("{w}.fog")), t).map_err(|e| e.to_string())
        })(),
        "vis-proof" => vis_harness::proof(&arg1),
        "packages" => (|| -> Result<(), String> { let p = esm::Plugin::open(crate::esm_path(&data)).map_err(|e| e.to_string())?; packages_bake::run(&p, &out, &arg1) })(), // c-184 (52-A v2)
        _ => Err("unknown command".into()),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        process::exit(1);
    }
}

/// c-278: the game master file — FalloutNV.esm, or `FNV_ESM` (e.g. Fallout3.esm for the FO3 demo).
pub(crate) fn esm_path(data: &std::path::Path) -> std::path::PathBuf {
    data.join(std::env::var("FNV_ESM").unwrap_or_else(|_| "FalloutNV.esm".to_owned()))
}
