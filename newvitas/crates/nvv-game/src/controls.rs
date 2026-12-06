//! The Ready Item button (SQUARE on the Vita, as the PlayStation 3 release's reload
//! button) and the short input buffer that keeps a press alive for a moment.
//!
//! Ready Item [NVForever engine/nvf-play/src/control.rs: "with the weapon away, draws
//! it; with it out, a tap reloads and a hold puts it away"; the hold's length is a
//! hypothesis there (0.5 s), [`HOLSTER_HOLD`] here]: with the weapon put away a press draws
//! it at once; with it out, a release before [`HOLSTER_HOLD`] reloads and holding that
//! long puts it away (once a hold).

/// Seconds Ready Item is held with the weapon out to put it away [design: 0.4 s, inside
/// the 0.35–0.45 s the owner asked for; NVForever's hypothesis is 0.5 s].
pub const HOLSTER_HOLD: f32 = 0.4;
/// Seconds a press waits for the action it asks for to become possible [design].
pub const BUFFER: f32 = 0.1;

/// What a Ready Item press or hold asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ready {
    Draw,
    Reload,
    Holster,
}

/// The Ready Item button's state between frames.
#[derive(Clone, Copy, Debug, Default)]
pub struct ReadyButton {
    /// Seconds held, and whether this hold already did its action.
    held: Option<(f32, bool)>,
}

impl ReadyButton {
    /// One frame: `down` the button now, `out` whether the weapon is out (drawn or on
    /// its way out). Returns what it asks for this frame.
    pub fn update(&mut self, down: bool, out: bool, dt: f32) -> Option<Ready> {
        let dt = dt.clamp(0.0, 0.1);
        match (self.held, down) {
            (None, true) => {
                if !out {
                    // Away: drawn on the press; this hold is spent.
                    self.held = Some((0.0, true));
                    return Some(Ready::Draw);
                }
                self.held = Some((0.0, false));
                None
            }
            (Some((t, used)), true) => {
                let t2 = t + dt;
                if !used && out && t2 >= HOLSTER_HOLD {
                    self.held = Some((t2, true));
                    return Some(Ready::Holster);
                }
                self.held = Some((t2, used));
                None
            }
            (Some((t, used)), false) => {
                self.held = None;
                (!used && t < HOLSTER_HOLD && out).then_some(Ready::Reload)
            }
            (None, false) => None,
        }
    }

    /// A press a menu took (its Take All or Accept closed it): this hold does nothing,
    /// neither now nor on its release.
    pub fn swallow(&mut self) {
        self.held = Some((self.held.map_or(0.0, |h| h.0), true));
    }

    /// Forgets a hold (a menu opened over it): its release does nothing.
    pub fn cancel(&mut self) {
        if let Some((t, _)) = self.held {
            self.held = Some((t, true));
        }
    }
}

/// One pending press of `T`, kept for [`BUFFER`] seconds until the game can act on it.
#[derive(Clone, Copy, Debug)]
pub struct Buffered<T: Copy> {
    pending: Option<(T, f32)>,
}

impl<T: Copy> Default for Buffered<T> {
    fn default() -> Self {
        Buffered { pending: None }
    }
}

impl<T: Copy> Buffered<T> {
    /// A press of `what` (replaces one waiting).
    pub fn press(&mut self, what: T) {
        self.pending = Some((what, BUFFER));
    }

    /// The press waiting, taken if `can` says it can be done now; the wait runs down by
    /// `dt` otherwise and the press is dropped past [`BUFFER`].
    pub fn take_if(&mut self, dt: f32, can: impl FnOnce(T) -> bool) -> Option<T> {
        let (what, left) = self.pending?;
        if can(what) {
            self.pending = None;
            return Some(what);
        }
        let left = left - dt.max(0.0);
        self.pending = (left > 0.0).then_some((what, left));
        None
    }

    pub fn clear(&mut self) {
        self.pending = None;
    }

    pub fn waiting(&self) -> bool {
        self.pending.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(b: &mut ReadyButton, frames: &[(bool, bool)]) -> Vec<Option<Ready>> {
        frames.iter().map(|&(down, out)| b.update(down, out, 1.0 / 30.0)).collect()
    }

    #[test]
    fn a_tap_with_the_weapon_out_reloads_on_release() {
        let mut b = ReadyButton::default();
        let got = run(&mut b, &[(true, true), (true, true), (false, true)]);
        assert_eq!(got, vec![None, None, Some(Ready::Reload)]);
    }

    #[test]
    fn a_hold_puts_it_away_once_and_its_release_does_nothing() {
        let mut b = ReadyButton::default();
        let mut got = Vec::new();
        for _ in 0..20 {
            got.push(b.update(true, true, 1.0 / 30.0));
        }
        let holsters = got.iter().filter(|g| **g == Some(Ready::Holster)).count();
        assert_eq!(holsters, 1);
        // Put away at about 0.4 s: the 12th or 13th frame at 30 a second.
        let at = got.iter().position(|g| *g == Some(Ready::Holster)).unwrap();
        assert!((11..=12).contains(&at), "holstered at frame {at}");
        assert_eq!(b.update(false, false, 1.0 / 30.0), None);
    }

    #[test]
    fn a_press_with_the_weapon_away_draws_at_once() {
        let mut b = ReadyButton::default();
        assert_eq!(b.update(true, false, 1.0 / 30.0), Some(Ready::Draw));
        // Held on after the draw: no holster, and no reload on release.
        for _ in 0..20 {
            assert_eq!(b.update(true, true, 1.0 / 30.0), None);
        }
        assert_eq!(b.update(false, true, 1.0 / 30.0), None);
    }

    #[test]
    fn a_long_frame_does_not_skip_the_hold() {
        let mut b = ReadyButton::default();
        assert_eq!(b.update(true, true, 0.0), None);
        // A 0.5 s hitch is counted as 0.1 s.
        assert_eq!(b.update(true, true, 0.5), None);
    }

    #[test]
    fn a_buffered_press_waits_a_tenth_of_a_second() {
        let mut q = Buffered::default();
        q.press(Ready::Reload);
        assert_eq!(q.take_if(0.033, |_| false), None);
        assert_eq!(q.take_if(0.033, |_| false), None);
        assert_eq!(q.take_if(0.033, |_| true), Some(Ready::Reload));
        q.press(Ready::Reload);
        for _ in 0..4 {
            assert_eq!(q.take_if(0.033, |_| false), None);
        }
        assert!(!q.waiting(), "dropped after 0.1 s");
    }
}
