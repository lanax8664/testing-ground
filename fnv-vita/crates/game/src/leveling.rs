//! New Vegas player progression settings and pure level calculations.
//!
//! GMSTs are supplied by the caller so the game crate does not bake vanilla
//! defaults into runtime code. The helpers here intentionally do not open UI.

use core::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelingError {
    MissingGmst(&'static str),
    NonFiniteGmst(&'static str),
    OutOfRangeGmst(&'static str),
    InvalidGmst(&'static str),
}

impl fmt::Display for LevelingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingGmst(name) => write!(f, "missing float GMST {name}"),
            Self::NonFiniteGmst(name) => write!(f, "non-finite float GMST {name}"),
            Self::OutOfRangeGmst(name) => write!(f, "float GMST {name} is outside i32 range"),
            Self::InvalidGmst(name) => write!(f, "invalid value for GMST {name}"),
        }
    }
}

impl std::error::Error for LevelingError {}

/// The integer GMSTs used by New Vegas player progression.
///
/// `iLevelUpSkillPointsBase` and `iLevelUpSkillPointsInterval` are deliberately
/// absent: vanilla New Vegas does not use either setting for skill points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LevelingSettings {
    pub xp_base: i32,
    pub xp_bump_base: i32,
    pub max_character_level: u32,
    pub levels_per_perk: u32,
}

impl LevelingSettings {
    /// Read settings from the same caller-owned lookup shape used by
    /// `ActorValueSettings::from_lookup`.
    pub fn from_lookup(
        lookup: &dyn Fn(&str) -> Option<f32>,
    ) -> Result<Self, LevelingError> {
        let xp_base = required_i32_gmst(lookup, "iXPBase")?;
        let xp_bump_base = required_i32_gmst(lookup, "iXPBumpBase")?;
        let max_character_level = required_i32_gmst(lookup, "iMaxCharacterLevel")?;
        let levels_per_perk = required_i32_gmst(lookup, "iLevelsPerPerk")?;

        if max_character_level <= 0 {
            return Err(LevelingError::InvalidGmst("iMaxCharacterLevel"));
        }
        if levels_per_perk <= 0 {
            return Err(LevelingError::InvalidGmst("iLevelsPerPerk"));
        }

        Ok(Self {
            xp_base,
            xp_bump_base,
            max_character_level: max_character_level as u32,
            levels_per_perk: levels_per_perk as u32,
        })
    }

    /// Cumulative XP required to have reached `target_level`.
    ///
    /// Level 1 starts at 0 XP. For level n >= 2 this is:
    /// `(n - 1) * iXPBase + ((n - 1) * (n - 2) / 2) * iXPBumpBase`.
    /// Returns `None` for level 0 or if the result cannot fit in an i32 XP pool.
    pub fn total_xp_for_level(&self, target_level: u32) -> Option<i32> {
        if target_level == 0 {
            return None;
        }
        let steps = i64::from(target_level - 1);
        let triangular = steps.checked_mul(steps.saturating_sub(1))? / 2;
        let base_part = steps.checked_mul(i64::from(self.xp_base))?;
        let bump_part = triangular.checked_mul(i64::from(self.xp_bump_base))?;
        i32::try_from(base_part.checked_add(bump_part)?).ok()
    }

    /// XP between `current_level` and the next level.
    ///
    /// For level L this is `iXPBase + (L - 1) * iXPBumpBase`.
    /// Returns `None` for level 0 or arithmetic outside the i32 XP range.
    pub fn xp_to_next_level(&self, current_level: u32) -> Option<i32> {
        if current_level == 0 {
            return None;
        }
        let bump_steps = i64::from(current_level - 1);
        let amount = i64::from(self.xp_base)
            .checked_add(bump_steps.checked_mul(i64::from(self.xp_bump_base))?)?;
        i32::try_from(amount).ok()
    }

