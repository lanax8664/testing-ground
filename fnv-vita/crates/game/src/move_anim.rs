//! Movement-group selection for an actor, independent of the renderer and KF reader.
//!
//! The caller supplies the clip metadata for the active unarmed / weapon-out stance.
//! `root_motion_speed_units_per_second` is the horizontal accumulation-root distance
//! over one KF cycle divided by that cycle's duration. `blend_time_seconds` is the
//! clip's parsed Blend text-key duration, when present; `None` uses the INI fallback.
//!
//! Important parity boundary: the selector is deliberately data-driven. The default
//! thresholds and transition curve below are provisional reference values, not claimed
//! to be proven FalloutNV.exe constants. See the notes after this file.

use core::f32::consts::PI;

/// The four horizontal directions in actor-local coordinates.
///
/// X is right and Y is forward; Z is ignored for ground locomotion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Forward,
    Backward,
    Left,
    Right,
}

impl Direction {
    const fn index(self) -> usize {
        match self {
            Self::Forward => 0,
            Self::Backward => 1,
            Self::Left => 2,
            Self::Right => 3,
        }
    }
}

/// Logical movement sequence selected for the actor.
///
/// The stance (unarmed or weapon out) is carried separately by [`AnimGroup`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MovementGroup {
    Idle,
    MoveForward,
    MoveBackward,
    MoveLeft,
    MoveRight,
    FastForward,
    FastBackward,
    FastLeft,
    FastRight,
    TurnLeft,
    TurnRight,
}

impl MovementGroup {
    const fn for_direction(direction: Direction, fast: bool) -> Self {
        match (direction, fast) {
            (Direction::Forward, false) => Self::MoveForward,
            (Direction::Backward, false) => Self::MoveBackward,
            (Direction::Left, false) => Self::MoveLeft,
            (Direction::Right, false) => Self::MoveRight,
            (Direction::Forward, true) => Self::FastForward,
            (Direction::Backward, true) => Self::FastBackward,
            (Direction::Left, true) => Self::FastLeft,
            (Direction::Right, true) => Self::FastRight,
        }
    }

}

/// A movement group plus the stance whose KF set supplies that group.
///
/// The boolean is necessary because an armed Forward and an unarmed Forward are
/// different animation sequences even though their logical movement direction agrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AnimGroup {
    pub movement: MovementGroup,
    pub weapon_out: bool,
}

impl AnimGroup {
    pub const fn new(movement: MovementGroup, weapon_out: bool) -> Self {
        Self {
            movement,
            weapon_out,
        }
    }

    pub const fn idle(weapon_out: bool) -> Self {
        Self::new(MovementGroup::Idle, weapon_out)
    }
}

/// Metadata for one KF sequence.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipMotion {
    /// Horizontal accumulation-root speed, in game units per second.
    ///
    /// This is ignored for Idle and Turn clips. A non-finite or non-positive value
    /// cannot be used to calculate movement playback rate.
    pub root_motion_speed_units_per_second: f32,
    /// Parsed `Blend:` key duration. `None` falls back to `fAnimationDefaultBlend`.
    /// Zero is meaningful and requests an immediate transition.
    pub blend_time_seconds: Option<f32>,
}

impl ClipMotion {
    pub const fn new(
        root_motion_speed_units_per_second: f32,
        blend_time_seconds: Option<f32>,
    ) -> Self {
        Self {
            root_motion_speed_units_per_second,
            blend_time_seconds,
        }
    }
}

/// Walk and fast/run clips for one direction.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DirectionalClips {
    pub walk: Option<ClipMotion>,
    pub run: Option<ClipMotion>,
}

/// Available clips for one stance (unarmed or the active weapon's stance).
///
/// The array order is Forward, Backward, Left, Right. Weapon-out clips differ by
/// weapon type (`1hp`, `1hm`, `2hh`, and so on), so callers must populate `weapon_out`
/// with the profile for the actor's current weapon, not a single universal armed set.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StanceClips {
    pub idle: Option<ClipMotion>,
    pub turn_left: Option<ClipMotion>,
    pub turn_right: Option<ClipMotion>,
    pub directions: [DirectionalClips; 4],
}

impl StanceClips {
    pub const fn direction(&self, direction: Direction) -> DirectionalClips {
        self.directions[direction.index()]
    }

}

