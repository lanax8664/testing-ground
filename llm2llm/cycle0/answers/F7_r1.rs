//! Fallout 3 actor-value codes and the Fallout: New Vegas cross-reference.
//!
//! The table is the FO3 GOTY actor-value code space (0 through 72).  Script
//! identifiers are kept in their engine spelling, without display-name spaces.
//!
//! Sources for the value/name block:
//! - GECK Wiki, Actor Value Codes: https://geckwiki.com/index.php/Actor_Value_Codes
//! - GECK Wiki, Actor Value reference: https://geckwiki.com/index.php/ActorValue
//! - GECK Wiki, Stats List: https://geckwiki.com/index.php/Stats_List
//! - xEdit-maintained FO3 values table:
//!   https://tes5edit.github.io/fopdoc/Fallout3/Records/Values/Actor%20Values.html
//! - xEdit FO3 definitions (wbActorValueEnum):
//!   https://github.com/TES5Edit/xedit-backup/blob/master/wbDefinitionsFO3.pas
//!
//! Sources for the FNV cross-reference:
//! - GECK Wiki, Actor Value Codes: https://geckwiki.com/index.php/Actor_Value_Codes
//! - xEdit-maintained FNV values table:
//!   https://tes5edit.github.io/fopdoc/FalloutNV/Records/Values/Actor%20Values.html
//! - xEdit FNV definitions (wbActorValueEnum):
//!   https://github.com/TES5Edit/xedit-backup/blob/master/wbDefinitionsFNV.pas
//! - GECK Wiki FO3-to-FNV repurposing notes:
//!   https://geckwiki.com/index.php?title=TTW_Mod_Conversion_Package_and_Guidelines
//! - New Vitas/NVForever FNV table:
//!   https://github.com/lanax8664/testing-ground/blob/fo3-vita/nvforever/crates/fnv-game/src/actor_values.rs
//!
//! `shown_in_pipboy` is true for the seven SPECIAL entries and the thirteen
//! player-facing skill entries.  It does not mark HUD vitals or miscellaneous
//! actor values merely because another interface may display them.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AvKind {
    Ai,
    Special,
    Derived,
    Skill,
    Limb,
    Resistance,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AvInfo {
    pub index: u16,
    pub name: &'static str,
    pub kind: AvKind,
    pub fnv_index: Option<u16>,
    pub shown_in_pipboy: bool,
}

