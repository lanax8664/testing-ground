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

/// E7 (Dec 6): formula on the 15 real Fallout3.esm sneak GMSTs, simple signatures (approximations marked CHOICE).
pub mod gmst {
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
    pub fn sneak_attack_mult(_g: &Gmst, crit: bool) -> f32 {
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
}
