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

// @VA04 test input automation (autoinput.txt)
/// Test input automation for the emulator, which can't be driven from outside: when
/// `ux0:data/newvitas/autoinput.txt` exists, its lines are pressed as if on the pad:
/// `<when> <button>[ hold_ms]` or `<when> LSTICK x y [ms]` / `RSTICK x y [ms]` (x, y in -1..1, y -1 = forward).
/// `<when>`: `12.5` process seconds (as in the log), `+12.5` after the new game started,
/// `CG01:20+3` 3 s after quest CG01 reached stage 20 (its editor ID). `#` starts a comment.
/// No file: nothing is read again, no cost.
pub struct AutoInput {
    events: Vec<AutoEvent>,
    /// Held now: (until µs, buttons) or a stick push (until µs, lx, ly).
    held: Vec<(u64, u32)>,
    stick: Option<(u64, u8, u8)>,
    rstick: Option<(u64, u8, u8)>,
}

struct AutoEvent {
    /// What `after_us` counts from: None = process start, "new" = the new game, else "QUEST:stage".
    anchor: Option<String>,
    after_us: u64,
    buttons: u32,
    stick: Option<(u8, u8)>,
    /// The stick is the right one (RSTICK).
    right: bool,
    hold_ms: u64,
    line: String,
}

/// A button's bit [documented: VitaSDK ctrl.h SceCtrlButtons; L/R = the L/R triggers].
fn button_bit(name: &str) -> Option<u32> {
    Some(match name {
        "SELECT" => 0x0001,
        "START" => 0x0008,
        "UP" => 0x0010,
        "RIGHT" => 0x0020,
        "DOWN" => 0x0040,
        "LEFT" => 0x0080,
        "L" => 0x0100,
        "R" => 0x0200,
        "TRIANGLE" => 0x1000,
        "CIRCLE" => 0x2000,
        "CROSS" => 0x4000,
        "SQUARE" => 0x8000,
        _ => return None,
    })
}

/// -1..1 to a stick byte (128 = centre).
fn stick_byte(v: f32) -> u8 {
    (128.0 + v.clamp(-1.0, 1.0) * 127.0).round().clamp(0.0, 255.0) as u8
}

fn parse_line(line: &str) -> Option<AutoEvent> {
    let t = line.split('#').next()?.trim();
    let w: Vec<&str> = t.split_whitespace().collect();
    if w.len() < 2 {
        return None;
    }
    let (anchor, secs) = match w[0].rsplit_once('+') {
        Some(("", s)) => (Some("new".to_string()), s),
        Some((a, s)) => (Some(a.to_ascii_uppercase()), s),
        None => (None, w[0]),
    };
    let after_us = (secs.parse::<f64>().ok()?.max(0.0) * 1e6) as u64;
    let name = w[1].to_ascii_uppercase();
    if name == "LSTICK" || name == "RSTICK" {
        let x: f32 = w.get(2)?.parse().ok()?;
        let y: f32 = w.get(3)?.parse().ok()?;
        let ms: u64 = w.get(4).and_then(|s| s.parse().ok()).unwrap_or(500);
        return Some(AutoEvent { anchor, after_us, buttons: 0, stick: Some((stick_byte(x), stick_byte(y))), right: name == "RSTICK", hold_ms: ms, line: t.into() });
    }
    let hold_ms = w.get(2).and_then(|s| s.parse().ok()).unwrap_or(100);
    Some(AutoEvent { anchor, after_us, buttons: button_bit(&name)?, stick: None, right: false, hold_ms, line: t.into() })
}

/// When each anchor was reached (µs): "new", "QUEST:stage".
static ANCHORS: std::sync::Mutex<Vec<(String, u64)>> = std::sync::Mutex::new(Vec::new());
static AUTO_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl AutoInput {
    /// The file's events, or None (no file / no valid line).
    pub fn load() -> Option<AutoInput> {
        let path = format!("{}/autoinput.txt", crate::config::DATA_DIR);
        let text = std::fs::read_to_string(&path).ok()?;
        let events: Vec<AutoEvent> = text.lines().filter_map(parse_line).collect();
        crate::info!("Autoinput: {} events from {path}", events.len());
        AUTO_ON.store(!events.is_empty(), std::sync::atomic::Ordering::Relaxed);
        (!events.is_empty()).then_some(AutoInput { events, held: Vec::new(), stick: None, rstick: None })
    }

    /// Presses this frame's injected buttons/stick into `pad` (logs each event as it starts).
    pub fn apply(&mut self, pad: &mut sys::SceCtrlData, now_us: u64) {
        let anchors = ANCHORS.lock().map(|a| a.clone()).unwrap_or_default();
        let due = |e: &AutoEvent| match &e.anchor {
            None => e.after_us <= now_us,
            Some(a) => anchors.iter().find(|(k, _)| k == a).is_some_and(|(_, at)| at + e.after_us <= now_us),
        };
        while let Some(k) = self.events.iter().position(due) {
            let e = self.events.remove(k);
            crate::info!("Autoinput: {} (at {:.3})", e.line, now_us as f64 / 1e6);
            let until = now_us + e.hold_ms * 1000;
            match e.stick {
                Some((x, y)) if e.right => self.rstick = Some((until, x, y)),
                Some((x, y)) => self.stick = Some((until, x, y)),
                None => self.held.push((until, e.buttons)),
            }
        }
        self.held.retain(|&(until, _)| until > now_us);
        for &(_, b) in &self.held {
            pad.buttons |= b;
        }
        match self.stick {
            Some((until, x, y)) if until > now_us => (pad.lx, pad.ly) = (x, y),
            _ => self.stick = None,
        }
        match self.rstick {
            Some((until, x, y)) if until > now_us => (pad.rx, pad.ry) = (x, y),
            _ => self.rstick = None,
        }
    }
}

