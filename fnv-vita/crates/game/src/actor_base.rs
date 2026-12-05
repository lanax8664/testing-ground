//! c-276: ABT1 — actor base data for condition evaluation on the device
//! (GetIsSex, GetIsVoiceType, GetIsRace, GetIsClass, GetInFaction, GetFactionRank)
//! and the form lists (FLST) those conditions name. Baked by `fnv-bake actor-base`
//! from NPC_/CREA (ACBS flags, VTCK, RNAM, CNAM, SNAM) and FLST (LNAM) records.
//!
//! Layout (little endian): "ABT1", u32 version=1, u32 actors, u32 faction rows,
//! u32 lists, u32 list members; actors sorted by form id, 28 bytes each
//! (form, flags, voice, race, class, first_faction, faction_count); faction rows
//! 8 bytes (faction, rank i32); lists sorted by id, 12 bytes (id, first, count);
//! members u32.

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActorBase {
    pub form_id: u32,
    /// ACBS flags (bit 0 = female).
    pub flags: u32,
    pub voice: u32,
    pub race: u32,
    pub class: u32,
    pub first_faction: u32,
    pub faction_count: u32,
}

#[derive(Debug, Default, Clone)]
pub struct ActorBaseTable {
    pub actors: Vec<ActorBase>,
    pub factions: Vec<(u32, i32)>,
    pub lists: Vec<(u32, u32, u32)>,
    pub members: Vec<u32>,
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

impl ActorBaseTable {
    pub fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.get(0..4) != Some(b"ABT1") { return Err("ABT1: bad magic"); }
        if u32_at(bytes, 4) != Some(1) { return Err("ABT1: unsupported version"); }
        let count = |at| u32_at(bytes, at).map(|v| v as usize).ok_or("ABT1: truncated header");
        let (actors, factions, lists, members) = (count(8)?, count(12)?, count(16)?, count(20)?);
        let mut at = 24usize;
        let mut table = ActorBaseTable::default();
        for _ in 0..actors {
            let row = |i: usize| u32_at(bytes, at + i * 4).ok_or("ABT1: truncated actors");
            table.actors.push(ActorBase {
                form_id: row(0)?, flags: row(1)?, voice: row(2)?, race: row(3)?, class: row(4)?,
                first_faction: row(5)?, faction_count: row(6)?,
            });
            at += 28;
        }
        for _ in 0..factions {
            let faction = u32_at(bytes, at).ok_or("ABT1: truncated factions")?;
            let rank = u32_at(bytes, at + 4).ok_or("ABT1: truncated factions")? as i32;
            table.factions.push((faction, rank));
            at += 8;
        }
        for _ in 0..lists {
            let row = |i: usize| u32_at(bytes, at + i * 4).ok_or("ABT1: truncated lists");
            table.lists.push((row(0)?, row(1)?, row(2)?));
            at += 12;
        }
        for _ in 0..members {
            table.members.push(u32_at(bytes, at).ok_or("ABT1: truncated members")?);
            at += 4;
        }
        Ok(table)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"ABT1");
        for v in [1, self.actors.len(), self.factions.len(), self.lists.len(), self.members.len()] {
            out.extend_from_slice(&(v as u32).to_le_bytes());
        }
        for a in &self.actors {
            for v in [a.form_id, a.flags, a.voice, a.race, a.class, a.first_faction, a.faction_count] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
        for (faction, rank) in &self.factions {
            out.extend_from_slice(&faction.to_le_bytes());
            out.extend_from_slice(&rank.to_le_bytes());
        }
        for (id, first, count) in &self.lists {
            for v in [*id, *first, *count] { out.extend_from_slice(&v.to_le_bytes()); }
        }
        for m in &self.members { out.extend_from_slice(&m.to_le_bytes()); }
        out
    }

    pub fn actor(&self, form_id: u32) -> Option<&ActorBase> {
        self.actors.binary_search_by_key(&form_id, |a| a.form_id).ok().map(|i| &self.actors[i])
    }
    pub fn is_female(&self, form_id: u32) -> bool {
        self.actor(form_id).is_some_and(|a| a.flags & 1 != 0)
    }
    /// Faction rank, -1 when not a member.
    pub fn faction_rank(&self, form_id: u32, faction: u32) -> i32 {
        let Some(a) = self.actor(form_id) else { return -1 };
        let start = a.first_faction as usize;
        let end = start.saturating_add(a.faction_count as usize).min(self.factions.len());
        self.factions[start.min(end)..end].iter().find(|(f, _)| *f == faction).map_or(-1, |(_, rank)| *rank)
    }
    pub fn list_contains(&self, list_id: u32, form_id: u32) -> bool {
        let Ok(i) = self.lists.binary_search_by_key(&list_id, |l| l.0) else { return false };
        let (_, first, count) = self.lists[i];
        let start = first as usize;
        let end = start.saturating_add(count as usize).min(self.members.len());
        self.members[start.min(end)..end].contains(&form_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trips_and_answers_lookups() {
        let table = ActorBaseTable {
            actors: vec![
                ActorBase { form_id: 5, flags: 1, voice: 0x100, race: 0x200, class: 0x300, first_faction: 0, faction_count: 2 },
                ActorBase { form_id: 9, flags: 0, voice: 0x101, race: 0x200, class: 0x301, first_faction: 2, faction_count: 0 },
            ],
            factions: vec![(0x500, 0), (0x501, 2)],
            lists: vec![(0x900, 0, 2)],
            members: vec![0x100, 0x102],
        };
        let parsed = ActorBaseTable::parse(&table.encode()).unwrap();
        assert!(parsed.is_female(5));
        assert!(!parsed.is_female(9));
        assert_eq!(parsed.faction_rank(5, 0x501), 2);
        assert_eq!(parsed.faction_rank(9, 0x501), -1);
        assert!(parsed.list_contains(0x900, 0x100));
        assert!(!parsed.list_contains(0x900, 0x101));
        assert_eq!(parsed.actor(9).unwrap().voice, 0x101);
    }
}
