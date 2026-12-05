//! Deterministic combat-intent adapter for the game crate.
//!
//! The executable does not run a flat distance/health if-chain: CombatController
//! advances a CombatPlanner plan and installs concrete CombatProcedure objects.
//! This module is deliberately the small, pure boundary between the game-data /
//! world-query layer and those intents. The caller supplies already-resolved
//! target, threat, cover, weapon-score, CSTY and GMST data; pathfinding, faction
//! hostility, group-strength calculation and weapon candidate scoring remain
//! the caller's responsibility.
//!
//! Native anchors (FalloutNV.exe 1.4.0.525):
//! - CombatController::Update               0x0097DA50
//! - CombatPlanner::CreatePlan              0x00994BD0
//! - CombatState::UpdatePeriodicData        0x00998A50
//! - CombatState::FindBestCoverLocation     0x0099B8E0
//! - CombatState::FindBetterWeapon          0x0099F6D0
//! - CombatController::SetActionProcedure   0x00980110
//! - CombatController::SetMovementProcedure 0x009801B0
//!
//! CombatStyle numeric traits are supplied as decoded values. The IDs below
//! are the JIP/GECK numeric-trait IDs, not byte offsets in a CSTY record.

/// GECK actor-value index for Aggression (`actor_values.rs`, name table entry 0).
pub const AV_AGGRESSION: usize = 0;
/// GECK actor-value index for Confidence (`actor_values.rs`, name table entry 1).
pub const AV_CONFIDENCE: usize = 1;

pub const CSTY_COVER_SEARCH_RADIUS: u8 = 0;
pub const CSTY_TAKE_COVER_CHANCE: u8 = 1;
pub const CSTY_COVER_WAIT_MIN: u8 = 2;
pub const CSTY_COVER_WAIT_MAX: u8 = 3;
pub const CSTY_WAIT_TO_FIRE_MIN: u8 = 4;
pub const CSTY_WAIT_TO_FIRE_MAX: u8 = 5;
pub const CSTY_FIRE_TIMER_MIN: u8 = 6;
pub const CSTY_FIRE_TIMER_MAX: u8 = 7;
pub const CSTY_RANGED_RANGE_MULT_MIN: u8 = 8;
pub const CSTY_WEAPON_RESTRICTIONS: u8 = 9;
pub const CSTY_RANGED_RANGE_MULT_MAX: u8 = 10;
pub const CSTY_COMBAT_RADIUS: u8 = 12;
pub const CSTY_MELEE_ATTACK_CHANCE: u8 = 26;
pub const CSTY_HOLD_TIMER_MIN: u8 = 38;
pub const CSTY_HOLD_TIMER_MAX: u8 = 39;

