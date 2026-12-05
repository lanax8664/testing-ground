//! One trigger-pull for a Fallout: New Vegas hitscan weapon.
//!
//! This module deliberately stops at ray generation and item-side accounting.
//! The caller owns ray casting, hit selection, and damage application.

use std::f32::consts::PI;

const SPREAD_DEGREES_PER_UNIT: f32 = 5.955;
const MAX_SAMPLE_ANGLE_DEGREES: f32 = 179.0;

/// Weapon fields needed by one firing event.
///
/// Values that come from WEAP/AMMO/weapon-mod records are copied into this
/// small runtime view by the caller. `condition` is current health / maximum
/// health in the inclusive range 0..=1. Ammo and mod multipliers are already
/// combined from the active ammo and installed mods.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeaponStats {
    /// WEAP DNAM `Min Spread` (not the legacy `Spread` field).
    pub min_spread: f32,
    /// WEAP DNAM `# Projectiles` (for example, shotgun pellets per shot).
    pub projectile_count: u8,
    /// WEAP DNAM `Ammo Use`, consumed once per trigger pull, not per pellet.
    pub ammo_use: u8,
    /// WEAP required Strength value, if present; 0 means no requirement.
    pub required_strength: f32,
    /// WEAP required skill value, if present; 0 means no requirement.
    pub required_skill: f32,
    /// True for GetWeaponAnimType == 4 (one-handed firearm).
    pub one_handed: bool,
    /// Weapon condition fraction, current item health / max item health.
    pub condition: f32,
    /// Combined active-ammo spread multiplier; use 1.0 when unmodified.
    pub ammo_spread_multiplier: f32,
    /// Combined WEAPMOD decrease-spread subtraction (Weapon Mod Bonus A).
    pub mod_spread_decrease: f32,
    /// Combined split-beam multiplier (Weapon Mod Bonus B); use 1.0 normally.
    pub split_beam_spread_multiplier: f32,
    /// Combined active-ammo condition degradation multiplier; use 1.0 normally.
    pub ammo_condition_multiplier: f32,
    /// WEAP override damage-to-weapon multiplier; use 1.0 if absent.
    pub damage_to_weapon_multiplier: f32,
}

impl Default for WeaponStats {
    fn default() -> Self {
        Self {
            min_spread: 0.0,
            projectile_count: 1,
            ammo_use: 1,
            required_strength: 0.0,
            required_skill: 0.0,
            one_handed: false,
            condition: 1.0,
            ammo_spread_multiplier: 1.0,
            mod_spread_decrease: 0.0,
            split_beam_spread_multiplier: 1.0,
            ammo_condition_multiplier: 1.0,
            damage_to_weapon_multiplier: 1.0,
        }
    }
}

/// The firing-relevant snapshot of the actor at the instant of the pull.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShooterState {
    /// World-space forward / aim direction. New Vegas uses Z-up coordinates.
    pub forward: [f32; 3],
    /// Current value of the weapon's associated skill (0..=100).
    pub weapon_skill: f32,
    /// Current Strength actor value.
    pub strength: f32,
    pub aiming: bool,
    pub sneaking: bool,
    pub running: bool,
    pub moving: bool,
    pub left_arm_crippled: bool,
    pub right_arm_crippled: bool,
    /// Player spread formula differs from NPC spread by fNPCMaxGunWobbleAngle.
    pub is_player: bool,
    /// False for NPCs when their weapon form does not have NPCs Use Ammo enabled.
    pub consumes_ammo: bool,
    /// Ammunition currently available to this shooter.
    pub ammo_available: u32,
    /// Modify Aiming Move Speed perk result. Values below 1 cannot reduce
    /// the walking/running penalty further, per the GECK formula notes.
    pub aiming_move_speed_multiplier: f32,
    /// Optional result after the Calculate Gun Spread perk entry point. When
    /// Some, it replaces the pre-perk PlayerSpread; this lets the perk system
    /// preserve arbitrary native perk effects without embedding perks here.
    pub calculated_player_spread: Option<f32>,
    /// Other perk-side durability modifier (for example Raul's maintenance).
    pub condition_loss_multiplier: f32,
}

