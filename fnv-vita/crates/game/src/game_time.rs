//! Fallout: New Vegas game clock and the time effects exposed to the game loop.
//!
//! The caller resolves the six `GLOB` FormIDs from the game's own records. No
//! FormIDs, game settings, cell timestamps, or actor lists are embedded here.
//! All global reads and writes go through the supplied callback:
//! `FnMut(form_id, None)` reads; `FnMut(form_id, Some(value))` writes.
//!
//! This module deliberately uses `f32` at the global boundary. In particular,
//! the real-time path does not keep a higher-precision accumulator for
//! `GameDaysPassed`: when a frame-sized increment rounds back to the same
//! global value, the vanilla-compatible real-time update is treated as stalled.
//! An explicit wait/sleep time jump bypasses that real-time precision gate.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeGlobalIds {
    pub time_scale: u32,
    pub game_hour: u32,
    pub game_days_passed: u32,
    pub game_day: u32,
    pub game_month: u32,
    pub game_year: u32,
}

impl TimeGlobalIds {
    /// FormIDs are supplied by the caller after resolving the original GLOBs.
    pub const fn new(
        time_scale: u32,
        game_hour: u32,
        game_days_passed: u32,
        game_day: u32,
        game_month: u32,
        game_year: u32,
    ) -> Self {
        Self {
            time_scale,
            game_hour,
            game_days_passed,
            game_day,
            game_month,
            game_year,
        }
    }

    fn is_valid(self) -> bool {
        let ids = [
            self.time_scale,
            self.game_hour,
            self.game_days_passed,
            self.game_day,
            self.game_month,
            self.game_year,
        ];
        ids.iter().all(|id| *id != 0)
            && ids.iter().enumerate().all(|(index, id)| {
                !ids[index + 1..].iter().any(|other| other == id)
            })
    }
}

/// The effects of one successful clock update.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TimeAdvance {
    /// Requested number of game hours before vanilla f32 precision effects.
    pub requested_hours: f32,
    /// Number of game hours actually applied to the calendar.
    pub elapsed_hours: f32,
    /// Number of midnight boundaries crossed by this update.
    pub midnights_crossed: u32,
    /// Wait/sleep jumps request package evaluation once the jump has finished.
    /// Ordinary real-time AI scheduling remains the responsibility of the AI loop.
    pub reevaluate_ai_packages: bool,
    /// Cell expiry is checked when a cell is revisited, not by resetting every
    /// cell at the moment this flag is set.
    pub check_cell_respawn_on_reentry: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellRespawnStatus {
    /// No usable detach timestamp or invalid time/settings data.
    Unknown,
    /// A valid detach timestamp exists, but the interval has not elapsed.
    NotExpired,
    /// The original reset-sentinel timestamp was stored, or the interval elapsed.
    Expired,
}

/// Stateless clock adapter. The game loop owns the global store and the IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GameTime {
    ids: TimeGlobalIds,
}

impl GameTime {
    pub const fn new(ids: TimeGlobalIds) -> Self {
        Self { ids }
    }

    /// Advances ordinary real time using `TimeScale` (game minutes per real minute).
    ///
    /// `GameDaysPassed` is updated with a single f32 global addition per call. If
    /// that addition rounds to the same value, the vanilla real-time clock stall
    /// is retained and the coupled hour/date globals are not advanced either.
    pub fn advance_real(
        &self,
        dt_seconds: f32,
        globals: &mut dyn FnMut(u32, Option<f32>) -> f32,
    ) -> TimeAdvance {
        if !self.ids.is_valid() || !dt_seconds.is_finite() || dt_seconds <= 0.0 {
            return TimeAdvance::default();
        }
        let time_scale = read_global(globals, self.ids.time_scale);
        if !time_scale.is_finite() || time_scale <= 0.0 {
            return TimeAdvance::default();
        }

        // TimeScale is game-minutes per real minute:
        // real seconds * game minutes / 3600 = game hours.
        let hours = dt_seconds * time_scale / 3600.0;
        if !hours.is_finite() || hours <= 0.0 {
            return TimeAdvance::default();
        }
        self.advance_by_hours(hours, false, globals)
    }