const COVER_DECISION_INTERVAL_SECONDS: f32 = 10.0;
const CONFIDENCE_GMSTS: [&str; 5] = [
    "fConfidenceCowardly",
    "fConfidenceCautious",
    "fConfidenceAverage",
    "fConfidenceBrave",
    "fConfidenceFoolhardy",
];

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CombatIntent {
    Idle,
    /// A world-space destination. The movement/pathing system still resolves a path.
    Approach([f32; 3]),
    Attack(u32),
    /// The point to flee away from (normally the current target's position).
    Flee([f32; 3]),
    TakeCover([f32; 3]),
    Reload,
    /// The inventory/equipment layer selects the weapon already scored in the context.
    SwitchWeapon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeaponKind {
    Melee,
    Ranged,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WeaponRestriction {
    None,
    MeleeOnly,
    RangedOnly,
    /// Retains an out-of-range/unknown CSTY numeric value without silently allowing it.
    Invalid,
}

impl WeaponRestriction {
    /// Decode CSTY numeric trait 9: 0 = unrestricted, 1 = melee, 2 = ranged.
    pub fn from_csty_value(value: f32) -> Self {
        if !value.is_finite() {
            return Self::Invalid;
        }
        match value as i32 {
            0 if value == 0.0 => Self::None,
            1 if value == 1.0 => Self::MeleeOnly,
            2 if value == 2.0 => Self::RangedOnly,
            _ => Self::Invalid,
        }
    }

    fn allows(self, kind: WeaponKind) -> bool {
        match self {
            Self::None => true,
            Self::MeleeOnly => kind == WeaponKind::Melee,
            Self::RangedOnly => kind == WeaponKind::Ranged,
            Self::Invalid => false,
        }
    }
}

/// Relevant decoded CSTY values. Percent traits use the record's 0..=100 scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CombatStyle {
    pub cover_search_radius: f32,
    pub take_cover_chance_percent: f32,
    pub cover_wait_min: f32,
    pub cover_wait_max: f32,
    pub wait_to_fire_min: f32,
    pub wait_to_fire_max: f32,
    pub fire_timer_min: f32,
    pub fire_timer_max: f32,
    pub ranged_range_mult_min: f32,
    pub ranged_range_mult_max: f32,
    pub weapon_restriction: WeaponRestriction,
    pub combat_radius: f32,
    pub melee_attack_chance_percent: f32,
    pub hold_timer_min: f32,
    pub hold_timer_max: f32,
    /// GECK Combat Style checkbox: use personal rather than group survival.
    pub flee_based_on_personal_survival: bool,
}

impl CombatStyle {
    /// Neutral values for tests/tools that do not yet have a decoded CSTY record.
    /// Production callers should populate every field from the actor's actual CSTY.
    pub const fn neutral() -> Self {
        Self {
            cover_search_radius: 0.0,
            take_cover_chance_percent: 0.0,
            cover_wait_min: 0.0,
            cover_wait_max: 0.0,
            wait_to_fire_min: 0.0,
            wait_to_fire_max: 0.0,
            fire_timer_min: 0.0,
            fire_timer_max: 0.0,
            ranged_range_mult_min: 1.0,
            ranged_range_mult_max: 1.0,
            weapon_restriction: WeaponRestriction::None,
            combat_radius: 0.0,
            melee_attack_chance_percent: 100.0,
            hold_timer_min: 0.0,
            hold_timer_max: 0.0,
            flee_based_on_personal_survival: false,
        }
    }
}

/// Caller-provided random samples. Each value is normalized to [0, 1].
/// This keeps the game crate deterministic and leaves the executable-compatible
/// random-number generator in the host layer where it can be reproduced/tested.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CombatRolls {
    pub confidence_modifier: f32,
    pub flee_interval: f32,
    pub cover: f32,
    pub attack: f32,
    pub timer: f32,
}

impl CombatRolls {
    pub const fn midpoint() -> Self {
        Self {
            confidence_modifier: 0.5,
            flee_interval: 0.5,
            cover: 0.5,
            attack: 0.5,
            timer: 0.5,
        }
    }
}

/// Per-actor timers/state retained between calls to `combat_tick`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CombatActor {
    initialized: bool,
    confidence_modifier: Option<f32>,
    flee_check_remaining: f32,
    cover_check_remaining: f32,
    weapon_search_remaining: f32,
    attack_remaining: f32,
    wait_to_fire_remaining: f32,
    cover_wait_remaining: f32,
    was_line_of_sight: bool,
    weapon_search_has_run: bool,
}

impl CombatActor {
    pub const fn new() -> Self {
        Self {
            initialized: false,
            confidence_modifier: None,
            flee_check_remaining: 0.0,
            cover_check_remaining: 0.0,
            weapon_search_remaining: 0.0,
            attack_remaining: 0.0,
            wait_to_fire_remaining: 0.0,
            cover_wait_remaining: 0.0,
            was_line_of_sight: false,
            weapon_search_has_run: false,
        }
    }
}

impl Default for CombatActor {
    fn default() -> Self { Self::new() }
}