impl Default for ShooterState {
    fn default() -> Self {
        Self {
            forward: [0.0, 1.0, 0.0],
            weapon_skill: 0.0,
            strength: 10.0,
            aiming: false,
            sneaking: false,
            running: false,
            moving: false,
            left_arm_crippled: false,
            right_arm_crippled: false,
            is_player: true,
            consumes_ammo: true,
            ammo_available: u32::MAX,
            aiming_move_speed_multiplier: 1.0,
            calculated_player_spread: None,
            condition_loss_multiplier: 1.0,
        }
    }
}

/// Output of one trigger pull. `condition_loss` is in item-health points.
#[derive(Debug, Clone, PartialEq)]
pub struct FireResult {
    pub rays: Vec<[f32; 3]>,
    pub ammo_used: u32,
    pub condition_loss: f32,
    pub jammed: bool,
    /// Maximum sampled angular deviation, in degrees, before per-ray RNG.
    pub max_deviation_degrees: f32,
}

impl Default for FireResult {
    fn default() -> Self {
        Self {
            rays: Vec::new(),
            ammo_used: 0,
            condition_loss: 0.0,
            jammed: false,
            max_deviation_degrees: 0.0,
        }
    }
}

/// Fire one hitscan trigger pull.
///
/// `gmst` reads the active GMST table (the caller should chain the QPK and
/// GMS1 sources). Missing settings use the vanilla defaults documented by
/// GECK; `fNPCMaxGunWobbleAngle` has an unverified zero fallback. `rng` must
/// return uniform samples in [0, 1); out-of-range and non-finite samples are
/// sanitized to that interval.
pub fn fire(
    weapon: &WeaponStats,
    shooter: &ShooterState,
    gmst: &dyn Fn(&str) -> Option<f32>,
    rng: &mut dyn FnMut() -> f32,
) -> FireResult {
    let mut result = FireResult::default();
    let condition = finite_or(weapon.condition, 0.0).clamp(0.0, 1.0);
    if condition <= 0.0 || weapon.projectile_count == 0 {
        return result;
    }

    let ammo_cost = if shooter.consumes_ammo {
        u32::from(weapon.ammo_use)
    } else {
        0
    };
    if ammo_cost > shooter.ammo_available {
        return result;
    }

    let jam_chance = jam_chance(condition, gmst);
    if jam_chance > 0.0 && unit_sample(rng) < jam_chance {
        result.jammed = true;
        return result;
    }

    let player_spread = shooter.calculated_player_spread.unwrap_or_else(|| {
        calculate_player_spread(weapon, shooter, gmst)
    });
    let weapon_spread = finite_or(weapon.min_spread, 0.0)
        - finite_or(weapon.mod_spread_decrease, 0.0);
    let weapon_angle_units = 0.0125 * weapon_spread * weapon_spread + 0.125 * weapon_spread;
    let mut total_spread_units = (finite_or(player_spread, 0.0) + weapon_angle_units)
        * finite_or(weapon.ammo_spread_multiplier, 1.0)
        * finite_or(weapon.split_beam_spread_multiplier, 1.0);

    if !shooter.is_player {
        total_spread_units *= 1.0 + setting(gmst, "fNPCMaxGunWobbleAngle", 0.0).max(0.0);
    }
    let max_angle = (total_spread_units * SPREAD_DEGREES_PER_UNIT)
        .max(0.0)
        .min(MAX_SAMPLE_ANGLE_DEGREES);
    result.max_deviation_degrees = max_angle;

    let direction = normalize_or(shooter.forward, [0.0, 1.0, 0.0]);
    let projectile_count = usize::from(weapon.projectile_count);
    result.rays.reserve(projectile_count);
    for _ in 0..projectile_count {
        result.rays.push(sample_ray(direction, max_angle, rng));
    }

    result.ammo_used = ammo_cost;
    result.condition_loss = (setting(gmst, "fDamageToWeaponValue", 0.2)
        * finite_or(weapon.damage_to_weapon_multiplier, 1.0)
        * finite_or(weapon.ammo_condition_multiplier, 1.0)
        * finite_or(shooter.condition_loss_multiplier, 1.0))
        .max(0.0);
    result
}