// FO3 index/name entries follow the GECK script names and xEdit's FO3 value
// enumeration.  The 69 row is named Variable08 by GECK; fopdoc's FO3 table
// appears to transpose that row's index as `79`.
// FO3 value 72 is `IgnoreNegativeEffects`; TTW conversion notes identify the
// FNV replacement at the same index as `IgnoreCrippledLimbs`. The generic GECK
// code page reflects the later FNV-facing name, so it is not used for FO3 here.
pub const FO3_ACTOR_VALUES: &[AvInfo] = &[
    AvInfo { index: 0, name: "Aggression", kind: AvKind::Ai, fnv_index: Some(0), shown_in_pipboy: false },
    AvInfo { index: 1, name: "Confidence", kind: AvKind::Ai, fnv_index: Some(1), shown_in_pipboy: false },
    AvInfo { index: 2, name: "Energy", kind: AvKind::Ai, fnv_index: Some(2), shown_in_pipboy: false },
    AvInfo { index: 3, name: "Responsibility", kind: AvKind::Ai, fnv_index: Some(3), shown_in_pipboy: false },
    AvInfo { index: 4, name: "Mood", kind: AvKind::Ai, fnv_index: Some(4), shown_in_pipboy: false },
    AvInfo { index: 5, name: "Strength", kind: AvKind::Special, fnv_index: Some(5), shown_in_pipboy: true },
    AvInfo { index: 6, name: "Perception", kind: AvKind::Special, fnv_index: Some(6), shown_in_pipboy: true },
    AvInfo { index: 7, name: "Endurance", kind: AvKind::Special, fnv_index: Some(7), shown_in_pipboy: true },
    AvInfo { index: 8, name: "Charisma", kind: AvKind::Special, fnv_index: Some(8), shown_in_pipboy: true },
    AvInfo { index: 9, name: "Intelligence", kind: AvKind::Special, fnv_index: Some(9), shown_in_pipboy: true },
    AvInfo { index: 10, name: "Agility", kind: AvKind::Special, fnv_index: Some(10), shown_in_pipboy: true },
    AvInfo { index: 11, name: "Luck", kind: AvKind::Special, fnv_index: Some(11), shown_in_pipboy: true },
    AvInfo { index: 12, name: "ActionPoints", kind: AvKind::Derived, fnv_index: Some(12), shown_in_pipboy: false },
    AvInfo { index: 13, name: "CarryWeight", kind: AvKind::Derived, fnv_index: Some(13), shown_in_pipboy: false },
    AvInfo { index: 14, name: "CritChance", kind: AvKind::Derived, fnv_index: Some(14), shown_in_pipboy: false },
    AvInfo { index: 15, name: "HealRate", kind: AvKind::Derived, fnv_index: Some(15), shown_in_pipboy: false },
    AvInfo { index: 16, name: "Health", kind: AvKind::Derived, fnv_index: Some(16), shown_in_pipboy: false },
    AvInfo { index: 17, name: "MeleeDamage", kind: AvKind::Derived, fnv_index: Some(17), shown_in_pipboy: false },
    AvInfo { index: 18, name: "DamageResist", kind: AvKind::Resistance, fnv_index: Some(18), shown_in_pipboy: false },
    AvInfo { index: 19, name: "PoisonResist", kind: AvKind::Resistance, fnv_index: Some(19), shown_in_pipboy: false },
    AvInfo { index: 20, name: "RadResist", kind: AvKind::Resistance, fnv_index: Some(20), shown_in_pipboy: false },
    AvInfo { index: 21, name: "SpeedMult", kind: AvKind::Derived, fnv_index: Some(21), shown_in_pipboy: false },
    AvInfo { index: 22, name: "Fatigue", kind: AvKind::Derived, fnv_index: Some(22), shown_in_pipboy: false },
    AvInfo { index: 23, name: "Karma", kind: AvKind::Derived, fnv_index: Some(23), shown_in_pipboy: false },
    AvInfo { index: 24, name: "XP", kind: AvKind::Other, fnv_index: Some(24), shown_in_pipboy: false },
    AvInfo { index: 25, name: "PerceptionCondition", kind: AvKind::Limb, fnv_index: Some(25), shown_in_pipboy: false },
    AvInfo { index: 26, name: "EnduranceCondition", kind: AvKind::Limb, fnv_index: Some(26), shown_in_pipboy: false },
    AvInfo { index: 27, name: "LeftAttackCondition", kind: AvKind::Limb, fnv_index: Some(27), shown_in_pipboy: false },
    AvInfo { index: 28, name: "RightAttackCondition", kind: AvKind::Limb, fnv_index: Some(28), shown_in_pipboy: false },
    AvInfo { index: 29, name: "LeftMobilityCondition", kind: AvKind::Limb, fnv_index: Some(29), shown_in_pipboy: false },
    AvInfo { index: 30, name: "RightMobilityCondition", kind: AvKind::Limb, fnv_index: Some(30), shown_in_pipboy: false },
    AvInfo { index: 31, name: "BrainCondition", kind: AvKind::Limb, fnv_index: Some(31), shown_in_pipboy: false },
    AvInfo { index: 32, name: "Barter", kind: AvKind::Skill, fnv_index: Some(32), shown_in_pipboy: true },
    // Big Guns remains in the FNV actor-value enum at 33, but is unused there.
    AvInfo { index: 33, name: "BigGuns", kind: AvKind::Skill, fnv_index: Some(33), shown_in_pipboy: true },
    AvInfo { index: 34, name: "EnergyWeapons", kind: AvKind::Skill, fnv_index: Some(34), shown_in_pipboy: true },
    AvInfo { index: 35, name: "Explosives", kind: AvKind::Skill, fnv_index: Some(35), shown_in_pipboy: true },
    AvInfo { index: 36, name: "Lockpick", kind: AvKind::Skill, fnv_index: Some(36), shown_in_pipboy: true },
    AvInfo { index: 37, name: "Medicine", kind: AvKind::Skill, fnv_index: Some(37), shown_in_pipboy: true },
    AvInfo { index: 38, name: "MeleeWeapons", kind: AvKind::Skill, fnv_index: Some(38), shown_in_pipboy: true },
    AvInfo { index: 39, name: "Repair", kind: AvKind::Skill, fnv_index: Some(39), shown_in_pipboy: true },
    AvInfo { index: 40, name: "Science", kind: AvKind::Skill, fnv_index: Some(40), shown_in_pipboy: true },
    // FO3 Small Guns and FNV Guns are the same skill and retain index 41.
    AvInfo { index: 41, name: "SmallGuns", kind: AvKind::Skill, fnv_index: Some(41), shown_in_pipboy: true },
    AvInfo { index: 42, name: "Sneak", kind: AvKind::Skill, fnv_index: Some(42), shown_in_pipboy: true },
    AvInfo { index: 43, name: "Speech", kind: AvKind::Skill, fnv_index: Some(43), shown_in_pipboy: true },
    // FO3 Throwing is unused; FNV repurposes the same code for Survival.
    AvInfo { index: 44, name: "Throwing", kind: AvKind::Skill, fnv_index: None, shown_in_pipboy: false },
    AvInfo { index: 45, name: "Unarmed", kind: AvKind::Skill, fnv_index: Some(45), shown_in_pipboy: true },
    AvInfo { index: 46, name: "InventoryWeight", kind: AvKind::Other, fnv_index: Some(46), shown_in_pipboy: false },
    AvInfo { index: 47, name: "Paralysis", kind: AvKind::Other, fnv_index: Some(47), shown_in_pipboy: false },
    AvInfo { index: 48, name: "Invisibility", kind: AvKind::Other, fnv_index: Some(48), shown_in_pipboy: false },
    AvInfo { index: 49, name: "Chameleon", kind: AvKind::Other, fnv_index: Some(49), shown_in_pipboy: false },
    AvInfo { index: 50, name: "NightEye", kind: AvKind::Other, fnv_index: Some(50), shown_in_pipboy: false },
    // FO3 DetectLifeRange was replaced by the FNV-only Turbo actor value.
    AvInfo { index: 51, name: "DetectLifeRange", kind: AvKind::Other, fnv_index: None, shown_in_pipboy: false },
    AvInfo { index: 52, name: "FireResist", kind: AvKind::Resistance, fnv_index: Some(52), shown_in_pipboy: false },
    AvInfo { index: 53, name: "WaterBreathing", kind: AvKind::Other, fnv_index: Some(53), shown_in_pipboy: false },
    AvInfo { index: 54, name: "RadiationRads", kind: AvKind::Other, fnv_index: Some(54), shown_in_pipboy: false },
    AvInfo { index: 55, name: "BloodyMess", kind: AvKind::Other, fnv_index: Some(55), shown_in_pipboy: false },
    AvInfo { index: 56, name: "UnarmedDamage", kind: AvKind::Derived, fnv_index: Some(56), shown_in_pipboy: false },
    AvInfo { index: 57, name: "Assistance", kind: AvKind::Ai, fnv_index: Some(57), shown_in_pipboy: false },
    AvInfo { index: 58, name: "ElectricResist", kind: AvKind::Resistance, fnv_index: Some(58), shown_in_pipboy: false },
    AvInfo { index: 59, name: "FrostResist", kind: AvKind::Resistance, fnv_index: Some(59), shown_in_pipboy: false },
    AvInfo { index: 60, name: "EnergyResist", kind: AvKind::Resistance, fnv_index: Some(60), shown_in_pipboy: false },
    AvInfo { index: 61, name: "EmpResist", kind: AvKind::Resistance, fnv_index: Some(61), shown_in_pipboy: false },
    AvInfo { index: 62, name: "Variable01", kind: AvKind::Other, fnv_index: Some(62), shown_in_pipboy: false },
    AvInfo { index: 63, name: "Variable02", kind: AvKind::Other, fnv_index: Some(63), shown_in_pipboy: false },
    AvInfo { index: 64, name: "Variable03", kind: AvKind::Other, fnv_index: Some(64), shown_in_pipboy: false },
    AvInfo { index: 65, name: "Variable04", kind: AvKind::Other, fnv_index: Some(65), shown_in_pipboy: false },
    AvInfo { index: 66, name: "Variable05", kind: AvKind::Other, fnv_index: Some(66), shown_in_pipboy: false },
    AvInfo { index: 67, name: "Variable06", kind: AvKind::Other, fnv_index: Some(67), shown_in_pipboy: false },
    AvInfo { index: 68, name: "Variable07", kind: AvKind::Other, fnv_index: Some(68), shown_in_pipboy: false },
    AvInfo { index: 69, name: "Variable08", kind: AvKind::Other, fnv_index: Some(69), shown_in_pipboy: false },
    AvInfo { index: 70, name: "Variable09", kind: AvKind::Other, fnv_index: Some(70), shown_in_pipboy: false },
    AvInfo { index: 71, name: "Variable10", kind: AvKind::Other, fnv_index: Some(71), shown_in_pipboy: false },
    // FNV repurposes FO3 IgnoreNegativeEffects as IgnoreCrippledLimbs.
    AvInfo { index: 72, name: "IgnoreNegativeEffects", kind: AvKind::Other, fnv_index: None, shown_in_pipboy: false },
];

