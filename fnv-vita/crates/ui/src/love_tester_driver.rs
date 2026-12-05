//! LoveTesterMenu (class 0x432, the Vit-o-matic Vigor Tester SPECIAL machine) — page and point
//! logic only (c-300). The 3D machine (InitMachine/RenderMachine) is the renderer's job.
//!
//! Sources (confirmed, nv-rs translations of FalloutNV.exe 1.4.0.525):
//! - constructor (menumanager.rs): state +0x48 = 0, chosen +0x4c = 1;
//! - 007915f0 Create_ov2(points) keeps the points (+0x58); 007915e0 Create() = 0x23 points;
//! - 00794d30: the page's actor value = state + 4 on states 1..=7; on the summary (8) the
//!   chosen value + 4 only when 004b71d0 answers true (`summary_edit` here); else none;
//! - 00791e40 DoClick: 0/1 turn page (forward/back), 2/3 raise/lower, 4 finish, 6/7 chosen
//!   down (above 1) / up (below 7) on the summary;
//! - 007949f0 TurnPage: forward below 8 → next, back above 0 → previous (page sound);
//!   forward on 8 finishes when all points are spent, else the refused sound;
//! - change_value: raise to min(v+1, 10) only while points used < available; lower to
//!   max(v-1, 1); written with SetActorBaseValue on the player;
//! - 00794d80 GetTotalPointsUsed = sum of the player's base values 5..=11 (wrapping).

/// Actor value index of Strength; the seven SPECIAL values are 5..=11.
pub const AV_STRENGTH: u32 = 5;
/// The summary page.
pub const STATE_SUMMARY: i32 = 8;
/// 007915e0 `LoveTesterMenu::Create()` default points.
pub const DEFAULT_POINTS: i32 = 0x23;

/// What a click did, for the caller's sounds and refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoveTesterEvent {
    Nothing,
    PageTurned,
    ValueUp,
    ValueDown,
    /// Value buttons pressed but the value stayed (no sound, page refreshed).
    ValueUnchanged,
    ChoiceMoved,
    /// Finish sound; the machine closes (007917a0).
    Finished,
    /// Refused sound (points left to spend).
    Refused,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoveTester {
    /// +0x48: 0 = intro, 1..=7 = Strength..Luck, 8 = summary.
    pub state: i32,
    /// +0x4c: the summary's chosen value (1..=7).
    pub chosen: i32,
    /// +0x58 iAvailablePoints.
    pub available: i32,
    /// 004b71d0 (CHOICE false until decoded: a global byte + string check, not hardcore mode).
    pub summary_edit: bool,
    pub closed: bool,
}

impl LoveTester {
    pub fn new(points: Option<i32>) -> Self {
        Self { state: 0, chosen: 1, available: points.unwrap_or(DEFAULT_POINTS), summary_edit: false, closed: false }
    }

    /// 00794d30: the actor value the current page edits.
    pub fn page_value_index(&self) -> Option<u32> {
        match self.state {
            1..=7 => Some((self.state + 4) as u32),
            STATE_SUMMARY if self.summary_edit => Some((self.chosen + 4) as u32),
            _ => None,
        }
    }

    /// 00794d80 over `special` = the player's base values 5..=11 in order.
    pub fn points_used(special: &[i32; 7]) -> i32 {
        special.iter().fold(0i32, |sum, value| sum.wrapping_add(*value))
    }

    pub fn points_left(&self, special: &[i32; 7]) -> i32 {
        self.available - Self::points_used(special)
    }

    /// 00791e40 DoClick. `page_animation_done` = +0x54 (turns wait for it).
    pub fn click(&mut self, id: u32, special: &mut [i32; 7], page_animation_done: bool) -> LoveTesterEvent {
        if self.closed {
            return LoveTesterEvent::Nothing;
        }
        match id {
            0 | 1 if page_animation_done => self.turn_page(id == 0, special),
            0 | 1 => LoveTesterEvent::Nothing,
            2 | 3 => {
                let Some(index) = self.page_value_index() else { return LoveTesterEvent::ValueUnchanged };
                let slot = (index - AV_STRENGTH) as usize;
                let before = special[slot];
                if id == 2 {
                    if Self::points_used(special) < self.available {
                        special[slot] = (before.wrapping_add(1)).min(10);
                    }
                } else {
                    special[slot] = (before.wrapping_sub(1)).max(1);
                }
                let after = special[slot];
                if before > after { LoveTesterEvent::ValueDown } else if before < after { LoveTesterEvent::ValueUp } else { LoveTesterEvent::ValueUnchanged }
            }
            4 => self.finish(special),
            6 if self.state == STATE_SUMMARY && self.chosen > 1 => { self.chosen -= 1; LoveTesterEvent::ChoiceMoved }
            7 if self.state == STATE_SUMMARY && self.chosen < 7 => { self.chosen += 1; LoveTesterEvent::ChoiceMoved }
            _ => LoveTesterEvent::Nothing,
        }
    }

