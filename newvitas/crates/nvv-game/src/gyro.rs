//! Fine aiming with the Vita's gyroscope down the sights: the device's turn rate (radians a
//! second, `SceMotionState.angularVelocity`) becomes a turn of the view, added on top of
//! the right stick, only while the player aims down the sights in live play.
//!
//! The device's axes: x to the right, y up the screen, z toward the player [documented:
//! Vita3K passes the host gyroscope's axes through for a landscape device]. Turning the
//! Vita to the left about y turns the view left (yaw grows); tilting its top toward the
//! player about x looks up (pitch grows) [design: the right-hand rule on those axes; to be
//! confirmed on the device].
//!
//! Every number here is [design].

/// The gyroscope's shaping.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GyroParams {
    /// Turn rates under this (radians a second) are hand tremor and sensor noise: dropped,
    /// and the rest is measured from it (no jump at its edge).
    pub deadzone: f32,
    /// The low-pass filter's time constant, seconds.
    pub smoothing: f32,
    /// View turn per device turn down iron sights and through a scope, before the view's
    /// own narrowing (which scales both).
    pub iron_sights: f32,
    pub scope: f32,
    /// Fastest view turn it gives, radians a second (a shake of the Vita is not a flick).
    pub max_rate: f32,
}

impl Default for GyroParams {
    fn default() -> Self {
        GyroParams { deadzone: 0.02, smoothing: 0.035, iron_sights: 1.0, scope: 0.7, max_rate: 6.0 }
    }
}

/// The longest frame the turn is made for (a 30 frames a second step).
pub const MAX_DT: f32 = 1.0 / 30.0;

/// The filtered turn rate between frames.
#[derive(Clone, Copy, Debug, Default)]
pub struct GyroAim {
    /// Filtered (yaw, pitch) rates, radians a second.
    rate: [f32; 2],
    pub params: GyroParams,
    /// The sensor's own offset (what it reads at rest), learned while not aiming: the reading's
    /// slow average while the device is nearly still. Without it a Vita whose gyroscope rests
    /// off zero looked down (or aside) by itself down the sights (device, 2026-11-30).
    bias: [f32; 3],
}

/// Readings under this (radians a second, each axis) count as nearly still for the offset.
const STILL: f32 = 0.2;
/// The offset's averaging time, seconds.
const BIAS_TIME: f32 = 3.0;

impl GyroAim {
    pub fn new(params: GyroParams) -> GyroAim {
        GyroAim { rate: [0.0; 2], params, bias: [0.0; 3] }
    }

    /// Drops what the filter holds (aiming ended, a menu opened).
    pub fn reset(&mut self) {
        self.rate = [0.0; 2];
    }