/// The clip catalogue for the two actor weapon states.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MovementProfiles {
    pub unarmed: StanceClips,
    /// The weapon-type-specific movement set for the currently equipped weapon.
    pub weapon_out: StanceClips,
}

/// Inputs needed for one selection update.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MovementInput {
    /// Actor-local velocity (X right, Y forward, Z up), in game units per second.
    pub local_velocity: [f32; 3],
    /// Signed yaw rate in radians/second; positive is a left turn.
    pub turn_rate_radians_per_second: f32,
    /// Desired weapon state for this update.
    pub weapon_out: bool,
    /// The currently playing group, including its current weapon stance.
    pub current_group: AnimGroup,
    /// Seconds elapsed since the current transition began. Supply zero when a new
    /// transition is first requested; keep advancing it while the same target remains.
    pub transition_elapsed_seconds: f32,
}

/// Tunable selector values. Defaults mirror public/reference values, but some are
/// provisional until checked against the executable's movement-selection functions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MovementTuning {
    /// Horizontal speed below which the actor is treated as standing.
    pub stand_speed_units_per_second: f32,
    /// Turn rate required to select a turn-in-place clip while standing.
    pub turn_threshold_radians_per_second: f32,
    /// Lowest and highest allowed playback-rate multipliers.
    pub minimum_playback_rate: f32,
    pub maximum_playback_rate: f32,
    /// Fallback for clips without a parsed `Blend:` key.
    pub default_blend_seconds: f32,
}

impl Default for MovementTuning {
    fn default() -> Self {
        Self {
            // NVForever reference choice; original executable threshold not verified.
            stand_speed_units_per_second: 5.0,
            // 15 degrees/second; original executable threshold not verified.
            turn_threshold_radians_per_second: 15.0 * PI / 180.0,
            // Reference range from NVForever's locomotion implementation; unverified
            // against the original executable.
            minimum_playback_rate: 0.4,
            maximum_playback_rate: 2.5,
            // GECK's documented FNV default for fAnimationDefaultBlend.
            default_blend_seconds: 0.2,
        }
    }
}

/// Result for the animation binder.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MovementSelection {
    /// New movement group and weapon stance.
    pub group: AnimGroup,
    /// Group that was playing when this transition began.
    pub blend_from: AnimGroup,
    /// Incoming-group weight in [0, 1]; outgoing weight is `1 - blend_weight`.
    pub blend_weight: f32,
    /// Duration for the incoming clip's transition, in seconds.
    pub blend_time_seconds: f32,
    /// Clip playback multiplier; Idle and Turn clips use 1.0.
    pub playback_rate: f32,
}

/// Select an Idle, Turn, directional Walk, or directional Fast/Run clip.
///
/// The walk/run boundary is derived from the supplied clip speeds, so different
/// directions and weapon stances do not share an assumed absolute speed threshold.
/// Missing run clips fall back to walk; a run-only direction uses its run clip.
pub fn select_movement_anim(
    input: MovementInput,
    profiles: &MovementProfiles,
    tuning: MovementTuning,
) -> MovementSelection {
    let tuning = sanitized_tuning(tuning);
    let profile = if input.weapon_out {
        &profiles.weapon_out
    } else {
        &profiles.unarmed
    };
    let speed = horizontal_speed(input.local_velocity);

    let (movement, clip, playback_rate) = if speed < tuning.stand_speed_units_per_second {
        select_standing(profile, input.turn_rate_radians_per_second, tuning)
    } else {
        select_locomotion(profile, input.local_velocity, speed, tuning)
    };

    let group = AnimGroup::new(movement, input.weapon_out);
    let blend_time_seconds = clip_blend_time(clip, tuning.default_blend_seconds);
    let changed = group != input.current_group;
    let blend_weight = if changed {
        blend_progress(input.transition_elapsed_seconds, blend_time_seconds)
    } else {
        1.0
    };

    MovementSelection {
        group,
        blend_from: input.current_group,
        blend_weight,
        blend_time_seconds,
        playback_rate,
    }
}

fn select_standing(
    profile: &StanceClips,
    turn_rate: f32,
    tuning: MovementTuning,
) -> (MovementGroup, Option<ClipMotion>, f32) {
    if turn_rate.is_finite() && turn_rate.abs() > tuning.turn_threshold_radians_per_second {
        if turn_rate > 0.0 {
            if let Some(clip) = profile.turn_left {
                return (MovementGroup::TurnLeft, Some(clip), 1.0);
            }
        } else if let Some(clip) = profile.turn_right {
            return (MovementGroup::TurnRight, Some(clip), 1.0);
        }
    }
    (MovementGroup::Idle, profile.idle, 1.0)
}