/// Snapshot needed for one deterministic decision step.
///
/// `may_attack_target` is resolved by the caller from faction/hostility and the
/// actor's Aggression AV; the native planner also has faction, group, detection,
/// combat-target and world-state inputs that are intentionally not guessed here.
/// `group_threat_ratio` / `personal_threat_ratio` are the ratios calculated by
/// the host's combat-strength model, not raw health percentages.
pub struct CombatContext<'a> {
    pub actor_position: [f32; 3],
    pub target: Option<u32>,
    pub target_position: Option<[f32; 3]>,
    pub distance_to_target: f32,
    pub distance_from_combat_origin: f32,
    pub line_of_sight: bool,
    pub health_percent: f32,
    pub has_taken_damage_since_combat: bool,
    pub group_threat_ratio: f32,
    pub personal_threat_ratio: f32,
    pub actor_aggression: f32,
    /// Confidence AV category: 0 Cowardly, 1 Cautious, 2 Average, 3 Brave, 4 Foolhardy.
    pub actor_confidence: f32,
    pub may_attack_target: bool,
    pub weapon_kind: Option<WeaponKind>,
    pub weapon_min_range: f32,
    pub weapon_max_range: f32,
    pub ammo_in_clip: u32,
    pub reserve_ammo: u32,
    pub current_weapon_score: f32,
    pub best_weapon_score: Option<f32>,
    pub best_weapon_kind: Option<WeaponKind>,
    pub cover_position: Option<[f32; 3]>,
    pub cover_distance: f32,
    pub already_in_cover: bool,
    pub style: &'a CombatStyle,
    pub gmst: &'a dyn Fn(&str) -> Option<f32>,
    pub rolls: CombatRolls,
}