    /// Advances an explicit sleep/wait/fast-forward duration in game hours.
    ///
    /// This path does not apply `TimeScale`: the requested duration is already
    /// expressed in game hours. A successful jump requests AI package evaluation
    /// at the end of the jump; cell expiry remains an on-reentry check.
    pub fn advance_hours(
        &self,
        hours: f32,
        globals: &mut dyn FnMut(u32, Option<f32>) -> f32,
    ) -> TimeAdvance {
        if !self.ids.is_valid() || !hours.is_finite() || hours <= 0.0 {
            return TimeAdvance::default();
        }
        self.advance_by_hours(hours, true, globals)
    }

    fn advance_by_hours(
        &self,
        requested_hours: f32,
        is_time_jump: bool,
        globals: &mut dyn FnMut(u32, Option<f32>) -> f32,
    ) -> TimeAdvance {
        let empty = TimeAdvance {
            requested_hours,
            ..TimeAdvance::default()
        };
        let game_days_passed = read_global(globals, self.ids.game_days_passed);
        let game_hour = read_global(globals, self.ids.game_hour);
        let game_day = read_global(globals, self.ids.game_day);
        let game_month = read_global(globals, self.ids.game_month);
        let game_year = read_global(globals, self.ids.game_year);

        if !game_days_passed.is_finite()
            || !game_hour.is_finite()
            || !(0.0..24.0).contains(&game_hour)
            || !game_day.is_finite()
            || !game_month.is_finite()
            || !game_year.is_finite()
        {
            return empty;
        }

        // Keep the f32 operation at the GLOB boundary. This intentionally allows
        // a small frame delta to disappear at large GameDaysPassed values.
        let new_days_passed = game_days_passed + requested_hours / 24.0;
        if !new_days_passed.is_finite() {
            return empty;
        }
        if !is_time_jump && new_days_passed == game_days_passed {
            return empty;
        }

        let total_hours = game_hour + requested_hours;
        if !total_hours.is_finite() {
            return empty;
        }
        let crossed_days_f = (total_hours / 24.0).floor();
        if !crossed_days_f.is_finite()
            || crossed_days_f < 0.0
            || crossed_days_f > u64::MAX as f32
        {
            return empty;
        }
        let new_hour = total_hours - crossed_days_f * 24.0;
        if !(0.0..24.0).contains(&new_hour) {
            return empty;
        }

        // The game stores the month as 0..11 and the day as 1..31. Fractional
        // values in the short-like date globals are truncated as native casts do.
        let day = game_day as i64;
        let month = game_month as i64;
        let year = game_year as i64;
        if !(0..12).contains(&month) || day < 1 || day > days_in_month(month) {
            return empty;
        }
        let crossed_days = crossed_days_f as u64;
        let Some((new_day, new_month, new_year)) =
            advance_calendar(day, month, year, crossed_days)
        else {
            return empty;
        };

        // Keep the writes grouped after validation so a malformed calendar does
        // not leave half of the clock globals updated.
        write_global(globals, self.ids.game_hour, new_hour);
        write_global(globals, self.ids.game_days_passed, new_days_passed);
        write_global(globals, self.ids.game_day, new_day as f32);
        write_global(globals, self.ids.game_month, new_month as f32);
        write_global(globals, self.ids.game_year, new_year as f32);

        TimeAdvance {
            requested_hours,
            elapsed_hours: requested_hours,
            midnights_crossed: crossed_days.min(u32::MAX as u64) as u32,
            reevaluate_ai_packages: is_time_jump,
            check_cell_respawn_on_reentry: true,
        }
    }
}

fn read_global(
    globals: &mut dyn FnMut(u32, Option<f32>) -> f32,
    form_id: u32,
) -> f32 {
    globals(form_id, None)
}

