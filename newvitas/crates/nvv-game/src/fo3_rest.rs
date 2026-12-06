// SELF-CHECK
// Functions: wait, fast_travel_hours, rad_x_resistance_percent; std only, no unsafe, no dependencies.
// Verified: FO3 rest gates, full-HP sleep recovery, Well Rested/Deep Sleep, fixed 1-hour fast travel.
// UNSURE: exact Well Rested/Deep Sleep EDIDs and any wait/sleep-related GMST; no Fallout3.esm was inspected.
// First real-data test: resolve Timescale, Well Rested, Deep Sleep, Rad Absorption and RadX records in FO3/GOTY ESMs.
// TEST STATUS: not run here; neither rustc nor cargo is installed in this environment.
// UESP cross-check and Fallout3.esm record inspection remain outstanding.

/// Minimum selectable wait/sleep duration, in game hours.
pub const MIN_REST_HOURS: u32 = 1;
/// Maximum selectable wait/sleep duration, in game hours.
pub const MAX_REST_HOURS: u32 = 24;

/// FO3's `Timescale` global: game minutes which pass per real-world minute.
/// The vanilla default is 30. It is a GLOB, not a GMST.
/// Source: https://geckwiki.com/index.php?title=List_of_Fallout_3_Global_Variables
pub const TIMESCALE_GLOBAL_EDID: &str = "Timescale";
pub const DEFAULT_TIMESCALE: f32 = 30.0;

/// UNSURE: no wait/sleep-specific GMST has been verified; keep this empty rather
/// than inventing an EDID. `Timescale` is a GLOB. xEdit distinguishes GLOB and
/// GMST records in the FO3 schema; an ESM scan is still required to prove whether
/// any other wait/sleep-related GMST exists.
/// Sources:
/// - https://raw.githubusercontent.com/TES5Edit/TES5Edit/dev-4.1.6/Core/wbDefinitionsFO3.pas
/// - https://tes5edit.github.io/fopdoc/Fallout3/Records/GMST.html
pub const RELEVANT_GMST_EDIDS: &[&str] = &[];

/// Hidden Well Rested effect: +10% XP for 8 in-game hours after qualifying sleep.
/// The hidden PERK/ENCH/effect record EDID was not verified from Fallout3.esm.
pub const WELL_RESTED_RECORD_EDID: Option<&str> = None; // UNSURE: ESM lookup required.
/// Minimum sleep length (hours) to earn Well Rested (UESP).
pub const WELL_RESTED_MIN_SLEEP_HOURS: u32 = 6;
pub const WELL_RESTED_XP_BONUS: f32 = 0.10;
pub const WELL_RESTED_DURATION_HOURS: u32 = 8;
/// Broken Steel's Deep Sleep grants the Well Rested effect for 8 in-game hours.
pub const DEEP_SLEEP_PERK_EDID: Option<&str> = None; // UNSURE: ESM lookup required.
pub const RAD_ABSORPTION_PERK_EDID: Option<&str> = None; // UNSURE: ESM lookup required.
pub const DEEP_SLEEP_DURATION_HOURS: u32 = 8;

/// Broken Steel Rad Absorption: one rad removed per 20 real-world seconds.
/// The documented rate corresponds to 6 rads per in-game hour at Timescale 30.
/// Source: https://fallout.fandom.com/wiki/Rad_Absorption_%28Broken_Steel%29.
pub const RAD_ABSORPTION_REAL_SECONDS_PER_RAD: f32 = 20.0;
pub const REAL_SECONDS_PER_GAME_HOUR: f32 = 3_600.0;
/// At the vanilla Timescale of 30, Rad Absorption removes 6 rads per game hour.
pub const RAD_ABSORPTION_RADS_PER_GAME_HOUR_AT_DEFAULT_TIMESCALE: f32 = 6.0;

/// Fallout 3's Rad-X consumable record EDID.
pub const RAD_X_ITEM_EDID: &str = "RadX";
/// Rad-X's base resistance and duration; Medicine skill scales magnitude.
pub const RAD_X_BASE_RESISTANCE_PERCENT: f32 = 25.0;
pub const RAD_X_RESISTANCE_PER_MEDICINE_POINT: f32 = 0.5;
pub const RAD_X_MAX_MEDICINE_SKILL: u32 = 100;
pub const RAD_X_DURATION_MINUTES: u32 = 4;

