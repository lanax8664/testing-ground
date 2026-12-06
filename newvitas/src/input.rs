//! The Vita's touch panels, motion sensor and a DualShock through a plugin behind safe
//! types: every `unsafe` call to `sceTouch*`, `sceMotion*` and the extended pad read is here,
//! a failed read is an empty one (no finger, no turn), never a panic, and nothing is
//! allocated per frame.

use crate::sys;
use core::mem::MaybeUninit;

/// The front panel's size in its own units [documented: VitaSDK touch.h, 1920 × 1088],
/// and the screen's in points.
const FRONT_W: f32 = 1920.0;
const FRONT_H: f32 = 1088.0;
const SCREEN_W: f32 = 960.0;
const SCREEN_H: f32 = 544.0;

/// A touch panel being sampled.
pub struct TouchPanel {
    port: u32,
}

/// One read of a panel: the fingers on it (at most two kept), in the panel's own units.
#[derive(Clone, Copy, Default)]
pub struct TouchRead {
    pub count: usize,
    pub raw: [(f32, f32); 2],
}

impl TouchRead {
    /// Finger `i` on the front panel in screen points (960 × 544).
    pub fn screen(&self, i: usize) -> Option<(f32, f32)> {
        (i < self.count).then(|| (self.raw[i].0 * (SCREEN_W / FRONT_W), self.raw[i].1 * (SCREEN_H / FRONT_H)))
    }
}

impl TouchPanel {
    /// Starts sampling the front panel.
    pub fn front() -> TouchPanel {
        TouchPanel::start(sys::SCE_TOUCH_PORT_FRONT)
    }

    /// Starts sampling the rear pad.
    pub fn back() -> TouchPanel {
        TouchPanel::start(sys::SCE_TOUCH_PORT_BACK)
    }

    fn start(port: u32) -> TouchPanel {
        // SAFETY: a plain call with constants; a failure leaves the panel unsampled and
        // reads come back empty.
        let r = unsafe { sys::sceTouchSetSamplingState(port, sys::SCE_TOUCH_SAMPLING_STATE_START) };
        if r < 0 {
            crate::warn!("Touch panel {port}: sampling did not start ({r:#x})");
        }
        TouchPanel { port }
    }

    /// The fingers on the panel now (none when the read fails).
    pub fn read(&self) -> TouchRead {
        let mut d = sys::SceTouchData::default();
        // SAFETY: `d` is a valid SceTouchData for the one record asked for.
        let r = unsafe { sys::sceTouchPeek(self.port, &mut d, 1) };
        let mut out = TouchRead::default();
        if r < 0 {
            return out;
        }
        let n = (d.report_num as usize).min(d.report.len());
        out.count = n.min(2);
        for (k, p) in d.report.iter().take(out.count).enumerate() {
            out.raw[k] = (p.x as f32, p.y as f32);
        }
        // A palm on the rear pad is several fingers: the count is kept whole.
        if n > 2 {
            out.count = n;
        }
        out
    }
}

/// The motion sensor, sampled from [`Motion::start`] until it is dropped.
pub struct Motion {
    started: bool,
}

impl Motion {
    /// Starts sampling, magnetometer off (it only drifts the yaw and the view never uses an
    /// absolute heading). A failure leaves the sensor off: [`Motion::angular_velocity`]
    /// then answers `None`.
    pub fn start() -> Motion {
        // SAFETY: plain calls with no arguments.
        let r = unsafe { sys::sceMotionStartSampling() };
        if r < 0 {
            crate::warn!("Motion: sampling did not start ({r:#x}); no gyro aiming");
            return Motion { started: false };
        }
        let m = unsafe { sys::sceMotionMagnetometerOff() };
        // The system's own cure for a gyroscope that rests off zero, and its deadband for a
        // device held still (the view looked down by itself down the sights, 2026-11-30).
        let (b, d) = unsafe { (sys::sceMotionSetGyroBiasCorrection(1), sys::sceMotionSetDeadband(1)) };
        crate::info!("Motion: sampling (magnetometer off: {}; bias correction {b:#x}, deadband {d:#x})", if m >= 0 { "yes" } else { "no" });
        Motion { started: true }
    }