/// Advance one actor's combat decision state and return at most one intent.
///
/// Timers are actor-owned, `dt` is seconds, and all stochastic choices come from
/// `ctx.rolls`. Missing GMSTs do not get replaced with invented defaults: the
/// corresponding periodic behavior is disabled until the caller supplies them.
pub fn combat_tick(actor: &mut CombatActor, ctx: &CombatContext<'_>, dt: f32) -> CombatIntent {
    let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
    if !actor.initialized {
        initialize_actor(actor, ctx);
    } else {
        tick_timer(&mut actor.flee_check_remaining, dt);
        tick_timer(&mut actor.cover_check_remaining, dt);
        tick_timer(&mut actor.weapon_search_remaining, dt);
        tick_timer(&mut actor.attack_remaining, dt);
        if !ctx.line_of_sight {
            actor.was_line_of_sight = false;
            actor.wait_to_fire_remaining = 0.0;
        } else if !actor.was_line_of_sight {
            actor.wait_to_fire_remaining = range(
                ctx.style.wait_to_fire_min,
                ctx.style.wait_to_fire_max,
                ctx.rolls.timer,
            );
            actor.was_line_of_sight = true;
        } else {
            tick_timer(&mut actor.wait_to_fire_remaining, dt);
        }
        if ctx.already_in_cover {
            tick_timer(&mut actor.cover_wait_remaining, dt);
        }
    }

    if ctx.target.is_none() || ctx.target_position.is_none() || ctx.health_percent <= 0.0 {
        return CombatIntent::Idle;
    }
    let target_id = ctx.target.unwrap();
    let target_position = ctx.target_position.unwrap();

    // A combat actor whose Confidence check succeeds can enter the native flee
    // behavior. GECK documents the damage gate, confidence thresholds and timer.
    if actor.flee_check_remaining <= 0.0 {
        let period = gmst(ctx, "fCombatThreatRatioUpdateTime");
        actor.flee_check_remaining = period
            .map(|seconds| seconds.max(0.0) * unit(ctx.rolls.flee_interval))
            .unwrap_or(f32::INFINITY);
        if ctx.has_taken_damage_since_combat && ctx.actor_aggression.round() < 3.0 {
            if let Some(threshold) = confidence_threshold(ctx) {
                let ratio = if ctx.style.flee_based_on_personal_survival {
                    ctx.personal_threat_ratio
                } else {
                    ctx.group_threat_ratio
                };
                if let Some(modifier) = actor.confidence_modifier {
                    if ratio.is_finite() && ratio < threshold + modifier {
                        return CombatIntent::Flee(target_position);
                    }
                }
            }
        }
    }

    // The native weapon search is periodic and scores inventory candidates using
    // damage, range, ammo and reachability. This boundary receives the scored best
    // candidate; it does not pretend a simple DPS comparison is the native scorer.
    if actor.weapon_search_remaining <= 0.0 {
        let disarmed = ctx.weapon_kind.is_none();
        let period_name = if disarmed && !actor.weapon_search_has_run {
            "fCombatDisarmedFindBetterWeaponInitialTime"
        } else if disarmed {
            "fCombatDisarmedFindBetterWeaponTime"
        } else {
            "fCombatFindBetterWeaponTime"
        };
        actor.weapon_search_remaining = gmst(ctx, period_name)
            .map(|seconds| seconds.max(0.0))
            .unwrap_or(f32::INFINITY);
        actor.weapon_search_has_run = true;
        if let (Some(best_score), Some(best_kind)) = (ctx.best_weapon_score, ctx.best_weapon_kind) {
            let current_allowed = ctx.weapon_kind
                .map(|kind| ctx.style.weapon_restriction.allows(kind))
                .unwrap_or(false);
            let best_allowed = ctx.style.weapon_restriction.allows(best_kind);
            let score_is_better = best_score.is_finite()
                && (!ctx.current_weapon_score.is_finite()
                    || best_score > ctx.current_weapon_score);
            if best_allowed && (!current_allowed || score_is_better) {
                return CombatIntent::SwitchWeapon;
            }
        }
    }

    // Automatic reload is represented only when the current ranged weapon has
    // no loaded rounds but matching reserve ammunition exists. Ammo compatibility
    // and reload-animation gates are resolved by the equipment/animation layer.
    if ctx.weapon_kind == Some(WeaponKind::Ranged)
        && ctx.ammo_in_clip == 0
        && ctx.reserve_ammo > 0
    {
        return CombatIntent::Reload;
    }

    if ctx.already_in_cover && actor.cover_wait_remaining > 0.0 {
        return CombatIntent::Idle;
    }

    // Cover chance is sampled on the documented ten-second cadence. The cover
    // position itself must come from the native-equivalent pathing/cover query.
    if actor.cover_check_remaining <= 0.0 {
        actor.cover_check_remaining = COVER_DECISION_INTERVAL_SECONDS;
        let chance = finite_nonnegative(ctx.style.take_cover_chance_percent).min(100.0);
        let cover_is_near = ctx.cover_distance.is_finite()
            && ctx.cover_distance <= finite_nonnegative(ctx.style.cover_search_radius);
        if ctx.line_of_sight
            && !ctx.already_in_cover
            && cover_is_near
            && ctx.cover_position.is_some()
            && unit(ctx.rolls.cover) * 100.0 < chance
        {
            actor.cover_wait_remaining = range(
                ctx.style.cover_wait_min,
                ctx.style.cover_wait_max,
                ctx.rolls.timer,
            );
            return CombatIntent::TakeCover(ctx.cover_position.unwrap());
        }
    }

    if !ctx.may_attack_target {
        return CombatIntent::Idle;
    }

    if ctx.distance_from_combat_origin.is_finite()
        && ctx.style.combat_radius > 0.0
        && ctx.distance_from_combat_origin > ctx.style.combat_radius
    {
        return CombatIntent::Idle;
    }

    if !ctx.line_of_sight {
        return CombatIntent::Approach(target_position);
    }

    let Some(kind) = ctx.weapon_kind else {
        return CombatIntent::Idle;
    };
    if !ctx.style.weapon_restriction.allows(kind) {
        return CombatIntent::Idle;
    }

    let max_range = if kind == WeaponKind::Ranged {
        finite_nonnegative(ctx.weapon_max_range)
            * finite_nonnegative(ctx.style.ranged_range_mult_max)
    } else {
        finite_nonnegative(ctx.weapon_max_range)
    };
    let min_range = if kind == WeaponKind::Ranged {
        finite_nonnegative(ctx.weapon_min_range)
            * finite_nonnegative(ctx.style.ranged_range_mult_min)
    } else {
        0.0
    };
    if !ctx.distance_to_target.is_finite() || ctx.distance_to_target > max_range {
        return CombatIntent::Approach(point_at_range(
            ctx.actor_position,
            target_position,
            max_range,
        ));
    }
    if kind == WeaponKind::Ranged
        && ctx.distance_to_target < min_range
        && min_range > 0.0
    {
        return CombatIntent::Approach(point_at_range(
            ctx.actor_position,
            target_position,
            min_range,
        ));
    }

    if actor.wait_to_fire_remaining > 0.0 || actor.attack_remaining > 0.0 {
        return CombatIntent::Idle;
    }

    if kind == WeaponKind::Melee {
        let chance = finite_nonnegative(ctx.style.melee_attack_chance_percent).min(100.0);
        actor.attack_remaining = range(
            ctx.style.hold_timer_min,
            ctx.style.hold_timer_max,
            ctx.rolls.timer,
        );
        if unit(ctx.rolls.attack) * 100.0 >= chance {
            return CombatIntent::Idle;
        }
    } else {
        actor.attack_remaining = range(
            ctx.style.fire_timer_min,
            ctx.style.fire_timer_max,
            ctx.rolls.timer,
        );
    }
    CombatIntent::Attack(target_id)
}

