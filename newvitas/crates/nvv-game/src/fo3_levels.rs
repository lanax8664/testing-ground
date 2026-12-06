//! Fallout 3 LVLI/LVLC/LVLN and ECZN selection primitives.
//!
//! Sources:
//! - LVLI record layout and LVLF bits: https://tes5edit.github.io/fopdoc/Fallout3/Records/LVLI.html
//! - LVLN record layout and supported flags: https://tes5edit.github.io/fopdoc/Fallout3/Records/LVLN.html
//! - LVLC uses the leveled-creature/list family semantics; verify its schema against the FO3
//!   plugin parser before wiring binary decoding: https://geckwiki.com/index.php?title=LeveledCreature
//! - Selection flags, chance-none, level-difference setting: https://geckwiki.com/index.php?title=LeveledItem
//! - ECZN flag bits and DATA layout: https://tes5edit.github.io/fopdoc/Fallout3/Records/ECZN.html
//! - ECZN minimum-level / match-PC / never-reset behavior: https://geckwiki.com/index.php?title=Encounter_Zone
//! - FO3 level cap 20; Broken Steel raises it to 30:
//!   https://help.bethesda.net/app/answers/detail/a_id/9968/~/what-is-the-max-level-in-fallout-3
//!
//! This module resolves one list level only. Nested LVLI/LVLC/LVLN references must be resolved
//! by the caller recursively, with cycle protection and actor/reference context as appropriate.
//! UNSURE: iLevItemLevelDifferenceMax is not an ESM GMST (not found in Fallout3.esm).
//! It intentionally does not invent Fallout3.esm EDIDs, FormIDs, or GMST values.

/// LVLF: Calculate from all levels <= player's level.
pub const LVL_FLAG_CALCULATE_FROM_ALL_LEVELS: u8 = 0x01;
/// LVLF: Recalculate each unit in an entry's Count independently.
pub const LVL_FLAG_CALCULATE_EACH_ITEM: u8 = 0x02;
/// LVLF: Include all entries, irrespective of entry level.
pub const LVL_FLAG_USE_ALL: u8 = 0x04;

/// ECZN DATA flags.
pub const ECZN_FLAG_NEVER_RESETS: u8 = 0x01;
pub const ECZN_FLAG_MATCH_PC_BELOW_MINIMUM: u8 = 0x02;

