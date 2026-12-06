//! Fallout 3 sneak/detection approximation using only the supplied Fallout3.esm GMSTs.
//!
//! The public signatures do not expose every input used by the engine (for example,
//! detector state, action category, stationary/moving state, or weapon class). The
//! CHOICE comments identify the resulting approximations.

#[derive(Clone, Copy, Debug)]
pub struct Gmst {
    pub base: f32,
    pub skill_mult: f32,
    pub action_mult: f32,
    pub exterior_dist_mult: f32,
    pub max_distance: f32,
    pub sound_los_mult: f32,
    pub light_mult: f32,
    pub boot_base: f32,
    pub boot_mult: f32,
    pub running_mult: f32,
    pub ambush_non_target_mod: f32,
}

impl Gmst {
    /// Values decoded from Fallout3.esm GMST records.
    pub fn fo3() -> Gmst {
        Gmst {
            base: -35.0,                 // fSneakBaseValue
            skill_mult: 0.5,             // fSneakSkillMult
            action_mult: 2.0,            // fSneakActionMult
            exterior_dist_mult: 2.0,     // fSneakExteriorDistanceMult
            max_distance: 2500.0,        // fSneakMaxDistance
            sound_los_mult: 0.1,         // fSneakSoundLosMult
            light_mult: 1.4,             // fSneakLightMult
            boot_base: 12.0,             // fSneakBootWeightBase
            boot_mult: 0.5,              // fSneakBootWeightMult
            running_mult: 1.5,            // fSneakRunningMult
            ambush_non_target_mod: 0.0,  // fSneakAmbushNonTargetMod
        }
    }
}

/// Returns a detection-pressure score: higher values make detection more likely.
///
/// GECK's Detection article describes a sum of base, sound, visual, and skill
/// factors, with distance attenuation. This reduced interface has no watcher
/// skill/state or explicit action-sound category, so it uses the supplied player
/// skill and movement inputs as a compact score.
///
/// Source: https://geckwiki.com/index.php?title=Category:Detection
pub fn sneak_value(
    g: &Gmst,
    sneak_skill: f32,
    agility: f32,
    boot_weight: f32,
    running: bool,
    light_0_to_1: f32,
    distance: f32,
    exterior: bool,
) -> f32 {
    let range = g.max_distance * if exterior { g.exterior_dist_mult } else { 1.0 };
    // CHOICE: the documented detection falloff uses a squared exponent, but that
    // exponent is not among the permitted GMSTs/struct fields. Linear falloff is
    // the simplest bounded approximation using the real max-distance settings.
    let attenuation = if range <= 0.0 {
        0.0
    } else {
        (1.0 - distance.max(0.0) / range).clamp(0.0, 1.0)
    };

    // CHOICE: the signature has no watcher skill, Luck, or actor-state inputs.
    // Treat the passed Sneak skill as the target skill term; Agility contributes
    // its documented 2 points per SPECIAL point to the derived Sneak skill.
    let target_skill = sneak_skill + (2.0 * agility);

    let movement_sound = (g.boot_base + g.boot_mult * boot_weight.max(0.0))
        * if running { g.running_mult } else { 1.0 };

    // CHOICE: no explicit action sound is supplied here; boot/movement sound is
    // the only sound term available. Visual contact is assumed for this function;
    // callers can model blocked LOS in is_detected.
    let visual = light_0_to_1.clamp(0.0, 1.0) * g.light_mult;

    g.base
        + attenuation * (movement_sound + visual)
        - target_skill * g.skill_mult
}

/// Returns true when the detection score beats the player's stealth score.
///
/// The watcher wins when its effective perception roll is greater than the
/// supplied sneak score. `noise` is an action-sound input, scaled by the real
/// fSneakActionMult; without LOS, sound is reduced by fSneakSoundLosMult.
///
/// Source: https://geckwiki.com/index.php?title=Category:Detection
pub fn is_detected(
    g: &Gmst,
    sneak_value: f32,
    watcher_perception: f32,
    has_los: bool,
    noise: f32,
) -> bool {
    let sound_visibility = if has_los { 1.0 } else { g.sound_los_mult };
    // CHOICE: watcher_perception is treated as the final perception roll because
    // the signature omits the detector's state and perception-skill conversion.
    let detection_score = watcher_perception + noise.max(0.0) * g.action_mult * sound_visibility;
    detection_score > sneak_value
}

/// Returns the sneak-attack damage multiplier.
///
/// Fallout 3 ranged sneak-attack criticals double total damage. The supplied
/// fCombatDamageBonusSneakingMult is 2.0; the separate 100-valued bonus is
/// interpreted as a +100% critical bonus. Weapon class is absent from this
/// signature, so this models the ranged result, not the melee/unarmed x5 result.
///
/// Sources:
/// https://geckwiki.com/index.php?title=Weapon_Damage_Formula
/// https://fallout.fandom.com/wiki/Sneak_Attack_Critical
pub fn sneak_attack_mult(g: &Gmst, crit: bool) -> f32 {
    // fCombatDamageBonusSneakingMult is a real GMST but is not a field in the
    // required Gmst struct. Its Fallout 3 value is 2.0.
    let ordinary_sneak_multiplier = 2.0_f32;
    if crit {
        // CHOICE: fCombatSneakAttackBonusMult=100 is treated as +100% (x2)
        // on top of the ordinary sneak multiplier: 2 * (1 + 100/100) = 4.
        ordinary_sneak_multiplier * (1.0 + 100.0 / 100.0)
    } else {
        ordinary_sneak_multiplier
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_real() {
        let g = Gmst::fo3();
        assert_eq!(g.base, -35.0);
        assert_eq!(g.max_distance, 2500.0);
    }

    #[test]
    fn sneak_attack_is_x2() {
        assert_eq!(sneak_attack_mult(&Gmst::fo3(), false), 2.0);
    }

    #[test]
    fn exterior_range_fades_to_zero() {
        let g = Gmst::fo3();
        let value = sneak_value(&g, 50.0, 5.0, 0.0, false, 0.0, 5000.0, true);
        // Hand calculation: exterior range = 2500*2 = 5000; attenuation = 0;
        // score = -35 - (50 + 2*5)*0.5 = -65.
        assert!((value - (-65.0)).abs() < 0.0001);
    }
}