fn write_global(
    globals: &mut dyn FnMut(u32, Option<f32>) -> f32,
    form_id: u32,
    value: f32,
) {
    let _ = globals(form_id, Some(value));
}

fn days_in_month(month: i64) -> i64 {
    match month {
        0 | 2 | 4 | 6 | 7 | 9 | 11 => 31,
        1 => 28,
        3 | 5 | 8 | 10 => 30,
        _ => 0,
    }
}

fn advance_calendar(
    mut day: i64,
    mut month: i64,
    mut year: i64,
    mut remaining_days: u64,
) -> Option<(i64, i64, i64)> {
    while remaining_days != 0 {
        // A complete game year is always 365 days; February is never a leap
        // month in the Fallout calendar.
        if month == 0 && day == 1 {
            let whole_years = remaining_days / 365;
            if whole_years != 0 {
                let whole_years = i64::try_from(whole_years).ok()?;
                year = year.checked_add(whole_years)?;
                remaining_days %= 365;
                if remaining_days == 0 {
                    break;
                }
            }
        }

        let month_days = days_in_month(month) as u64;
        let until_next_month = month_days.checked_sub(day as u64)?.checked_add(1)?;
        if remaining_days < until_next_month {
            day = day.checked_add(remaining_days as i64)?;
            remaining_days = 0;
        } else {
            remaining_days -= until_next_month;
            day = 1;
            month += 1;
            if month == 12 {
                month = 0;
                year = year.checked_add(1)?;
            }
        }
    }
    Some((day, month, year))
}

/// Tests whether a detached cell has reached its original respawn threshold.
///
/// `current_game_days_passed` is the current `GameDaysPassed` GLOB. The detach
/// timestamp is in whole game hours. `i_hours_to_respawn_cell` must come from
/// the loaded game settings (the vanilla default is 72; it is not embedded here).
/// The original rule compares whole elapsed game hours, not fractional hours.
pub fn cell_respawn_status(
    current_game_days_passed: f32,
    detach_time_hours: i32,
    i_hours_to_respawn_cell: i32,
) -> CellRespawnStatus {
    if detach_time_hours == -1 || detach_time_hours == -2 {
        return CellRespawnStatus::Expired;
    }
    if detach_time_hours <= 0
        || !current_game_days_passed.is_finite()
        || i_hours_to_respawn_cell < 0
    {
        return CellRespawnStatus::Unknown;
    }
    let now_hours_f = (current_game_days_passed * 24.0).floor();
    if !now_hours_f.is_finite()
        || now_hours_f < i64::MIN as f32
        || now_hours_f > i64::MAX as f32
    {
        return CellRespawnStatus::Unknown;
    }
    let elapsed_hours = (now_hours_f as i64) - i64::from(detach_time_hours);
    if elapsed_hours >= i64::from(i_hours_to_respawn_cell) {
        CellRespawnStatus::Expired
    } else {
        CellRespawnStatus::NotExpired
    }
}

#[cfg(test)]
mod tests {
    use super::{
        cell_respawn_status, CellRespawnStatus, GameTime, TimeGlobalIds,
    };

    fn ids() -> TimeGlobalIds {
        // Synthetic IDs only; tests do not depend on FalloutNV.esm.
        TimeGlobalIds::new(1, 2, 3, 4, 5, 6)
    }