/// Calculate the New Vegas PlayerSpread before the Calculate Gun Spread perk
/// entry point. The legacy fGunSpread* formula is intentionally not used.
pub fn calculate_player_spread(
    weapon: &WeaponStats,
    shooter: &ShooterState,
    gmst: &dyn Fn(&str) -> Option<f32>,
) -> f32 {
    let unaimed = setting(gmst, "fUnaimedSpreadPenalty", 0.2)
        * if shooter.aiming { 0.0 } else { 1.0 };
    let movement_penalty = if !shooter.moving {
        0.0
    } else if shooter.running {
        setting(gmst, "fRunningSpreadPenalty", 0.2)
    } else {
        setting(gmst, "fWalkingSpreadPenalty", 0.1)
    };
    let move_divisor = finite_or(shooter.aiming_move_speed_multiplier, 1.0).max(1.0);
    let standing = setting(gmst, "fStandingSpreadPenalty", 0.1)
        * if shooter.sneaking { 0.0 } else { 1.0 };

    let arms = if weapon.one_handed {
        if shooter.left_arm_crippled && shooter.right_arm_crippled {
            setting(gmst, "fCrippledArms1HSpreadPenalty", 0.4)
        } else if shooter.right_arm_crippled {
            setting(gmst, "fCrippledArm1HSpreadPenalty", 0.2)
        } else {
            0.0
        }
    } else if shooter.left_arm_crippled && shooter.right_arm_crippled {
        setting(gmst, "fCrippledArms2HSpreadPenalty", 0.6)
    } else if shooter.left_arm_crippled || shooter.right_arm_crippled {
        setting(gmst, "fCrippledArm2HSpreadPenalty", 0.4)
    } else {
        0.0
    };

    let str_deficit = (finite_or(weapon.required_strength, 0.0)
        - finite_or(shooter.strength, 0.0).min(10.0))
        .max(0.0);
    let strength_penalty = str_deficit * setting(gmst, "fWeapStrengthReqPenalty", 0.025);

    // Vanilla FNV uses fWeapStrengthReqPenalty in this skill-requirement
    // term too; fWeapSkillReqPenalty is present but does not drive this term.
    let skill_deficit = (finite_or(weapon.required_skill, 0.0)
        - finite_or(shooter.weapon_skill, 0.0).min(100.0))
        .max(0.0);
    let skill_penalty = skill_deficit
        * 0.1
        * setting(gmst, "fWeapStrengthReqPenalty", 0.025);

    let skill_multiplier = 1.0
        - setting(gmst, "fWobbleToSkillConversion", 0.5)
            * finite_or(shooter.weapon_skill, 0.0).clamp(0.0, 100.0)
            / 100.0;
    let unbounded = skill_multiplier
        * (unaimed + movement_penalty / move_divisor + standing + arms
            + skill_penalty + strength_penalty);
    unbounded.max(setting(gmst, "fMinGunSpreadValue", 0.01))
}

fn jam_chance(condition: f32, gmst: &dyn Fn(&str) -> Option<f32>) -> f32 {
    // The tenth bucket includes exactly 100%; at an exact 10% boundary the
    // higher bucket is selected (0..10%, 10..20%, ...).
    let bucket = ((condition * 10.0).floor() as usize).min(9) + 1;
    let name = match bucket {
        1 => "fWeaponConditionJam1",
        2 => "fWeaponConditionJam2",
        3 => "fWeaponConditionJam3",
        4 => "fWeaponConditionJam4",
        5 => "fWeaponConditionJam5",
        6 => "fWeaponConditionJam6",
        7 => "fWeaponConditionJam7",
        8 => "fWeaponConditionJam8",
        9 => "fWeaponConditionJam9",
        _ => "fWeaponConditionJam10",
    };
    setting(gmst, name, 0.0).clamp(0.0, 1.0)
}

fn setting(gmst: &dyn Fn(&str) -> Option<f32>, name: &str, default: f32) -> f32 {
    gmst(name).filter(|value| value.is_finite()).unwrap_or(default)
}

