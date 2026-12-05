//! Pure Fallout: New Vegas weapon-hit damage stages.
//!
//! The caller supplies game settings and already-resolved engine modifiers. This module does not
//! look up GMSTs, AMMO records, perks, body parts, or difficulty state.

/// Game settings read by `CombatFormulas::CalcWeaponDamage` and `HitData::ReduceDamage`.
///
/// Populate these from the active game data (GMSTs); do not rely on compiled-in defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeaponDamageSettings {
    /// `fDamageWeaponMult`.
    pub weapon_damage_multiplier: f32,
    /// `fDamageSkillBase`.
    pub skill_base: f32,
    /// `fDamageSkillMult`.
    pub skill_multiplier: f32,
    /// `fMinDamMultiplier` (vanilla GECK default: 0.2).
    pub minimum_damage_multiplier: f32,
    /// Setting read at `0x011D1020`, expressed as percent (vanilla tests use 85).
    pub maximum_resistance_percent: f32,
}

/// A pre-folded chain of AmmoEffect operations: `value * multiplier + additive`.
///
/// `0059A030` applies each AMMO effect kind to a float. The host should fold the actual effect
/// list, preserving its original order, into this affine transform before calling the pure hit
/// calculation. Values are neutral at multiplier 1 and additive 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AmmoScalarEffect {
    pub multiplier: f32,
    pub additive: f32,
}

impl AmmoScalarEffect {
    pub const IDENTITY: Self = Self {
        multiplier: 1.0,
        additive: 0.0,
    };

    #[inline]
    fn apply(self, value: f32) -> f32 {
        (value as f64 * self.multiplier as f64 + self.additive as f64) as f32
    }
}

/// The three AMMO effect kinds consumed by `HitData::ReduceDamage`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AmmoDamageModifiers {
    /// Kind 0: modifies health damage after DR and DT.
    pub damage: AmmoScalarEffect,
    /// Kind 1: modifies the target DR fraction before the engine's maximum-DR cap.
    pub damage_resistance: AmmoScalarEffect,
    /// Kind 2: modifies target DT before the engine's non-negative clamp.
    pub damage_threshold: AmmoScalarEffect,
}

impl AmmoDamageModifiers {
    pub const NONE: Self = Self {
        damage: AmmoScalarEffect::IDENTITY,
        damage_resistance: AmmoScalarEffect::IDENTITY,
        damage_threshold: AmmoScalarEffect::IDENTITY,
    };
}

/// Inputs already resolved by the host for one ordinary weapon hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeaponHitInput {
    /// Weapon damage quality returned by the weapon sub-object (before `fDamageWeaponMult`).
    pub base_weapon_damage: f32,
    /// Weapon condition fraction supplied to `CalcWeaponDamage` (normally 0 through 1).
    pub weapon_condition: f32,
    /// Attacker's weapon skill, in actor-value points (0 through 100 in ordinary data).
    pub attacker_skill: f32,
    /// Pre-resolved aggressor factor applied after `CalcWeaponDamage` and before crit.
    /// Include `0x00598040` and the player-attacker `player_factor` when applicable.
    pub difficulty_multiplier: f32,
    /// Power/special attack scale passed as `CalcWeaponDamage`'s `scale` argument (normally 1).
    pub attack_scale: f32,
    /// Pre-resolved arm-condition factor. Use 1 when the weapon does not use it.
    pub arm_condition_multiplier: f32,
    /// Native CalcWeaponDamage ammo bonus added to base damage before skill scaling.
    pub ammo_weapon_damage_bonus: f32,
    /// Native attack bonus added after skill scaling and before weapon condition.
    pub attack_damage_bonus: f32,
    /// Native `weapon_mult` tail from the weapon-specific special case; use 1 when absent.
    /// The internal CalcWeaponDamage player multiplier is supplied separately.
    pub weapon_special_multiplier: f32,
    /// Native CalcWeaponDamage player AV-8 multiplier; use 1 for non-player attackers.
    pub calc_weapon_player_multiplier: f32,
    /// Whether `CheckCriticalStrike` succeeded.
    pub critical: bool,
    /// Flat weapon critical damage returned by `0x00645C20`.
    pub critical_bonus_damage: f32,
    /// Caller-supplied plain-multiplier approximation for critical entry point 2; use 1 when absent.
    pub critical_perk_multiplier: f32,
    /// Caller-supplied plain-multiplier approximation for damage entry point 0; use 1 when absent.
    pub perk_damage_multiplier: f32,
    /// Target actor-value DR in percent (e.g. 30 means 30%).
    pub target_damage_resistance_percent: f32,
    /// Target actor-value DT in points.
    pub target_damage_threshold: f32,
    /// Native player-target factor (`1 + 0.05 * player AV 8`) applied to target DR and DT
    /// before AMMO effects; use 1.0 for non-player targets.
    pub target_player_factor: f32,
    /// Already-resolved AMMO effect chains (kinds 0, 1, and 2).
    pub ammo: AmmoDamageModifiers,
    /// Exact `HitData::fBonusMult` after `SetTargetedLimb`; zero and negative values are preserved.
    pub limb_multiplier: f32,
    /// True only when the native sneak-attack test set HitData flag 0x400.
    pub sneak_attack: bool,
    /// `fCombatDamageBonusSneakingMult` (ranged) or
    /// `fCombatDamageBonusMeleeSneakingMult` (melee/unarmed), selected by the caller.
    pub sneak_attack_multiplier: f32,
}

