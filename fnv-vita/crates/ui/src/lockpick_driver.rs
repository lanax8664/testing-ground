//! Renderer-free LockPickMenu model (part 1).
//!
//! The model mirrors the state and arithmetic in nv-rs' translation of
//! FalloutNV.exe 1.4.0.525. It deliberately does not render the lock model,
//! write tile traits, mutate lock records, consume inventory items, or award
//! XP. Those are caller/world responsibilities signalled by LockpickEvent.
//!
//! `pick_angle` is the lockpick tile's local X coordinate, not degrees and
//! not a raw stick value. The input bridge should map the left stick to this
//! coordinate and map R to `turning`.
//!
//! The four sweet-spot/concentric arrays are the original INI setting tables
//! (`iSweetSpotLengthMin/Max{VeryEasy,Easy,Average,Hard,VeryHard}` and
//! `iConcentricLengthMin/Max{...}`), not GMSTs. Defaults below are the
//! published vanilla INI values. Pass the owner's actual INI values through
//! LockpickTuning when they differ.

use crate::menu_eval::MenuInstance;

pub const LOCKPICK_MENU_FILE: &str = "menus\\lockpickmenu.xml";
const MENU_ROOT: &str = "LockPickMenu";
const MAIN: &str = "LockPickMenu/NOGLOW_BRANCH/LPM_MainRect";
const INFO: &str = "LockPickMenu/NOGLOW_BRANCH/LPM_MainRect/LPM_InfoRect";
const BUTTONS: &str = "LockPickMenu/NOGLOW_BRANCH/LPM_MainRect/LPM_ButtonRect";

const OPEN_ANGLE: f64 = 90.0;
const RING_COUNT: usize = 6;
const REINSERT_SECONDS: f32 = 1.0;

/// The concrete XML tiles that the native menu's visible UI uses.
///
/// This is only a read-only bind step. Part 1 intentionally performs no tile
/// writes; the XML remains the source of layout and visibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockpickMenuBindings {
    pub root: usize,
    pub skill_value: usize,
    pub pick_count_value: usize,
    pub level_value: usize,
    pub force_lock_button: usize,
    pub exit_button: usize,
    pub status_text: usize,
    pub pick_health_text: usize,
    pub detect_area: usize,
    pub detect_meter: usize,
    pub detect_arrow: usize,
}

fn required_tile(menu: &MenuInstance, path: &str) -> Result<usize, String> {
    menu.tile_index(path)
        .ok_or_else(|| format!("LockPickMenu tile not found: {path}"))
}

/// Resolve the stable, concrete tile paths used by LockPickMenu.
///
/// Sweet-spot rings are created dynamically with AddTileFromTemplate; their
/// instances are deliberately not fabricated or bound here.
pub fn bind_lockpick_menu(menu: &MenuInstance) -> Result<LockpickMenuBindings, String> {
    let root = required_tile(menu, MENU_ROOT)?;
    Ok(LockpickMenuBindings {
        root,
        skill_value: required_tile(menu, &format!("{INFO}/LPM_SkillDisplay/LPM_SkillValue"))?,
        pick_count_value: required_tile(
            menu,
            &format!("{INFO}/LPM_PickCountDisplay/LPM_PickCountValue"),
        )?,
        level_value: required_tile(menu, &format!("{INFO}/LPM_LevelDisplay/LPM_LevelValue"))?,
        force_lock_button: required_tile(menu, &format!("{BUTTONS}/LPM_ForceLockButton"))?,
        exit_button: required_tile(menu, &format!("{BUTTONS}/LPM_ExitButton"))?,
        status_text: required_tile(menu, &format!("{MAIN}/LPM_StatusText"))?,
        pick_health_text: required_tile(menu, &format!("{MAIN}/LPM_PickHealthText"))?,
        detect_area: required_tile(menu, &format!("{MAIN}/LPM_DetectArea"))?,
        detect_meter: required_tile(menu, &format!("{MAIN}/LPM_DetectMeter"))?,
        detect_arrow: required_tile(menu, &format!("{MAIN}/LPM_DetectArrow"))?,
    })
}