/// FO3 Rad-X resistance percentage for the player's Medicine skill (0..=100).
/// Resistance is capped at 75% from Rad-X; the global radiation-resistance
/// cap is 85%, and at least +1 rad exposure remains in irradiated areas.
/// Source: https://fallout.fandom.com/wiki/Rad-X_%28Fallout_3%29
pub fn rad_x_resistance_percent(medicine_skill: u32) -> f32 {
    RAD_X_BASE_RESISTANCE_PERCENT
        + medicine_skill.min(RAD_X_MAX_MEDICINE_SKILL) as f32
            * RAD_X_RESISTANCE_PER_MEDICINE_POINT
}

/// State inputs required to evaluate one player wait or sleep action.
///
/// `bed_owned_by_player` should be true for a player-owned or rented bed.
/// `bed_owned_by_other` means the bed is explicitly owned by another actor;
/// that restriction still applies with Deep Sleep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RestState {
    pub current_hp: f32,
    pub max_hp: f32,
    pub rads: f32,
    /// Current `Timescale` global value (game minutes per real-world minute).
    pub timescale: f32,
    pub has_rad_absorption: bool,
    /// Informational state only: Rad-X does not bypass the irradiated-area rest gate.
    pub rad_x_active: bool,
    pub hostile_nearby: bool,
    pub trespassing: bool,
    pub airborne: bool,
    pub swimming: bool,
    pub being_irradiated: bool,
    pub in_dialogue: bool,
    pub has_bed: bool,
    pub bed_owned_by_player: bool,
    pub bed_owned_by_other: bool,
    pub has_deep_sleep: bool,
}

impl Default for RestState {
    fn default() -> Self {
        Self {
            current_hp: 100.0,
            max_hp: 100.0,
            rads: 0.0,
            timescale: DEFAULT_TIMESCALE,
            has_rad_absorption: false,
            rad_x_active: false,
            hostile_nearby: false,
            trespassing: false,
            airborne: false,
            swimming: false,
            being_irradiated: false,
            in_dialogue: false,
            has_bed: false,
            bed_owned_by_player: false,
            bed_owned_by_other: false,
            has_deep_sleep: false,
        }
    }
}

/// Outcome of an accepted wait/sleep action.
///
/// `rads_delta` is signed: negative values remove rads. A blocked or invalid
/// action returns all-zero fields, including `hours == 0`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WaitResult {
    pub hours: u32,
    pub hp_gain: f32,
    pub rads_delta: f32,
    pub well_rested: bool,
}

/// Evaluate an FO3 wait (`sleeping == false`) or bed-rest (`sleeping == true`).
///
/// Hours outside the game's selectable 1..=24 range are rejected. Both actions
/// are blocked by nearby hostiles, trespassing, airborne/swimming state,
/// radiation exposure, and dialogue. Sleeping additionally requires a bed
/// that is not owned by another actor. Sleeping restores HP to maximum at once;
/// waiting restores none. Qualifying owned-bed sleep grants Well Rested; with
/// Broken Steel's Deep Sleep, a non-NPC-owned bed also qualifies.
///
/// Sources:
/// - Wait gates: https://fallout.fandom.com/wiki/Waiting
/// - Sleep HP/limbs, bed ownership, radiation and Well Rested: https://fallout.fandom.com/wiki/Bed_%28Fallout_3%29
/// - Well Rested magnitude/duration: https://fallout.fandom.com/wiki/Well_Rested
/// - Deep Sleep: https://fallout.fandom.com/wiki/Deep_Sleep
/// - Selected sleep hours: https://geckwiki.com/index.php?title=GetPCSleepHours
/// - UNSURE: UESP did not independently verify these rules in this research pass;
///   Fallout3.esm must be scanned before asserting exact PERK/ENCH EDIDs.
pub fn wait(state: &RestState, hours: u32, sleeping: bool) -> WaitResult {
    if !(MIN_REST_HOURS..=MAX_REST_HOURS).contains(&hours) {
        return WaitResult::default();
    }

    if state.hostile_nearby
        || state.trespassing
        || state.airborne
        || state.swimming
        || state.being_irradiated
        || state.in_dialogue
    {
        return WaitResult::default();
    }

    if sleeping && (!state.has_bed || state.bed_owned_by_other) {
        return WaitResult::default();
    }

    let hp_gain = if sleeping {
        let max_hp = finite_nonnegative(state.max_hp);
        let current_hp = finite_nonnegative(state.current_hp).min(max_hp);
        max_hp - current_hp
    } else {
        0.0
    };

    let well_rested = sleeping && hours >= WELL_RESTED_MIN_SLEEP_HOURS
        && (state.bed_owned_by_player
            || (state.has_deep_sleep && !state.bed_owned_by_other));

    let rads_delta = rad_absorption_delta(state, hours);

    WaitResult {
        hours,
        hp_gain,
        rads_delta,
        well_rested,
    }
}

