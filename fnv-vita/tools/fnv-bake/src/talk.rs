//! c-073 PC dialogue harness: bake an NPC's dialogue from the real ESM, load it with the Vita-side
//! `game::dialogue` runtime and walk topics under a stub world. Prints ids/counts only (no game text).
//! `FNV_STAGES="VCG01=10,VCG02=0"` sets quest stages (EDID=stage); FNV_TALK_TEXT=1 prints labels locally.

use game::conditions::World;
use game::dialogue::{DialogueSession, DialogueTable};
use std::collections::HashMap;

struct Stub { stages: HashMap<u32, u8>, bases: game::actor_base::ActorBaseTable }

impl World for Stub {
    fn quest_stage(&self, q: u32) -> u8 { *self.stages.get(&q).unwrap_or(&0) }
    fn quest_var(&self, _q: u32, _v: u32) -> f32 { 0.0 }
    fn actor_value(&self, _w: u32, _av: u32) -> f32 { 5.0 }
    fn item_count(&self, _w: u32, _i: u32) -> i32 { 0 }
    fn is_sex(&self, w: u32) -> u8 { self.bases.is_female(w) as u8 }
    fn in_cell(&self, _w: u32, _c: u32) -> bool { true }
    fn is_dead(&self, _w: u32) -> bool { false }
    fn is_in_faction(&self, w: u32, f: u32) -> bool { self.bases.faction_rank(w, f) >= 0 }
    fn voice_type(&self, w: u32) -> u32 { self.bases.actor(w).map_or(0, |a| a.voice) }
    fn race(&self, w: u32) -> u32 { self.bases.actor(w).map_or(0, |a| a.race) }
    fn class(&self, w: u32) -> u32 { self.bases.actor(w).map_or(0, |a| a.class) }
    fn faction_rank(&self, w: u32, f: u32) -> i32 { self.bases.faction_rank(w, f) }
    fn form_list_contains(&self, l: u32, f: u32) -> bool { self.bases.list_contains(l, f) }
    fn random_percent(&self) -> f32 { 50.0 }
}

pub fn run(plugin: &esm::Plugin, npc: &str) -> Result<(), String> {
    let bytes = crate::dialogue_gem::bake_dialogue(plugin, npc)?;
    let mut table = Box::new(DialogueTable::default());
    table.parse_dlg1(&bytes).map_err(|e| format!("parse_dlg1: {e}"))?;
    let npc_fid = plugin.find_by_editor_id(npc, None).map_err(|e| e.to_string())?.ok_or("npc not found")?.header.form_id.0;
    let mut stages = HashMap::new();
    for kv in std::env::var("FNV_STAGES").unwrap_or_default().split(',').filter(|s| !s.is_empty()) {
        let (k, v) = kv.split_once('=').ok_or("FNV_STAGES: EDID=stage")?;
        let q = plugin.find_by_editor_id(k, None).map_err(|e| e.to_string())?.ok_or(format!("quest {k} not found"))?;
        stages.insert(q.header.form_id.0, v.parse::<u8>().map_err(|e| e.to_string())?);
    }
    // c-276: real actor base data (actor_base.abt1 next to the ESM bake output, if baked).
    let bases = std::fs::read("../logs/bake/actor_base.abt1").ok()
        .and_then(|b| game::actor_base::ActorBaseTable::parse(&b).ok()).unwrap_or_default();
    let world = Stub { stages, bases };
    let show = std::env::var("FNV_TALK_TEXT").is_ok();
    // c-075 (round 28): walk a real conversation — GREETING, menu, choose slot 0, up to FNV_TALK_STEPS (5) steps
    let mut s = Box::new(DialogueSession::new());
    let mut hooks = game::dialogue::NoopHooks;
    let started = s.start_conversation(&table, &world, &mut hooks, 0x14, npc_fid);
    // c-276: no own greeting → the shared generic greeting lines (chosen by conditions).
    let generic_bytes;
    let mut generic = Box::new(DialogueTable::default());
    let (table, started) = if !started {
        generic_bytes = crate::dialogue_gem::bake_dialogue(plugin, crate::dialogue_gem::GENERIC_DIALOGUE)?;
        generic.parse_dlg1(&generic_bytes).map_err(|e| format!("generic parse_dlg1: {e}"))?;
        s = Box::new(DialogueSession::new());
        let started = s.start_conversation(&generic, &world, &mut hooks, 0x14, npc_fid);
        println!("  (generic greeting table: started={started})");
        (&*generic, started)
    } else { (&*table, started) };
    println!("talk {npc} ({npc_fid:08X}): {} bytes, topics {}, started={started} | diag unknown fn {} op {} runon {} flags {}",
        bytes.len(), table.topic_count, s.last_diag.unknown_functions, s.last_diag.unknown_ops, s.last_diag.unknown_run_on, s.last_diag.unknown_flags);
    let steps: usize = std::env::var("FNV_TALK_STEPS").ok().and_then(|v| v.parse().ok()).unwrap_or(5);
    for step in 0..steps {
        let info = s.active_info_idx.map(|i| table.infos[i].form_id).unwrap_or(0);
        let resp = s.active_response_count(&table);
        if show { if let Some(r) = s.active_response(&table) { println!("    says: {}", table.response_text(r)); } }
        let prompted = (0..s.available_topic_count).filter(|&i| s.menu_infos[i] != usize::MAX && table.infos[s.menu_infos[i]].prompt_len > 0).count();
        println!("    menu slots with a prompt (RNAM): {prompted} of {}", s.available_topic_count);
        let menu: Vec<String> = (0..s.available_topic_count).map(|i| {
            let t = &table.topics[s.available_topics[i]];
            if show { format!("{:08X} '{}'", t.form_id, table.topic_label(t)) } else { format!("{:08X}/t{}", t.form_id, t.dial_type) }
        }).collect();
        println!("  step {step}: info {info:08X}, responses {resp}, menu {} [{}], ended {}", menu.len(), menu.join(" "), s.ended);
        if s.ended || menu.is_empty() { break; }
        // first non-GOODBYE topic (0xD4) so the walk goes deeper
        let want = std::env::var("FNV_TALK_PICK").ok().and_then(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16).ok());
        let slot = (0..s.available_topic_count).find(|&i| match want { Some(w) => table.topics[s.available_topics[i]].form_id == w, None => table.topics[s.available_topics[i]].form_id != 0xD4 }).unwrap_or(0);
        s.choose_menu_slot(&table, slot, &world, &mut hooks, 0x14, npc_fid);
    }
    Ok(())
}