/// RNG adapter for the two native random calls used by this model.
///
/// `random_float` must match the executable's `RANDOM_FLOAT` result;
/// `random_unsigned(n)` must return the native `RANDOM_UNSIGNED` result in
/// `0..n`. Keeping these as separate methods avoids substituting `% n` for the
/// executable's bounded-integer routine.
pub trait LockpickRng {
    fn random_float(&mut self) -> f64;
    fn random_unsigned(&mut self, upper_exclusive: u32) -> u32;
}

/// Values read from the game's INI/settings and the running executable.
///
/// `None` means the value was not recovered from nv-rs and must be provided
/// by the game-data/executable adapter. It is never silently replaced with a
/// guessed value.
#[derive(Debug, Clone)]
pub struct LockpickTuning {
    /// `SKILL_FOR_LEVEL` at `0x011DA28C`, indexed by lock level and level + 1.
    /// The public thresholds 0..=100 are documented; the final 125 sentinel
    /// is an extrapolation and should be replaced by the value read from the
    /// executable before claiming exact Very Hard interpolation.
    pub skill_for_level: [i32; 6],
    /// `iSweetSpotLengthMin{difficulty}` values, ordered VeryEasy..VeryHard.
    pub sweet_spot_min: [i32; 5],
    /// `iSweetSpotLengthMax{difficulty}` values, ordered VeryEasy..VeryHard.
    pub sweet_spot_max: [i32; 5],
    /// `iConcentricLengthMin{difficulty}` values, ordered VeryEasy..VeryHard.
    pub concentric_min: [i32; 5],
    /// `iConcentricLengthMax{difficulty}` values, ordered VeryEasy..VeryHard.
    pub concentric_max: [i32; 5],
    /// Runtime width of generated tile +0x64 (`LPM_SweetSpot`).
    pub sweet_spot_axis_width: Option<f32>,
    /// Executable global `OUTSIDE_SCALE` at `0x01015A38`.
    pub outside_scale: Option<f64>,
    /// Executable global `FORCE_LOCK_ANGLE` at `0x010249D8`, documented as 90.0 degrees.
    pub force_lock_angle: Option<f32>,
    /// Value returned by `SETTING_FLOAT(HEALTH_SETTING)` (`0x011D41C8`).
    pub health_setting: Option<f32>,
    /// Value returned by `SETTING_FLOAT(SKILL_SCALE_SETTING)` in state 6.
    pub skill_scale_setting: Option<f32>,
    /// Native `LOCKPICK_SKILL_FLOAT` used to initialise a fresh pick.
    pub lockpick_skill_float: Option<f32>,
    /// End-key time of the native pick-break sequence (`PICK_BREAK_ANIM`).
    pub break_animation_seconds: Option<f32>,
    /// `SPOT_SCALE` at `0x01011590`. Ring construction uses doubled offsets;
    /// 2.0 is the geometrically consistent native scale, but is overridable.
    pub spot_scale: f64,
}