/// FO3 fast travel advances the game clock by one hour regardless of distance.
/// `distance_units` is retained for API compatibility and intentionally ignored.
/// There is no verified FO3 distance-based travel-speed GMST for this mechanic.
///
/// Source: https://fallout.fandom.com/wiki/Fast_travel
pub fn fast_travel_hours(_distance_units: f32) -> f32 {
    1.0
}

fn rad_absorption_delta(state: &RestState, hours: u32) -> f32 {
    if !state.has_rad_absorption {
        return 0.0;
    }

    let current_rads = finite_nonnegative(state.rads);
    if current_rads == 0.0 {
        return 0.0;
    }

    let timescale = if state.timescale.is_finite() && state.timescale > 0.0 {
        state.timescale
    } else {
        DEFAULT_TIMESCALE
    };
    let real_seconds_per_game_hour = REAL_SECONDS_PER_GAME_HOUR / timescale;
    let rads_per_game_hour = real_seconds_per_game_hour / RAD_ABSORPTION_REAL_SECONDS_PER_RAD;
    let reduction = rads_per_game_hour * hours as f32;

    -current_rads.min(reduction)
}

fn finite_nonnegative(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_state() -> RestState {
        RestState {
            current_hp: 70.0,
            max_hp: 100.0,
            rads: 100.0,
            ..RestState::default()
        }
    }

    #[test]
    fn one_hour_wait_advances_time_without_healing() {
        let state = test_state();
        let result = wait(&state, 1, false);

        assert_eq!(result.hours, 1);
        assert_eq!(result.hp_gain, 0.0);
        assert_eq!(result.rads_delta, 0.0);
        assert!(!result.well_rested);
    }

    #[test]
    fn eight_hour_owned_bed_sleep_heals_and_grants_well_rested() {
        let state = RestState {
            has_bed: true,
            bed_owned_by_player: true,
            ..test_state()
        };
        let result = wait(&state, 8, true);

        assert_eq!(result.hours, 8);
        assert_eq!(result.hp_gain, 30.0);
        assert!(result.well_rested);
    }

    #[test]
    fn eight_hour_unowned_bed_sleep_heals_without_well_rested() {
        let state = RestState {
            has_bed: true,
            bed_owned_by_player: false,
            has_deep_sleep: false,
            ..test_state()
        };
        let result = wait(&state, 8, true);

        assert_eq!(result.hours, 8);
        assert_eq!(result.hp_gain, 30.0);
        assert!(!result.well_rested);
    }

    #[test]
    fn deep_sleep_grants_well_rested_in_an_unowned_bed() {
        let state = RestState {
            has_bed: true,
            has_deep_sleep: true,
            ..test_state()
        };
        let result = wait(&state, 8, true);

        assert_eq!(result.hours, 8);
        assert!(result.well_rested);
    }

    #[test]
    fn fast_travel_is_one_hour_even_over_ten_thousand_units() {
        assert_eq!(fast_travel_hours(10_000.0), 1.0);
    }

    #[test]
    fn rad_x_resistance_scales_with_medicine_skill() {
        assert_eq!(rad_x_resistance_percent(0), 25.0);
        assert_eq!(rad_x_resistance_percent(50), 50.0);
        assert_eq!(rad_x_resistance_percent(100), 75.0);
        assert_eq!(rad_x_resistance_percent(150), 75.0);
    }

    #[test]
    fn rad_absorption_removes_six_rads_per_game_hour_at_default_timescale() {
        let state = RestState {
            has_rad_absorption: true,
            ..test_state()
        };
        let result = wait(&state, 8, false);

        assert_eq!(result.hours, 8);
        assert_eq!(result.rads_delta, -48.0);
    }

    #[test]
    fn rad_x_does_not_allow_rest_while_being_irradiated() {
        let state = RestState {
            has_bed: true,
            bed_owned_by_player: true,
            being_irradiated: true,
            rad_x_active: true,
            ..test_state()
        };
        let result = wait(&state, 8, true);

        assert_eq!(result, WaitResult::default());
    }

    #[test]
    fn npc_owned_bed_is_blocked_even_with_deep_sleep() {
        let state = RestState {
            has_bed: true,
            bed_owned_by_other: true,
            has_deep_sleep: true,
            ..test_state()
        };
        assert_eq!(wait(&state, 8, true), WaitResult::default());
    }

    #[test]
    fn invalid_hours_are_rejected() {
        let state = test_state();
        assert_eq!(wait(&state, 0, false), WaitResult::default());
        assert_eq!(wait(&state, 25, false), WaitResult::default());
    }
}