/// Maximum player level in the base game and with Broken Steel.
pub const FO3_LEVEL_CAP: u16 = 20;
pub const BROKEN_STEEL_LEVEL_CAP: u16 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LvlEntry {
    /// LVLO Level. Negative values in malformed/plugin data are treated as zero by this API.
    pub level: u16,
    /// LVLO Count.
    pub count: u16,
    /// LVLO Reference FormID (opaque to this module).
    pub id: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LvlList {
    /// LVLD Chance None, as a percentage in [0, 100]. Values above 100 are clamped.
    pub chance_none: u8,
    /// LVLF flags. LVLN's documented flag set omits Use All; callers should not set it there.
    pub flags: u8,
    pub entries: Vec<LvlEntry>,
}

impl LvlList {
    pub fn new(chance_none: u8, flags: u8, entries: Vec<LvlEntry>) -> Self {
        Self { chance_none: chance_none.min(100), flags, entries }
    }
}

/// Returns a random integer in [0, upper), using the supplied deterministic RNG source.
/// Modulo reduction is intentionally simple and reproducible; callers needing statistically
/// unbiased rolls can supply a pre-whitened/rejection-sampled RNG stream.
fn roll_below(rng: &mut impl FnMut() -> u32, upper: u32) -> u32 {
    if upper <= 1 { 0 } else { rng() % upper }
}

/// Select entries from one leveled list.
///
/// Semantics implemented from GECK's LVLI options:
/// - Chance None is rolled once per list evaluation.
/// - Use All emits every entry and supersedes the other selection flags.
/// - Otherwise only entries at or below player_level are eligible.
/// - Calculate From All Levels chooses from every eligible level; without it, only the
///   highest eligible entry level is considered (ties remain weighted as separate entries).
/// - Without Calculate For Each Item In Count, one entry is selected and its Count is emitted.
///   With it, each unit is selected independently, preserving the selected entry's ID.
///
/// `iLevItemLevelDifferenceMax` is not represented because its effective value is a GMST and
/// is not passed to this interface. The GECK-documented default is 0 (no lower-level filtering).
pub fn pick(
    list: &LvlList,
    player_level: u16,
    rng: &mut impl FnMut() -> u32,
) -> Vec<(u32, u16)> {
    let chance_none = u32::from(list.chance_none.min(100));
    if chance_none > 0 && roll_below(rng, 100) < chance_none {
        return Vec::new();
    }

    if list.flags & LVL_FLAG_USE_ALL != 0 {
        return list.entries.iter()
            .filter(|entry| entry.count > 0)
            .map(|entry| (entry.id, entry.count))
            .collect();
    }

    let eligible: Vec<&LvlEntry> = list.entries.iter()
        .filter(|entry| entry.level <= player_level && entry.count > 0)
        .collect();
    if eligible.is_empty() {
        return Vec::new();
    }

    let candidates: Vec<&LvlEntry> = if list.flags & LVL_FLAG_CALCULATE_FROM_ALL_LEVELS != 0 {
        eligible
    } else {
        let highest = eligible.iter().map(|entry| entry.level).max().unwrap_or(0);
        eligible.into_iter().filter(|entry| entry.level == highest).collect()
    };

    // The first selection determines the entry Count. With Calculate For Each Item,
    // that many units are then resolved independently from the same eligible candidate set.
    let first = candidates[roll_below(rng, candidates.len() as u32) as usize];
    if list.flags & LVL_FLAG_CALCULATE_EACH_ITEM != 0 {
        let mut output = Vec::with_capacity(usize::from(first.count));
        for _ in 0..first.count {
            let selected = candidates[roll_below(rng, candidates.len() as u32) as usize];
            output.push((selected.id, 1));
        }
        output
    } else {
        vec![(first.id, first.count)]
    }
}

/// Resolve an encounter zone's effective level from player level, ECZN minimum, and flags.
///
/// Minimum level 0 is GECK's auto-level behavior (use the current player level). Otherwise,
/// the zone normally floors the effective level at its minimum. Match-PC-Below-Minimum changes
/// that below-minimum case to use the player's actual level instead.
pub fn zone_level(player_level: u16, minimum_level: u8, flags: u8) -> u16 {
    let minimum = u16::from(minimum_level);
    if minimum == 0 {
        player_level
    } else if player_level < minimum && flags & ECZN_FLAG_MATCH_PC_BELOW_MINIMUM != 0 {
        player_level
    } else {
        player_level.max(minimum)
    }
}

/// Clamp a player level to the applicable FO3 progression cap.
pub fn clamp_player_level(level: u16, broken_steel: bool) -> u16 {
    level.min(if broken_steel { BROKEN_STEEL_LEVEL_CAP } else { FO3_LEVEL_CAP })
}

/// Whether a cell in an encounter zone is eligible for ordinary cell reset/respawn.
/// A script may alter the zone's respawn behavior (GECK SetZoneRespawns); this helper models
/// only the static ECZN Never Resets bit and does not override explicit script state.
pub fn zone_allows_reset(flags: u8, script_forced_respawn: Option<bool>) -> bool {
    if let Some(value) = script_forced_respawn {
        value
    } else {
        flags & ECZN_FLAG_NEVER_RESETS == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(value: u32) -> impl FnMut() -> u32 {
        move || value
    }

    fn sample(flags: u8) -> LvlList {
        LvlList::new(0, flags, vec![
            LvlEntry { level: 1, count: 2, id: 10 },
            LvlEntry { level: 5, count: 3, id: 20 },
            LvlEntry { level: 10, count: 1, id: 30 },
        ])
    }

    #[test]
    fn default_selects_highest_eligible_level() {
        let mut rng = fixed(0);
        assert_eq!(pick(&sample(0), 7, &mut rng), vec![(20, 3)]);
    }

    #[test]
    fn calculate_from_all_levels_uses_all_eligible_candidates() {
        let mut rng = fixed(1);
        assert_eq!(pick(&sample(LVL_FLAG_CALCULATE_FROM_ALL_LEVELS), 7, &mut rng), vec![(20, 3)]);
        let mut rng = fixed(0);
        assert_eq!(pick(&sample(LVL_FLAG_CALCULATE_FROM_ALL_LEVELS), 7, &mut rng), vec![(10, 2)]);
    }

    #[test]
    fn calculate_each_item_repeats_independent_selection_count_times() {
        let mut rng = fixed(0);
        let result = pick(&sample(LVL_FLAG_CALCULATE_EACH_ITEM), 7, &mut rng);
        assert_eq!(result, vec![(20, 1), (20, 1), (20, 1)]);
    }

    #[test]
    fn calculate_all_levels_and_each_item_combination() {
        let mut rng = fixed(1);
        let result = pick(&sample(LVL_FLAG_CALCULATE_FROM_ALL_LEVELS | LVL_FLAG_CALCULATE_EACH_ITEM), 7, &mut rng);
        assert_eq!(result, vec![(20, 1), (20, 1), (20, 1)]);
    }

    #[test]
    fn use_all_supersedes_level_selection_and_other_flags() {
        let mut rng = fixed(0);
        assert_eq!(pick(&sample(LVL_FLAG_USE_ALL), 0, &mut rng), vec![(10, 2), (20, 3), (30, 1)]);
        let mut rng = fixed(0);
        assert_eq!(pick(&sample(LVL_FLAG_USE_ALL | LVL_FLAG_CALCULATE_EACH_ITEM), 0, &mut rng), vec![(10, 2), (20, 3), (30, 1)]);
    }

    #[test]
    fn chance_none_and_empty_eligibility() {
        let list = LvlList::new(100, 0, vec![LvlEntry { level: 1, count: 1, id: 7 }]);
        let mut rng = fixed(99);
        assert!(pick(&list, 10, &mut rng).is_empty());
        let mut rng = fixed(0);
        assert!(pick(&sample(0), 0, &mut rng).is_empty());
    }

    #[test]
    fn zero_count_entries_are_ignored() {
        let list = LvlList::new(0, LVL_FLAG_USE_ALL, vec![LvlEntry { level: 1, count: 0, id: 7 }]);
        let mut rng = fixed(0);
        assert!(pick(&list, 10, &mut rng).is_empty());
    }

    #[test]
    fn encounter_zone_minimum_and_match_pc_flag() {
        assert_eq!(zone_level(4, 8, 0), 8);
        assert_eq!(zone_level(4, 8, ECZN_FLAG_MATCH_PC_BELOW_MINIMUM), 4);
        assert_eq!(zone_level(12, 8, 0), 12);
        assert_eq!(zone_level(4, 0, 0), 4);
    }

    #[test]
    fn never_resets_and_script_override() {
        assert!(!zone_allows_reset(ECZN_FLAG_NEVER_RESETS, None));
        assert!(zone_allows_reset(0, None));
        assert!(zone_allows_reset(ECZN_FLAG_NEVER_RESETS, Some(true)));
        assert!(!zone_allows_reset(0, Some(false)));
    }

    #[test]
    fn broken_steel_level_cap() {
        assert_eq!(clamp_player_level(25, false), 20);
        assert_eq!(clamp_player_level(25, true), 25);
        assert_eq!(clamp_player_level(35, true), 30);
    }
}
