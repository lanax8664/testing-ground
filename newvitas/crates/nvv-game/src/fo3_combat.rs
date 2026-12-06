//! Fallout 3 combat formula helpers.
//!
//! Pure, allocation-free, `std`-only helpers. Inputs are in game units unless documented:
//! skills are 0..=100, condition is 0..=1, DR/chances are percentage points, and spread is
//! in degrees.
//!
//! Scope: these helpers cover the formulas represented by their arguments. The full FO3
//! damage pipeline also has weapon-kind, Strength, arm-condition, power-attack, sneak,
//! difficulty and perk-entry-point terms; callers must apply those separately where relevant.
//!
//! Sources consulted:
//! - GECK Wiki, Weapon Damage Formula:
//!   https://geckwiki.com/index.php/Weapon_Damage_Formula
//! - GECK Wiki, Critical Hit Chance Formula:
//!   https://geckwiki.com/index.php/Critical_Hit_Chance_Formula
//! - GECK Wiki, Gun Spread Formula:
//!   https://geckwiki.com/index.php/Gun_Spread_Formula
//! - GECK Wiki, VATS Settings and its Hit Chance Formula discussion:
//!   https://geckwiki.com/index.php/VATS_Settings
//!   https://geckwiki.com/index.php?title=Talk:VATS_Settings
//! - GECK Wiki, Weapons (Base VATS To-Hit Chance / WEAP fields):
//!   https://geckwiki.com/index.php/Weapons
//! - Fallout 3 community reference pages used for FO3-specific examples and caps:
//!   https://fallout.fandom.com/wiki/Fallout_3_combat
//!   https://fallout.fandom.com/wiki/Critical_Chance
//!   https://fallout.fandom.com/wiki/VATS
//!   https://fallout.fandom.com/wiki/Damage_Resistance
//!   https://fallout.fandom.com/wiki/Action_Points
//!
//! The UESP Fallout 3 pages named in the task were not retrievable in this environment;
//! no UESP-only values are represented as verified below.
//!
//! Build check: `rustc` is not installed in the execution environment, so the embedded
//! tests could not be run here. They are standalone `rustc --edition 2021 --test` tests.

/// The two FO3 weapon-condition damage curves supported by the documented formula.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeaponKind {
    Ranged,
    Melee,
    Unarmed,
}

/// Fallout 3 gameplay settings used by the helpers in this module.
///
/// Defaults below are the Fallout 3 values reported by the cited GECK pages, not the
/// New Vegas values. A caller loading a modded GMST table can replace any field.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CombatSettings {
    /// `fDamageWeaponMult` — GECK Weapon Damage Formula, default 1.0.
    pub damage_weapon_mult: f32,
    /// `fDamageSkillBase` — GECK Weapon Damage Formula, default 0.5.
    pub damage_skill_base: f32,
    /// `fDamageSkillMult` — GECK Weapon Damage Formula, default 0.5.
    pub damage_skill_mult: f32,
    /// `fDamageGunWeapCondBase` — FO3 condition term, default 0.66.
    pub damage_gun_condition_base: f32,
    /// `fDamageGunWeapCondMult` — FO3 condition term, default 0.34.
    pub damage_gun_condition_mult: f32,
    /// `fDamageMeleeWeapCondBase` — FO3 condition term, default 0.5.
    pub damage_melee_condition_base: f32,
    /// `fDamageMeleeWeapCondMult` — FO3 condition term, default 0.5.
    pub damage_melee_condition_mult: f32,
    /// `fMaxArmorRating` — maximum FO3 DR, default 85 percentage points.
    pub max_damage_resistance: f32,

    /// `fAVDCritLuckBase` — GECK Critical Hit Chance Formula, default 0.
    pub crit_luck_base: f32,
    /// `fAVDCritLuckMult` — GECK Critical Hit Chance Formula, default 1.
    pub crit_luck_mult: f32,
    /// `fWeaponConditionCriticalChanceMult` — FO3 default 0.1. The engine's weapon
    /// condition input to this term is 0..=10, so a normalized 0..=1 condition is
    /// multiplied by 10 before applying this setting.
    pub crit_condition_mult: f32,
    /// NOT a GMST (fVATSCriticalChanceBonus does not exist in Fallout3.esm). CHOICE/UNSURE: 15 points.
    pub vats_critical_chance_bonus: f32,
    /// `fCombatDamageBonusSneakingMult` — ranged sneak-attack damage multiplier, default 2.
    pub sneak_ranged_damage_mult: f32,
    /// `fCombatDamageBonusMeleeSneakingMult` — melee/unarmed sneak multiplier, default 5.
    pub sneak_melee_damage_mult: f32,

    /// `fGunSpreadIronSightsBase` — default 1.0.
    pub spread_iron_sights_base: f32,
    /// `fGunSpreadIronSightsMult` — default -0.65.
    pub spread_iron_sights_mult: f32,
    /// `fGunSpreadCrouchBase` — default 1.0.
    pub spread_crouch_base: f32,
    /// `fGunSpreadCrouchMult` — default -0.4.
    pub spread_crouch_mult: f32,
    /// `fGunSpreadCondBase` — default 0.0 (condition has no spread effect by default).
    pub spread_condition_base: f32,
    /// `fGunSpreadCondMult` — default 0.0 (condition has no spread effect by default).
    pub spread_condition_mult: f32,
    /// `fGunSpreadSkillBase` — default 0.5.
    pub spread_skill_base: f32,
    /// `fGunSpreadSkillMult` — default -0.005 per skill point.
    pub spread_skill_mult: f32,
    /// `fGunSpreadWalkBase` — default 1.0; stationary uses the not-running walk term.
    pub spread_walk_base: f32,
    /// `fGunSpreadWalkMult` — default 0.0.
    pub spread_walk_mult: f32,
    /// `fGunSpreadRunBase` — default 1.0.
    pub spread_run_base: f32,
    /// `fGunSpreadRunMult` — default 0.0.
    pub spread_run_mult: f32,
    /// `fGunSpreadArmBase` — default 0.5; healthy-arm condition is 1.0.
    pub spread_arm_base: f32,
    /// `fGunSpreadArmMult` — default -0.5.
    pub spread_arm_mult: f32,

    /// Display cap, NOT a GMST (fVATSMaxChance does not exist); = [`crate::fo3_vats::HIT_CAP`].
    pub vats_max_chance: f32,
    /// `fVATSDistanceFactor` — default 2.0 in FO3; absent in New Vegas.
    pub vats_distance_factor: f32,
    /// `fVATSSpreadMult` — default 0.5 in FO3.
    pub vats_spread_mult: f32,
    /// NOT a GMST (fVATSHitChanceMult does not exist); neutral CHOICE 1.0, UNSURE.
    pub vats_hit_chance_mult: f32,
}

