//! Fallout 3 (GOTY) item condition and repair rules.
//!
//! This module deliberately separates verified FO3 mechanics from unresolved
//! engine details. Condition arguments are normalized fractions in [0.0, 1.0].
//! No external crates are used.
//!
//! Sources:
//! - Fallout 3 combat: https://fallout.fandom.com/wiki/Fallout_3_combat
//! - Equipment condition: https://fallout.fandom.com/wiki/Equipment_condition
//! - Repair (Fallout 3): https://fallout.fandom.com/wiki/Repair_(Fallout_3)
//! - Weapon decay discussion: https://fallout.fandom.com/wiki/Fallout_Wiki_talk:Weapon_condition_project
//!
//! IMPORTANT: No GMST EDID/FormID below is asserted. The exact FO3.esm GMST
//! records for condition scaling/degradation were not verified against the
//! plugin; see `GMST_CANDIDATES` and its UNSURE annotations.

/// Weapon families for the documented Fallout 3 per-shot degradation rates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WeaponClass {
    SmallGuns,
    BigGuns,
    EnergyWeapons,
    MeleeOrUnarmed,
}

/// Documented condition degradation fraction of base weapon damage per shot.
///
/// Small Guns = 3%, Energy Weapons = 4%, Melee/Unarmed = 5%, Big Guns = 6%.
/// Source: Equipment condition (Fallout 3); corroborating weapon-condition
/// project discussion linked in the module documentation.
pub fn condition_loss_per_shot(base_damage: f32, class: WeaponClass) -> f32 {
    let rate = match class {
        WeaponClass::SmallGuns => 0.03,
        WeaponClass::BigGuns => 0.06,
        WeaponClass::EnergyWeapons => 0.04,
        WeaponClass::MeleeOrUnarmed => 0.05,
    };
    base_damage.max(0.0) * rate
}

/// Weapon damage multiplier due solely to condition, for ordinary ranged
/// weapons at 100 weapon skill: 0.66 at broken/zero condition, 1.0 at full.
///
/// Source: Fallout 3 combat, `MinCond = 0.66` for ranged weapons. This is not
/// the complete damage formula: skill, perks, attack type and weapon category
/// are intentionally outside this helper. Melee/unarmed uses a 0.50 minimum;
/// use `melee_damage_mult` for that case.
pub fn damage_mult(condition: f32) -> f32 {
    let c = clamp_condition(condition);
    0.66 + 0.34 * c
}

/// Melee/unarmed condition multiplier (0.50 at zero condition, 1.0 at full).
/// Source: Fallout 3 combat, `MinCond = 0.5` for Unarmed or Melee Weapon.
pub fn melee_damage_mult(condition: f32) -> f32 {
    let c = clamp_condition(condition);
    0.50 + 0.50 * c
}

/// Armor DR multiplier due to condition.
///
/// UNSURE: FO3 sources consulted establish that low condition lowers armor DR,
/// but do not establish the numeric interpolation endpoints. The often-quoted
/// New Vegas `0.62 + ...` condition expression is not imported into FO3.
/// Returning 1.0 is a neutral placeholder, NOT a verified FO3 mechanic.
pub fn armor_dr_mult(_condition: f32) -> f32 {
    1.0
}

/// Automatic weapon rate-of-fire multiplier by condition.
/// Source: Equipment condition (Fallout 3): `.8 + .02 * ceil(10 * condition)`.
/// This helper exposes the documented step function independently of damage.
pub fn automatic_rate_of_fire_mult(condition: f32) -> f32 {
    let c = clamp_condition(condition);
    0.8 + 0.02 * (10.0 * c).ceil()
}

/// Maximum repairable condition as a fraction of maximum item condition.
/// Source: Repair (Fallout 3): `40 + 3 * (Repair / 5)` percent.
pub fn repair_condition_cap(repair_skill: u32) -> f32 {
    ((40.0 + 3.0 * (repair_skill as f32 / 5.0)) / 100.0).min(1.0)
}

/// Combine a target item and a donor item using the Fallout 3 player repair
/// formula, then apply the Repair-skill cap.
///
/// Formula from the documented examples in Repair (Fallout 3): 5% base +
/// donor condition + 5% of target condition + 15% of Repair skill. Example:
/// target 10%, donor 20%, skill 10 => 27%; skill 50 => 33%.
/// The result is capped by `40 + 3 * (Repair / 5)` percent.
pub fn merge_repair(cond_a: f32, cond_b: f32, repair_skill: u32) -> f32 {
    let target = clamp_condition(cond_a);
    let donor = clamp_condition(cond_b);
    let raw = 0.05 + donor + 0.05 * (target * 100.0) / 100.0
        + 0.15 * (repair_skill as f32 / 100.0);
    raw.min(repair_condition_cap(repair_skill)).min(1.0)
}