impl Default for LockpickTuning {
    fn default() -> Self {
        Self {
            skill_for_level: [0, 25, 50, 75, 100, 125],
            sweet_spot_min: [400, 200, 100, 50, 25],
            sweet_spot_max: [400, 200, 100, 50, 25],
            concentric_min: [200; 5],
            concentric_max: [200; 5],
            sweet_spot_axis_width: None,
            outside_scale: None,
            force_lock_angle: Some(90.0),
            health_setting: None,
            skill_scale_setting: None,
            lockpick_skill_float: None,
            break_animation_seconds: None,
            spot_scale: 2.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockpickState {
    Ready,
    Turning,
    Bending,
    BreakAnimation,
    Reinserting,
    Opened,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockpickNativeValue {
    SweetSpotAxisWidth,
    OutsideScale,
    ForceLockAngle,
    LockpickSkillFloat,
    HealthSetting,
    SkillScaleSetting,
    BreakAnimationSeconds,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LockpickEvent {
    None,
    TurnStarted,
    TurnStopped,
    Turning { lock_angle: f32, max_lock_angle: f32 },
    PickBending,
    PickDamaged { health: f32 },
    PickBroken,
    BreakAnimationFinished,
    PickReinserted,
    ForceLockStarted,
    ForceLockFailed,
    Unlocked,
    NeedsNativeValue(LockpickNativeValue),
    InvalidDeltaTime,
}

#[derive(Debug)]
pub struct LockpickGame<R: LockpickRng> {
    lock_level: usize,
    skill: i32,
    tuning: LockpickTuning,
    rng: R,
    skill_share: f32,
    sweet_spot_width: i32,
    concentric_width: i32,
    sweet_spot_radius: f32,
    sweet_spot_roll: f64,
    sweet_spot_center: Option<f32>,
    pick_position: Option<f32>,
    max_lock_angle: f32,
    lock_angle: f32,
    pick_health: Option<f32>,
    state: LockpickState,
    state_elapsed: f32,
    state_just_entered: bool,
    force_lock_success: bool,
}

impl<R: LockpickRng> LockpickGame<R> {
    /// Create a model using the published vanilla INI sweet-spot defaults.
    ///
    /// Supply executable-only values through the `set_*` methods below before
    /// the first update that needs them. Use `with_tuning` when the owner's
    /// INI differs from the published vanilla defaults.
    pub fn new(lock_level: i32, skill: i32, rng: R) -> Self {
        Self::with_tuning(lock_level, skill, rng, LockpickTuning::default())
    }

    pub fn with_tuning(
        lock_level: i32,
        skill: i32,
        rng: R,
        tuning: LockpickTuning,
    ) -> Self {
        let level = lock_level.max(0).min(4) as usize;
        let required = tuning.skill_for_level[level];
        let next = tuning.skill_for_level[level + 1];
        let span = next.wrapping_sub(required);
        let into = skill.wrapping_sub(required);
        let doubled_span = span.wrapping_add(span);
        let raw_share = into as f32 / doubled_span as f32;
        let skill_share = raw_share.min(1.0).max(0.0);
        let sweet_spot_width = interpolate_width(
            tuning.sweet_spot_min[level],
            tuning.sweet_spot_max[level],
            skill_share,
        );
        let concentric_width = interpolate_width(
            tuning.concentric_min[level],
            tuning.concentric_max[level],
            skill_share,
        );
        let sweet_spot_radius = (sweet_spot_width / 2).wrapping_add(concentric_width) as f32;
        let mut rng = rng;
        let sweet_spot_roll = rng.random_float();
        Self::from_parts(
            level,
            skill,
            tuning,
            rng,
            skill_share,
            sweet_spot_width,
            concentric_width,
            sweet_spot_radius,
            sweet_spot_roll,
        )
    }

    fn from_parts(
        lock_level: usize,
        skill: i32,
        tuning: LockpickTuning,
        rng: R,
        skill_share: f32,
        sweet_spot_width: i32,
        concentric_width: i32,
        sweet_spot_radius: f32,
        sweet_spot_roll: f64,
    ) -> Self {
        let mut game = Self {
            lock_level,
            skill,
            tuning,
            rng,
            skill_share,
            sweet_spot_width,
            concentric_width,
            sweet_spot_radius,
            sweet_spot_roll,
            sweet_spot_center: None,
            pick_position: None,
            max_lock_angle: 0.0,
            lock_angle: 0.0,
            pick_health: None,
            state: LockpickState::Ready,
            state_elapsed: 0.0,
            state_just_entered: true,
            force_lock_success: false,
        };
        game.recompute_sweet_spot_center();
        game.reset_pick_health();
        game
    }

    fn recompute_sweet_spot_center(&mut self) {
        let Some(width) = self.tuning.sweet_spot_axis_width else {
            self.sweet_spot_center = None;
            return;
        };
        let place = (self.sweet_spot_roll * width as f64) as f32;
        let low = self.sweet_spot_radius;
        let high = width - self.sweet_spot_radius;
        // Preserve the native FLOAT_MAX then FLOAT_MIN ordering, including
        // the result when the available width is narrower than the radius.
        self.sweet_spot_center = Some(place.max(low).min(high));
    }

    fn reset_pick_health(&mut self) {
        self.pick_health = match (
            self.tuning.lockpick_skill_float,
            self.tuning.skill_scale_setting,
        ) {
            (Some(skill_float), Some(scale)) => Some(skill_float * scale + 1.0),
            _ => None,
        };
    }

    fn enter_state(&mut self, state: LockpickState) {
        self.state = state;
        self.state_elapsed = 0.0;
        self.state_just_entered = true;
    }

    /// Native state seconds reset on the first frame after a state change.
    fn advance_state_seconds(&mut self, dt: f32) -> f32 {
        if self.state_just_entered {
            self.state_just_entered = false;
            self.state_elapsed = 0.0;
        } else {
            self.state_elapsed += dt;
        }
        self.state_elapsed
    }

    fn maximum_angle_for_position(
        &self,
        position: f32,
    ) -> Result<Option<f32>, LockpickNativeValue> {
        let axis_width = self
            .tuning
            .sweet_spot_axis_width
            .ok_or(LockpickNativeValue::SweetSpotAxisWidth)?;
        let center = self
            .sweet_spot_center
            .ok_or(LockpickNativeValue::SweetSpotAxisWidth)?;
        let distance = (position - center).abs();

        if distance < self.sweet_spot_radius {
            let scale = self.tuning.spot_scale;
            let mut best = axis_width;
            let mut best_ring: Option<usize> = None;
            let half_a = self.sweet_spot_width / 2;
            let mut start = (center as f64 - half_a as f64) as i32;
            let step = self.concentric_width / 5;
            for ring in 0..RING_COUNT {
                let offset = center as f64 - start as f64;
                let full_width = (offset + offset) as f32;
                let half_width = (full_width as f64 / scale) as f32;
                if best > half_width && half_width > distance {
                    best = half_width;
                    best_ring = Some(ring);
                }
                start = start.wrapping_sub(step);
            }
            let Some(ring) = best_ring else {
                // The native helper leaves MAX_LOCK_ANGLE unchanged when no
                // generated ring contains the distance.
                return Ok(None);
            };
            let share = ring as f64 / (RING_COUNT - 1) as f64;
            return Ok(Some(((1.0 - share) * OPEN_ANGLE) as f32));
        }

        let outside_scale = self
            .tuning
            .outside_scale
            .ok_or(LockpickNativeValue::OutsideScale)?;
        let reach = self.sweet_spot_radius as f64 + distance as f64;
        let over = reach - axis_width as f64;
        let span = self.sweet_spot_radius as f64 * self.tuning.spot_scale;
        let share = over / (span - axis_width as f64);
        Ok(Some((share as f32 as f64 * outside_scale) as f32))
    }

    /// Set the runtime width of generated tile +0x64 (`LPM_SweetSpot`).
    pub fn set_sweet_spot_axis_width(&mut self, width: f32) {
        self.tuning.sweet_spot_axis_width = Some(width);
        self.recompute_sweet_spot_center();
    }

    /// Set the executable global used by `outside_sweet_spot`.
    pub fn set_outside_scale(&mut self, value: f64) {
        self.tuning.outside_scale = Some(value);
    }

    /// Override the documented 90-degree executable angle used after a successful force-lock roll.
    pub fn set_force_lock_angle(&mut self, value: f32) {
        self.tuning.force_lock_angle = Some(value);
    }

    /// Provide the three native inputs used by the pick-health code.
    ///
    /// Initial/replacement pick health is `LOCKPICK_SKILL_FLOAT *
    /// SKILL_SCALE_SETTING + 1`. While bending, native wear per update is
    /// `frame_delta_seconds / HEALTH_SETTING`.
    pub fn set_pick_health_inputs(
        &mut self,
        lockpick_skill_float: f32,
        skill_scale_setting: f32,
        health_setting: f32,
    ) {
        self.tuning.lockpick_skill_float = Some(lockpick_skill_float);
        self.tuning.skill_scale_setting = Some(skill_scale_setting);
        self.tuning.health_setting = Some(health_setting);
        self.reset_pick_health();
    }

    /// Set the end-key time of the original pick-break animation sequence.
    pub fn set_break_animation_seconds(&mut self, seconds: f32) {
        self.tuning.break_animation_seconds = Some(seconds);
    }

    /// Override the skill threshold table read from `SKILL_FOR_LEVEL`.
    pub fn set_skill_thresholds(&mut self, thresholds: [i32; 6]) {
        self.tuning.skill_for_level = thresholds;
        let required = thresholds[self.lock_level];
        let next = thresholds[self.lock_level + 1];
        let span = next.wrapping_sub(required);
        let into = self.skill.wrapping_sub(required);
        let raw_share = into as f32 / span.wrapping_add(span) as f32;
        self.skill_share = raw_share.min(1.0).max(0.0);
        self.recompute_widths();
    }

    /// Override the four five-level INI tables (VeryEasy..VeryHard).
    pub fn set_sweet_spot_ini_values(
        &mut self,
        sweet_min: [i32; 5],
        sweet_max: [i32; 5],
        concentric_min: [i32; 5],
        concentric_max: [i32; 5],
    ) {
        self.tuning.sweet_spot_min = sweet_min;
        self.tuning.sweet_spot_max = sweet_max;
        self.tuning.concentric_min = concentric_min;
        self.tuning.concentric_max = concentric_max;
        self.recompute_widths();
    }

    fn recompute_widths(&mut self) {
        self.sweet_spot_width = interpolate_width(
            self.tuning.sweet_spot_min[self.lock_level],
            self.tuning.sweet_spot_max[self.lock_level],
            self.skill_share,
        );
        self.concentric_width = interpolate_width(
            self.tuning.concentric_min[self.lock_level],
            self.tuning.concentric_max[self.lock_level],
            self.skill_share,
        );
        self.sweet_spot_radius = (self.sweet_spot_width / 2)
            .wrapping_add(self.concentric_width) as f32;
        self.recompute_sweet_spot_center();
    }

    /// Attempt the native force-lock roll using the caller-computed effective
    /// chance (0..100). nv-rs calls `GET_FORCE_LOCK_CHANCE(0x00648D30)` after
    /// Entry Point 0x20, but that function body is not translated.
    pub fn force_lock(&mut self, effective_chance: u32) -> LockpickEvent {
        if self.state != LockpickState::Ready {
            return LockpickEvent::None;
        }
        let roll = self.rng.random_unsigned(100).min(99);
        if roll >= effective_chance {
            return LockpickEvent::ForceLockFailed;
        }
        let Some(limit) = self.tuning.force_lock_angle else {
            return LockpickEvent::NeedsNativeValue(LockpickNativeValue::ForceLockAngle);
        };
        self.force_lock_success = true;
        self.max_lock_angle = limit;
        self.enter_state(LockpickState::Turning);
        LockpickEvent::ForceLockStarted
    }

    /// Advance the native lockpick state machine by `dt` seconds.
    ///
    /// In Ready, `pick_angle` is clamped to `[0, LPM_SweetSpot.width]` and the
    /// native inside/outside angle limit is recalculated. Once turning starts,
    /// the pick position is held just as in the original state 3.
    pub fn update(&mut self, dt: f32, pick_angle: f32, turning: bool) -> LockpickEvent {
        if !dt.is_finite() || dt < 0.0 {
            return LockpickEvent::InvalidDeltaTime;
        }

        match self.state {
            LockpickState::Ready => {
                let Some(axis_width) = self.tuning.sweet_spot_axis_width else {
                    return LockpickEvent::NeedsNativeValue(
                        LockpickNativeValue::SweetSpotAxisWidth,
                    );
                };
                self.pick_position = Some(pick_angle.max(0.0).min(axis_width));
                match self.maximum_angle_for_position(self.pick_position.unwrap()) {
                    Ok(Some(limit)) => self.max_lock_angle = limit,
                    Ok(None) => {}
                    Err(value) => return LockpickEvent::NeedsNativeValue(value),
                }

                if turning {
                    self.enter_state(LockpickState::Turning);
                    // State 2 starts state 3 and still returns the lock cylinder
                    // toward zero in that same native tick.
                    self.lock_angle = (self.lock_angle as f64 - 90.0 * dt as f64).max(0.0) as f32;
                    LockpickEvent::TurnStarted
                } else {
                    self.lock_angle = (self.lock_angle as f64 - 90.0 * dt as f64).max(0.0) as f32;
                    LockpickEvent::None
                }
            }
            LockpickState::Turning => {
                if !turning && !self.force_lock_success {
                    self.enter_state(LockpickState::Ready);
                    return LockpickEvent::TurnStopped;
                }
                if self.max_lock_angle >= self.lock_angle {
                    self.lock_angle = (self.lock_angle as f64 + 90.0 * dt as f64).min(self.max_lock_angle as f64) as f32;
                }
                if self.max_lock_angle <= self.lock_angle {
                    if self.lock_angle as f64 >= OPEN_ANGLE {
                        self.enter_state(LockpickState::Opened);
                        self.force_lock_success = false;
                        return LockpickEvent::Unlocked;
                    }
                    self.enter_state(LockpickState::Bending);
                    return LockpickEvent::PickBending;
                }
                LockpickEvent::Turning {
                    lock_angle: self.lock_angle,
                    max_lock_angle: self.max_lock_angle,
                }
            }
            LockpickState::Bending => {
                if !turning {
                    self.enter_state(LockpickState::Ready);
                    return LockpickEvent::TurnStopped;
                }
                if self.tuning.lockpick_skill_float.is_none() {
                    return LockpickEvent::NeedsNativeValue(LockpickNativeValue::LockpickSkillFloat);
                }
                if self.tuning.skill_scale_setting.is_none() {
                    return LockpickEvent::NeedsNativeValue(LockpickNativeValue::SkillScaleSetting);
                }
                let health = self.pick_health.unwrap_or(0.0);
                let Some(health_setting) = self.tuning.health_setting else {
                    return LockpickEvent::NeedsNativeValue(LockpickNativeValue::HealthSetting);
                };
                let next_health = if health_setting != 0.0 {
                    (health as f64 - dt as f64 / health_setting as f64).max(0.0) as f32
                } else {
                    health.max(0.0)
                };
                self.pick_health = Some(next_health);
                if next_health <= 0.0 {
                    self.enter_state(LockpickState::BreakAnimation);
                    return LockpickEvent::PickBroken;
                }
                LockpickEvent::PickDamaged { health: next_health }
            }
            LockpickState::BreakAnimation => {
                let Some(duration) = self.tuning.break_animation_seconds else {
                    return LockpickEvent::NeedsNativeValue(
                        LockpickNativeValue::BreakAnimationSeconds,
                    );
                };
                let elapsed = self.advance_state_seconds(dt);
                if elapsed >= duration {
                    self.enter_state(LockpickState::Reinserting);
                    return LockpickEvent::BreakAnimationFinished;
                }
                LockpickEvent::None
            }
            LockpickState::Reinserting => {
                let elapsed = self.advance_state_seconds(dt);
                if elapsed >= REINSERT_SECONDS {
                    self.enter_state(LockpickState::Ready);
                    self.lock_angle = 0.0;
                    self.force_lock_success = false;
                    self.reset_pick_health();
                    return LockpickEvent::PickReinserted;
                }
                LockpickEvent::None
            }
            LockpickState::Opened => LockpickEvent::None,
        }
    }

    pub const fn state(&self) -> LockpickState {
        self.state
    }

    pub const fn lock_level(&self) -> usize {
        self.lock_level
    }

    pub const fn skill(&self) -> i32 {
        self.skill
    }

    pub const fn skill_share(&self) -> f32 {
        self.skill_share
    }

    pub const fn sweet_spot_width(&self) -> i32 {
        self.sweet_spot_width
    }

    pub const fn concentric_width(&self) -> i32 {
        self.concentric_width
    }

    pub const fn sweet_spot_radius(&self) -> f32 {
        self.sweet_spot_radius
    }

    pub const fn sweet_spot_center(&self) -> Option<f32> {
        self.sweet_spot_center
    }

    pub const fn pick_position(&self) -> Option<f32> {
        self.pick_position
    }

    pub const fn max_lock_angle(&self) -> f32 {
        self.max_lock_angle
    }

    pub const fn lock_angle(&self) -> f32 {
        self.lock_angle
    }

    pub const fn pick_health(&self) -> Option<f32> {
        self.pick_health
    }
}

fn interpolate_width(low: i32, high: i32, share: f32) -> i32 {
    (low as f64 + (high.wrapping_sub(low) as f64) * share as f64) as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_eval::EmptyMenuEnvironment;

    #[derive(Debug, Clone, Copy)]
    struct FixedRng {
        float: f64,
        integer: u32,
    }

    impl LockpickRng for FixedRng {
        fn random_float(&mut self) -> f64 {
            self.float
        }

        fn random_unsigned(&mut self, upper_exclusive: u32) -> u32 {
            if upper_exclusive == 0 {
                0
            } else {
                self.integer.min(upper_exclusive - 1)
            }
        }
    }

    fn configured_game(level: i32, skill: i32, rng: FixedRng) -> LockpickGame<FixedRng> {
        let mut tuning = LockpickTuning::default();
        tuning.sweet_spot_axis_width = Some(1000.0);
        tuning.outside_scale = Some(0.0);
        tuning.force_lock_angle = Some(90.0);
        tuning.lockpick_skill_float = Some(0.0);
        tuning.skill_scale_setting = Some(0.0);
        tuning.health_setting = Some(0.1);
        tuning.break_animation_seconds = Some(0.25);
        LockpickGame::with_tuning(level, skill, rng, tuning)
    }

    #[test]
    fn levels_clamp_and_native_skill_share_sets_widths() {
        let rng = FixedRng { float: 0.0, integer: 0 };
        let novice = configured_game(-1, 0, rng);
        let very_hard = configured_game(99, 125, rng);
        assert_eq!(novice.lock_level(), 0);
        assert_eq!(novice.sweet_spot_width(), 400);
        assert_eq!(novice.concentric_width(), 200);
        assert_eq!(novice.sweet_spot_radius(), 400.0);
        assert_eq!(very_hard.lock_level(), 4);
        assert_eq!(very_hard.sweet_spot_width(), 25);
        assert_eq!(very_hard.concentric_width(), 200);
    }

    #[test]
    fn random_spot_is_clamped_in_native_max_then_min_order() {
        let game = configured_game(
            0,
            0,
            FixedRng {
                float: 0.0,
                integer: 0,
            },
        );
        assert_eq!(game.sweet_spot_center(), Some(400.0));
        let game = configured_game(
            0,
            0,
            FixedRng {
                float: 1.0,
                integer: 0,
            },
        );
        assert_eq!(game.sweet_spot_center(), Some(600.0));
    }

    #[test]
    fn best_covering_ring_controls_inside_sweet_spot_limit() {
        let mut game = configured_game(
            0,
            0,
            FixedRng {
                float: 0.0,
                integer: 0,
            },
        );
        assert_eq!(game.update(0.0, 400.0, false), LockpickEvent::None);
        assert_eq!(game.max_lock_angle(), 90.0);
        assert_eq!(game.update(0.0, 799.0, false), LockpickEvent::None);
        assert_eq!(game.max_lock_angle(), 0.0);
    }

    #[test]
    fn outside_limit_reports_unresolved_native_global_instead_of_guessing() {
        let rng = FixedRng { float: 0.0, integer: 0 };
        let mut tuning = LockpickTuning::default();
        tuning.sweet_spot_axis_width = Some(1000.0);
        tuning.outside_scale = None;
        let mut game = LockpickGame::with_tuning(0, 0, rng, tuning);
        assert_eq!(
            game.update(0.0, 0.0, false),
            LockpickEvent::NeedsNativeValue(LockpickNativeValue::OutsideScale),
        );
    }

    #[test]
    fn turning_is_ninety_degrees_per_second_then_unlocks() {
        let mut game = configured_game(
            0,
            0,
            FixedRng {
                float: 0.0,
                integer: 0,
            },
        );
        assert_eq!(game.update(0.0, 400.0, true), LockpickEvent::TurnStarted);
        assert_eq!(game.update(1.0, 400.0, true), LockpickEvent::Unlocked);
        assert_eq!(game.state(), LockpickState::Opened);
        assert_eq!(game.lock_angle(), 90.0);
    }

    #[test]
    fn bending_wear_uses_frame_delta_and_reinserts_after_one_second() {
        let mut game = configured_game(
            0,
            0,
            FixedRng {
                float: 0.0,
                integer: 0,
            },
        );
        assert_eq!(game.update(0.0, 0.0, true), LockpickEvent::TurnStarted);
        assert_eq!(game.update(0.0, 0.0, true), LockpickEvent::PickBending);
        assert_eq!(game.update(0.025, 0.0, true), LockpickEvent::PickDamaged { health: 0.75 });
        assert_eq!(game.update(0.025, 0.0, true), LockpickEvent::PickDamaged { health: 0.5 });
        assert_eq!(game.update(0.025, 0.0, true), LockpickEvent::PickDamaged { health: 0.25 });
        assert_eq!(game.update(0.025, 0.0, true), LockpickEvent::PickBroken);
        assert_eq!(game.update(0.0, 0.0, true), LockpickEvent::None);
        assert_eq!(game.update(0.25, 0.0, true), LockpickEvent::BreakAnimationFinished);
        assert_eq!(game.update(0.0, 0.0, true), LockpickEvent::None);
        assert_eq!(game.update(1.0, 0.0, true), LockpickEvent::PickReinserted);
        assert_eq!(game.state(), LockpickState::Ready);
    }

    #[test]
    fn force_lock_uses_native_bounded_integer_comparison() {
        let mut game = configured_game(
            2,
            50,
            FixedRng {
                float: 0.5,
                integer: 7,
            },
        );
        assert_eq!(game.force_lock(7), LockpickEvent::ForceLockFailed);
        assert_eq!(game.force_lock(8), LockpickEvent::ForceLockStarted);
        assert_eq!(game.update(1.0, 0.0, false), LockpickEvent::Unlocked);
    }

    const FIXTURE: &str = r#"
    <menu name="LockPickMenu">
      <rect name="NOGLOW_BRANCH">
        <rect name="LPM_MainRect">
          <rect name="LPM_InfoRect">
            <rect name="LPM_SkillDisplay"><id>0</id><_value>0</_value><text name="LPM_SkillTitle"><font>1</font><string></string></text><text name="LPM_SkillValue"><font>1</font><string></string><justify>2</justify><x>0</x></text></rect>
            <rect name="LPM_PickCountDisplay"><id>0</id><_value>0</_value><text name="LPM_PickCountTitle"><font>1</font><string></string></text><text name="LPM_PickCountValue"><font>1</font><string></string><justify>2</justify><x>0</x></text></rect>
            <rect name="LPM_LevelDisplay"><id>0</id><_value>0</_value><text name="LPM_LevelTitle"><font>1</font><string></string></text><text name="LPM_LevelValue"><font>1</font><string></string><justify>2</justify><x>0</x></text></rect>
          </rect>
          <rect name="LPM_ButtonRect">
            <hotrect name="LPM_ForceLockButton"><id>0</id><_xbox_button>0</_xbox_button><string></string><justify>2</justify><_glow>0</_glow><_verbuf>0</_verbuf><_pcbuttontext></_pcbuttontext></hotrect>
            <hotrect name="LPM_ExitButton"><id>0</id><_y>0</_y><_xbox_button>0</_xbox_button><string></string><justify>2</justify><_glow>0</_glow><_verbuf>0</_verbuf><_pcbuttontext></_pcbuttontext></hotrect>
          </rect>
          <text name="LPM_StatusText"><id>0</id><font>1</font><justify>2</justify><x>0</x><y>0</y><visible>1</visible></text>
          <text name="LPM_PickHealthText"><id>0</id><font>1</font><justify>2</justify><x>0</x><y>0</y><visible>1</visible></text>
          <hotrect name="LPM_DetectArea"><id>0</id><_selected>0</_selected><x>0</x><y>0</y><width>10</width><height>10</height><alpha>255</alpha><depth>0</depth></hotrect>
          <hotrect name="LPM_DetectMeter"><id>0</id><y>0</y><width>10</width><height>10</height><depth>0</depth><alpha>255</alpha><locus>0</locus><clipwindow>0</clipwindow><visible>1</visible></hotrect>
          <image name="LPM_DetectArrow"><id>0</id><filename></filename><texatlas></texatlas><width>10</width><height>10</height><_x>0</_x><x>0</x><y>0</y><visible>1</visible></image>
        </rect>
      </rect>
      <template name="LPM_SweetSpotTemplate">
        <image name="LPM_SweetSpot"><filename></filename><texatlas></texatlas><height>10</height><clips>0</clips></image>
      </template>
    </menu>
    "#;

    fn fixture() -> MenuInstance {
        MenuInstance::load(
            LOCKPICK_MENU_FILE,
            960.0,
            544.0,
            |path| {
                if path.ends_with("lockpickmenu.xml") {
                    Some((FIXTURE.as_bytes().to_vec(), "hand-built LockPickMenu fixture".to_owned()))
                } else {
                    None
                }
            },
            &EmptyMenuEnvironment,
        )
        .unwrap()
    }

    #[test]
    fn binds_native_lockpick_tiles_from_hand_built_xml() {
        let menu = fixture();
        let bindings = bind_lockpick_menu(&menu).unwrap();
        assert_eq!(menu.tile_path(bindings.root), Some("LockPickMenu"));
        assert_eq!(
            menu.tile_path(bindings.status_text),
            Some("LockPickMenu/NOGLOW_BRANCH/LPM_MainRect/LPM_StatusText"),
        );
        assert_ne!(bindings.force_lock_button, bindings.exit_button);
        assert_ne!(bindings.detect_area, bindings.detect_meter);
    }
}