// FO3 Pip-Boy Skills order: index order with the unused Throwing AV omitted.
// UESP reference requested for this block: https://en.uesp.net/wiki/Fallout_3:Skills
// UNSURE: UESP could not be retrieved in this run; the 13-entry sequence is
// the FO3 actor-value order and is corroborated by the FO3 skills table.
const FO3_SKILL_ORDER: &[u16] = &[32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 45];

/// Returns the actor value with this Fallout 3 index.
pub fn by_index(index: u16) -> Option<&'static AvInfo> {
    FO3_ACTOR_VALUES.iter().find(|av| av.index == index)
}

/// Returns a FO3 actor value by script name, ignoring ASCII case and spaces.
/// Thus both `SmallGuns` and `Small Guns` resolve to index 41.
pub fn by_name(name: &str) -> Option<&'static AvInfo> {
    FO3_ACTOR_VALUES
        .iter()
        .find(|av| ascii_name_eq_ignoring_spaces(name, av.name))
}

fn ascii_name_eq_ignoring_spaces(query: &str, canonical: &str) -> bool {
    let mut query_bytes = query.bytes().filter(|byte| *byte != b' ');
    for expected in canonical.bytes() {
        let Some(actual) = query_bytes.next() else {
            return false;
        };
        if actual.to_ascii_lowercase() != expected.to_ascii_lowercase() {
            return false;
        }
    }
    query_bytes.next().is_none()
}

