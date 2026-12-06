//! Fallout 3 stealth/detection helpers.
//!
//! Sources:
//! - GECK Wiki, Category:Detection: https://geckwiki.com/index.php?title=Category:Detection
//! - Fallout 3 Sneak: https://fallout.fandom.com/wiki/Sneak_(Fallout_3)
//! - Fallout 3 manual, Stealth: https://shared.fastly.steamstatic.com/store_item_assets/steam/apps/22300/manuals/fallout3_us_pc_manual.pdf
//! - Fallout 3 Ninja: https://fallout.fandom.com/wiki/Ninja_(Fallout_3)
//! - Fallout 3 Mister Sandman: https://fallout.fandom.com/wiki/Mister_Sandman_(Fallout_3)

/// ESM-verified GMSTs (Fallout3.esm, decoded): fSneakBaseValue -35, fSneakSkillMult 0.5, fSneakActionMult 2,
/// fSneakExteriorDistanceMult 2, fSneakMaxDistance 2500, fSneakSoundLosMult 0.1, fSneakLightMult 1.4,
/// fSneakBootWeightBase 12, fSneakBootWeightMult 0.5, fSneakRunningMult 1.5, fCombatDamageBonusSneakingMult 2,
/// fSneakAmbushNonTargetMod 0. The perception/alert/sleep/combat fields below are UNSURE (names absent from ESM).
/// Verified FO3 detection settings from GECK Wiki's Detection page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SneakSettings {
    /// GMST fSneakBaseValue; GECK Wiki default -35.0.
    pub base_value: f32,
    /// GMST fSneakSkillMult; GECK Wiki default 0.5.
    pub skill_mult: f32,
    /// UNSURE: this GMST name is NOT in Fallout3.esm (checked with fnvtool); value is the helper's guess.
    /// GMST fSneakPerceptionSkillMin; GECK Wiki default 10.0.
    pub perception_skill_min: f32,
    /// UNSURE: this GMST name is NOT in Fallout3.esm (checked with fnvtool); value is the helper's guess.
    /// GMST fSneakPerceptionSkillMax; GECK Wiki default 90.0.
    pub perception_skill_max: f32,
    /// UNSURE: this GMST name is NOT in Fallout3.esm (checked with fnvtool); value is the helper's guess.
    /// GMST fSneakAlertMod; GECK Wiki default 0.2.
    pub alert_mod: f32,
    /// UNSURE: this GMST name is NOT in Fallout3.esm (checked with fnvtool); value is the helper's guess.
    /// GMST fSneakSleepBonus; GECK Wiki default -0.2.
    pub sleep_bonus: f32,
    /// UNSURE: this GMST name is NOT in Fallout3.esm (checked with fnvtool); value is the helper's guess.
    /// GMST fSneakCombatMod; GECK Wiki default -0.4.
    pub combat_mod: f32,
    /// GMST fCombatDamageBonusSneakingMult; documented Fallout 3 value 2.0.
    pub sneak_damage_mult: f32,
}

impl Default for SneakSettings {
    fn default() -> Self {
        Self {
            base_value: -35.0,
            skill_mult: 0.5,
            perception_skill_min: 10.0,
            perception_skill_max: 90.0,
            alert_mod: 0.2,
            sleep_bonus: -0.2,
            combat_mod: -0.4,
            sneak_damage_mult: 2.0,
        }
    }
}

/// Inputs to one detector-versus-target evaluation.
#[derive(Clone, Copy, Debug)]
pub struct DetectionInput {
    pub sneak_skill: f32,
    /// Detector's effective perception skill before state modifiers.
    pub detector_skill: f32,
    /// Sound and visual contributions after engine-side event calculations.
    pub sound_factor: f32,
    pub visual_factor: f32,
    pub target_is_sneaking: bool,
    pub detector_alert: bool,
    pub detector_sleeping: bool,
    pub detector_busy_in_combat: bool,
    /// Active chameleon/Stealth Boy visual multiplier; 1.0 means none.
    /// UNSURE: exact FO3 GMST/effect integration is not independently verified.
    pub stealth_boy_multiplier: f32,
}

impl Default for DetectionInput {
    fn default() -> Self {
        Self {
            sneak_skill: 0.0,
            detector_skill: 50.0,
            sound_factor: 0.0,
            visual_factor: 0.0,
            target_is_sneaking: false,
            detector_alert: false,
            detector_sleeping: false,
            detector_busy_in_combat: false,
            stealth_boy_multiplier: 1.0,
        }
    }
}