fn select_locomotion(
    profile: &StanceClips,
    velocity: [f32; 3],
    speed: f32,
    tuning: MovementTuning,
) -> (MovementGroup, Option<ClipMotion>, f32) {
    let direction = direction_from_velocity(velocity[0], velocity[1]);
    let clips = profile.direction(direction);
    let fast = match (clips.walk, clips.run) {
        (Some(walk), Some(run)) => {
            match (
                positive_finite(walk.root_motion_speed_units_per_second),
                positive_finite(run.root_motion_speed_units_per_second),
            ) {
                (Some(walk_speed), Some(run_speed)) => {
                    speed > (walk_speed * run_speed).sqrt()
                }
                _ => false,
            }
        }
        (None, Some(_)) => true,
        _ => false,
    };

    let selected = if fast {
        clips.run.or(clips.walk)
    } else {
        clips.walk.or(clips.run)
    };

    let Some(clip) = selected else {
        return (MovementGroup::Idle, profile.idle, 1.0);
    };
    let group = MovementGroup::for_direction(direction, fast && clips.run.is_some());
    let playback_rate = positive_finite(clip.root_motion_speed_units_per_second)
        .map(|clip_speed| {
            (speed / clip_speed).clamp(
                tuning.minimum_playback_rate,
                tuning.maximum_playback_rate,
            )
        })
        .unwrap_or(1.0);
    (group, Some(clip), playback_rate)
}

fn direction_from_velocity(x: f32, y: f32) -> Direction {
    let angle = x.atan2(y);
    let quarter = PI * 0.25;
    let three_quarters = PI * 0.75;
    if angle.abs() <= quarter {
        Direction::Forward
    } else if angle.abs() >= three_quarters {
        Direction::Backward
    } else if x > 0.0 {
        Direction::Right
    } else {
        Direction::Left
    }
}

fn horizontal_speed(velocity: [f32; 3]) -> f32 {
    let x = velocity[0];
    let y = velocity[1];
    if !x.is_finite() || !y.is_finite() {
        return 0.0;
    }
    let speed = x.hypot(y);
    if speed.is_finite() { speed } else { 0.0 }
}

fn positive_finite(value: f32) -> Option<f32> {
    (value.is_finite() && value > 0.0).then_some(value)
}

fn clip_blend_time(clip: Option<ClipMotion>, default_seconds: f32) -> f32 {
    clip.and_then(|motion| motion.blend_time_seconds)
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
        .unwrap_or(default_seconds)
}