/// Intermediate and final values from the ordinary character-target weapon-hit path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeaponHitDamage {
    /// Result of the modeled `CalcWeaponDamage` stages, including additive bonuses, skill,
    /// condition, and the separate caller-supplied weapon and player multipliers.
    pub weapon_damage: f32,
    /// Damage after the attacker/difficulty factor and additive critical bonus, before DR/DT.
    pub incoming_damage: f32,
    /// Effective DR fraction after AMMO kind 1 and the engine maximum-DR cap.
    pub effective_damage_resistance: f32,
    /// Effective DT after AMMO kind 2 and its non-negative clamp.
    pub effective_damage_threshold: f32,
    /// Damage after DR.
    pub after_resistance: f32,
    /// Damage after DT.
    pub after_threshold: f32,
    /// Damage after AMMO kind 0 and the caller-supplied perk multiplier, before the minimum floor.
    pub before_minimum_floor: f32,
    /// Minimum damage derived from incoming (pre-DR/DT) damage.
    pub minimum_damage: f32,
    /// Final health damage after the minimum floor and native outcome bonus stages.
    pub final_damage: f32,
}

/// The vanilla FNV condition curve from `0x00646D00`.
///
/// The executable returns 1 above 0.75; at or below 0.75 it returns
/// `1 - (0.75 - condition) * 0.68`. The input is intentionally not clamped, matching the native
/// function for out-of-range values.
#[inline]
pub fn weapon_condition_multiplier(condition: f32) -> f32 {
    let threshold = 0.75f32 as f64;
    let scale = 0.68f32 as f64;
    if condition as f64 > threshold {
        1.0
    } else {
        (1.0f64 - (threshold - condition as f64) * scale) as f32
    }
}