impl Default for CombatSettings {
    fn default() -> Self {
        Self {
            damage_weapon_mult: 1.0,
            damage_skill_base: 0.5,
            damage_skill_mult: 0.5,
            damage_gun_condition_base: 0.66,
            damage_gun_condition_mult: 0.34,
            damage_melee_condition_base: 0.5,
            damage_melee_condition_mult: 0.5,
            max_damage_resistance: 85.0,
            crit_luck_base: 0.0,
            crit_luck_mult: 1.0,
            crit_condition_mult: 0.1,
            vats_critical_chance_bonus: 15.0,
            sneak_ranged_damage_mult: 2.0,
            sneak_melee_damage_mult: 5.0,
            spread_iron_sights_base: 1.0,
            spread_iron_sights_mult: -0.65,
            spread_crouch_base: 1.0,
            spread_crouch_mult: -0.4,
            spread_condition_base: 0.0,
            spread_condition_mult: 0.0,
            spread_skill_base: 0.5,
            spread_skill_mult: -0.005,
            spread_walk_base: 1.0,
            spread_walk_mult: 0.0,
            spread_run_base: 1.0,
            spread_run_mult: 0.0,
            spread_arm_base: 0.5,
            spread_arm_mult: -0.5,
            vats_max_chance: crate::fo3_vats::HIT_CAP,
            vats_distance_factor: 2.0,
            vats_spread_mult: 0.5,
            vats_hit_chance_mult: 1.0,
        }
    }
}

/// FO3 damage for a ranged weapon, using the documented 0.66..1.0 condition curve.
///
/// Formula: `base * fDamageWeaponMult * (fDamageSkillBase + fDamageSkillMult*skill/100)
/// * (fDamageGunWeapCondBase + fDamageGunWeapCondMult*condition)`.
/// Skill is clamped to 0..=100 and condition to 0..=1. Melee/unarmed callers should use
/// [`weapon_damage_for_kind`] so the 0.5..1.0 melee condition curve is selected.
pub fn weapon_damage(s: &CombatSettings, base: f32, skill: f32, condition: f32) -> f32 {
    weapon_damage_for_kind(s, base, skill, condition, WeaponKind::Ranged)
}

