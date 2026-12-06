//! Fallout: New Vegas faction relations and actor faction ranks.
//!
//! The stores are fixed-capacity and allocate nothing after construction.
//! They are deliberately keyed by FormID so the ESM baker can feed records
//! directly, without depending on the ESM crate.
//!
//! Record input:
//! * FACT/XNAM: target faction FormID (u32), disposition modifier (i32),
//!   combat reaction (u32), all little-endian; 12 bytes total.
//! * NPC_/SNAM: faction FormID (u32), rank (u8), three unused bytes; 8 bytes.
//!
//! References:
//! * GECK: SetAlly, SetEnemy, SetFactionRank, ModFactionRank, GetFactionRank,
//!   GetInFaction, SetFactionReaction, ModFactionReaction, GetFactionReaction,
//!   GetFactionRelation.
//! * fopdoc FalloutNV FACT and NPC_ records (XNAM and SNAM layouts).
//! * nv-rs: the Fallout shared script-command units corresponding to opcodes
//!   0x1047, 0x1049, 0x1078, 0x1079, 0x1089, 0x108A, 0x10A7-0x10A9 and 0x11C2,
//!   plus its TESFaction/TESActor faction helpers. The precise function-unit
//!   source addresses for those faction helpers have not been independently
//!   pinned down here; see the integration note about GetFactionRelation below.
//!
//! Combat-reaction values follow the FNV command contract used by this port:
//! 0 Neutral, 1 Enemy, 2 Ally, 3 Friend. Some fopdoc-derived tables publish
//! the older one-based 1..4 labels; the owner's actual FNV XNAM dumps and the
//! GECK script return-value contract are the basis for the zero-based mapping.

const MAX_RELATIONS: usize = 2048;
const MAX_ACTOR_FACTION_RANKS: usize = 16384; // c-112: FalloutNV.esm has 12 120 NPC_ SNAM (38-A count)

pub const RELATION_NEUTRAL: u32 = 0;
pub const RELATION_ENEMY: u32 = 1;
pub const RELATION_ALLY: u32 = 2;
pub const RELATION_FRIEND: u32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RelationEntry {
    used: bool,
    faction_id: u32,
    other_faction_id: u32,
    base_modifier: i32,
    base_combat_reaction: u32,
    runtime_modifier: Option<i32>,
    runtime_combat_reaction: Option<u32>,
}