    fn access(values: &mut [f32; 6]) -> impl FnMut(u32, Option<f32>) -> f32 + '_ {
        move |form_id, new_value| {
            let index = match form_id {
                1 => 0,
                2 => 1,
                3 => 2,
                4 => 3,
                5 => 4,
                6 => 5,
                _ => panic!("unexpected synthetic global FormID {form_id}"),
            };
            if let Some(value) = new_value {
                values[index] = value;
            }
            values[index]
        }
    }

    #[test]
    fn time_scale_30_advances_one_game_hour_in_two_real_minutes() {
        let game_time = GameTime::new(ids());
        let mut values = [30.0, 12.0, 5.0, 19.0, 9.0, 2281.0];
        let report;
        {
            let mut globals = access(&mut values);
            report = game_time.advance_real(120.0, &mut globals);
        }
        assert!((values[1] - 13.0).abs() < 0.0001);
        assert!((values[2] - (5.0 + 1.0 / 24.0)).abs() < 0.0001);
        assert_eq!(report.requested_hours, 1.0);
        assert_eq!(report.elapsed_hours, 1.0);
        assert!(!report.reevaluate_ai_packages);
    }

    #[test]
    fn wait_rolls_midnight_month_and_year() {
        let game_time = GameTime::new(ids());
        let mut values = [30.0, 23.5, 5.0, 31.0, 11.0, 2281.0];
        let report;
        {
            let mut globals = access(&mut values);
            report = game_time.advance_hours(1.0, &mut globals);
        }
        assert_eq!(values[1], 0.5);
        assert_eq!(values[3], 1.0);
        assert_eq!(values[4], 0.0);
        assert_eq!(values[5], 2282.0);
        assert_eq!(report.midnights_crossed, 1);
        assert!(report.reevaluate_ai_packages);
        assert!(report.check_cell_respawn_on_reentry);
    }

    #[test]
    fn february_has_twenty_eight_days_even_in_a_leap_numbered_year() {
        let game_time = GameTime::new(ids());
        let mut values = [30.0, 23.5, 5.0, 28.0, 1.0, 2284.0];
        {
            let mut globals = access(&mut values);
            game_time.advance_hours(1.0, &mut globals);
        }
        assert_eq!(values[1], 0.5);
        assert_eq!(values[3], 1.0);
        assert_eq!(values[4], 2.0);
        assert_eq!(values[5], 2284.0);
    }

    #[test]
    fn real_time_retains_the_vanilla_large_days_passed_precision_stall_but_wait_advances() {
        let game_time = GameTime::new(ids());
        let mut values = [30.0, 12.0, 200.0, 19.0, 9.0, 2281.0];
        let real_report;
        {
            let mut globals = access(&mut values);
            real_report = game_time.advance_real(1.0 / 60.0, &mut globals);
        }
        assert_eq!(real_report.elapsed_hours, 0.0);
        assert_eq!(values[1], 12.0);
        assert_eq!(values[2], 200.0);

        {
            let mut globals = access(&mut values);
            game_time.advance_hours(1.0, &mut globals);
        }
        assert!((values[1] - 13.0).abs() < 0.0001);
        assert!(values[2] > 200.0);
    }

    #[test]
    fn zero_or_negative_time_scale_pauses_real_time() {
        let game_time = GameTime::new(ids());
        let mut values = [0.0, 12.0, 5.0, 19.0, 9.0, 2281.0];
        {
            let mut globals = access(&mut values);
            game_time.advance_real(3600.0, &mut globals);
        }
        assert_eq!(values[1], 12.0);
        assert_eq!(values[2], 5.0);
    }

    #[test]
    fn cell_respawn_uses_whole_hours_and_loaded_setting() {
        // GameDaysPassed=20 means floor(20 * 24) = 480 whole game hours.
        assert_eq!(
            cell_respawn_status(20.0, 408, 72),
            CellRespawnStatus::Expired
        );
        assert_eq!(
            cell_respawn_status(20.0, 409, 72),
            CellRespawnStatus::NotExpired
        );
        assert_eq!(
            cell_respawn_status(20.0, 408, 96),
            CellRespawnStatus::NotExpired
        );
    }

    #[test]
    fn cell_respawn_preserves_native_reset_sentinels_and_unknown_timestamp() {
        assert_eq!(
            cell_respawn_status(20.0, -1, 72),
            CellRespawnStatus::Expired
        );
        assert_eq!(
            cell_respawn_status(20.0, -2, 72),
            CellRespawnStatus::Expired
        );
        assert_eq!(
            cell_respawn_status(20.0, 0, 72),
            CellRespawnStatus::Unknown
        );
    }
}