/// Whether test input automation drives the pad this run (the system keyboard is then
/// left closed: the emulator's can't be typed in by it).
pub fn auto_on() -> bool {
    AUTO_ON.load(std::sync::atomic::Ordering::Relaxed)
}

/// An anchor reached now (first time only): "new" (the new game started) or "QUEST:stage".
pub fn anchor(key: &str) {
    if !auto_on() && !RECORDING.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let key = key.to_ascii_uppercase();
    if let Ok(mut a) = ANCHORS.lock() {
        if !a.iter().any(|(k, _)| *k == key) {
            a.push((key, crate::now_us()));
        }
    }
}

// @VA06 input recording (record-input.txt -> autoinput-recorded.txt)
static RECORDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Records the player's pad to `ux0:data/newvitas/autoinput-recorded.txt` when
/// `record-input.txt` exists, in [`AutoInput`]'s format: each press when it ends (its
/// hold), each stick push past the dead zone as LSTICK/RSTICK segments; times `+s` from
/// the new game's start (process seconds before it), the last quest stage as a comment.
/// Lines are appended as they end (a closed emulator loses at most the held ones).
pub struct Recorder {
    file: std::fs::File,
    /// Per button bit: when it went down (µs).
    down: [Option<u64>; 16],
    /// Per stick: the segment open (since µs, x, y as -1..1).
    sticks: [Option<(u64, f32, f32)>; 2],
}

/// A stick byte to -1..1 (0.1 steps), None inside the dead zone.
fn stick_axis(x: u8, y: u8) -> Option<(f32, f32)> {
    let f = |v: u8| ((f32::from(v) - 128.0) / 127.0).clamp(-1.0, 1.0);
    let (fx, fy) = (f(x), f(y));
    (fx.abs() > 0.25 || fy.abs() > 0.25).then(|| ((fx * 10.0).round() / 10.0, (fy * 10.0).round() / 10.0))
}

const NAMES: [(u32, &str); 12] = [(0x0001, "SELECT"), (0x0008, "START"), (0x0010, "UP"), (0x0020, "RIGHT"), (0x0040, "DOWN"), (0x0080, "LEFT"), (0x0100, "L"), (0x0200, "R"), (0x1000, "TRIANGLE"), (0x2000, "CIRCLE"), (0x4000, "CROSS"), (0x8000, "SQUARE")];

impl Recorder {
    /// Recording when the flag file exists.
    pub fn start() -> Option<Recorder> {
        let flag = format!("{}/record-input.txt", crate::config::DATA_DIR);
        if !std::path::Path::new(&flag).exists() {
            return None;
        }
        let path = format!("{}/autoinput-recorded.txt", crate::config::DATA_DIR);
        let mut file = std::fs::File::create(&path).ok()?;
        use std::io::Write;
        let _ = writeln!(file, "# Recorded by New Vitas (@VA06): replay with V3K_INPUT=this file. Start with no save on the card.");
        RECORDING.store(true, std::sync::atomic::Ordering::Relaxed);
        crate::info!("Input recording: on -> {path}");
        Some(Recorder { file, down: [None; 16], sticks: [None, None] })
    }

    /// `+s` after the new game, else process seconds, and the last stage reached.
    fn when(start_us: u64) -> (String, String) {
        let anchors = ANCHORS.lock().map(|a| a.clone()).unwrap_or_default();
        let new = anchors.iter().find(|(k, _)| k == "NEW").map(|a| a.1);
        let t = match new {
            Some(n) if start_us >= n => format!("+{:.2}", (start_us - n) as f64 / 1e6),
            _ => format!("{:.2}", start_us as f64 / 1e6),
        };
        let stage = anchors.iter().rev().find(|(k, _)| k != "NEW").map(|(k, at)| format!(" # after {k} (+{:.1} s)", start_us.saturating_sub(*at) as f64 / 1e6)).unwrap_or_default();
        (t, stage)
    }

    fn write(&mut self, line: String) {
        use std::io::Write;
        let _ = writeln!(self.file, "{line}");
        let _ = self.file.flush();
    }

    /// The pad as the player holds it this frame (before any injected input).
    pub fn frame(&mut self, pad: &sys::SceCtrlData, now_us: u64) {
        for (k, (bit, name)) in NAMES.iter().enumerate() {
            let held = pad.buttons & bit != 0;
            match (held, self.down[k]) {
                (true, None) => self.down[k] = Some(now_us),
                (false, Some(since)) => {
                    self.down[k] = None;
                    let (t, c) = Self::when(since);
                    self.write(format!("{t} {name} {}{c}", (now_us - since) / 1000));
                }
                _ => {}
            }
        }
        for (s, (x, y), name) in [(0usize, (pad.lx, pad.ly), "LSTICK"), (1, (pad.rx, pad.ry), "RSTICK")] {
            let now = stick_axis(x, y);
            let open = self.sticks[s];
            if open.map(|o| (o.1, o.2)) == now {
                continue;
            }
            if let Some((since, ox, oy)) = open {
                let (t, c) = Self::when(since);
                self.write(format!("{t} {name} {ox} {oy} {}{c}", (now_us - since) / 1000));
            }
            self.sticks[s] = now.map(|(nx, ny)| (now_us, nx, ny));
        }
    }
}

/// Whether the player's pad is being recorded this run ([`Recorder`]): the system keyboard
/// stays closed then too, so a replay meets the same screens.
pub fn recording() -> bool {
    RECORDING.load(std::sync::atomic::Ordering::Relaxed)
}