impl RelationEntry {
    const EMPTY: Self = Self {
        used: false,
        faction_id: 0,
        other_faction_id: 0,
        base_modifier: 0,
        base_combat_reaction: RELATION_NEUTRAL,
        runtime_modifier: None,
        runtime_combat_reaction: None,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RankEntry {
    used: bool,
    /// NPC_ base FormID for base records; actor-reference FormID for an
    /// instance override. `runtime` distinguishes the two namespaces.
    actor_id: u32,
    faction_id: u32,
    rank: i32,
    runtime: bool,
}

impl RankEntry {
    const EMPTY: Self = Self {
        used: false,
        actor_id: 0,
        faction_id: 0,
        rank: -1,
        runtime: false,
    };
}

/// Fixed-capacity FACT relation and NPC_/actor faction-rank store.
///
/// FACT relations are directed: an XNAM in faction A's FACT record is A's
/// reaction toward faction B. Runtime relation overrides are kept separately
/// from the baked XNAM values, so the authored data remains available and
/// `SetAlly`/`SetEnemy` can modify combat reaction without overwriting the
/// disposition modifier.
#[derive(Debug, Clone)]
pub struct FactionTable {
    relations: [RelationEntry; MAX_RELATIONS],
    relation_count: usize,
    // c-112: heap, allocated once at load (12 120 entries overflow the stack inside GameState)
    ranks: Box<[RankEntry]>,
    rank_count: usize,
}

impl Default for FactionTable {
    fn default() -> Self { Self::new() }
}

impl FactionTable {
    pub fn new() -> Self {
        Self {
            relations: [RelationEntry::EMPTY; MAX_RELATIONS],
            relation_count: 0,
            ranks: vec![RankEntry::EMPTY; MAX_ACTOR_FACTION_RANKS].into_boxed_slice(),
            rank_count: 0,
        }
    }

    pub const fn relation_count(&self) -> usize { self.relation_count }
    pub const fn rank_entry_count(&self) -> usize { self.rank_count }
    /// Runtime rows only; includes -1 membership-removal overrides.
    pub(crate) fn runtime_rank_overrides(
        &self,
    ) -> impl Iterator<Item = (u32, u32, i32)> + '_ {
        self.ranks[..self.rank_count]
            .iter()
            .filter(|entry| entry.used && entry.runtime)
            .map(|entry| (entry.actor_id, entry.faction_id, entry.rank))
    }

    /// Remove save-restored/session rank rows while retaining authored NPC_ SNAM rows.
    pub(crate) fn clear_runtime_rank_overrides(&mut self) {
        let mut kept = 0usize;
        for read in 0..self.rank_count {
            let row = self.ranks[read];
            if !row.runtime {
                self.ranks[kept] = row;
                kept += 1;
            }
        }
        for row in &mut self.ranks[kept..self.rank_count] {
            *row = RankEntry::EMPTY;
        }
        self.rank_count = kept;
    }

    /// Add one FACT XNAM (exactly 12 bytes).
    ///
    /// Duplicate `(faction, target)` pairs replace the earlier authored entry,
    /// which allows a later loaded plugin override to be fed into this table.
    /// Returns false for malformed bytes, null FormIDs, or exhausted capacity.
    pub fn add_fact_xnam(&mut self, faction: u32, xnam: &[u8]) -> bool {
        if faction == 0 || xnam.len() != 12 { return false; }
        let other_faction_id = u32::from_le_bytes([xnam[0], xnam[1], xnam[2], xnam[3]]);
        if other_faction_id == 0 { return false; }
        let modifier = i32::from_le_bytes([xnam[4], xnam[5], xnam[6], xnam[7]]);
        let combat_reaction = u32::from_le_bytes([xnam[8], xnam[9], xnam[10], xnam[11]]);

        let Some(index) = self.ensure_relation_slot(faction, other_faction_id) else {
            return false;
        };
        let entry = &mut self.relations[index];
        entry.base_modifier = modifier;
        entry.base_combat_reaction = combat_reaction;
        true
    }

    /// Add one NPC_ SNAM (exactly 8 bytes).
    ///
    /// SNAM rank is an unsigned byte in the record. A runtime rank of -1 is
    /// represented separately as a removal override and never written here.
    pub fn add_npc_snam(&mut self, npc_base: u32, snam: &[u8]) -> bool {
        if npc_base == 0 || snam.len() != 8 { return false; }
        let faction_id = u32::from_le_bytes([snam[0], snam[1], snam[2], snam[3]]);
        if faction_id == 0 { return false; }
        let rank = i32::from(snam[4]);

        let Some(index) = self.ensure_rank_slot(npc_base, faction_id, false) else {
            return false;
        };
        self.ranks[index].rank = rank;
        true
    }

    /// Current disposition modifier from `faction` toward `other_faction`.
    /// Missing XNAM entries have the engine's default modifier of zero.
    pub fn get_faction_reaction_raw(&self, faction: u32, other_faction: u32) -> i32 {
        self.find_relation(faction, other_faction)
            .map(|entry| entry.runtime_modifier.unwrap_or(entry.base_modifier))
            .unwrap_or(0)
    }

    /// GECK documents GetFactionReaction as a float-valued query. The FACT
    /// XNAM modifier itself is stored as an i32, so the script result is an
    /// exact numeric conversion of that stored integer.
    pub fn get_faction_reaction(&self, faction: u32, other_faction: u32) -> f64 {
        f64::from(self.get_faction_reaction_raw(faction, other_faction))
    }

    /// Current combat reaction from `faction` toward `other_faction`.
    /// Missing XNAM entries default to Neutral (0).
    pub fn get_combat_reaction(&self, faction: u32, other_faction: u32) -> u32 {
        self.find_relation(faction, other_faction)
            .map(|entry| entry.runtime_combat_reaction.unwrap_or(entry.base_combat_reaction))
            .unwrap_or(RELATION_NEUTRAL)
    }

    /// Set the directed disposition modifier. This changes faction1's view of
    /// faction2 only, matching the GECK `SetFactionReaction` description.
    pub fn set_faction_reaction(&mut self, faction: u32, other_faction: u32, value: i32) -> bool {
        if faction == 0 || other_faction == 0 { return false; }
        let Some(index) = self.ensure_relation_slot(faction, other_faction) else {
            return false;
        };
        self.relations[index].runtime_modifier = Some(value);
        true
    }

    /// Add to the directed disposition modifier. Uses wrapping i32 addition,
    /// mirroring the executable's 32-bit integer field arithmetic.
    pub fn mod_faction_reaction(&mut self, faction: u32, other_faction: u32, delta: i32) -> bool {
        if faction == 0 || other_faction == 0 { return false; }
        let next = self.get_faction_reaction_raw(faction, other_faction).wrapping_add(delta);
        self.set_faction_reaction(faction, other_faction, next)
    }

    /// Set the two directed combat reactions used by SetAlly.
    ///
    /// `faction1_to_faction2_friend` and `faction2_to_faction1_friend` are the
    /// two optional script flags: 0 means Ally, 1 means Friend. Both directions
    /// are updated independently; the default for each is Ally (`false`).
    pub fn set_ally(
        &mut self,
        faction1: u32,
        faction2: u32,
        faction1_to_faction2_friend: bool,
        faction2_to_faction1_friend: bool,
    ) -> bool {
        self.set_two_combat_reactions(
            faction1,
            faction2,
            if faction1_to_faction2_friend { RELATION_FRIEND } else { RELATION_ALLY },
            if faction2_to_faction1_friend { RELATION_FRIEND } else { RELATION_ALLY },
        )
    }

    /// Set the two directed combat reactions used by SetEnemy.
    ///
    /// Each optional flag is 0 for Enemy and 1 for Neutral. Both directions
    /// are updated independently; the default for each is Enemy (`false`).
    pub fn set_enemy(
        &mut self,
        faction1: u32,
        faction2: u32,
        faction1_to_faction2_neutral: bool,
        faction2_to_faction1_neutral: bool,
    ) -> bool {
        self.set_two_combat_reactions(
            faction1,
            faction2,
            if faction1_to_faction2_neutral { RELATION_NEUTRAL } else { RELATION_ENEMY },
            if faction2_to_faction1_neutral { RELATION_NEUTRAL } else { RELATION_ENEMY },
        )
    }

    /// GetFactionRank: rank, or -1 when the actor is not in the faction.
    /// The reference-specific runtime entry wins over its base NPC_ record.
    pub fn get_actor_faction_rank(
        &self,
        actor_ref: u32,
        npc_base: u32,
        faction: u32,
    ) -> i32 {
        self.effective_rank(actor_ref, npc_base, faction).unwrap_or(-1)
    }

    /// GetInFaction: 1/true for any nonnegative rank, otherwise 0/false.
    pub fn get_in_faction(&self, actor_ref: u32, npc_base: u32, faction: u32) -> bool {
        self.get_actor_faction_rank(actor_ref, npc_base, faction) >= 0
    }

    /// SetFactionRank. GECK documents this as changing both the actor's base
    /// object and the live actor reference. A value of -1 removes membership.
    ///
    /// Returns false only for invalid IDs or fixed-capacity exhaustion.
    pub fn set_actor_faction_rank(
        &mut self,
        npc_base: u32,
        actor_ref: u32,
        faction: u32,
        rank: i32,
    ) -> bool {
        if npc_base == 0 || actor_ref == 0 || faction == 0 { return false; }
        if npc_base == actor_ref {
            let Some(index) = self.ensure_rank_slot(actor_ref, faction, true) else { return false; };
            self.ranks[index].rank = rank;
            return true;
        }

        // Preflight both slots, so a nearly-full table cannot leave only one
        // half of SetFactionRank applied.
        let base_existing = self.find_rank_slot(npc_base, faction, true);
        let ref_existing = self.find_rank_slot(actor_ref, faction, true);
        let missing = (if base_existing.is_none() { 1 } else { 0 })
            + (if ref_existing.is_none() { 1 } else { 0 });
        if self.rank_free_slots() < missing { return false; }
        let Some(base_index) = self.ensure_rank_slot(npc_base, faction, true) else { return false; };
        let Some(ref_index) = self.ensure_rank_slot(actor_ref, faction, true) else { return false; };
        self.ranks[base_index].rank = rank;
        self.ranks[ref_index].rank = rank;
        true
    }

    /// ModFactionRank. A non-member is unchanged; rank never falls below zero.
    /// The changed rank is written to both the base NPC and actor reference,
    /// just as SetFactionRank writes both representations.
    pub fn mod_actor_faction_rank(
        &mut self,
        npc_base: u32,
        actor_ref: u32,
        faction: u32,
        delta: i32,
    ) -> bool {
        let current = self.get_actor_faction_rank(actor_ref, npc_base, faction);
        if current < 0 { return true; }
        let next = current.saturating_add(delta).max(0);
        self.set_actor_faction_rank(npc_base, actor_ref, faction, next)
    }

    /// Fill the actor's active faction IDs in executable order: base NPC_ rows,
    /// then reference-only additions. The EXE leaves removed slots null in its
    /// temporary array; this API omits nulls because its reaction loop skips them.
    /// Output storage is caller-owned and capped by the caller (normally 128).
    pub fn fill_actor_faction_ids(
        &self,
        actor_ref: u32,
        npc_base: u32,
        out: &mut [u32],
    ) -> usize {
        if actor_ref == 0 || npc_base == 0 || out.is_empty() {
            return 0;
        }

        let mut count = 0usize;
        for entry in &self.ranks[..self.rank_count] {
            if !entry.used || entry.actor_id != npc_base {
                continue;
            }
            if self.effective_rank(actor_ref, npc_base, entry.faction_id).unwrap_or(-1) < 0 {
                continue;
            }
            if out[..count].contains(&entry.faction_id) {
                continue;
            }
            if count == out.len() {
                return count;
            }
            out[count] = entry.faction_id;
            count += 1;
        }

        for entry in &self.ranks[..self.rank_count] {
            if !entry.used || !entry.runtime || entry.actor_id != actor_ref || entry.rank < 0 {
                continue;
            }
            if out[..count].contains(&entry.faction_id) {
                continue;
            }
            if count == out.len() {
                return count;
            }
            out[count] = entry.faction_id;
            count += 1;
        }
        count
    }
    /// GetFactionRelation for two actor references. Each actor's memberships
    /// are taken from its live reference overrides plus its NPC_ base SNAMs.
    ///
    /// The result is the highest-valued directed reaction found among the
    /// faction-pair cross product (Friend > Ally > Enemy > Neutral). This is a
    /// deterministic aggregate suitable for script conditions, but the exact
    /// multi-faction tie/priority rule has not been confirmed against the
    /// original TESActor helper in nv-rs; it should be checked before claiming
    /// byte-for-byte behavioral equivalence for actors with conflicting pairs.
    pub fn get_actor_faction_relation(
        &self,
        actor1_ref: u32,
        actor1_base: u32,
        actor2_ref: u32,
        actor2_base: u32,
    ) -> u32 {
        if actor1_ref == 0 || actor1_base == 0 || actor2_ref == 0 || actor2_base == 0 {
            return RELATION_NEUTRAL;
        }
        let mut best = RELATION_NEUTRAL;
        for entry in &self.ranks[..self.rank_count] {
            if !entry.used || !Self::entry_belongs_to_actor(entry, actor1_ref, actor1_base) {
                continue;
            }
            let faction1 = entry.faction_id;
            if self.get_actor_faction_rank(actor1_ref, actor1_base, faction1) < 0 { continue; }
            for other in &self.ranks[..self.rank_count] {
                if !other.used || !Self::entry_belongs_to_actor(other, actor2_ref, actor2_base) {
                    continue;
                }
                let faction2 = other.faction_id;
                if self.get_actor_faction_rank(actor2_ref, actor2_base, faction2) < 0 { continue; }
                best = best.max(self.get_combat_reaction(faction1, faction2));
                if best == RELATION_FRIEND { return best; }
            }
        }
        best
    }

    fn entry_belongs_to_actor(entry: &RankEntry, actor_ref: u32, actor_base: u32) -> bool {
        entry.actor_id == actor_ref || entry.actor_id == actor_base
    }

    fn find_relation(&self, faction: u32, other_faction: u32) -> Option<&RelationEntry> {
        self.relations[..self.relation_count]
            .iter()
            .find(|entry| entry.used && entry.faction_id == faction && entry.other_faction_id == other_faction)
    }

    fn ensure_relation_slot(&mut self, faction: u32, other_faction: u32) -> Option<usize> {
        if let Some(index) = self.relations[..self.relation_count]
            .iter()
            .position(|entry| entry.used && entry.faction_id == faction && entry.other_faction_id == other_faction)
        {
            return Some(index);
        }
        if self.relation_count >= MAX_RELATIONS { return None; }
        let index = self.relation_count;
        self.relations[index] = RelationEntry {
            used: true,
            faction_id: faction,
            other_faction_id: other_faction,
            ..RelationEntry::EMPTY
        };
        self.relation_count += 1;
        Some(index)
    }

    fn set_two_combat_reactions(
        &mut self,
        faction1: u32,
        faction2: u32,
        faction1_to_faction2: u32,
        faction2_to_faction1: u32,
    ) -> bool {
        if faction1 == 0 || faction2 == 0 || faction1 == faction2 { return false; }
        let first_exists = self.find_relation(faction1, faction2).is_some();
        let second_exists = self.find_relation(faction2, faction1).is_some();
        let needed = (if first_exists { 0 } else { 1 })
            + (if second_exists { 0 } else { 1 });
        if MAX_RELATIONS.saturating_sub(self.relation_count) < needed { return false; }
        let Some(first) = self.ensure_relation_slot(faction1, faction2) else { return false; };
        let Some(second) = self.ensure_relation_slot(faction2, faction1) else { return false; };
        self.relations[first].runtime_combat_reaction = Some(faction1_to_faction2);
        self.relations[second].runtime_combat_reaction = Some(faction2_to_faction1);
        true
    }

    fn find_rank_slot(&self, actor_id: u32, faction_id: u32, runtime: bool) -> Option<usize> {
        self.ranks[..self.rank_count]
            .iter()
            .position(|entry| entry.used
                && entry.actor_id == actor_id
                && entry.faction_id == faction_id
                && entry.runtime == runtime)
    }

    fn ensure_rank_slot(&mut self, actor_id: u32, faction_id: u32, runtime: bool) -> Option<usize> {
        if let Some(index) = self.find_rank_slot(actor_id, faction_id, runtime) {
            return Some(index);
        }
        if self.rank_count >= MAX_ACTOR_FACTION_RANKS { return None; }
        let index = self.rank_count;
        self.ranks[index] = RankEntry {
            used: true,
            actor_id,
            faction_id,
            rank: -1,
            runtime,
        };
        self.rank_count += 1;
        Some(index)
    }

    fn rank_free_slots(&self) -> usize {
        MAX_ACTOR_FACTION_RANKS.saturating_sub(self.rank_count)
    }

    fn effective_rank(&self, actor_ref: u32, npc_base: u32, faction: u32) -> Option<i32> {
        if actor_ref != 0 {
            if let Some(index) = self.find_rank_slot(actor_ref, faction, true) {
                return Some(self.ranks[index].rank);
            }
        }
        if npc_base != 0 {
            if let Some(index) = self.find_rank_slot(npc_base, faction, true) {
                return Some(self.ranks[index].rank);
            }
            if let Some(index) = self.find_rank_slot(npc_base, faction, false) {
                return Some(self.ranks[index].rank);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn xnam(target: u32, modifier: i32, combat: u32) -> [u8; 12] {
        let mut bytes = [0u8; 12];
        bytes[0..4].copy_from_slice(&target.to_le_bytes());
        bytes[4..8].copy_from_slice(&modifier.to_le_bytes());
        bytes[8..12].copy_from_slice(&combat.to_le_bytes());
        bytes
    }

    fn snam(faction: u32, rank: u8) -> [u8; 8] {
        let mut bytes = [0u8; 8];
        bytes[0..4].copy_from_slice(&faction.to_le_bytes());
        bytes[4] = rank;
        bytes[5..8].copy_from_slice(&[0x4F, 0x44, 0x4C]);
        bytes
    }

    #[test]
    fn loads_the_supplied_goodsprings_fact_xnam_dump() {
        let goodsprings = 0x0010_4C6E;
        let mut table = FactionTable::new();
        assert!(table.add_fact_xnam(goodsprings, &[
            0xAB, 0x2C, 0x16, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ]));
        assert!(table.add_fact_xnam(goodsprings, &[
            0xF6, 0xB3, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
        ]));
        assert!(table.add_fact_xnam(goodsprings, &[
            0x6E, 0x4C, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00,
        ]));

        assert_eq!(table.get_faction_reaction(goodsprings, 0x0016_2CAB), 0.0);
        assert_eq!(table.get_combat_reaction(goodsprings, 0x0016_2CAB), RELATION_NEUTRAL);
        assert_eq!(table.get_combat_reaction(goodsprings, 0x0010_B3F6), RELATION_ALLY);
        assert_eq!(table.get_combat_reaction(goodsprings, goodsprings), RELATION_ALLY);
        assert_eq!(table.get_combat_reaction(0x0010_B3F6, goodsprings), RELATION_NEUTRAL);
    }

    #[test]
    fn loads_the_supplied_sunny_smiles_npc_snam_dump() {
        let sunny_smiles = 0x0010_4E84;
        let mut table = FactionTable::new();
        let records = [
            [0xDB, 0xF8, 0x15, 0x00, 0x00, 0x4F, 0x44, 0x4C],
            [0x6E, 0x4C, 0x10, 0x00, 0x00, 0x4F, 0x44, 0x4C],
            [0x58, 0xEC, 0x15, 0x00, 0x00, 0x4F, 0x44, 0x4C],
            [0x9B, 0xF8, 0x13, 0x00, 0x00, 0x4F, 0x44, 0x4C],
            [0xA4, 0xF8, 0x13, 0x00, 0x00, 0x4F, 0x44, 0x4C],
            [0xEA, 0x91, 0x16, 0x00, 0x00, 0x4F, 0x44, 0x4C],
        ];
        for record in records { assert!(table.add_npc_snam(sunny_smiles, &record)); }

        assert_eq!(table.get_actor_faction_rank(sunny_smiles, sunny_smiles, 0x0015_F8DB), 0);
        assert_eq!(table.get_actor_faction_rank(sunny_smiles, sunny_smiles, 0x0010_4C6E), 0);
        assert!(table.get_in_faction(sunny_smiles, sunny_smiles, 0x0015_EC58));
        assert_eq!(table.get_actor_faction_rank(sunny_smiles, sunny_smiles, 0x0013_F89B), 0);
        assert_eq!(table.get_actor_faction_rank(sunny_smiles, sunny_smiles, 0x0016_91EA), 0);
        assert_eq!(table.get_actor_faction_rank(sunny_smiles, sunny_smiles, 0x00FF_FFFF), -1);
    }

    #[test]
    fn set_ally_and_set_enemy_update_both_directions_independently() {
        let mut table = FactionTable::new();
        assert!(table.set_ally(10, 20, false, true));
        assert_eq!(table.get_combat_reaction(10, 20), RELATION_ALLY);
        assert_eq!(table.get_combat_reaction(20, 10), RELATION_FRIEND);

        assert!(table.set_enemy(10, 20, true, false));
        assert_eq!(table.get_combat_reaction(10, 20), RELATION_NEUTRAL);
        assert_eq!(table.get_combat_reaction(20, 10), RELATION_ENEMY);
    }

    #[test]
    fn faction_reaction_modifiers_are_directional_and_separate_from_combat() {
        let mut table = FactionTable::new();
        assert!(table.add_fact_xnam(10, &xnam(20, -12, RELATION_ENEMY)));
        assert!(table.add_fact_xnam(20, &xnam(10, 30, RELATION_FRIEND)));
        assert_eq!(table.get_faction_reaction(10, 20), -12.0);
        assert_eq!(table.get_faction_reaction(20, 10), 30.0);

        assert!(table.set_faction_reaction(10, 20, -45));
        assert!(table.mod_faction_reaction(10, 20, 7));
        assert_eq!(table.get_faction_reaction(10, 20), -38.0);
        assert_eq!(table.get_faction_reaction(20, 10), 30.0);
        assert_eq!(table.get_combat_reaction(10, 20), RELATION_ENEMY);
        assert!(table.set_ally(10, 20, false, false));
        assert_eq!(table.get_faction_reaction(10, 20), -38.0);
        assert_eq!(table.get_combat_reaction(10, 20), RELATION_ALLY);
    }

    #[test]
    fn set_rank_minus_one_removes_and_mod_rank_never_goes_below_zero() {
        let base = 0x0010_4E84;
        let actor_ref = 0x0000_1234;
        let faction = 0x0010_4C6E;
        let mut table = FactionTable::new();
        assert!(table.add_npc_snam(base, &snam(faction, 2)));
        assert_eq!(table.get_actor_faction_rank(actor_ref, base, faction), 2);
        assert!(table.get_in_faction(actor_ref, base, faction));

        assert!(table.set_actor_faction_rank(base, actor_ref, faction, 4));
        assert_eq!(table.get_actor_faction_rank(actor_ref, base, faction), 4);
        assert_eq!(table.get_actor_faction_rank(base, base, faction), 4);

        assert!(table.mod_actor_faction_rank(base, actor_ref, faction, -99));
        assert_eq!(table.get_actor_faction_rank(actor_ref, base, faction), 0);
        assert!(table.mod_actor_faction_rank(base, actor_ref, faction, 3));
        assert_eq!(table.get_actor_faction_rank(actor_ref, base, faction), 3);

        assert!(table.set_actor_faction_rank(base, actor_ref, faction, -1));
        assert_eq!(table.get_actor_faction_rank(actor_ref, base, faction), -1);
        assert!(!table.get_in_faction(actor_ref, base, faction));
        assert!(table.mod_actor_faction_rank(base, actor_ref, faction, 1));
        assert_eq!(table.get_actor_faction_rank(actor_ref, base, faction), -1);
    }
    #[test]
    fn clearing_runtime_rank_rows_restores_authored_snam_membership() {
        let base = 0x0010_4E84;
        let actor_ref = 0x0000_1234;
        let faction = 0x0010_4C6E;
        let mut table = FactionTable::new();
        assert!(table.add_npc_snam(base, &snam(faction, 2)));
        assert!(table.set_actor_faction_rank(base, actor_ref, faction, -1));
        assert_eq!(table.get_actor_faction_rank(actor_ref, base, faction), -1);
        table.clear_runtime_rank_overrides();
        assert_eq!(table.get_actor_faction_rank(actor_ref, base, faction), 2);
        assert_eq!(table.runtime_rank_overrides().count(), 0);
    }
    #[test]
    fn relation_between_actors_uses_their_base_and_instance_memberships() {
        let mut table = FactionTable::new();
        let base_a = 100;
        let ref_a = 1000;
        let base_b = 200;
        let ref_b = 2000;
        assert!(table.add_npc_snam(base_a, &snam(10, 0)));
        assert!(table.add_npc_snam(base_b, &snam(20, 0)));
        assert!(table.add_fact_xnam(10, &xnam(20, 0, RELATION_ENEMY)));
        assert_eq!(table.get_actor_faction_relation(ref_a, base_a, ref_b, base_b), RELATION_ENEMY);

        // Runtime combat-reaction overrides are used instead of the FACT base value.
        assert!(table.set_ally(10, 20, false, false));
        assert_eq!(table.get_actor_faction_relation(ref_a, base_a, ref_b, base_b), RELATION_ALLY);
    }

    #[test]
    fn malformed_records_and_null_form_ids_are_rejected() {
        let mut table = FactionTable::new();
        assert!(!table.add_fact_xnam(1, &[0; 11]));
        assert!(!table.add_fact_xnam(0, &xnam(1, 0, 0)));
        assert!(!table.add_fact_xnam(1, &xnam(0, 0, 0)));
        assert!(!table.add_npc_snam(1, &[0; 7]));
        assert!(!table.add_npc_snam(0, &snam(1, 0)));
        assert!(!table.add_npc_snam(1, &snam(0, 0)));
    }
}