/// GECK FO3 equation:
/// `fSneakBaseValue + Sound + Visual + (DetectorSkillFactor - TargetSkillFactor) * fSneakSkillMult`.
/// FO3 target skill is `SneakSkill * IsSneaking`; it has no FNV level or armor penalty.
pub fn detection_value(s: &SneakSettings, input: DetectionInput) -> f32 {
    let mut detector_skill = input.detector_skill
        .clamp(s.perception_skill_min, s.perception_skill_max);
    if input.detector_alert {
        detector_skill *= 1.0 + s.alert_mod;
    }
    if input.detector_sleeping {
        detector_skill *= 1.0 + s.sleep_bonus;
    }
    if input.detector_busy_in_combat {
        detector_skill *= 1.0 + s.combat_mod;
    }
    let target_skill = if input.target_is_sneaking { input.sneak_skill } else { 0.0 };
    s.base_value + input.sound_factor + input.visual_factor * input.stealth_boy_multiplier
        + (detector_skill - target_skill) * s.skill_mult
}

/// Positive detection value means detected. Intermediate caution/alert boundaries
/// are controlled by AI logic; no unsupported numeric boundary is invented here.
pub fn is_detected(value: f32) -> bool {
    value > 0.0
}

/// Base sneak attack is x2 via fCombatDamageBonusSneakingMult.
/// Ninja adds 25% sneak-critical damage for melee/unarmed only. Mister Sandman
/// enables a sleeping human/Ghoul silent-kill interaction; it is not a damage bonus.
pub fn sneak_attack_mult(
    s: &SneakSettings,
    melee_or_unarmed: bool,
    ninja: bool,
    _mister_sandman: bool,
) -> f32 {
    if melee_or_unarmed && ninja { s.sneak_damage_mult * 1.25 } else { s.sneak_damage_mult }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Movement { Still, Walk, Run }

/// Relative movement/action noise helper. FO3 sources confirm equipped weight,
/// movement and Silent Running affect footstep audibility, but do not publish a
/// universal numeric weight-to-noise coefficient.
pub fn noise(equipped_weight: f32, movement: Movement, action_noise: f32, silent_running: bool) -> f32 {
    let movement_noise = if silent_running || movement == Movement::Still {
        0.0
    } else {
        // UNSURE: coefficient is a relative model, not a verified FO3 engine constant.
        equipped_weight.max(0.0) * match movement {
            Movement::Still => 0.0,
            Movement::Walk => 1.0,
            Movement::Run => 1.5,
        }
    };
    movement_noise + action_noise.max(0.0)
}

/// Relative light contribution; caller supplies engine-sampled light level.
/// FO3 sources establish light and movement dependencies, not this exact scale.
pub fn visual_light_factor(light_level: f32, moving: bool, running: bool) -> f32 {
    let movement_factor = if !moving { 1.0 } else if running { 1.21 } else { 1.01 };
    light_level.max(0.0) * movement_factor
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_skill_examples_zero_fifty_hundred() {
        let s = SneakSettings::default();
        for skill in [0.0, 50.0, 100.0] {
            let input = DetectionInput { sneak_skill: skill, detector_skill: 50.0,
                target_is_sneaking: true, ..DetectionInput::default() };
            let expected = -35.0 + (50.0 - skill) * 0.5;
            assert!((detection_value(&s, input) - expected).abs() < 0.0001);
        }
    }

    #[test]
    fn not_sneaking_disables_target_skill() {
        let s = SneakSettings::default();
        let input = DetectionInput { sneak_skill: 100.0, detector_skill: 50.0,
            ..DetectionInput::default() };
        assert!((detection_value(&s, input) - -10.0).abs() < 0.0001);
    }

    #[test]
    fn detection_threshold() {
        assert!(!is_detected(-0.001));
        assert!(!is_detected(0.0));
        assert!(is_detected(0.001));
    }

    #[test]
    fn sneak_attack_perks() {
        let s = SneakSettings::default();
        assert_eq!(sneak_attack_mult(&s, false, false, false), 2.0);
        assert_eq!(sneak_attack_mult(&s, true, true, false), 2.5);
        assert_eq!(sneak_attack_mult(&s, false, true, false), 2.0);
        assert_eq!(sneak_attack_mult(&s, true, false, true), 2.0);
    }

    #[test]
    fn movement_states() {
        assert_eq!(noise(10.0, Movement::Still, 0.0, false), 0.0);
        assert_eq!(noise(10.0, Movement::Walk, 0.0, false), 10.0);
        assert_eq!(noise(10.0, Movement::Run, 0.0, false), 15.0);
        assert_eq!(noise(10.0, Movement::Run, 4.0, true), 4.0);
    }

    #[test]
    fn detector_state_modifiers() {
        let s = SneakSettings::default();
        let base = DetectionInput { detector_skill: 50.0, ..DetectionInput::default() };
        let alert = DetectionInput { detector_alert: true, ..base };
        let sleeping = DetectionInput { detector_sleeping: true, ..base };
        assert!(detection_value(&s, alert) > detection_value(&s, base));
        assert!(detection_value(&s, sleeping) < detection_value(&s, base));
    }
}