/// FO3 weapon damage with the correct ranged vs melee/unarmed condition curve.
///
/// This helper does not apply the separate Strength bonus, arm-condition penalty, power
/// attack multiplier, sneak multiplier, damage perks, or difficulty multiplier.
pub fn weapon_damage_for_kind(
    s: &CombatSettings,
    base: f32,
    skill: f32,
    condition: f32,
    kind: WeaponKind,
) -> f32 {
    let skill = skill.clamp(0.0, 100.0);
    let condition = condition.clamp(0.0, 1.0);
    let skill_factor = s.damage_skill_base + s.damage_skill_mult * (skill / 100.0);
    let condition_factor = match kind {
        WeaponKind::Ranged => {
            s.damage_gun_condition_base + s.damage_gun_condition_mult * condition
        }
        WeaponKind::Melee | WeaponKind::Unarmed => {
            s.damage_melee_condition_base + s.damage_melee_condition_mult * condition
        }
    };
    base.max(0.0) * s.damage_weapon_mult * skill_factor.max(0.0) * condition_factor.max(0.0)
}

/// Apply FO3 percentage Damage Resistance, capped by `fMaxArmorRating` (85 by default).
///
/// Unlike FNV Damage Threshold, FO3 DR scales damage by `(100 - capped_dr) / 100`.
pub fn damage_after_dr(s: &CombatSettings, damage: f32, dr: f32) -> f32 {
    let capped_dr = dr.clamp(0.0, s.max_damage_resistance.max(0.0));
    damage.max(0.0) * (1.0 - capped_dr / 100.0)
}

/// Critical chance in percentage points at full weapon condition and outside V.A.T.S.
/// `perk_bonus` is an additive percentage-point bonus to the Luck-derived CritChance
/// actor value (e.g. Finesse = 5). `weapon_crit_chance_mult` is the weapon's effective
/// Crit % Mult; automatic-weapon callers must divide the record value by fire rate.
///
/// For condition and V.A.T.S. aware use, call [`crit_chance_with_context`].
pub fn crit_chance(
    s: &CombatSettings,
    luck: u8,
    weapon_crit_chance_mult: f32,
    perk_bonus: f32,
) -> f32 {
    crit_chance_with_context(
        s,
        luck,
        weapon_crit_chance_mult,
        perk_bonus,
        1.0,
        false,
    )
}

/// FO3 critical chance with condition and optional V.A.T.S. bonus.
///
/// Formula follows GECK: `(condition penalty * CritChance actor value * weapon multiplier)
/// + VATS bonus`. A normalized condition is converted to the engine's 0..=10 scale before
/// `fWeaponConditionCriticalChanceMult` is applied. Result is not capped at 100 because
/// weapon multipliers and perks can produce values over 100 in the documented formula.
pub fn crit_chance_with_context(
    s: &CombatSettings,
    luck: u8,
    weapon_crit_chance_mult: f32,
    perk_bonus: f32,
    condition: f32,
    using_vats: bool,
) -> f32 {
    // FO3's natural Luck-derived base chance tops out at 10%; perk bonuses are added after
    // the Luck value, as in the GECK CritChance actor-value description.
    let luck = luck.min(10) as f32;
    let actor_value = s.crit_luck_base + s.crit_luck_mult * luck + perk_bonus;
    let engine_condition = condition.clamp(0.0, 1.0) * 10.0;
    let condition_penalty = s.crit_condition_mult * engine_condition;
    let vats_bonus = if using_vats {
        s.vats_critical_chance_bonus
    } else {
        0.0
    };
    (condition_penalty * actor_value * weapon_crit_chance_mult).max(0.0) + vats_bonus
}

/// Weapon's additive critical damage. FO3 sneak-attack criticals deal twice the weapon's
/// ordinary critical-damage amount (the full sneak-attack damage multiplier is separate).
pub fn crit_damage(s: &CombatSettings, weapon_crit_damage: f32, sneak: bool) -> f32 {
    weapon_crit_damage.max(0.0)
        * if sneak {
            s.sneak_ranged_damage_mult
        } else {
            1.0
        }
}

/// Apply the FO3 sneak-attack damage multiplier to a complete weapon-damage value.
/// Ranged weapons use `fCombatDamageBonusSneakingMult` (2); melee/unarmed use
/// `fCombatDamageBonusMeleeSneakingMult` (5). This is separate from the additive CRIT DMG.
pub fn sneak_attack_damage(s: &CombatSettings, damage: f32, kind: WeaponKind) -> f32 {
    let mult = match kind {
        WeaponKind::Ranged => s.sneak_ranged_damage_mult,
        WeaponKind::Melee | WeaponKind::Unarmed => s.sneak_melee_damage_mult,
    };
    damage.max(0.0) * mult.max(0.0)
}

