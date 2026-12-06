// fo3_limbs.rs
//! Fallout 3 limb condition and crippled effects.
//!
//! Sources:
//! - GECK Stats List:
//!   https://geckwiki.com/index.php/Stats_List
//! - GECK Actor Value Codes:
//!   https://geckwiki.com/index.php/Actor_Value_Codes
//! - xEdit fopdoc, Fallout 3 Actor Values:
//!   https://tes5edit.github.io/fopdoc/Fallout3/Records/Values/Actor%20Values.html
//! - Fallout 3 manual, pp. 17-18:
//!   https://static.wikia.nocookie.net/fallout/images/b/b3/Fallout_3_Manual.pdf
//! - Crippled Limbs:
//!   https://fallout.fandom.com/wiki/Crippled_Limbs
//!
//! No unverified GMSTs or FormIDs are introduced.
//! Damage arguments represent already-scaled limb condition damage.
//! BPTD-specific multipliers must be supplied by the ESM data layer.

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[repr(u8)]
pub enum ActorValue {
    Perception = 6,
    Endurance = 7,
    SpeedMult = 21,

    // GECK FO3 actor-value codes.
    PerceptionCondition = 25,
    EnduranceCondition = 26,
    LeftAttackCondition = 27,
    RightAttackCondition = 28,
    LeftMobilityCondition = 29,
    RightMobilityCondition = 30,
    BrainCondition = 31,

    MeleeWeapons = 38,
    Unarmed = 45,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum ActorType {
    Humanoid,
    Robot,
    Creature,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[repr(usize)]
pub enum Limb {
    Head = 0,
    Torso = 1,
    LeftArm = 2,
    RightArm = 3,
    LeftLeg = 4,
    RightLeg = 5,
    Brain = 6,
}

impl Limb {
    pub const ALL_HUMANOID: [Limb; 6] = [
        Limb::Head,
        Limb::Torso,
        Limb::LeftArm,
        Limb::RightArm,
        Limb::LeftLeg,
        Limb::RightLeg,
    ];

    pub const ALL: [Limb; 7] = [
        Limb::Head,
        Limb::Torso,
        Limb::LeftArm,
        Limb::RightArm,
        Limb::LeftLeg,
        Limb::RightLeg,
        Limb::Brain,
    ];

    pub const fn actor_value(self) -> ActorValue {
        match self {
            Limb::Head => ActorValue::PerceptionCondition,
            Limb::Torso => ActorValue::EnduranceCondition,
            Limb::LeftArm => ActorValue::LeftAttackCondition,
            Limb::RightArm => ActorValue::RightAttackCondition,
            Limb::LeftLeg => ActorValue::LeftMobilityCondition,
            Limb::RightLeg => ActorValue::RightMobilityCondition,
            Limb::Brain => ActorValue::BrainCondition,
        }
    }
}

/// UNSURE: robot and creature limb mappings are BPTD-specific.
/// Do not assume that every physical part has an independent AV.
pub fn limbs_for(actor_type: ActorType) -> Option<&'static [Limb]> {
    match actor_type {
        ActorType::Humanoid => Some(&Limb::ALL_HUMANOID),
        ActorType::Robot => None,
        ActorType::Creature => None,
    }
}

/// Seven condition channels, each initialized to 100.
#[derive(Clone, Debug, PartialEq)]
pub struct LimbState {
    condition: [f32; 7],
}

impl Default for LimbState {
    fn default() -> Self {
        Self::new()
    }
}

impl LimbState {
    pub const MAX_CONDITION: f32 = 100.0;
    pub const CRIPPLED_AT: f32 = 0.0;

    pub const fn new() -> Self {
        Self {
            condition: [100.0; 7],
        }
    }

    pub fn from_conditions(values: [(Limb, f32); 7]) -> Self {
        let mut state = Self::new();

        for (limb, value) in values {
            state.set_condition(limb, value);
        }

        state
    }

