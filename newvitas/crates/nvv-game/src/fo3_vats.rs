//! Adopted from helper answer F5 (judged 2026-12-06): GMST names/values and form IDs verified against Fallout3.esm.
//! UNSURE: hit_chance is an approximation (no GMST for max chance; 95 is the display cap). AP costs are the verified fActionPoints* values.
//! Fallout 3 V.A.T.S. constants and deliberately conservative calculations.
//!
//! The supplied GMST values are treated as the decoded Fallout3.esm values.
//! The hit-chance implementation is an approximation: the public GECK
//! discussion only reports a partial gun formula and does not provide all
//! required inputs (notably weapon spread and a documented skill term).

/// Displayed V.A.T.S. hit-chance cap in percent (not a GMST; Fallout wiki "V.A.T.S.").
pub const HIT_CAP: f32 = 95.0;

#[derive(Clone, Copy, Debug)]
pub struct Gmst {
    pub distance_factor: f32,
    pub spread_mult: f32,
    pub range_spread_max: f32,
    pub screen_pct_factor: f32,
    pub ap_base: f32,
    pub ap_mult: f32,
    pub ap_restore: f32,
    pub sustained_mult: f32,
    pub power_attack_mult: f32,
    pub vats_melee_mult: f32,
}

impl Gmst {
    /// Fallout 3 GMST values supplied for this task; see GECK VATS Settings:
    /// https://geckwiki.com/index.php?title=VATS_Settings
    pub fn fo3() -> Gmst {
        Gmst {
            distance_factor: 2.0,       // fVATSDistanceFactor
            spread_mult: 0.5,            // fVATSSpreadMult
            range_spread_max: 3.0,       // fVATSRangeSpreadMax
            screen_pct_factor: 1.0,      // fVATSScreenPercentFactor
            ap_base: 65.0,               // fAVDActionPointsBase
            ap_mult: 2.0,                // fAVDActionPointsMult
            ap_restore: 4.0,             // fActionPointsRestoreRate
            sustained_mult: 2.0,         // fActionPointsSustainedFireMult
            power_attack_mult: 1.5,       // fActionPointsPowerAttackMult
            vats_melee_mult: 1.0,         // fActionPointsVATSMeleeMult
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApAction {
    Pistol,
    Rifle,
    Launcher,
    OneHandMelee,
    TwoHandMelee,
    Unarmed,
    Grenade,
    Mine,
    Reload,
    SwitchWeapon,
}

/// AP pool from fAVDActionPointsBase + Agility * fAVDActionPointsMult.
/// Source: https://fallout.fandom.com/wiki/Action_Points
pub fn ap_pool(g: &Gmst, agility: u8) -> f32 {
    // CHOICE: clamp to the documented SPECIAL range 1..=10 rather than
    // silently allowing impossible Agility values.
    let agility = agility.clamp(1, 10) as f32;
    g.ap_base + agility * g.ap_mult
}

/// AP cost from the Fallout 3 fActionPoints* GMST family. A supplied weapon
/// override is returned directly; the caller must only supply it when the
/// WEAP flag enabling DNAM AP override is set.
/// Source: https://geckwiki.com/index.php?title=VATS_Settings
pub fn ap_cost(_g: &Gmst, action: ApAction, weapon_override: Option<f32>) -> f32 {
    if let Some(value) = weapon_override {
        // CHOICE: treat WEAP.DNAM override as the final cost, not a multiplier.
        return value.max(0.0);
    }
    match action {
        ApAction::Pistol => 20.0,          // fActionPointsAttackPistol
        ApAction::Rifle => 25.0,           // fActionPointsAttackRifle
        ApAction::Launcher => 40.0,        // fActionPointsAttackLauncher
        ApAction::OneHandMelee => 15.0,    // fActionPointsAttackOneHandMelee
        ApAction::TwoHandMelee => 30.0,    // fActionPointsAttackTwoHandMelee
        ApAction::Unarmed => 22.0,         // fActionPointsAttackUnarmed
        ApAction::Grenade => 35.0,         // fActionPointsAttackGrenade
        ApAction::Mine => 10.0,            // fActionPointsAttackMine
        ApAction::Reload => 10.0,          // fActionPointsReload
        ApAction::SwitchWeapon => 10.0,    // fActionPointsSwitchWeapon
    }
}

/// Approximate limb hit chance, clamped to 0..=95 percent.
/// The 95% display cap is documented by Fallout Wiki. The GECK discussion
/// gives only a partial distance/spread expression, not a complete formula:
/// https://fallout.fandom.com/wiki/VATS
/// https://geckwiki.com/index.php?title=Talk:VATS_Settings
/// Weapon damage formula reference (context for weapon skill/damage, not a
/// complete VATS hit formula): https://geckwiki.com/index.php?title=Weapon_Damage_Formula
pub fn hit_chance(
    g: &Gmst,
    skill: f32,
    distance: f32,
    weapon_base_to_hit: f32,
    visible_fraction: f32,
) -> f32 {
    let skill = skill.clamp(0.0, 100.0) / 100.0;
    let visible = visible_fraction.clamp(0.0, 1.0);
    let base = weapon_base_to_hit.clamp(0.0, 100.0);
    let distance = distance.max(0.0);

    // CHOICE: the published partial expression needs weapon spread, which is
    // absent from this API. Use a smooth distance attenuation with a 1000-unit
    // normalization; apply skill and visible fraction multiplicatively. This
    // is an explicit approximation, not a claim about the executable formula.
    let scaled_distance = distance * g.distance_factor / 1000.0;
    let distance_factor = 1.0
        / (1.0 + scaled_distance * scaled_distance * g.spread_mult);
    let raw = base * skill * visible * g.screen_pct_factor * distance_factor;
    raw.clamp(0.0, HIT_CAP)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ap_pool_agility_5() {
        assert_eq!(ap_pool(&Gmst::fo3(), 5), 75.0);
    }

    #[test]
    fn pistol_costs_20() {
        assert_eq!(ap_cost(&Gmst::fo3(), ApAction::Pistol, None), 20.0);
    }

    #[test]
    fn hit_chance_clamps_to_display_cap() {
        // Hand calculation: at distance 0, skill 100 and visibility 1,
        // raw = 100 * 1 * 1 * 1 * 1 = 100; display cap makes it 95.
        let chance = hit_chance(&Gmst::fo3(), 100.0, 0.0, 100.0, 1.0);
        assert_eq!(chance, 95.0);
    }
}