/// Vendor repair price in caps.
///
/// UNSURE: No Fallout 3-specific formula has been verified. A commonly cited
/// `2 * (value_at_repair_cap - value_at_current_condition)` formula is sourced
/// for Fallout: New Vegas, not Fallout 3, and must not be silently transplanted.
/// This conservative placeholder returns zero until the FO3 executable or
/// FO3.esm/vendor scripts establish the actual pricing rule.
pub fn vendor_repair_cost(
    _base_value: u32,
    _current_condition: f32,
    _repair_condition_cap: f32,
) -> u32 {
    0
}

fn clamp_condition(condition: f32) -> f32 {
    if condition.is_nan() {
        0.0
    } else {
        condition.clamp(0.0, 1.0)
    }
}

/// Candidate GMST names encountered in the task brief, intentionally not
/// represented as verified records. Verify EDIDs and FormIDs directly in
/// Fallout3.esm (or an FO3 xEdit wbDefinitionsFO3.pas) before wiring these.
pub const GMST_CANDIDATES: &[(&str, &str)] = &[
    // Lead-verified in Fallout3.esm: fDamageGunWeapCondBase=0.66, fDamageGunWeapCondMult=0.34,
    // fDamageMeleeWeapCondBase=0.5, fDamageMeleeWeapCondMult=0.5, fWeaponConditionRateOfFire1..9=0.82..0.98,
    // fItemRepairCostMult=2.0, fRepairSkillMax=10, fItemConditionValueMult=0.0316.
    ("fDamageGunWeapCondBase", "verified 0.66"),
    ("fDamageGunWeapCondMult", "verified 0.34"),
    ("fItemRepairCostMult", "verified 2.0; use for vendor_repair_cost (UNSURE formula)"),
    ("fArmorRatingBase", "exists 0.2 but is armor rating, not condition: UNSURE"),
    ("fArmorRatingMax", "exists 1.0: UNSURE"),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 0.0001, "{a} != {b}");
    }

    #[test]
    fn ranged_damage_boundaries() {
        close(damage_mult(0.0), 0.66);
        close(damage_mult(1.0), 1.0);
        close(damage_mult(-1.0), 0.66);
        close(damage_mult(2.0), 1.0);
    }

    #[test]
    fn melee_damage_boundaries() {
        close(melee_damage_mult(0.0), 0.50);
        close(melee_damage_mult(1.0), 1.0);
    }

    #[test]
    fn armor_placeholder_is_explicitly_neutral() {
        close(armor_dr_mult(0.0), 1.0);
        close(armor_dr_mult(1.0), 1.0);
    }

    #[test]
    fn degradation_rates() {
        close(condition_loss_per_shot(100.0, WeaponClass::SmallGuns), 3.0);
        close(condition_loss_per_shot(100.0, WeaponClass::EnergyWeapons), 4.0);
        close(condition_loss_per_shot(100.0, WeaponClass::MeleeOrUnarmed), 5.0);
        close(condition_loss_per_shot(100.0, WeaponClass::BigGuns), 6.0);
        close(condition_loss_per_shot(-10.0, WeaponClass::SmallGuns), 0.0);
    }

    #[test]
    fn automatic_rate_of_fire_steps() {
        close(automatic_rate_of_fire_mult(0.0), 0.80);
        close(automatic_rate_of_fire_mult(0.05), 0.82); // fixed by lead: ESM fWeaponConditionRateOfFire1..9 = 0.82..0.98
        close(automatic_rate_of_fire_mult(1.0), 1.0);
    }

    #[test]
    fn repair_skill_boundaries_and_examples() {
        close(repair_condition_cap(0), 0.40);
        close(repair_condition_cap(100), 1.0);
        close(merge_repair(0.10, 0.20, 10), 0.27);
        close(merge_repair(0.10, 0.20, 50), 0.33);
        close(merge_repair(0.0, 0.0, 0), 0.05);
        close(merge_repair(0.90, 1.0, 100), 1.0);
    }

    #[test]
    fn vendor_cost_is_unverified_placeholder() {
        assert_eq!(vendor_repair_cost(100, 0.5, 1.0), 0);
    }
}