    pub fn condition(&self, limb: Limb) -> f32 {
        self.condition[limb as usize]
    }

    pub fn set_condition(&mut self, limb: Limb, value: f32) {
        self.condition[limb as usize] = clamp_condition(value);
    }

    pub fn is_crippled(&self, limb: Limb) -> bool {
        self.condition(limb) <= Self::CRIPPLED_AT
    }

    pub fn restore_limb(&mut self, limb: Limb) {
        self.set_condition(limb, Self::MAX_CONDITION);
    }

    pub fn restore_all(&mut self) {
        self.condition = [Self::MAX_CONDITION; 7];
    }
}

fn clamp_condition(value: f32) -> f32 {
    if value.is_nan() {
        0.0
    } else {
        value.clamp(0.0, LimbState::MAX_CONDITION)
    }
}

/// Apply already-scaled limb condition damage.
///
/// Source: GECK Stats List; Fallout 3 manual.
/// Condition decreases from 100 to 0.
/// UNSURE: raw weapon damage to limb condition multiplier.
/// That multiplier belongs to the actor's BPTD data.
pub fn apply_limb_damage(
    state: &mut LimbState,
    limb: Limb,
    damage: f32,
) {
    if !damage.is_finite() || damage <= 0.0 {
        return;
    }

    let next = state.condition(limb) - damage;
    state.set_condition(limb, next);
}

/// Zero condition means crippled.
///
/// Source: Fallout 3 manual, V.A.T.S. limb condition description.
pub fn is_crippled(state: &LimbState, limb: Limb) -> bool {
    state.is_crippled(limb)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RepairMethod {
    DoctorsBag,
    Sleep,
    StimpakOnLimb(Limb),
    StimpakGeneral,
}

/// Standard non-Hardcore restoration behavior.
///
/// Sources: Fallout 3 manual and Crippled Limbs.
/// UNSURE: exact general-use Stimpak limb restoration amount.
pub fn repair(state: &mut LimbState, method: RepairMethod) {
    match method {
        RepairMethod::DoctorsBag | RepairMethod::Sleep => {
            state.restore_all();
        }

        RepairMethod::StimpakOnLimb(limb) => {
            state.restore_limb(limb);
        }

        RepairMethod::StimpakGeneral => {
            // UNSURE: exact amount; deliberately not fabricated.
        }
    }
}

/// Numeric cripple effects.
///
/// Verified:
/// - Head: -4 Perception.
///
/// Descriptive effects also documented:
/// - Torso: Endurance-related penalty and increased sensitivity to hits.
/// - Arms: accuracy and melee/unarmed attack damage penalties.
/// - Legs: movement speed penalty.
///
/// UNSURE: exact numeric magnitudes and AV modifiers for those effects.
/// These are omitted instead of inventing multipliers.
pub fn effects(
    state: &LimbState,
    actor_type: ActorType,
) -> Vec<(ActorValue, f32)> {
    let mut result = Vec::new();

    if actor_type == ActorType::Humanoid
        && state.is_crippled(Limb::Head)
    {
        result.push((ActorValue::Perception, -4.0));
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_limb_can_be_crippled() {
        for limb in Limb::ALL {
            let mut state = LimbState::new();

            assert_eq!(state.condition(limb), 100.0);
            assert!(!is_crippled(&state, limb));

            apply_limb_damage(&mut state, limb, 100.0);

            assert_eq!(state.condition(limb), 0.0);
            assert!(is_crippled(&state, limb));
        }
    }

    #[test]
    fn damage_accumulates() {
        let mut state = LimbState::new();

        apply_limb_damage(&mut state, Limb::LeftArm, 25.0);
        apply_limb_damage(&mut state, Limb::LeftArm, 30.0);

        assert_eq!(state.condition(Limb::LeftArm), 45.0);
    }

    #[test]
    fn damage_clamps_at_zero() {
        let mut state = LimbState::new();

        apply_limb_damage(&mut state, Limb::Head, 200.0);

        assert_eq!(state.condition(Limb::Head), 0.0);
        assert!(is_crippled(&state, Limb::Head));
    }

    #[test]
    fn invalid_damage_is_ignored() {
        let mut state = LimbState::new();

        apply_limb_damage(&mut state, Limb::Torso, f32::NAN);
        apply_limb_damage(&mut state, Limb::Torso, f32::INFINITY);
        apply_limb_damage(&mut state, Limb::Torso, -10.0);

        assert_eq!(state.condition(Limb::Torso), 100.0);
    }

    #[test]
    fn crippled_head_reduces_perception_by_four() {
        let mut state = LimbState::new();

        apply_limb_damage(&mut state, Limb::Head, 100.0);

        assert_eq!(
            effects(&state, ActorType::Humanoid),
            vec![(ActorValue::Perception, -4.0)]
        );
    }

    #[test]
    fn healthy_head_has_no_penalty() {
        let state = LimbState::new();

        assert!(effects(&state, ActorType::Humanoid).is_empty());
    }

    #[test]
    fn other_penalty_magnitudes_are_not_guessed() {
        let mut state = LimbState::new();

        for limb in [
            Limb::Torso,
            Limb::LeftArm,
            Limb::RightArm,
            Limb::LeftLeg,
            Limb::RightLeg,
        ] {
            apply_limb_damage(&mut state, limb, 100.0);
        }

        assert!(effects(&state, ActorType::Humanoid).is_empty());
    }

    #[test]
    fn direct_stimpak_repairs_selected_limb() {
        let mut state = LimbState::new();

        apply_limb_damage(&mut state, Limb::LeftLeg, 100.0);
        apply_limb_damage(&mut state, Limb::RightLeg, 100.0);

        repair(
            &mut state,
            RepairMethod::StimpakOnLimb(Limb::LeftLeg),
        );

        assert!(!is_crippled(&state, Limb::LeftLeg));
        assert!(is_crippled(&state, Limb::RightLeg));
    }

    #[test]
    fn doctors_bag_repairs_all_channels() {
        let mut state = LimbState::new();

        for limb in Limb::ALL {
            apply_limb_damage(&mut state, limb, 100.0);
        }

        repair(&mut state, RepairMethod::DoctorsBag);

        for limb in Limb::ALL {
            assert!(!is_crippled(&state, limb));
        }
    }

    #[test]
    fn sleeping_repairs_all_channels() {
        let mut state = LimbState::new();

        apply_limb_damage(&mut state, Limb::Head, 100.0);
        apply_limb_damage(&mut state, Limb::Torso, 100.0);

        repair(&mut state, RepairMethod::Sleep);

        assert!(!is_crippled(&state, Limb::Head));
        assert!(!is_crippled(&state, Limb::Torso));
    }

    #[test]
    fn humanoid_mapping_is_explicit() {
        assert_eq!(
            limbs_for(ActorType::Humanoid),
            Some(&Limb::ALL_HUMANOID[..])
        );
    }

    #[test]
    fn unsupported_bptd_mappings_are_not_guessed() {
        assert_eq!(limbs_for(ActorType::Robot), None);
        assert_eq!(limbs_for(ActorType::Creature), None);
    }

    #[test]
    fn condition_actor_value_codes_match_fo3() {
        assert_eq!(Limb::Head.actor_value() as u8, 25);
        assert_eq!(Limb::Torso.actor_value() as u8, 26);
        assert_eq!(Limb::LeftArm.actor_value() as u8, 27);
        assert_eq!(Limb::RightArm.actor_value() as u8, 28);
        assert_eq!(Limb::LeftLeg.actor_value() as u8, 29);
        assert_eq!(Limb::RightLeg.actor_value() as u8, 30);
        assert_eq!(Limb::Brain.actor_value() as u8, 31);
    }
}