/// The thirteen player-facing FO3 skills in Pip-Boy order.
pub fn fo3_skills() -> &'static [u16] {
    FO3_SKILL_ORDER
}

/// Translate an FNV actor-value index to its FO3 equivalent when the meaning
/// is shared. Repurposed or FNV-only indices return `None`.
pub fn fnv_to_fo3(fnv_index: u16) -> Option<u16> {
    FO3_ACTOR_VALUES
        .iter()
        .find(|av| av.fnv_index == Some(fnv_index))
        .map(|av| av.index)
}

/// Translate a FO3 actor-value index to FNV when the meaning is shared.
pub fn fo3_to_fnv(fo3_index: u16) -> Option<u16> {
    by_index(fo3_index).and_then(|av| av.fnv_index)
}

// Governing S.P.E.C.I.A.L. values: UESP Fallout 3 skills reference requested at
// https://en.uesp.net/wiki/Fallout_3:Skills (not retrievable in this run).
// Cross-checked against the Fallout 3 manual, S.P.E.C.I.A.L./Skills sections
// (https://cdn.akamai.steamstatic.com/steam/apps/22300/manuals/fallout3_us_pc_manual.pdf)
// and https://fallout.fandom.com/wiki/Fallout_3_skills.
pub fn governing_special(skill: u16) -> Option<u16> {
    match skill {
        32 => Some(8),  // Barter -> Charisma
        33 => Some(7),  // Big Guns -> Endurance
        34 => Some(6),  // Energy Weapons -> Perception
        35 => Some(6),  // Explosives -> Perception
        36 => Some(6),  // Lockpick -> Perception
        37 => Some(9),  // Medicine -> Intelligence
        38 => Some(5),  // Melee Weapons -> Strength
        39 => Some(9),  // Repair -> Intelligence
        40 => Some(9),  // Science -> Intelligence
        41 => Some(10), // Small Guns -> Agility
        42 => Some(10), // Sneak -> Agility
        43 => Some(8),  // Speech -> Charisma
        45 => Some(7),  // Unarmed -> Endurance
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn requested_core_indices_are_present() {
        assert_eq!(by_name("SmallGuns").map(|av| av.index), Some(41));
        assert_eq!(by_index(33).map(|av| av.name), Some("BigGuns"));
        assert_eq!(by_name("Strength").map(|av| av.index), Some(5));
        assert_eq!(by_name("Karma").map(|av| av.index), Some(23));
    }

    #[test]
    fn names_are_ascii_case_insensitive_and_accept_spaces() {
        assert_eq!(by_name("small guns").map(|av| av.index), Some(41));
        assert_eq!(by_name("SMALLGUNS").map(|av| av.index), Some(41));
        assert_eq!(by_name("  sMaLl   GuNs ").map(|av| av.index), Some(41));
        assert_eq!(by_name("not-an-actor-value"), None);
    }

    #[test]
    fn cross_game_mapping_preserves_meaning_not_just_numeric_identity() {
        assert_eq!(fnv_to_fo3(41), Some(41)); // FNV Guns == FO3 Small Guns
        assert_eq!(fo3_to_fnv(41), Some(41));
        assert_eq!(fnv_to_fo3(74), None); // FNV Hunger has no FO3 counterpart
        assert_eq!(fnv_to_fo3(44), None); // FNV Survival replaced FO3 Throwing
        assert_eq!(fo3_to_fnv(44), None);
        assert_eq!(fnv_to_fo3(51), None); // FNV Turbo replaced FO3 DetectLifeRange
        assert_eq!(fnv_to_fo3(72), None); // FNV IgnoreCrippledLimbs replaced FO3 IgnoreNegativeEffects
        assert_eq!(fo3_to_fnv(72), None);
        assert_eq!(fo3_to_fnv(33), Some(33)); // retained in FNV enum, unused there
    }

    #[test]
    fn table_is_sorted_and_has_no_duplicate_indices_or_names() {
        assert!(FO3_ACTOR_VALUES.len() >= 70);
        let mut indices = HashSet::new();
        let mut names = HashSet::new();
        let mut previous = None;
        for av in FO3_ACTOR_VALUES {
            if let Some(last) = previous {
                assert!(last < av.index, "not strictly sorted at {}", av.index);
            }
            previous = Some(av.index);
            assert!(indices.insert(av.index), "duplicate index {}", av.index);
            assert!(names.insert(av.name.to_ascii_lowercase()), "duplicate name {}", av.name);
        }
        assert_eq!(FO3_ACTOR_VALUES.len(), 73);
        assert_eq!(by_index(73), None);
    }

    #[test]
    fn thirteen_pipboy_skills_skip_unused_throwing() {
        assert_eq!(fo3_skills().len(), 13);
        assert_eq!(fo3_skills(), &[32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 45]);
        assert!(!by_index(44).unwrap().shown_in_pipboy);
        assert!(fo3_skills().iter().all(|index| by_index(*index).unwrap().shown_in_pipboy));
    }

    #[test]
    fn governing_special_uses_fo3_attributes() {
        assert_eq!(governing_special(32), Some(8));
        assert_eq!(governing_special(33), Some(7));
        assert_eq!(governing_special(34), Some(6));
        assert_eq!(governing_special(37), Some(9));
        assert_eq!(governing_special(38), Some(5));
        assert_eq!(governing_special(41), Some(10));
        assert_eq!(governing_special(45), Some(7));
        assert_eq!(governing_special(44), None);
        assert_eq!(governing_special(5), None);
    }
}
