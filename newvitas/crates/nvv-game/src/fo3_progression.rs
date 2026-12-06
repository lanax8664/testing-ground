//! Fallout 3 character progression formulas.
//!
//! GMST defaults and formulas are documented inline with their source URLs.
//! Values are the Fallout 3 defaults, not the differing New Vegas defaults.
//!
//! The requested UESP pages could not be retrieved in this research pass. The
//! formulas below are therefore cited to the GECK setting references and the
//! accessible Fallout 3 reference pages; no claim of UESP verification is made.

/// The seven primary attributes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Special {
    pub s: u8,
    pub p: u8,
    pub e: u8,
    pub c: u8,
    pub i: u8,
    pub a: u8,
    pub l: u8,
}

/// Fallout 3 game settings used by the progression calculations.
///
/// The integer fields represent the integer-valued defaults exposed by the
/// corresponding GMSTs. `health_base` is the constant in the documented
/// player-health formula, not a separately named GMST.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fo3Settings {
    /// `iXPBase`: base XP interval between levels; default 200.
    /// Source: https://geckwiki.com/index.php/Experience_Settings
    pub xp_base: u32,
    /// `iXPBumpBase`: amount by which the XP interval grows each level; default 150.
    /// Source: https://geckwiki.com/index.php/Experience_Settings
    pub xp_bump_base: u32,

    /// Constant player-health base in the GECK formula; default 100.
    /// Source: https://geckwiki.com/index.php/FAVDHealthLevelMult
    pub health_base: u32,
    /// `fAVDHealthEnduranceMult`: player health per END; default 20.
    /// Source: https://geckwiki.com/index.php/FAVDHealthEnduranceMult
    pub health_per_endurance: u32,
    /// `fAVDHealthEnduranceOffset`: player END offset; default 0.
    /// Source: https://geckwiki.com/index.php/Category%3ASettings
    pub health_endurance_offset: i32,
    /// `fAVDHealthLevelMult`: player health per level after level 1; default 10.
    /// Source: https://geckwiki.com/index.php/FAVDHealthLevelMult
    pub health_per_level: u32,

    /// `iLevelUpSkillPointsBase`: base skill points per level-up; default 11.
    /// Source: https://geckwiki.com/index.php?title=Derived_Skill_Settings
    pub skill_points_base: u32,
    /// `iLevelUpSkillPointsInterval`: added points per INT above 1; default 1.
    /// Source: https://geckwiki.com/index.php?title=Derived_Skill_Settings
    pub skill_points_interval: u32,

    /// Per-skill base GMSTs: `fAVDSkillBarterBase`, `fAVDSkillBigGunsBase`, `fAVDSkillEnergyWeaponsBase`, `fAVDSkillExplosivesBase`, `fAVDSkillLockpickBase`, `fAVDSkillMedicineBase`, `fAVDSkillMeleeWeaponsBase`, `fAVDSkillRepairBase`, `fAVDSkillScienceBase`, `fAVDSkillSmallGunsBase`, `fAVDSkillSneakBase`, `fAVDSkillSpeechBase`, and `fAVDSkillUnarmedBase`; each defaults to 2.
    /// Source: https://geckwiki.com/index.php?title=Derived_Skill_Settings
    pub skill_base: u32,
    /// `fAVDSkillPrimaryBonusMult`: governing SPECIAL multiplier; default 2.
    /// Source: https://geckwiki.com/index.php?title=Derived_Skill_Settings
    pub skill_primary_bonus_mult: u32,
    /// `fAVDSkillLuckBonusMult`: Luck multiplier, rounded upward; default 0.5.
    /// Source: https://geckwiki.com/index.php?title=Derived_Skill_Settings
    pub skill_luck_bonus_mult: f32,
    /// `fAVDTagSkillBonus`: bonus for a tagged skill; default 15.
    /// Source: https://geckwiki.com/index.php?title=Derived_Skill_Settings
    pub tag_bonus: u32,

    /// `fAVDActionPointsBase`: base AP; default 65.
    /// Source: https://geckwiki.com/index.php/FAVDActionPointsBase
    pub ap_base: u32,
    /// `fAVDActionPointsMult`: AP per AG; Fallout 3 default 2 (New Vegas differs).
    /// Source: https://fallout.fandom.com/wiki/Action_Points
    pub ap_per_agility: u32,

    /// `fAVDCarryWeightsBase`: base carry weight; default 150.
    /// Source: https://geckwiki.com/index.php/FAVDCarryWeightsBase
    pub carry_base: u32,
    /// `fAVDCarryWeightMult`: carry weight per STR; default 10.
    /// Source: https://geckwiki.com/index.php/FAVDCarryWeightMult
    pub carry_per_strength: u32,

    /// Perk interval. Vanilla Fallout 3 grants a perk each level after level 1,
    /// represented by 1 here. `iLevelsPerPerk` is a New Vegas setting and is
    /// not asserted to be a vanilla Fallout 3 GMST.
    /// Source: https://fallout.fandom.com/wiki/Fallout_3_perks
    pub levels_per_perk: u32,
    /// Fallout 3 level cap without Broken Steel; 20.
    /// Source: https://help.bethesda.net/app/answers/detail/a_id/9968/~/what-is-the-max-level-in-fallout-3
    pub max_level: u32,
    /// Fallout 3 level cap with Broken Steel; 30.
    /// Source: https://help.bethesda.net/app/answers/detail/a_id/9968/~/what-is-the-max-level-in-fallout-3
    pub max_level_broken_steel: u32,
}