fn initialize_actor(actor: &mut CombatActor, ctx: &CombatContext<'_>) {
    actor.initialized = true;
    let confidence_min = gmst(ctx, "fCombatConfidenceModifierMin");
    let confidence_max = gmst(ctx, "fCombatConfidenceModifierMax");
    actor.confidence_modifier = match (confidence_min, confidence_max) {
        (Some(min), Some(max)) if min.is_finite() && max.is_finite() => {
            Some(min + (max - min) * unit(ctx.rolls.confidence_modifier))
        }
        _ => None,
    };
    actor.flee_check_remaining = gmst(ctx, "fCombatThreatRatioUpdateTime")
        .map(|seconds| seconds.max(0.0) * unit(ctx.rolls.flee_interval))
        .unwrap_or(f32::INFINITY);
    actor.cover_check_remaining = COVER_DECISION_INTERVAL_SECONDS;
    let weapon_period = if ctx.weapon_kind.is_none() {
        "fCombatDisarmedFindBetterWeaponInitialTime"
    } else {
        "fCombatFindBetterWeaponTime"
    };
    actor.weapon_search_remaining = gmst(ctx, weapon_period)
        .map(|seconds| seconds.max(0.0))
        .unwrap_or(f32::INFINITY);
    // The initial/disarmed delay is now armed; subsequent checks use the repeat interval.
    actor.weapon_search_has_run = true;
    actor.was_line_of_sight = ctx.line_of_sight;
    actor.wait_to_fire_remaining = if ctx.line_of_sight {
        range(ctx.style.wait_to_fire_min, ctx.style.wait_to_fire_max, ctx.rolls.timer)
    } else {
        0.0
    };
}

fn confidence_threshold(ctx: &CombatContext<'_>) -> Option<f32> {
    if !ctx.actor_confidence.is_finite() {
        return None;
    }
    let index = ctx.actor_confidence.round();
    if !(0.0..=4.0).contains(&index) {
        return None;
    }
    gmst(ctx, CONFIDENCE_GMSTS[index as usize])
}

fn gmst(ctx: &CombatContext<'_>, name: &str) -> Option<f32> {
    let value = (ctx.gmst)(name)?;
    if value.is_finite() { Some(value) } else { None }
}