    /// One frame: the device's rate (`None`: no reading), whether gyro aiming applies now
    /// (down the sights in live play), the frame's seconds, the view's narrowing (aimed
    /// field of view over the hip one, 0..1) and whether it is a scope. Returns the view's
    /// (yaw, pitch) turn in radians, always finite; zero when it does not apply.
    pub fn step(&mut self, rate: Option<[f32; 3]>, active: bool, dt: f32, narrowing: f32, scoped: bool) -> (f32, f32) {
        let dt = if dt.is_finite() { dt.clamp(0.0, MAX_DT) } else { 0.0 };
        let Some(r) = rate.filter(|r| r.iter().all(|v| v.is_finite())) else {
            self.reset();
            return (0.0, 0.0);
        };
        if !active {
            // Not aiming: the offset follows the reading while the device is nearly still.
            if r.iter().zip(&self.bias).all(|(v, b)| (v - b).abs() < STILL) {
                let k = (dt / BIAS_TIME).min(1.0);
                for (b, v) in self.bias.iter_mut().zip(r) {
                    *b += (v - *b) * k;
                }
            }
            self.reset();
            return (0.0, 0.0);
        }
        let r = [r[0] - self.bias[0], r[1] - self.bias[1], r[2] - self.bias[2]];
        let p = self.params;
        let dead = |v: f32| v.signum() * (v.abs() - p.deadzone).max(0.0);
        let want = [dead(r[1]), dead(r[0])];
        let k = if p.smoothing > 0.0 { 1.0 - (-dt / p.smoothing).exp() } else { 1.0 };
        for (f, w) in self.rate.iter_mut().zip(want) {
            *f += (w - *f) * k;
            if !f.is_finite() {
                *f = 0.0;
            }
        }
        let gain = if scoped { p.scope } else { p.iron_sights } * if narrowing.is_finite() { narrowing.clamp(0.05, 1.0) } else { 1.0 };
        let turn = |v: f32| (v * gain).clamp(-p.max_rate, p.max_rate) * dt;
        (turn(self.rate[0]), turn(self.rate[1]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settle(g: &mut GyroAim, rate: [f32; 3], frames: usize) -> (f32, f32) {
        let mut last = (0.0, 0.0);
        for _ in 0..frames {
            last = g.step(Some(rate), true, MAX_DT, 1.0, false);
        }
        last
    }

    #[test]
    fn a_steady_turn_left_turns_the_view_left_at_its_rate_less_the_deadzone() {
        let mut g = GyroAim::new(GyroParams::default());
        let (yaw, pitch) = settle(&mut g, [0.0, 0.5, 0.0], 30);
        assert!((yaw - (0.5 - 0.02) * MAX_DT).abs() < 1e-4, "yaw {yaw}");
        assert_eq!(pitch, 0.0);
    }

    #[test]
    fn tilting_the_top_back_looks_up() {
        let mut g = GyroAim::new(GyroParams::default());
        let (_, pitch) = settle(&mut g, [0.3, 0.0, 0.0], 30);
        assert!(pitch > 0.0);
    }

    #[test]
    fn a_sensor_that_rests_off_zero_does_not_turn_the_view() {
        let mut g = GyroAim::new(GyroParams::default());
        // Ten seconds of play without aiming, the sensor reading 0.06 about x at rest.
        for _ in 0..300 {
            g.step(Some([0.06, -0.04, 0.0]), false, MAX_DT, 1.0, false);
        }
        let (yaw, pitch) = settle(&mut g, [0.06, -0.04, 0.0], 30);
        assert_eq!((yaw, pitch), (0.0, 0.0));
        // A real tilt on top of it still looks up.
        let (_, pitch) = settle(&mut g, [0.36, -0.04, 0.0], 30);
        assert!(pitch > 0.0);
        // A fast turn while not aiming does not teach it an offset.
        let mut h = GyroAim::new(GyroParams::default());
        for _ in 0..300 {
            h.step(Some([2.0, 0.0, 0.0]), false, MAX_DT, 1.0, false);
        }
        assert_eq!(settle(&mut h, [0.0, 0.0, 0.0], 30), (0.0, 0.0));
    }

    #[test]
    fn tremor_under_the_deadzone_does_nothing() {
        let mut g = GyroAim::new(GyroParams::default());
        assert_eq!(settle(&mut g, [0.015, -0.019, 0.01], 30), (0.0, 0.0));
    }

    #[test]
    fn nothing_outside_aiming_and_bad_readings_reset() {
        let mut g = GyroAim::new(GyroParams::default());
        settle(&mut g, [0.0, 1.0, 0.0], 10);
        assert_eq!(g.step(Some([0.0, 1.0, 0.0]), false, MAX_DT, 1.0, false), (0.0, 0.0));
        assert_eq!(g.step(Some([f32::NAN, 1.0, 0.0]), true, MAX_DT, 1.0, false), (0.0, 0.0));
        assert_eq!(g.step(None, true, MAX_DT, 1.0, false), (0.0, 0.0));
        // The filter starts again from rest: the first frame back is less than the rate.
        let (yaw, _) = g.step(Some([0.0, 1.0, 0.0]), true, MAX_DT, 1.0, false);
        assert!(yaw > 0.0 && yaw < 0.98 * MAX_DT);
    }

    #[test]
    fn a_long_frame_is_counted_as_a_thirtieth_and_a_scope_turns_slower() {
        let mut a = GyroAim::new(GyroParams { smoothing: 0.0, ..GyroParams::default() });
        let (long, _) = a.step(Some([0.0, 1.0, 0.0]), true, 0.5, 1.0, false);
        assert!((long - 0.98 * MAX_DT).abs() < 1e-5);
        let (scoped, _) = a.step(Some([0.0, 1.0, 0.0]), true, MAX_DT, 0.4, true);
        assert!((scoped - 0.98 * 0.7 * 0.4 * MAX_DT).abs() < 1e-5);
        let (nan_dt, _) = a.step(Some([0.0, 1.0, 0.0]), true, f32::NAN, 1.0, false);
        assert_eq!(nan_dt, 0.0);
    }
}