/// Damage to a body part before any body-part-specific perk or resistance processing.
/// The caller supplies the part's multiplier from its body-part record / hit context.
pub fn limb_damage(_s: &CombatSettings, damage: f32, limb_damage_mult: f32) -> f32 {
    damage.max(0.0) * limb_damage_mult.max(0.0)
}

/// FO3 gun spread in degrees for the supported stance inputs.
///
/// The GECK formula is Aim Spread + Weapon Min Spread. This helper models a stationary
/// actor with healthy arms because movement and arm condition are not arguments here.
/// FO3's WEAP `Spread` value is ignored by the documented formula; `weapon_spread` is
/// therefore retained for API compatibility but deliberately unused. `min_spread` is
/// the actual projectile deviation from the weapon record.
pub fn spread(
    s: &CombatSettings,
    _weapon_spread: f32,
    min_spread: f32,
    skill: f32,
    condition: f32,
    aiming: bool,
    crouched: bool,
) -> f32 {
    let skill = skill.clamp(0.0, 100.0);
    let condition = condition.clamp(0.0, 1.0);
    let iron_sights = s.spread_iron_sights_base
        + s.spread_iron_sights_mult * if aiming { 1.0 } else { 0.0 };
    let crouch = s.spread_crouch_base
        + s.spread_crouch_mult * if crouched { 1.0 } else { 0.0 };
    let condition_penalty =
        s.spread_condition_base + s.spread_condition_mult * condition;
    let skill_bonus = s.spread_skill_base + s.spread_skill_mult * skill;

    // Stationary means !running=1, IsWalking=0, IsRunning=0. Healthy arms have
    // ArmCondition=1, making the default arm penalty 0.
    let walk_penalty = s.spread_walk_base;
    let run_penalty = 0.0;
    let arm_condition = 1.0;
    let arm_penalty = s.spread_arm_base + s.spread_arm_mult * arm_condition;

    let aim = (3.0
        * (iron_sights * crouch * (condition_penalty + skill_bonus)
            * (walk_penalty + run_penalty)
            + arm_penalty))
        .clamp(0.0, 3.0);
    aim + min_spread.max(0.0)
}

/// Estimated FO3 V.A.T.S. hit chance in percentage points, clamped to 0..=`vats_max_chance` (95 cap, not a GMST).
///
/// `part_size` is treated as the visible/base chance for the selected body part (0..=100).
/// Skill affects V.A.T.S. through the GECK gun-spread skill term, and range falloff uses the
/// non-linear squared-distance form reported in the GECK VATS Settings discussion.
///
/// `perception` is retained to match the requested interface, but is deliberately not used:
/// the cited FO3 V.A.T.S. descriptions identify distance, visible part and combat skill,
/// while the published partial formula contains no Perception term.
///
/// UNSURE: the GECK discussion formula writes raw engine distance, while this API also
/// supplies `weapon_range`; dividing distance by range gives a scale-independent input but
/// is not verified against Fallout3.exe. The exact complete V.A.T.S. hit equation remains
/// undocumented. Treat this as a monotonic integration baseline, not proven parity.
pub fn vats_hit_chance(
    s: &CombatSettings,
    skill: f32,
    distance: f32,
    weapon_range: f32,
    part_size: f32,
    perception: u8,
) -> f32 {
    let _ = perception;
    if weapon_range <= 0.0 || !weapon_range.is_finite() {
        return 0.0;
    }
    let skill_spread = spread(s, 0.0, 0.0, skill, 1.0, false, false);
    let distance_ratio = distance.max(0.0) / weapon_range;
    let distance_term = distance_ratio * s.vats_distance_factor;
    let spread_term = s.vats_spread_mult * skill_spread;
    let penalty = (distance_term * distance_term) * (spread_term * spread_term);
    let chance = (part_size.max(0.0) - penalty) * s.vats_hit_chance_mult;
    chance.clamp(0.0, s.vats_max_chance.max(0.0))
}