fn finite_or(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

fn unit_sample(rng: &mut dyn FnMut() -> f32) -> f32 {
    finite_or(rng(), 0.0).clamp(0.0, 0.999_999_94)
}

fn sample_ray(forward: [f32; 3], max_degrees: f32, rng: &mut dyn FnMut() -> f32) -> [f32; 3] {
    if max_degrees <= 0.0 {
        return forward;
    }
    // A uniform solid-angle sample inside a cone. The native engine's exact
    // random-angle distribution has not yet been confirmed against nv-rs.
    let radial = unit_sample(rng);
    let azimuth = unit_sample(rng) * (2.0 * PI);
    let max_radians = max_degrees * (PI / 180.0);
    let cos_theta = 1.0 - radial * (1.0 - max_radians.cos());
    let sin_theta = (1.0 - cos_theta * cos_theta).max(0.0).sqrt();

    // Fallout world coordinates are Z-up. Use Y as a fallback reference for
    // near-vertical forward vectors so the basis remains well-conditioned.
    let reference_up = if forward[2].abs() > 0.999 { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] };
    let right = normalize_or(cross(forward, reference_up), [1.0, 0.0, 0.0]);
    let up = normalize_or(cross(right, forward), reference_up);
    let lateral = [
        right[0] * azimuth.cos() + up[0] * azimuth.sin(),
        right[1] * azimuth.cos() + up[1] * azimuth.sin(),
        right[2] * azimuth.cos() + up[2] * azimuth.sin(),
    ];
    normalize_or(
        [
            forward[0] * cos_theta + lateral[0] * sin_theta,
            forward[1] * cos_theta + lateral[1] * sin_theta,
            forward[2] * cos_theta + lateral[2] * sin_theta,
        ],
        forward,
    )
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize_or(v: [f32; 3], fallback: [f32; 3]) -> [f32; 3] {
    let length_sq = v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    if !length_sq.is_finite() || length_sq <= 1.0e-20 {
        return fallback;
    }
    let inv = length_sq.sqrt().recip();
    [v[0] * inv, v[1] * inv, v[2] * inv]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_gmst(_: &str) -> Option<f32> { None }

    fn fixed_gmst(name: &str) -> Option<f32> {
        match name {
            "fUnaimedSpreadPenalty" => Some(0.2),
            "fRunningSpreadPenalty" => Some(0.2),
            "fStandingSpreadPenalty" => Some(0.1),
            "fWalkingSpreadPenalty" => Some(0.1),
            "fCrippledArm1HSpreadPenalty" => Some(0.2),
            "fCrippledArm2HSpreadPenalty" => Some(0.4),
            "fCrippledArms1HSpreadPenalty" => Some(0.4),
            "fCrippledArms2HSpreadPenalty" => Some(0.6),
            "fWobbleToSkillConversion" => Some(0.5),
            "fMinGunSpreadValue" => Some(0.01),
            "fWeapStrengthReqPenalty" => Some(0.025),
            "fDamageToWeaponValue" => Some(0.2),
            "fWeaponConditionJam1" => Some(0.0),
            "fWeaponConditionJam2" => Some(0.0),
            "fWeaponConditionJam3" => Some(0.0),
            "fWeaponConditionJam4" => Some(0.0),
            "fWeaponConditionJam5" => Some(0.0),
            "fWeaponConditionJam6" => Some(0.0),
            "fWeaponConditionJam7" => Some(0.0),
            "fWeaponConditionJam8" => Some(0.0),
            "fWeaponConditionJam9" => Some(0.0),
            "fWeaponConditionJam10" => Some(0.0),
            _ => None,
        }
    }

    #[test]
    fn one_trigger_consumes_once_and_emits_all_pellets() {
        let weapon = WeaponStats { projectile_count: 7, ammo_use: 2, min_spread: 0.0, ..WeaponStats::default() };
        let shooter = ShooterState {
            ammo_available: 5,
            calculated_player_spread: Some(0.0),
            ..ShooterState::default()
        };
        let mut samples = [0.25, 0.75].into_iter().cycle();
        let mut rng = || samples.next().unwrap();
        let out = fire(&weapon, &shooter, &fixed_gmst, &mut rng);
        assert_eq!(out.rays.len(), 7);
        assert_eq!(out.ammo_used, 2);
        assert!((out.condition_loss - 0.2).abs() < 0.0001);
        assert!(!out.jammed);
        assert!(out.rays.iter().all(|ray| *ray == [0.0, 1.0, 0.0]));
    }

    #[test]
    fn insufficient_ammo_and_broken_weapon_do_not_consume_or_damage() {
        let weapon = WeaponStats { ammo_use: 2, ..WeaponStats::default() };
        let shooter = ShooterState { ammo_available: 1, ..ShooterState::default() };
        let mut rng = || 0.5;
        let out = fire(&weapon, &shooter, &fixed_gmst, &mut rng);
        assert_eq!(out, FireResult::default());

        let broken = WeaponStats { condition: 0.0, ..WeaponStats::default() };
        let out = fire(&broken, &ShooterState::default(), &fixed_gmst, &mut rng);
        assert_eq!(out, FireResult::default());
    }

    #[test]
    fn jam_check_uses_firing_table_and_prevents_shot_consumption() {
        let gmst = |name: &str| match name {
            "fWeaponConditionJam8" => Some(1.0),
            "fDamageToWeaponValue" => Some(0.2),
            _ => fixed_gmst(name),
        };
        let weapon = WeaponStats { condition: 0.75, ..WeaponStats::default() };
        let shooter = ShooterState { ammo_available: 10, ..ShooterState::default() };
        let mut rng = || 0.0;
        let out = fire(&weapon, &shooter, &gmst, &mut rng);
        assert!(out.jammed);
        assert!(out.rays.is_empty());
        assert_eq!(out.ammo_used, 0);
        assert_eq!(out.condition_loss, 0.0);
    }

    #[test]
    fn new_vegas_spread_obeys_skill_aim_motion_and_crippled_arm_inputs() {
        let weapon = WeaponStats { one_handed: true, required_strength: 8.0, required_skill: 75.0, ..WeaponStats::default() };
        let baseline = ShooterState { weapon_skill: 50.0, strength: 5.0, ..ShooterState::default() };
        let base = calculate_player_spread(&weapon, &baseline, &fixed_gmst);
        let steady = ShooterState {
            weapon_skill: 100.0,
            strength: 10.0,
            aiming: true,
            sneaking: true,
            ..ShooterState::default()
        };
        let steady_spread = calculate_player_spread(&weapon, &steady, &fixed_gmst);
        assert!(steady_spread < base);

        let crippled = ShooterState { right_arm_crippled: true, ..steady };
        assert!(calculate_player_spread(&weapon, &crippled, &fixed_gmst) > steady_spread);
    }

    #[test]
    fn generated_rays_are_normalized_and_inside_the_cone() {
        let forward = [0.0, 1.0, 0.0];
        let mut samples = [0.999, 0.25].into_iter();
        let mut rng = || samples.next().unwrap_or(0.5);
        let ray = sample_ray(forward, 20.0, &mut rng);
        let length = (ray[0] * ray[0] + ray[1] * ray[1] + ray[2] * ray[2]).sqrt();
        let cosine = ray[1] / length;
        assert!((length - 1.0).abs() < 0.0001);
        assert!(cosine >= (20.0f32.to_radians()).cos() - 0.0001);
    }

    #[test]
    fn gmst_defaults_are_used_and_missing_reload_jam_gmst_is_not_consulted() {
        let weapon = WeaponStats { min_spread: 1.0, ..WeaponStats::default() };
        let shooter = ShooterState { weapon_skill: 0.0, ..ShooterState::default() };
        let mut rng = || 0.5;
        let out = fire(&weapon, &shooter, &empty_gmst, &mut rng);
        assert_eq!(out.ammo_used, 1);
        assert_eq!(out.condition_loss, 0.2);
        assert!(out.max_deviation_degrees > 0.0);
    }
}