    /// Resolve the level implied by cumulative XP, bounded by `level_cap`.
    ///
    /// The caller supplies the effective cap, including any DLC bonus and
    /// trait-specific override. Returns `None` for a zero cap or XP-threshold
    /// arithmetic overflow.
    pub fn level_for_total_xp(&self, total_xp: i32, level_cap: u32) -> Option<u32> {
        if level_cap == 0 {
            return None;
        }
        let mut level = 1u32;
        while level < level_cap {
            let next_level = level.checked_add(1)?;
            let threshold = self.total_xp_for_level(next_level)?;
            if total_xp < threshold {
                break;
            }
            level = next_level;
        }
        Some(level)
    }

    /// Apply a caller-computed engine DLC bonus to `iMaxCharacterLevel`.
    ///
    /// Vanilla New Vegas raises the cap by 5 for each story DLC. The caller
    /// passes the resulting bonus here; this module does not inspect plugins
    /// or assume that a DLC global is available. Logan's Loophole caps the
    /// result at level 30.
    pub fn effective_level_cap(
        &self,
        dlc_level_bonus: u32,
        logans_loophole: bool,
    ) -> u32 {
        let cap = self.max_character_level.saturating_add(dlc_level_bonus);
        if logans_loophole {
            cap.min(30)
        } else {
            cap
        }
    }

    /// True when `level` is one at which the level-up menu offers a perk.
    /// Level numbers are the player's post-level-up level, as read by the menu.
    pub fn is_perk_level(&self, level: u32) -> bool {
        level != 0 && self.levels_per_perk != 0 && level % self.levels_per_perk == 0
    }
}

/// Vanilla New Vegas skill points before entry-point modifiers are applied.
///
/// The base is `floor(min(permanent_intelligence, 9) * 0.5 + 10)`. If both
/// the player's current (post-level-up) level and permanent Intelligence are
/// even, that level receives one additional point. The level-up menu then
/// applies entry point 10; callers must retain that separate perk/modifier step.
pub fn base_skill_points_for_level(
    current_level: u32,
    permanent_intelligence: i32,
) -> Option<i32> {
    if current_level == 0 {
        return None;
    }
    let intelligence = permanent_intelligence.min(9);
    let base = (20i32.checked_add(intelligence)?).div_euclid(2);
    let even_bonus = if current_level % 2 == 0 && permanent_intelligence % 2 == 0 { 1 } else { 0 };
    base.checked_add(even_bonus)
}