fn tick_timer(timer: &mut f32, dt: f32) {
    if timer.is_finite() {
        *timer = (*timer - dt).max(0.0);
    }
}

fn unit(value: f32) -> f32 {
    if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.5 }
}

fn finite_nonnegative(value: f32) -> f32 {
    if value.is_finite() { value.max(0.0) } else { 0.0 }
}

fn range(min: f32, max: f32, roll: f32) -> f32 {
    if !min.is_finite() || !max.is_finite() {
        return 0.0;
    }
    let low = min.min(max).max(0.0);
    let high = min.max(max).max(0.0);
    low + (high - low) * unit(roll)
}

fn point_at_range(actor: [f32; 3], target: [f32; 3], desired: f32) -> [f32; 3] {
    let dx = actor[0] - target[0];
    let dy = actor[1] - target[1];
    let dz = actor[2] - target[2];
    let length = (dx * dx + dy * dy + dz * dz).sqrt();
    if !length.is_finite() || length <= f32::EPSILON {
        return target;
    }
    let scale = finite_nonnegative(desired) / length;
    [target[0] + dx * scale, target[1] + dy * scale, target[2] + dz * scale]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_gmst(name: &str) -> Option<f32> {
        match name {
            "fCombatConfidenceModifierMin" => Some(0.0),
            "fCombatConfidenceModifierMax" => Some(0.0),
            "fCombatThreatRatioUpdateTime" => Some(7.5),
            "fCombatFindBetterWeaponTime" => Some(5.0),
            "fCombatDisarmedFindBetterWeaponInitialTime" => Some(1.0),
            "fCombatDisarmedFindBetterWeaponTime" => Some(2.5),
            "fConfidenceCowardly" => Some(1000.0),
            "fConfidenceCautious" => Some(0.375),
            "fConfidenceAverage" => Some(0.1875),
            "fConfidenceBrave" => Some(0.0375),
            "fConfidenceFoolhardy" => Some(0.0),
            _ => None,
        }
    }

    fn style() -> CombatStyle {
        CombatStyle {
            cover_search_radius: 256.0,
            take_cover_chance_percent: 0.0,
            cover_wait_min: 0.0,
            cover_wait_max: 0.0,
            wait_to_fire_min: 0.0,
            wait_to_fire_max: 0.0,
            fire_timer_min: 0.0,
            fire_timer_max: 0.0,
            ranged_range_mult_min: 1.0,
            ranged_range_mult_max: 1.0,
            weapon_restriction: WeaponRestriction::None,
            combat_radius: 0.0,
            melee_attack_chance_percent: 100.0,
            hold_timer_min: 0.0,
            hold_timer_max: 0.0,
            flee_based_on_personal_survival: false,
        }
    }

    fn context<'a>(style: &'a CombatStyle) -> CombatContext<'a> {
        CombatContext {
            actor_position: [0.0, 0.0, 0.0],
            target: Some(0x1234),
            target_position: Some([500.0, 0.0, 0.0]),
            distance_to_target: 500.0,
            distance_from_combat_origin: 0.0,
            line_of_sight: true,
            health_percent: 100.0,
            has_taken_damage_since_combat: false,
            group_threat_ratio: 10.0,
            personal_threat_ratio: 10.0,
            actor_aggression: 1.0,
            actor_confidence: 2.0,
            may_attack_target: true,
            weapon_kind: Some(WeaponKind::Ranged),
            weapon_min_range: 0.0,
            weapon_max_range: 1000.0,
            ammo_in_clip: 10,
            reserve_ammo: 20,
            current_weapon_score: 5.0,
            best_weapon_score: None,
            best_weapon_kind: None,
            cover_position: None,
            cover_distance: f32::INFINITY,
            already_in_cover: false,
            style,
            gmst: &test_gmst,
            rolls: CombatRolls::midpoint(),
        }
    }

    fn due_actor() -> CombatActor {
        let mut actor = CombatActor::new();
        actor.initialized = true;
        actor.confidence_modifier = Some(0.0);
        actor.flee_check_remaining = 0.0;
        actor.cover_check_remaining = 0.0;
        actor.weapon_search_remaining = f32::INFINITY;
        actor.was_line_of_sight = true;
        actor
    }

    #[test]
    fn idle_without_a_target() {
        let style = style();
        let mut ctx = context(&style);
        ctx.target = None;
        let mut actor = CombatActor::new();
        assert_eq!(combat_tick(&mut actor, &ctx, 0.016), CombatIntent::Idle);
    }

    #[test]
    fn approach_when_outside_weapon_range() {
        let style = style();
        let mut ctx = context(&style);
        ctx.actor_position = [0.0, 0.0, 0.0];
        ctx.target_position = Some([2000.0, 0.0, 0.0]);
        ctx.distance_to_target = 2000.0;
        assert_eq!(
            combat_tick(&mut CombatActor::new(), &ctx, 0.016),
            CombatIntent::Approach([1000.0, 0.0, 0.0]),
        );
    }

    #[test]
    fn attack_when_target_is_visible_and_in_range() {
        let style = style();
        let ctx = context(&style);
        assert_eq!(
            combat_tick(&mut CombatActor::new(), &ctx, 0.016),
            CombatIntent::Attack(0x1234),
        );
    }

    #[test]
    fn flee_when_confidence_check_says_threat_is_too_strong() {
        let style = style();
        let mut ctx = context(&style);
        ctx.actor_confidence = 1.0; // Cautious
        ctx.group_threat_ratio = 0.1;
        ctx.has_taken_damage_since_combat = true;
        let mut actor = due_actor();
        assert_eq!(
            combat_tick(&mut actor, &ctx, 0.016),
            CombatIntent::Flee([500.0, 0.0, 0.0]),
        );
    }

    #[test]
    fn take_cover_when_periodic_style_roll_succeeds() {
        let mut style = style();
        style.take_cover_chance_percent = 100.0;
        let mut ctx = context(&style);
        ctx.cover_position = Some([100.0, 64.0, 0.0]);
        ctx.cover_distance = 120.0;
        let mut actor = due_actor();
        assert_eq!(
            combat_tick(&mut actor, &ctx, 0.016),
            CombatIntent::TakeCover([100.0, 64.0, 0.0]),
        );
    }

    #[test]
    fn reload_when_magazine_empty_and_reserve_ammo_exists() {
        let style = style();
        let mut ctx = context(&style);
        ctx.ammo_in_clip = 0;
        ctx.reserve_ammo = 5;
        assert_eq!(
            combat_tick(&mut CombatActor::new(), &ctx, 0.016),
            CombatIntent::Reload,
        );
    }

    #[test]
    fn switch_weapon_when_periodic_search_has_a_better_allowed_candidate() {
        let style = style();
        let mut ctx = context(&style);
        ctx.best_weapon_score = Some(8.0);
        ctx.best_weapon_kind = Some(WeaponKind::Ranged);
        let mut actor = due_actor();
        // due_actor() suppresses unrelated weapon searches with INFINITY.
        // This test specifically exercises the expired periodic-search path.
        actor.weapon_search_remaining = 0.0;
        assert_eq!(
            combat_tick(&mut actor, &ctx, 0.016),
            CombatIntent::SwitchWeapon,
        );
    }

    #[test]
    fn weapon_restriction_numeric_values_match_geck_traits() {
        assert_eq!(WeaponRestriction::from_csty_value(0.0), WeaponRestriction::None);
        assert_eq!(WeaponRestriction::from_csty_value(1.0), WeaponRestriction::MeleeOnly);
        assert_eq!(WeaponRestriction::from_csty_value(2.0), WeaponRestriction::RangedOnly);
        assert_eq!(WeaponRestriction::from_csty_value(3.0), WeaponRestriction::Invalid);
    }
}