/// FO3 V.A.T.S. per-shot action-point cost.
///
/// The weapon's WEAP AP field is the per-shot cost (GECK Weapons; Fallout 3 Action Points).
/// Agility and Action Boy/Action Girl modify the actor's available AP pool, not the AP cost
/// of each shot, so `agility_perks`
/// is intentionally ignored here. It is retained for compatibility with the requested
/// interface. Callers must still model reload/other V.A.T.S. actions separately.
pub fn vats_ap_cost(_s: &CombatSettings, weapon_ap: f32, agility_perks: f32) -> f32 {
    let _ = agility_perks;
    weapon_ap.max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranged_damage_skill_and_condition_examples() {
        let s = CombatSettings::default();
        // GECK factors: skill 50 => 0.75; skill 100 => 1.0.
        assert!((weapon_damage(&s, 100.0, 50.0, 1.0) - 75.0).abs() < 0.001);
        // At skill 50 and half condition: 100 * 0.75 * 0.83 = 62.25.
        assert!((weapon_damage(&s, 100.0, 50.0, 0.5) - 62.25).abs() < 0.001);
        // FO3 ranged condition factor: 0.66 + 0.34 * 0.5 = 0.83.
        assert!((weapon_damage(&s, 100.0, 100.0, 0.5) - 83.0).abs() < 0.001);
    }

    #[test]
    fn melee_uses_its_separate_condition_curve() {
        let s = CombatSettings::default();
        // Skill factor 0.75; melee condition factor 0.5 + 0.5*0.5 = 0.75.
        let got = weapon_damage_for_kind(&s, 100.0, 50.0, 0.5, WeaponKind::Melee);
        assert!((got - 56.25).abs() < 0.001);
    }

    #[test]
    fn damage_resistance_is_percent_and_capped() {
        let s = CombatSettings::default();
        assert!((damage_after_dr(&s, 100.0, 30.0) - 70.0).abs() < 0.001);
        assert!((damage_after_dr(&s, 100.0, 90.0) - 15.0).abs() < 0.001);
    }

    #[test]
    fn critical_chance_uses_luck_weapon_and_condition() {
        let s = CombatSettings::default();
        assert!((crit_chance(&s, 5, 2.0, 0.0) - 10.0).abs() < 0.001);
        assert!(
            (crit_chance_with_context(&s, 5, 2.0, 0.0, 0.5, false) - 5.0).abs()
                < 0.001
        );
        assert!(
            (crit_chance_with_context(&s, 5, 1.0, 5.0, 1.0, true) - 25.0).abs()
                < 0.001
        );
    }

    #[test]
    fn sneak_critical_and_full_sneak_damage_are_distinct_helpers() {
        let s = CombatSettings::default();
        assert!((crit_damage(&s, 20.0, true) - 40.0).abs() < 0.001);
        assert!((sneak_attack_damage(&s, 20.0, WeaponKind::Melee) - 100.0).abs() < 0.001);
        assert!((sneak_attack_damage(&s, 20.0, WeaponKind::Ranged) - 40.0).abs() < 0.001);
    }

    #[test]
    fn limb_damage_multiplies_the_supplied_damage() {
        let s = CombatSettings::default();
        assert!((limb_damage(&s, 20.0, 1.5) - 30.0).abs() < 0.001);
    }

    #[test]
    fn spread_uses_skill_and_min_spread_but_not_unused_spread_field() {
        let s = CombatSettings::default();
        let low_skill = spread(&s, 99.0, 0.25, 0.0, 0.5, false, false);
        let high_skill = spread(&s, 0.0, 0.25, 100.0, 0.5, false, false);
        assert!((low_skill - 1.75).abs() < 0.001);
        assert!((high_skill - 0.25).abs() < 0.001);
        // Vanilla FO3 has both condition-spread GMSTs at zero.
        assert_eq!(
            spread(&s, 0.0, 0.25, 50.0, 0.0, false, false),
            spread(&s, 0.0, 0.25, 50.0, 1.0, false, false)
        );
        assert!(spread(&s, 0.0, 0.25, 50.0, 1.0, true, true) < low_skill);
    }

    #[test]
    fn vats_chance_is_capped_and_monotonic_in_skill() {
        let s = CombatSettings::default();
        let mut previous = vats_hit_chance(&s, 0.0, 400.0, 1000.0, 100.0, 1);
        assert!(previous <= 95.0);
        for skill in 1..=100 {
            let chance = vats_hit_chance(&s, skill as f32, 400.0, 1000.0, 100.0, 1);
            assert!(chance >= previous, "skill {skill}: {chance} < {previous}");
            assert!((0.0..=95.0).contains(&chance));
            previous = chance;
        }
        assert!(vats_hit_chance(&s, 100.0, 0.0, 1000.0, 100.0, 1) <= 95.0);
    }

    #[test]
    fn vats_action_cost_is_the_weapon_ap_field() {
        let s = CombatSettings::default();
        assert!((vats_ap_cost(&s, 20.0, 10.0) - 20.0).abs() < 0.001);
        assert_eq!(vats_ap_cost(&s, -1.0, 0.0), 0.0);
    }
}