    /// 007927a0 DoKey / gamepad raise (`raise_page_value`): clicks up only with a page value,
    /// points left and the value below 10; lower only with the value above 1.
    pub fn raise(&mut self, special: &mut [i32; 7]) -> LoveTesterEvent {
        match self.page_value_index() {
            Some(index) if Self::points_used(special) < self.available && special[(index - AV_STRENGTH) as usize] < 10 => self.click(2, special, true),
            _ => LoveTesterEvent::Nothing,
        }
    }

    pub fn lower(&mut self, special: &mut [i32; 7]) -> LoveTesterEvent {
        match self.page_value_index() {
            Some(index) if special[(index - AV_STRENGTH) as usize] > 1 => self.click(3, special, true),
            _ => LoveTesterEvent::Nothing,
        }
    }

    fn turn_page(&mut self, forward: bool, special: &[i32; 7]) -> LoveTesterEvent {
        if forward {
            if self.state < STATE_SUMMARY {
                self.state += 1;
                LoveTesterEvent::PageTurned
            } else {
                self.finish(special)
            }
        } else if self.state > 0 {
            self.state -= 1;
            LoveTesterEvent::PageTurned
        } else {
            LoveTesterEvent::Nothing
        }
    }

    fn finish(&mut self, special: &[i32; 7]) -> LoveTesterEvent {
        if Self::points_used(special) == self.available {
            self.closed = true;
            LoveTesterEvent::Finished
        } else {
            LoveTesterEvent::Refused
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vcg01_forty_points_from_all_fives() {
        let mut special = [5; 7];
        let mut machine = LoveTester::new(Some(40));
        assert_eq!(machine.points_left(&special), 5);
        assert_eq!(machine.click(2, &mut special, true), LoveTesterEvent::ValueUnchanged); // intro: no value
        assert_eq!(machine.click(0, &mut special, false), LoveTesterEvent::Nothing); // animation running
        assert_eq!(machine.click(0, &mut special, true), LoveTesterEvent::PageTurned);
        assert_eq!(machine.page_value_index(), Some(5));
        for _ in 0..5 { assert_eq!(machine.raise(&mut special), LoveTesterEvent::ValueUp); }
        assert_eq!(special[0], 10);
        assert_eq!(machine.raise(&mut special), LoveTesterEvent::Nothing); // at 10 / no points
        assert_eq!(machine.lower(&mut special), LoveTesterEvent::ValueDown);
        assert_eq!(machine.click(4, &mut special, true), LoveTesterEvent::Refused);
        assert_eq!(machine.raise(&mut special), LoveTesterEvent::ValueUp);
        for _ in 0..7 { machine.click(0, &mut special, true); }
        assert_eq!(machine.state, STATE_SUMMARY);
        assert_eq!(machine.page_value_index(), None);
        assert_eq!(machine.click(0, &mut special, true), LoveTesterEvent::Finished);
        assert!(machine.closed);
    }

    #[test]
    fn lower_stops_at_one_and_raise_needs_points() {
        let mut special = [1, 1, 1, 1, 1, 1, 1];
        let mut machine = LoveTester::new(None);
        assert_eq!(machine.available, 35);
        machine.state = 3;
        assert_eq!(machine.click(3, &mut special, true), LoveTesterEvent::ValueUnchanged);
        assert_eq!(machine.lower(&mut special), LoveTesterEvent::Nothing);
        machine.state = STATE_SUMMARY;
        assert_eq!(machine.click(6, &mut special, true), LoveTesterEvent::Nothing);
        assert_eq!(machine.click(7, &mut special, true), LoveTesterEvent::ChoiceMoved);
        machine.state = 0;
        assert_eq!(machine.click(1, &mut special, true), LoveTesterEvent::Nothing);
    }
}
