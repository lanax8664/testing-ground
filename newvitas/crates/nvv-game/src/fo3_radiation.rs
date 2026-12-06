//! Adopted from helper answer F6 (judged 2026-12-06): GMST names/values and form IDs verified against Fallout3.esm.
//! UNSURE: resistance as linear reduction; fRadiationDecayRate/AvoidLevel not applied (no verified equation).
//! Fallout 3 radiation accumulation and sickness thresholds.
//!
//! GMST values and spell FormIDs in this module are supplied from Fallout3.esm
//! by the project data. The formulas explicitly marked CHOICE are conservative
//! approximations where the public GECK references describe the setting's role
//! but not the complete executable implementation.

/// Fallout 3 radiation-related GameSettings.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gmst {
    pub accumulation_rate: f32,
    pub decay_rate: f32,
    pub avoid_level: f32,
    pub wade_mult: f32,
    pub swim_mult: f32,
}

impl Gmst {
    /// Return the Fallout3.esm values supplied for this project.
    ///
    /// Source: https://geckwiki.com/index.php/Radiation
    pub fn fo3() -> Gmst {
        Gmst {
            accumulation_rate: 1.0, // fRadiationAccumulationRate
            decay_rate: 0.01,       // fRadiationDecayRate
            avoid_level: 50.0,      // fRadiationResistanceAvoidLevel
            wade_mult: 0.1,         // fWadeRadiationDamageMult
            swim_mult: 0.1,         // fSwimRadiationDamageMult
        }
    }
}

/// Rads gained over `dt` seconds from a non-water source of `rads_per_sec`
/// after Radiation Resistance 0..=100.
///
/// Non-water environmental sources are multiplied by
/// `fRadiationAccumulationRate`. Radiation resistance is applied as a
/// percentage reduction. Resistance is clamped to the documented 0..=100
/// Actor Value range.
///
/// CHOICE: the public GECK description establishes the non-water multiplier,
/// and the Fallout 3 radiation references describe resistance as reducing
/// exposure. A linear `1 - resistance/100` reduction is used because the
/// precise executable-side resistance/avoid-threshold branch is not specified
/// by those references. `avoid_level` is retained in Gmst for data fidelity;
/// it is not treated as a hard immunity threshold without verified evidence.
///
/// Source: https://geckwiki.com/index.php?title=FRadiationAccumulationRate
/// Source: https://fallout.fandom.com/wiki/Radiation_(Fallout_3)
pub fn rads_gained(g: &Gmst, rads_per_sec: f32, resistance: f32, dt: f32) -> f32 {
    if !rads_per_sec.is_finite() || !resistance.is_finite() || !dt.is_finite() {
        return 0.0;
    }
    let source_rate = rads_per_sec.max(0.0);
    let resist = resistance.clamp(0.0, 100.0);
    let seconds = dt.max(0.0);
    let accumulation = if g.accumulation_rate.is_finite() {
        g.accumulation_rate.max(0.0)
    } else {
        0.0
    };
    let resistance_factor = 1.0 - resist / 100.0;
    source_rate * accumulation * resistance_factor * seconds
}

/// Return the pre-resistance rads-per-second rate for wading or swimming in
/// water whose radiation value is `water_rads`.
///
/// GECK documents that the water multipliers are scaled such that the vanilla
/// value 0.1 produces a 1x rate: multiply the water radiation value by the
/// setting and by 10. The non-water `fRadiationAccumulationRate` does not apply
/// to water. To apply resistance to this returned water rate using
/// `rads_gained`, pass a copied `Gmst` with `accumulation_rate: 1.0`; otherwise
/// that helper would also apply the non-water multiplier. CHOICE: the API has
/// no water-specific resistance function, so this explicit composition keeps
/// the water/non-water GMST distinction intact.
///
/// Source: https://geckwiki.com/index.php?title=FWadeRadiationDamageMult
/// Source: https://geckwiki.com/index.php?title=FSwimRadiationDamageMult
pub fn water_rads(g: &Gmst, water_rads: f32, swimming: bool) -> f32 {
    if !water_rads.is_finite() {
        return 0.0;
    }
    let setting = if swimming { g.swim_mult } else { g.wade_mult };
    if !setting.is_finite() {
        return 0.0;
    }
    // GECK examples: 0.1 => 1x; 0.5 => 5x; 1.0 => 10x.
    water_rads.max(0.0) * setting.max(0.0) * 10.0
}

/// Return the radiation sickness tier and its Fallout3.esm SPEL EDID.
///
/// The GECK Radiation Levels table defines thresholds at 200, 400, 600, 800,
/// and 1000 rads. Tier zero means no sickness spell. Values are clamped to the
/// 0..=1000 Radiation Rads Actor Value range for this helper. The supplied
/// signature exposes `decay_rate` but has no time/current-rads input for a
/// decay operation; callers must apply the verified executable decay behavior
/// in their actor-update layer. CHOICE: this module does not infer a decay
/// equation from the GMST value alone.
///
/// Source: https://geckwiki.com/index.php/Radiation
/// Source: https://fallout.fandom.com/wiki/Radiation_(Fallout_3)
/// Source: https://fallout-archive.fandom.com/wiki/Radiation_%28Fallout_3%29
pub fn sickness_tier(rads: f32) -> (u8, &'static str) {
    if !rads.is_finite() || rads < 200.0 {
        return (0, "");
    }
    if rads >= 1000.0 {
        (5, "Radiation1000")
    } else if rads >= 800.0 {
        (4, "Radiation800")
    } else if rads >= 600.0 {
        (3, "Radiation600")
    } else if rads >= 400.0 {
        (2, "Radiation400")
    } else {
        (1, "Radiation200")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_real() {
        let g = Gmst::fo3();
        assert_eq!(g.decay_rate, 0.01);
        assert_eq!(g.avoid_level, 50.0);
    }

    #[test]
    fn tier_none_below_200() {
        assert_eq!(sickness_tier(0.0).0, 0);
    }

    #[test]
    fn accumulation_water_and_thresholds() {
        let g = Gmst::fo3();
        // Hand calculation: 4 rads/sec * accumulation 1 * (1 - 25/100)
        // * 2 seconds = 6 rads.
        assert!((rads_gained(&g, 4.0, 25.0, 2.0) - 6.0).abs() < 0.0001);
        assert!((water_rads(&g, 3.0, false) - 3.0).abs() < 0.0001);
        assert!((water_rads(&g, 3.0, true) - 3.0).abs() < 0.0001);
        assert_eq!(sickness_tier(200.0), (1, "Radiation200"));
        assert_eq!(sickness_tier(400.0), (2, "Radiation400"));
        assert_eq!(sickness_tier(600.0), (3, "Radiation600"));
        assert_eq!(sickness_tier(800.0), (4, "Radiation800"));
        assert_eq!(sickness_tier(1000.0), (5, "Radiation1000"));
    }
}