/// Calculate one standard weapon hit against a character target.
///
/// Stage order follows FalloutNV.exe 1.4.0.525:
/// 1. `CalcWeaponDamage` (`0x00644CE0`): base plus ammo bonus, skill scale, attack bonus,
///    condition, and the final weapon/player multiplier.
/// 2. Attacker/difficulty factor; then `CheckCriticalStrike` (`0x009B7060`) adds the flat crit bonus.
/// 3. `ReduceDamage` (`0x009B5A30`): compute minimum from incoming damage, apply DR, then DT.
/// 4. AMMO kinds 0 and perk entry point 0 are applied; enforce the minimum floor.
/// 5. `DetermineOutcome` (`0x009B73D0`) applies the body-part bonus and, when its native flag is
///    set and the body-part bonus is at least 1, the sneak-attack setting.
///
/// This is deliberately not the entire hit pipeline: AMMO effect-list evaluation at `0x0059A030`,
/// DT block and perk entry points, the weapon-specific fractional-DT branch, weapon enchantment damage
/// reduction, fatigue, projectile splitting, and the calculation of the targeted-limb pool are handled by other engine code.
#[inline]
pub fn calculate_weapon_hit(
    input: &WeaponHitInput,
    settings: &WeaponDamageSettings,
) -> WeaponHitDamage {
    // CalcWeaponDamage's standard non-zero weapon-type skill path. `arm_condition_multiplier`
    // multiplies the skill contribution, not fDamageSkillBase.
    let weapon_damage = (input.base_weapon_damage as f64
        * settings.weapon_damage_multiplier as f64) as f32;
    let skill_factor = (input.attacker_skill as f64
        * 0.01f64
        * settings.skill_multiplier as f64
        * input.arm_condition_multiplier as f64
        + settings.skill_base as f64) as f32;
    let scaled_skill = (skill_factor as f64 * input.attack_scale as f64) as f32;
    let condition = weapon_condition_multiplier(input.weapon_condition);
    let weapon_damage = (((weapon_damage as f64
        + input.ammo_weapon_damage_bonus as f64)
        * scaled_skill as f64
        + input.attack_damage_bonus as f64)
        * condition as f64
        * input.weapon_special_multiplier as f64
        * input.calc_weapon_player_multiplier as f64) as f32;

    // InitializeHitData applies the aggressor factor before CheckCriticalStrike.
    let attacker_damage =
        (weapon_damage as f64 * input.difficulty_multiplier as f64) as f32;
    let critical_bonus = if input.critical {
        let bonus = (input.critical_bonus_damage as f64
            * input.critical_perk_multiplier as f64) as f32;
        if bonus > 0.0 { bonus } else { 0.0 }
    } else {
        0.0
    };
    let incoming_damage = (attacker_damage as f64 + critical_bonus as f64) as f32;

    // ReduceDamage snapshots the minimum before modifying the hit for DR or DT.
    let minimum_damage =
        (incoming_damage as f64 * settings.minimum_damage_multiplier as f64) as f32;

    // Native order: min(target DR, 100) / 100, ammo kind 1, then max-DR setting.
    // There is no lower clamp in the translated executable path; a negative DR can increase damage.
    let base_resistance = ((input.target_damage_resistance_percent.min(100.0) as f64
        / 100.0) as f32 * input.target_player_factor) as f32;
    let resistance_after_ammo = input.ammo.damage_resistance.apply(base_resistance);
    let maximum_resistance = (settings.maximum_resistance_percent as f64 / 100.0) as f32;
    let effective_damage_resistance = if resistance_after_ammo > maximum_resistance {
        maximum_resistance
    } else {
        resistance_after_ammo
    };
    let after_resistance = (incoming_damage as f64
        * (1.0f64 - effective_damage_resistance as f64)) as f32;

    // Native order: max(target DT, 0), ammo kind 2, then max(result, 0).
    let nonnegative_threshold = if input.target_damage_threshold.is_nan()
        || input.target_damage_threshold < 0.0
    {
        0.0
    } else {
        input.target_damage_threshold
    };
    let base_threshold =
        (nonnegative_threshold as f64 * input.target_player_factor as f64) as f32;
    let threshold_after_ammo = input.ammo.damage_threshold.apply(base_threshold);
    let effective_damage_threshold = if threshold_after_ammo < 0.0 {
        0.0
    } else {
        threshold_after_ammo
    };
    let after_threshold =
        (after_resistance as f64 - effective_damage_threshold as f64) as f32;

    // ReduceDamage applies AMMO kind 0 and entry point 0 after DT, but before its minimum clamp.
    let after_ammo = input.ammo.damage.apply(after_threshold);
    let before_minimum_floor =
        (after_ammo as f64 * input.perk_damage_multiplier as f64) as f32;
    let after_floor = if before_minimum_floor < minimum_damage {
        minimum_damage
    } else {
        before_minimum_floor
    };

    // DetermineOutcome scales health damage by fBonusMult after ReduceDamage. Its sneak multiplier
    // is folded into that value only when the multiplier is >= 1 and native flag 0x400 is set.
    let mut outcome_multiplier = input.limb_multiplier;
    if outcome_multiplier >= 1.0 && input.sneak_attack {
        outcome_multiplier =
            (outcome_multiplier as f64 * input.sneak_attack_multiplier as f64) as f32;
    }
    let final_damage = (after_floor as f64 * outcome_multiplier as f64) as f32;

    WeaponHitDamage {
        weapon_damage,
        incoming_damage,
        effective_damage_resistance,
        effective_damage_threshold,
        after_resistance,
        after_threshold,
        before_minimum_floor,
        minimum_damage,
        final_damage,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> WeaponDamageSettings {
        WeaponDamageSettings {
            weapon_damage_multiplier: 1.0,
            skill_base: 0.5,
            skill_multiplier: 0.5,
            minimum_damage_multiplier: 0.2,
            maximum_resistance_percent: 85.0,
        }
    }

    fn input() -> WeaponHitInput {
        WeaponHitInput {
            base_weapon_damage: 10.0,
            weapon_condition: 1.0,
            attacker_skill: 100.0,
            difficulty_multiplier: 1.0,
            attack_scale: 1.0,
            arm_condition_multiplier: 1.0,
            ammo_weapon_damage_bonus: 0.0,
            attack_damage_bonus: 0.0,
            weapon_special_multiplier: 1.0,
            calc_weapon_player_multiplier: 1.0,
            critical: false,
            critical_bonus_damage: 0.0,
            critical_perk_multiplier: 1.0,
            perk_damage_multiplier: 1.0,
            target_damage_resistance_percent: 0.0,
            target_damage_threshold: 0.0,
            target_player_factor: 1.0,
            ammo: AmmoDamageModifiers::NONE,
            limb_multiplier: 1.0,
            sneak_attack: false,
            sneak_attack_multiplier: 1.0,
        }
    }

    fn close(actual: f32, expected: f32) {
        assert!((actual - expected).abs() < 0.0001, "{actual} != {expected}");
    }

    #[test]
    fn calc_weapon_damage_uses_resolved_ammo_attack_and_tail_inputs() {
        let mut hit = input();
        hit.ammo_weapon_damage_bonus = 2.0;
        hit.attack_damage_bonus = 3.0;
        hit.weapon_special_multiplier = 2.0;
        hit.calc_weapon_player_multiplier = 1.5;
        let result = calculate_weapon_hit(&hit, &settings());
        close(result.weapon_damage, 45.0);
    }

    #[test]
    fn condition_curve_matches_executable_breakpoint_and_slope() {
        close(weapon_condition_multiplier(0.25), 0.66);
        close(weapon_condition_multiplier(0.75), 1.0);
        close(weapon_condition_multiplier(0.90), 1.0);
        close(weapon_condition_multiplier(0.0), 0.49);
    }

    #[test]
    fn condition_scales_weapon_damage_after_skill_factor() {
        let mut hit = input();
        hit.weapon_condition = 0.25;
        let result = calculate_weapon_hit(&hit, &settings());
        close(result.weapon_damage, 6.6);
        close(result.final_damage, 6.6);
    }

    #[test]
    fn dt_cannot_reduce_health_damage_below_incoming_minimum() {
        let mut hit = input();
        hit.target_damage_resistance_percent = 100.0;
        hit.target_damage_threshold = 200.0;
        let result = calculate_weapon_hit(&hit, &settings());
        close(result.incoming_damage, 10.0);
        close(result.effective_damage_resistance, 0.85);
        close(result.after_resistance, 1.5);
        close(result.after_threshold, -198.5);
        close(result.minimum_damage, 2.0);
        close(result.final_damage, 2.0);
    }

    #[test]
    fn critical_bonus_is_flat_and_is_reduced_by_dr() {
        let mut hit = input();
        hit.critical = true;
        hit.critical_bonus_damage = 8.0;
        hit.critical_perk_multiplier = 1.5;
        hit.target_damage_resistance_percent = 50.0;
        let result = calculate_weapon_hit(&hit, &settings());
        close(result.incoming_damage, 22.0);
        close(result.after_resistance, 11.0);
        close(result.final_damage, 11.0);
    }

    #[test]
    fn perk_and_sneak_body_part_bonus_are_applied_in_native_later_stages() {
        let mut hit = input();
        hit.ammo.damage.multiplier = 0.5;
        hit.perk_damage_multiplier = 2.0;
        hit.limb_multiplier = 1.0;
        hit.sneak_attack = true;
        hit.sneak_attack_multiplier = 2.0;
        let result = calculate_weapon_hit(&hit, &settings());
        close(result.before_minimum_floor, 10.0);
        close(result.final_damage, 20.0);
    }
}