    /// The device's turn rate, radians a second about its own axes (x right, y up the
    /// screen, z toward the player); `None` when the sensor is off, the read fails or a
    /// value is not finite.
    pub fn angular_velocity(&self) -> Option<[f32; 3]> {
        if !self.started {
            return None;
        }
        let mut s = MaybeUninit::<sys::SceMotionState>::zeroed();
        // SAFETY: `s` is zeroed storage the size of SceMotionState (asserted in sys), which
        // the call fills; all-zero bytes are a valid SceMotionState too.
        let r = unsafe { sys::sceMotionGetState(s.as_mut_ptr()) };
        if r < 0 {
            return None;
        }
        // SAFETY: zeroed then written by the call; every bit pattern of its fields is valid.
        let s = unsafe { s.assume_init() };
        let v = [s.angular_velocity.x, s.angular_velocity.y, s.angular_velocity.z];
        v.iter().all(|x| x.is_finite()).then_some(v)
    }
}

impl Drop for Motion {
    fn drop(&mut self) {
        if self.started {
            // SAFETY: a plain call; sampling was started by this value.
            unsafe { sys::sceMotionStopSampling() };
        }
    }
}

/// A DualShock's buttons the Vita lacks, as the extended read gives them [documented:
/// VitaSDK ctrl.h SceCtrlButtons]: the sticks' clicks and the shoulder buttons above the
/// triggers (its L2/R2 are the Vita's L/R).
pub const DS4_L3: u32 = 0x0002;
pub const DS4_R3: u32 = 0x0004;
pub const DS4_L1: u32 = 0x0400;
pub const DS4_R1: u32 = 0x0800;
const DS4_EXTRA: u32 = DS4_L3 | DS4_R3 | DS4_L1 | DS4_R1;
/// The extended read's ports: 0 the Vita's own, 1-4 the external pads [documented: ctrl.h].
const PORTS: i32 = 5;
/// Lines logged about the DualShock's own buttons (L1, R1, L3, R3) as they change: the
/// Vita's buttons are left out, which filled the log in the main menu (2026-12-02).
const LOG_LINES: u32 = 200;

/// A DualShock 4 (or 3) through a Bluetooth plugin (ds34vita, ds4vita), read only while
/// Settings > Controls > DualShock 4 Controller is on.
#[derive(Default)]
pub struct Ds4 {
    held: u32,
    /// The ports that answered (each logged once, as the plugin hands the pad over).
    seen: [bool; PORTS as usize],
    logged: u32,
}

/// The DualShock's own buttons in `bits`, by name.
fn ds4_names(bits: u32) -> String {
    let names: Vec<&str> = [(DS4_L1, "L1"), (DS4_R1, "R1"), (DS4_L3, "L3"), (DS4_R3, "R3")].into_iter().filter(|(b, _)| bits & b != 0).map(|(_, n)| n).collect();
    if names.is_empty() { "none".into() } else { names.join(" ") }
}

/// The DualShock's own buttons held and those pressed this frame.
#[derive(Clone, Copy, Default)]
pub struct Ds4Read {
    pub held: u32,
    pub pressed: u32,
}

impl Ds4 {
    /// Reads every port: an external pad's buttons and sticks go into `pad` (its sticks
    /// when pushed farther than the Vita's), the DualShock's own buttons come back.
    pub fn read(&mut self, pad: &mut sys::SceCtrlData, on: bool) -> Ds4Read {
        if !on {
            self.held = 0;
            return Ds4Read::default();
        }
        let mut extra = 0;
        for port in 0..PORTS {
            let mut d = sys::SceCtrlData::default();
            if unsafe { sys::sceCtrlPeekBufferPositiveExt2(port, &mut d, 1) } < 1 || d.buttons & sys::SCE_CTRL_INTERCEPTED != 0 {
                continue;
            }
            if !std::mem::replace(&mut self.seen[port as usize], true) {
                crate::info!("DualShock: port {port} answers (buttons {:#07x}, sticks {} {} {} {})", d.buttons, d.lx, d.ly, d.rx, d.ry);
            }
            extra |= d.buttons & DS4_EXTRA;
            if port > 0 {
                pad.buttons |= d.buttons & !DS4_EXTRA;
                let off = |a: u8, b: u8| (i32::from(a) - 128).abs().max((i32::from(b) - 128).abs());
                if off(d.lx, d.ly) > off(pad.lx, pad.ly) {
                    (pad.lx, pad.ly) = (d.lx, d.ly);
                }
                if off(d.rx, d.ry) > off(pad.rx, pad.ry) {
                    (pad.rx, pad.ry) = (d.rx, d.ry);
                }
            }
        }
        let pressed = extra & !self.held;
        if extra != self.held && self.logged < LOG_LINES {
            self.logged += 1;
            crate::info!("DualShock: held {}", ds4_names(extra));
        }
        self.held = extra;
        Ds4Read { held: extra, pressed }
    }
}
