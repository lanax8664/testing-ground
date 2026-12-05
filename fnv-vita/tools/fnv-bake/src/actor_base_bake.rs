//! c-276: `fnv-bake actor-base` → actor_base.abt1 (game::actor_base) for the
//! device's condition evaluation: NPC_/CREA sex flag (ACBS), voice type (VTCK),
//! race (RNAM), class (CNAM), factions (SNAM: faction u32 + rank u8), and every
//! FLST's members (LNAM) for list-valued condition parameters.
use std::path::Path;

use esm::plugin::Plugin;
use esm::types::{sig, FourCC};
use game::actor_base::{ActorBase, ActorBaseTable};

fn u32_of(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub fn bake_actor_base(plugin: &Plugin, out: &Path) -> Result<(usize, usize), String> {
    let (npc, crea, flst) = (FourCC::new(b"NPC_"), FourCC::new(b"CREA"), FourCC::new(b"FLST"));
    let mut actors: Vec<(ActorBase, Vec<(u32, i32)>)> = Vec::new();
    let mut lists: Vec<(u32, Vec<u32>)> = Vec::new();
    for entry in plugin.records().iter() {
        let kind = entry.header.kind;
        if kind != npc && kind != crea && kind != flst { continue; }
        let Ok(record) = plugin.record(entry) else { continue };
        let form_id = entry.header.form_id.0;
        if kind == flst {
            let members = record.get_all(FourCC::new(b"LNAM")).map(|s| u32_of(&s.data, 0)).collect();
            lists.push((form_id, members));
            continue;
        }
        let field = |tag: &[u8; 4]| record.get(FourCC::new(tag)).map_or(0, |s| u32_of(&s.data, 0));
        let factions = record.get_all(FourCC::new(b"SNAM"))
            .map(|s| (u32_of(&s.data, 0), s.data.get(4).copied().unwrap_or(0) as i8 as i32))
            .collect();
        actors.push((ActorBase {
            form_id,
            flags: field(b"ACBS"),
            voice: field(b"VTCK"),
            race: if kind == npc { field(b"RNAM") } else { 0 },
            class: if kind == npc { field(b"CNAM") } else { 0 },
            first_faction: 0,
            faction_count: 0,
        }, factions));
    }
    let _ = sig::NPC_;
    actors.sort_by_key(|(a, _)| a.form_id);
    lists.sort_by_key(|(id, _)| *id);
    let mut table = ActorBaseTable::default();
    for (mut actor, factions) in actors {
        actor.first_faction = table.factions.len() as u32;
        actor.faction_count = factions.len() as u32;
        table.factions.extend(factions);
        table.actors.push(actor);
    }
    for (id, members) in lists {
        table.lists.push((id, table.members.len() as u32, members.len() as u32));
        table.members.extend(members);
    }
    std::fs::write(out.join("actor_base.abt1"), table.encode()).map_err(|e| e.to_string())?;
    Ok((table.actors.len(), table.lists.len()))
}