impl Default for Fo3Settings {
    fn default() -> Self {
        Self {
            // GECK, Experience Settings: iXPBase=200, iXPBumpBase=150.
            xp_base: 200,
            xp_bump_base: 150,

            // GECK health formula: 100 + (END + offset) * END-multiplier
            // + (level - 1) * level-multiplier. Defaults are offset=0,
            // fAVDHealthEnduranceMult=20, fAVDHealthLevelMult=10.
            health_base: 100,
            health_per_endurance: 20,
            health_endurance_offset: 0,
            health_per_level: 10,

            // GECK, Derived Skill Settings: base=11, interval=1.
            // This evaluates to 10 + permanent Intelligence.
            skill_points_base: 11,
            skill_points_interval: 1,

            // GECK, Derived Skill Settings: per-skill base=2,
            // primary multiplier=2, Luck multiplier=0.5, tag bonus=15.
            skill_base: 2,
            skill_primary_bonus_mult: 2,
            skill_luck_bonus_mult: 0.5,
            tag_bonus: 15,

            // Fallout 3 AP formula is 65 + 2*AG. New Vegas uses 3*AG.
            ap_base: 65,
            ap_per_agility: 2,

            // GECK: carry weight = fAVDCarryWeightsBase
            // + STR*fAVDCarryWeightMult.
            carry_base: 150,
            carry_per_strength: 10,

            // Fallout 3 grants one perk at every level-up; no level-1 perk.
            levels_per_perk: 1,
            max_level: 20,
            max_level_broken_steel: 30,
        }
    }
}

/// Total XP required to reach `level` (level 1 starts at 0 XP).
///
/// GECK, Experience Settings documents the closed form using `iXPBase` and
/// `iXPBumpBase`. It is evaluated as integer arithmetic with the triangular
/// bump term, avoiding an intermediate fractional value.
pub fn xp_for_level(s: &Fo3Settings, level: u32) -> u32 {
    if level <= 1 {
        return 0;
    }

    let intervals = u64::from(level - 1);
    let bump_count = intervals.saturating_mul(intervals.saturating_sub(1)) / 2;
    let total = intervals
        .saturating_mul(u64::from(s.xp_base))
        .saturating_add(bump_count.saturating_mul(u64::from(s.xp_bump_base)));

    total.min(u64::from(u32::MAX)) as u32
}

/// Returns the highest level allowed by the selected edition and current XP.
/// XP beyond the cap does not raise the returned level above that cap.
pub fn level_for_xp(s: &Fo3Settings, xp: u32, broken_steel: bool) -> u32 {
    let cap = level_cap(s, broken_steel).max(1);
    let mut low = 1;
    let mut high = cap;

    while low < high {
        let middle = low + (high - low + 1) / 2;
        if xp >= xp_for_level(s, middle) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }

    low
}

/// Skill points awarded on level-up.
///
/// `intelligence` must be the permanent Intelligence value: temporary bonuses
/// do not change the skill-point award. Educated adds three points per level.
pub fn skill_points_at_level_up(
    s: &Fo3Settings,
    intelligence: u8,
    educated: bool,
) -> u32 {
    let intelligence_steps = u32::from(intelligence.saturating_sub(1));
    let base = s
        .skill_points_base
        .saturating_add(intelligence_steps.saturating_mul(s.skill_points_interval));

    if educated {
        base.saturating_add(3)
    } else {
        base
    }
}

/// Initial value of a skill before skill points are manually allocated.
///
/// `governing` is the linked SPECIAL score. The Luck contribution is rounded
/// upward, matching the documented Fallout 3 base-skill formula. `tagged`
/// adds `fAVDTagSkillBonus`.
pub fn initial_skill(
    governing: u8,
    luck: u8,
    tagged: bool,
    s: &Fo3Settings,
) -> u32 {
    let luck_bonus = (f32::from(luck) * s.skill_luck_bonus_mult)
        .ceil()
        .max(0.0) as u32;
    let mut value = s
        .skill_base
        .saturating_add(u32::from(governing).saturating_mul(s.skill_primary_bonus_mult))
        .saturating_add(luck_bonus);

    if tagged {
        value = value.saturating_add(s.tag_bonus);
    }
    value
}

