//! Fallout 3 / New Vegas game-clock globals.
//!
//! QPK v4 supplies the FormID/editor-ID association. This module stores only
//! the six FormIDs it needs, so advancing the clock performs no allocations.
use crate::host::GlobalValue; // c-206

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Clock {
    time_scale: Option<u32>,
    game_hour: Option<u32>,
    game_days_passed: Option<u32>,
    game_day: Option<u32>,
    game_month: Option<u32>,
    game_year: Option<u32>,
}

impl Clock {
    pub(super) fn bind_global(&mut self, form_id: u32, editor_id: &str) {
        if form_id == 0 {
            return;
        }
        let slot = if editor_id.eq_ignore_ascii_case("TimeScale") {
            &mut self.time_scale
        } else if editor_id.eq_ignore_ascii_case("GameHour") {
            &mut self.game_hour
        } else if editor_id.eq_ignore_ascii_case("GameDaysPassed") {
            &mut self.game_days_passed
        } else if editor_id.eq_ignore_ascii_case("GameDay") {
            &mut self.game_day
        } else if editor_id.eq_ignore_ascii_case("GameMonth") {
            &mut self.game_month
        } else if editor_id.eq_ignore_ascii_case("GameYear") {
            &mut self.game_year
        } else {
            return;
        };
        *slot = Some(form_id);
    }

    fn value(globals: &[GlobalValue], form_id: Option<u32>) -> Option<f64> {
        let form_id = form_id?;
        globals.iter()
            .find(|global| global.used && global.form_id == form_id)
            .map(|global| global.value)
    }

    fn set_value(globals: &mut [GlobalValue], form_id: Option<u32>, value: f64) {
        let Some(form_id) = form_id else { return; };
        if let Some(global) = globals.iter_mut()
            .find(|global| global.used && global.form_id == form_id)
        {
            global.value = value;
        }
    }

    pub(super) fn current_time(&self, globals: &[GlobalValue]) -> Option<f64> {
        Self::value(globals, self.game_hour).filter(|hour| hour.is_finite())
    }

    pub(super) fn day_of_week(&self, globals: &[GlobalValue]) -> Option<u8> {
        let days = Self::value(globals, self.game_days_passed)?;
        if !days.is_finite() {
            return None;
        }
        // GECK defines 0=Sunday..6=Saturday; New Vegas starts at 5 (Friday).
        Some(days.floor().rem_euclid(7.0) as u8)
    }

    pub(super) fn advance(&self, globals: &mut [GlobalValue], seconds: f64) {
        if !seconds.is_finite() || seconds <= 0.0 {
            return;
        }
        let (Some(scale), Some(hour), Some(days_passed), Some(day), Some(month), Some(year)) = (
            Self::value(globals, self.time_scale),
            Self::value(globals, self.game_hour),
            Self::value(globals, self.game_days_passed),
            Self::value(globals, self.game_day),
            Self::value(globals, self.game_month),
            Self::value(globals, self.game_year),
        ) else {
            return;
        };
        if !scale.is_finite() || scale <= 0.0
            || !hour.is_finite() || !(0.0..24.0).contains(&hour)
            || !days_passed.is_finite()
            || !day.is_finite()
            || !month.is_finite()
            || !year.is_finite()
        {
            return;
        }

        // TimeScale is game-minutes per real minute: seconds * scale / 3600
        // is the number of in-game hours elapsed.
        let elapsed_hours = seconds * scale / 3600.0;
        let total_hours = hour + elapsed_hours;
        let elapsed_days = elapsed_hours / 24.0;
        let new_days_passed = days_passed + elapsed_days;
        if !elapsed_hours.is_finite() || !total_hours.is_finite()
            || !elapsed_days.is_finite() || !new_days_passed.is_finite()
        {
            return;
        }
        let crossed_days_f = (total_hours / 24.0).floor();
        if crossed_days_f < 0.0 || crossed_days_f > u64::MAX as f64 {
            return;
        }
        let new_hour = total_hours - crossed_days_f * 24.0;
        if !(0.0..24.0).contains(&new_hour) {
            return;
        }

        let mut day = day as i64;
        let mut month = month as i64;
        let mut year = year as i64;
        if !(0..12).contains(&month) || day < 1
            || day > Self::days_in_month(month)
        {
            return;
        }
        let mut remaining = crossed_days_f as u64;
        while remaining != 0 {
            // The documented stock-game month lengths form a 365-day year.
            if month == 0 && day == 1 {
                let years = remaining / 365;
                if years != 0 {
                    let Some(years) = i64::try_from(years).ok() else { return; };
                    let Some(next_year) = year.checked_add(years) else { return; };
                    year = next_year;
                    remaining %= 365;
                    if remaining == 0 { break; }
                }
            }
            let month_days = Self::days_in_month(month) as u64;
            let until_next_month = month_days - day as u64 + 1;
            if remaining < until_next_month {
                day += remaining as i64;
                remaining = 0;
            } else {
                remaining -= until_next_month;
                day = 1;
                month += 1;
                if month == 12 {
                    month = 0;
                    let Some(next_year) = year.checked_add(1) else { return; };
                    year = next_year;
                }
            }
        }

        Self::set_value(globals, self.game_hour, new_hour);
        Self::set_value(globals, self.game_days_passed, new_days_passed);
        Self::set_value(globals, self.game_day, day as f64);
        Self::set_value(globals, self.game_month, month as f64);
        Self::set_value(globals, self.game_year, year as f64);
    }