/// Smooth incoming weight for a transition. The smoothstep curve is provisional;
/// the original executable's precise curve still needs a decomp/source comparison.
pub fn blend_progress(elapsed_seconds: f32, duration_seconds: f32) -> f32 {
    if !duration_seconds.is_finite() || duration_seconds <= 0.0 {
        return 1.0;
    }
    let elapsed = if elapsed_seconds.is_finite() {
        elapsed_seconds.max(0.0)
    } else {
        0.0
    };
    let t = (elapsed / duration_seconds).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn sanitized_tuning(mut tuning: MovementTuning) -> MovementTuning {
    let defaults = MovementTuning::default();
    if !tuning.stand_speed_units_per_second.is_finite()
        || tuning.stand_speed_units_per_second < 0.0
    {
        tuning.stand_speed_units_per_second = defaults.stand_speed_units_per_second;
    }
    if !tuning.turn_threshold_radians_per_second.is_finite()
        || tuning.turn_threshold_radians_per_second < 0.0
    {
        tuning.turn_threshold_radians_per_second = defaults.turn_threshold_radians_per_second;
    }
    if !tuning.minimum_playback_rate.is_finite() || tuning.minimum_playback_rate <= 0.0 {
        tuning.minimum_playback_rate = defaults.minimum_playback_rate;
    }
    if !tuning.maximum_playback_rate.is_finite()
        || tuning.maximum_playback_rate < tuning.minimum_playback_rate
    {
        tuning.maximum_playback_rate = defaults.maximum_playback_rate;
    }
    if !tuning.default_blend_seconds.is_finite() || tuning.default_blend_seconds < 0.0 {
        tuning.default_blend_seconds = defaults.default_blend_seconds;
    }
    tuning
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(speed: f32) -> ClipMotion {
        ClipMotion::new(speed, Some(0.2))
    }

    fn profiles() -> MovementProfiles {
        let mut unarmed = StanceClips {
            idle: Some(clip(0.0)),
            turn_left: Some(clip(0.0)),
            turn_right: Some(clip(0.0)),
            ..StanceClips::default()
        };
        let mut weapon_out = unarmed;

        for direction in [
            Direction::Forward,
            Direction::Backward,
            Direction::Left,
            Direction::Right,
        ] {
            let index = direction.index();
            unarmed.directions[index] = DirectionalClips {
                walk: Some(clip(100.0)),
                run: Some(clip(400.0)),
            };
            // Weapon-specific synthetic fixture, intentionally different from unarmed.
            weapon_out.directions[index] = DirectionalClips {
                walk: Some(clip(80.0)),
                run: Some(clip(320.0)),
            };
        }

        MovementProfiles {
            unarmed,
            weapon_out,
        }
    }

    fn input(velocity: [f32; 3]) -> MovementInput {
        MovementInput {
            local_velocity: velocity,
            turn_rate_radians_per_second: 0.0,
            weapon_out: false,
            current_group: AnimGroup::idle(false),
            transition_elapsed_seconds: 0.0,
        }
    }

    #[test]
    fn standing_selects_idle() {
        let result = select_movement_anim(input([0.0, 0.0, 0.0]), &profiles(), MovementTuning::default());
        assert_eq!(result.group, AnimGroup::idle(false));
        assert_eq!(result.playback_rate, 1.0);
        assert_eq!(result.blend_weight, 1.0);
    }

    #[test]
    fn half_walk_speed_uses_walk_at_half_rate() {
        let result = select_movement_anim(input([0.0, 50.0, 0.0]), &profiles(), MovementTuning::default());
        assert_eq!(result.group.movement, MovementGroup::MoveForward);
        assert!((result.playback_rate - 0.5).abs() < 1.0e-6);
    }

    #[test]
    fn speed_above_directional_geometric_mean_selects_run() {
        let result = select_movement_anim(input([0.0, 220.0, 0.0]), &profiles(), MovementTuning::default());
        assert_eq!(result.group.movement, MovementGroup::FastForward);
        assert!((result.playback_rate - 0.55).abs() < 1.0e-6);
    }

    #[test]
    fn positive_and_negative_strafe_select_right_and_left() {
        let right = select_movement_anim(input([50.0, 0.0, 0.0]), &profiles(), MovementTuning::default());
        let left = select_movement_anim(input([-50.0, 0.0, 0.0]), &profiles(), MovementTuning::default());
        assert_eq!(right.group.movement, MovementGroup::MoveRight);
        assert_eq!(left.group.movement, MovementGroup::MoveLeft);
    }

    #[test]
    fn weapon_out_uses_its_own_clip_speeds_and_marks_the_group() {
        let mut movement = input([0.0, 40.0, 0.0]);
        movement.weapon_out = true;
        movement.current_group = AnimGroup::idle(true);
        let result = select_movement_anim(movement, &profiles(), MovementTuning::default());
        assert_eq!(result.group, AnimGroup::new(MovementGroup::MoveForward, true));
        assert!((result.playback_rate - 0.5).abs() < 1.0e-6);
    }

    #[test]
    fn standing_turn_rate_selects_turn_in_place() {
        let mut movement = input([0.0, 0.0, 0.0]);
        movement.turn_rate_radians_per_second = 30.0 * PI / 180.0;
        let result = select_movement_anim(movement, &profiles(), MovementTuning::default());
        assert_eq!(result.group.movement, MovementGroup::TurnLeft);
        assert_eq!(result.playback_rate, 1.0);
    }

    #[test]
    fn incoming_blend_weight_uses_elapsed_time_and_clip_blend_key() {
        let mut movement = input([0.0, 100.0, 0.0]);
        movement.transition_elapsed_seconds = 0.1;
        let result = select_movement_anim(movement, &profiles(), MovementTuning::default());
        assert!((result.blend_time_seconds - 0.2).abs() < 1.0e-6);
        assert!((result.blend_weight - 0.5).abs() < 1.0e-6);
    }
}