/// Player maximum health at the supplied END and level.
///
/// GECK formula: `100 + (END + fAVDHealthEnduranceOffset) *
/// fAVDHealthEnduranceMult + (level - 1) * fAVDHealthLevelMult`.
pub fn max_health(s: &Fo3Settings, endurance: u8, level: u32) -> u32 {
    let endurance_term = i64::from(endurance)
        .saturating_add(i64::from(s.health_endurance_offset))
        .saturating_mul(i64::from(s.health_per_endurance));
    let level_term = i64::from(level.saturating_sub(1))
        .saturating_mul(i64::from(s.health_per_level));
    let health = i64::from(s.health_base)
        .saturating_add(endurance_term)
        .saturating_add(level_term);

    health.clamp(0, i64::from(u32::MAX)) as u32
}

/// Action points from Agility: `fAVDActionPointsBase + AG*fAVDActionPointsMult`.
pub fn action_points(s: &Fo3Settings, agility: u8) -> u32 {
    s.ap_base
        .saturating_add(u32::from(agility).saturating_mul(s.ap_per_agility))
}

/// Carry capacity from Strength: `fAVDCarryWeightsBase + STR*fAVDCarryWeightMult`.
pub fn carry_weight(s: &Fo3Settings, strength: u8) -> u32 {
    s.carry_base
        .saturating_add(u32::from(strength).saturating_mul(s.carry_per_strength))
}

/// Whether a perk is awarded at `level` under the configured perk interval.
/// Vanilla Fallout 3's interval is 1, so every level after level 1 qualifies.
pub fn perk_at_level(s: &Fo3Settings, level: u32) -> bool {
    s.levels_per_perk != 0 && level > 1 && level % s.levels_per_perk == 0
}

/// Level cap: 20 without Broken Steel, 30 with Broken Steel.
pub fn level_cap(s: &Fo3Settings, broken_steel: bool) -> u32 {
    if broken_steel {
        s.max_level_broken_steel
    } else {
        s.max_level
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    // Published threshold table: https://fallout.fandom.com/wiki/Level
    fn xp_thresholds_match_published_fo3_table() {
        let settings = Fo3Settings::default();
        assert_eq!(xp_for_level(&settings, 2), 200);
        assert_eq!(xp_for_level(&settings, 10), 7_200);
        assert_eq!(xp_for_level(&settings, 20), 29_450);
        assert_eq!(xp_for_level(&settings, 30), 66_700);
    }

    #[test]
    fn xp_thresholds_round_trip_for_all_broken_steel_levels() {
        let settings = Fo3Settings::default();
        for level in 1..=30 {
            assert_eq!(
                level_for_xp(&settings, xp_for_level(&settings, level), true),
                level
            );
        }
    }

    #[test]
    fn xp_level_is_bounded_by_selected_cap() {
        let settings = Fo3Settings::default();
        assert_eq!(level_cap(&settings, false), 20);
        assert_eq!(level_cap(&settings, true), 30);
        assert_eq!(level_for_xp(&settings, u32::MAX, false), 20);
        assert_eq!(level_for_xp(&settings, u32::MAX, true), 30);
    }

    #[test]
    // https://geckwiki.com/index.php?title=Derived_Skill_Settings
    // https://fallout.fandom.com/wiki/Educated_(Fallout_3)
    fn skill_points_include_intelligence_and_educated_bonus() {
        let settings = Fo3Settings::default();
        assert_eq!(skill_points_at_level_up(&settings, 5, false), 15);
        assert_eq!(skill_points_at_level_up(&settings, 5, true), 18);
    }

    #[test]
    // https://geckwiki.com/index.php?title=Derived_Skill_Settings
    fn initial_skill_uses_rounded_luck_and_tag_bonus() {
        let settings = Fo3Settings::default();
        assert_eq!(initial_skill(5, 5, false, &settings), 15);
        assert_eq!(initial_skill(5, 5, true, &settings), 30);
    }

    #[test]
    // GECK formula and default multipliers:
    // https://geckwiki.com/index.php/FAVDHealthLevelMult
    // https://geckwiki.com/index.php/FAVDHealthEnduranceMult
    fn health_matches_fo3_endurance_and_level_formula() {
        let settings = Fo3Settings::default();
        assert_eq!(max_health(&settings, 5, 1), 200);
        assert_eq!(max_health(&settings, 5, 5), 240);
    }

    #[test]
    fn action_points_and_carry_weight_use_fo3_multipliers() {
        let settings = Fo3Settings::default();
        assert_eq!(action_points(&settings, 5), 75);
        assert_eq!(carry_weight(&settings, 5), 200);
    }

    #[test]
    fn perk_is_awarded_each_level_after_starting_level() {
        let settings = Fo3Settings::default();
        assert!(!perk_at_level(&settings, 1));
        for level in 2..=30 {
            assert!(perk_at_level(&settings, level));
        }
    }
}
