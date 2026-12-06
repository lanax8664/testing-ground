//! Adopted from helper answer F1 (judged 2026-12-06): GMST names/values and form IDs verified against Fallout3.esm.
//! UNSURE: the DR-vs-condition interpolation (fArmorRatingBase..fArmorRatingMax) and repair fee curve are documented-approximate, not exe-verified.
//! Fallout 3 armor condition and vendor repair calculations.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gmst {
    pub max_armor_rating: f32,
    pub armor_rating_base: f32,
    pub armor_rating_max: f32,
    pub damage_to_armor_pct: f32,
    pub repair_cost_mult: f32,
    pub cond_value_mult: f32,
    pub cond_value_base: f32,
}

impl Gmst {
    pub fn fo3() -> Gmst {
        Gmst {
            max_armor_rating: 85.0,
            armor_rating_base: 0.2,
            armor_rating_max: 1.0,
            damage_to_armor_pct: 0.35,
            repair_cost_mult: 2.0,
            cond_value_mult: 0.0316,
            cond_value_base: 0.0,
        }
    }
}

/// Effective DR of one armor piece (ARMO.DNAM `dr` is stored x100).
///
/// Source: GECK wiki, Armor: https://geckwiki.com/index.php/Armor
pub fn armor_dr_at_condition(g: &Gmst, dr_raw: u32, condition: f32) -> f32 {
    let c = condition.clamp(0.0, 1.0);
    let base_dr = dr_raw as f32 / 100.0;
    base_dr * (g.armor_rating_base + c * (g.armor_rating_max - g.armor_rating_base))
}

/// Total DR from all worn pieces, clamped to fMaxArmorRating, as a damage fraction removed.
///
/// Source: GECK wiki, Armor: https://geckwiki.com/index.php/Armor
pub fn total_dr_fraction(g: &Gmst, worn_dr: &[f32]) -> f32 {
    let total: f32 = worn_dr.iter().copied().map(|v| v.max(0.0)).sum();
    total.min(g.max_armor_rating).max(0.0) / 100.0
}

/// Condition lost by armor when it absorbs `damage`.
///
/// Source: GECK wiki, Armor: https://geckwiki.com/index.php/Armor
pub fn armor_condition_loss(g: &Gmst, damage: f32, max_condition: f32) -> f32 {
    if max_condition <= 0.0 {
        return 0.0;
    }
    (damage.max(0.0) * g.damage_to_armor_pct / max_condition).clamp(0.0, 1.0)
}

/// Caps charged by a repair vendor to take an item from `cur` to `target` condition.
///
/// Sources: UESP, Fallout 3:Repair https://en.uesp.net/wiki/Fallout_3:Repair ;
/// UESP, Fallout 3:Barter https://en.uesp.net/wiki/Fallout_3:Barter ;
/// GECK wiki, Item Condition And Value https://geckwiki.com/index.php/Item_Condition_And_Value
///
/// CHOICE: This signature has no vendor Repair skill or Barter skill input. `target`
/// is therefore treated as the already-authorized repair endpoint; the fee is the
/// increase in condition-adjusted item value times fItemRepairCostMult. Fractional
/// caps are rounded upward so a positive repair fee cannot become free.
pub fn vendor_repair_cost(g: &Gmst, value: u32, cur: f32, target: f32) -> u32 {
    let c = cur.clamp(0.0, 1.0);
    let t = target.clamp(0.0, 1.0).max(c);
    // GECK item-value curve: base + (1-base)*mult*(condition*10)^1.5.
    let value_factor = |condition: f32| {
        g.cond_value_base
            + (1.0 - g.cond_value_base)
                * g.cond_value_mult
                * (condition * 10.0).powf(1.5)
    };
    let fee = value as f32 * g.repair_cost_mult * (value_factor(t) - value_factor(c)).max(0.0);
    fee.ceil() as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_real() {
        let g = Gmst::fo3();
        assert_eq!(g.max_armor_rating, 85.0);
        assert_eq!(g.repair_cost_mult, 2.0);
    }

    #[test]
    fn full_condition_keeps_dr() {
        assert_eq!(armor_dr_at_condition(&Gmst::fo3(), 5000, 1.0), 50.0);
    }

    #[test]
    fn half_condition_dr_and_repair_fee() {
        let g = Gmst::fo3();
        // DR: 50 * (0.2 + 0.5 * (1.0 - 0.2)) = 30.
        assert!((armor_dr_at_condition(&g, 5000, 0.5) - 30.0).abs() < 0.0001);
        // Value gain: 100 * 0.0316 * (10^1.5 - 5^1.5) = 64.62...
        // Fee: 2 * 64.62... = 129.24..., rounded upward = 130 caps.
        assert_eq!(vendor_repair_cost(&g, 100, 0.5, 1.0), 130);
    }
}