fn required_i32_gmst(
    lookup: &dyn Fn(&str) -> Option<f32>,
    name: &'static str,
) -> Result<i32, LevelingError> {
    let value = lookup(name).ok_or(LevelingError::MissingGmst(name))?;
    if !value.is_finite() {
        return Err(LevelingError::NonFiniteGmst(name));
    }
    // The upper bound is exclusive because i32::MAX rounds up when converted
    // to f32. Truncation matches the engine's float-to-int conversion here.
    if value < i32::MIN as f32 || value >= 2_147_483_648.0_f32 {
        return Err(LevelingError::OutOfRangeGmst(name));
    }
    Ok(value.trunc() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made_up_settings() -> LevelingSettings {
        // Deliberately omit the Fallout 3 skill-point GMSTs. They are unused
        // by vanilla New Vegas and must not be required by this reader.
        LevelingSettings::from_lookup(&|name| match name {
            "iXPBase" => Some(100.0),
            "iXPBumpBase" => Some(25.0),
            "iMaxCharacterLevel" => Some(40.0),
            "iLevelsPerPerk" => Some(3.0),
            "fUnrelatedOptionalSetting" => Some(17.5),
            _ => None,
        })
        .unwrap()
    }

    #[test]
    fn cumulative_xp_and_per_level_increment_use_different_quantities() {
        let settings = made_up_settings();
        assert_eq!(settings.total_xp_for_level(1), Some(0));
        assert_eq!(settings.total_xp_for_level(2), Some(100));
        assert_eq!(settings.total_xp_for_level(3), Some(225));
        assert_eq!(settings.total_xp_for_level(4), Some(375));
        assert_eq!(settings.xp_to_next_level(1), Some(100));
        assert_eq!(settings.xp_to_next_level(2), Some(125));
        assert_eq!(settings.xp_to_next_level(3), Some(150));
        assert_eq!(settings.total_xp_for_level(0), None);
        assert_eq!(settings.xp_to_next_level(0), None);
    }

    #[test]
    fn total_xp_resolves_level_and_obeys_the_effective_cap() {
        let settings = made_up_settings();
        assert_eq!(settings.level_for_total_xp(224, 40), Some(2));
        assert_eq!(settings.level_for_total_xp(225, 40), Some(3));
        assert_eq!(settings.level_for_total_xp(10_000, 3), Some(3));
        assert_eq!(settings.level_for_total_xp(10_000, 0), None);
    }

    #[test]
    fn dlc_bonus_is_supplied_by_caller_and_logans_loophole_caps_at_30() {
        let settings = made_up_settings();
        assert_eq!(settings.effective_level_cap(0, false), 40);
        assert_eq!(settings.effective_level_cap(10, false), 50);
        assert_eq!(settings.effective_level_cap(20, false), 60);
        assert_eq!(settings.effective_level_cap(20, true), 30);
    }

    #[test]
    fn perks_are_offered_on_multiples_of_the_setting() {
        let settings = made_up_settings();
        assert!(!settings.is_perk_level(0));
        assert!(!settings.is_perk_level(2));
        assert!(settings.is_perk_level(3));
        assert!(settings.is_perk_level(6));
    }

    #[test]
    fn new_vegas_skill_points_use_capped_intelligence_and_even_level_bonus() {
        assert_eq!(base_skill_points_for_level(1, 9), Some(14));
        assert_eq!(base_skill_points_for_level(2, 9), Some(14));
        assert_eq!(base_skill_points_for_level(2, 8), Some(15));
        assert_eq!(base_skill_points_for_level(3, 8), Some(14));
        assert_eq!(base_skill_points_for_level(2, 10), Some(15));
        assert_eq!(base_skill_points_for_level(0, 8), None);
    }

    #[test]
    fn gmst_values_are_truncated_and_invalid_required_values_fail() {
        let settings = LevelingSettings::from_lookup(&|name| match name {
            "iXPBase" => Some(100.9),
            "iXPBumpBase" => Some(25.9),
            "iMaxCharacterLevel" => Some(40.9),
            "iLevelsPerPerk" => Some(3.9),
            _ => None,
        })
        .unwrap();
        assert_eq!(settings.xp_base, 100);
        assert_eq!(settings.xp_bump_base, 25);
        assert_eq!(settings.max_character_level, 40);
        assert_eq!(settings.levels_per_perk, 3);

        let missing = LevelingSettings::from_lookup(&|name| {
            if name == "iXPBase" { Some(1.0) } else { None }
        });
        assert_eq!(missing, Err(LevelingError::MissingGmst("iXPBumpBase")));

        let non_finite = LevelingSettings::from_lookup(&|name| match name {
            "iXPBase" => Some(1.0),
            "iXPBumpBase" => Some(f32::NAN),
            _ => Some(1.0),
        });
        assert_eq!(non_finite, Err(LevelingError::NonFiniteGmst("iXPBumpBase")));

        let zero_perk_interval = LevelingSettings::from_lookup(&|name| match name {
            "iXPBase" | "iXPBumpBase" | "iMaxCharacterLevel" => Some(1.0),
            "iLevelsPerPerk" => Some(0.0),
            _ => None,
        });
        assert_eq!(zero_perk_interval, Err(LevelingError::InvalidGmst("iLevelsPerPerk")));
    }

    #[test]
    fn threshold_overflow_is_reported_instead_of_wrapping() {
        let settings = LevelingSettings {
            xp_base: i32::MAX,
            xp_bump_base: i32::MAX,
            max_character_level: 100,
            levels_per_perk: 2,
        };
        assert_eq!(settings.total_xp_for_level(3), None);
        assert_eq!(settings.xp_to_next_level(3), None);
    }
}