    fn days_in_month(month: i64) -> i64 {
        match month {
            0 | 2 | 4 | 6 | 7 | 9 | 11 => 31,
            1 => 28,
            3 | 5 | 8 | 10 => 30,
            _ => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Clock;
    use crate::host::GlobalValue;

    fn setup(hour: f64, days: f64, day: f64, month: f64, year: f64) -> (Clock, [GlobalValue; 6]) {
        let mut clock = Clock::default();
        let globals = [
            GlobalValue { form_id: 1, value: 30.0, used: true },
            GlobalValue { form_id: 2, value: hour, used: true },
            GlobalValue { form_id: 3, value: days, used: true },
            GlobalValue { form_id: 4, value: day, used: true },
            GlobalValue { form_id: 5, value: month, used: true },
            GlobalValue { form_id: 6, value: year, used: true },
        ];
        for (id, name) in [
            (1, "TimeScale"), (2, "GameHour"), (3, "GameDaysPassed"),
            (4, "GameDay"), (5, "GameMonth"), (6, "GameYear"),
        ] {
            clock.bind_global(id, name);
        }
        (clock, globals)
    }

    fn value(globals: &[GlobalValue; 6], form_id: u32) -> f64 {
        globals.iter().find(|g| g.form_id == form_id).unwrap().value
    }

    #[test]
    fn timescale_30_advances_one_game_hour_in_two_real_minutes() {
        let (clock, mut globals) = setup(12.0, 5.0, 19.0, 9.0, 2281.0);
        clock.advance(&mut globals, 120.0);
        assert_eq!(value(&globals, 2), 13.0);
        assert!((value(&globals, 3) - (5.0 + 1.0 / 24.0)).abs() < 1e-12);
    }

    #[test]
    fn midnight_rolls_day_month_and_year() {
        let (clock, mut globals) = setup(23.5, 5.0, 31.0, 11.0, 2281.0);
        clock.advance(&mut globals, 120.0);
        assert_eq!(value(&globals, 2), 0.5);
        assert_eq!(value(&globals, 4), 1.0);
        assert_eq!(value(&globals, 5), 0.0);
        assert_eq!(value(&globals, 6), 2282.0);
    }

    #[test]
    fn february_rolls_after_twenty_eight_days() {
        let (clock, mut globals) = setup(23.5, 5.0, 28.0, 1.0, 2281.0);
        clock.advance(&mut globals, 120.0);
        assert_eq!(value(&globals, 4), 1.0);
        assert_eq!(value(&globals, 5), 2.0);
        assert_eq!(value(&globals, 6), 2281.0);
    }

    #[test]
    fn april_rolls_after_thirty_days() {
        let (clock, mut globals) = setup(23.5, 5.0, 30.0, 3.0, 2281.0);
        clock.advance(&mut globals, 120.0);
        assert_eq!(value(&globals, 4), 1.0);
        assert_eq!(value(&globals, 5), 4.0);
    }

    #[test]
    fn day_of_week_uses_zero_based_weekdays() {
        let (clock, globals) = setup(19.75, 5.5, 19.0, 9.0, 2281.0);
        assert_eq!(clock.current_time(&globals), Some(19.75));
        assert_eq!(clock.day_of_week(&globals), Some(5));
    }
}
