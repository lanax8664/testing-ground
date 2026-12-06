//! The lockpicking screen's lock as New Vegas draws it: its own models, the lock
//! (`meshes\terminals\lockinterface01.nif`: the plate `frame`, the cylinder `lock`, the
//! `screwdriver`) and the bobby pin (`meshes\terminals\bobbypin01.nif`: `bobbypin`, the
//! long piece `Pin2`), posed by their own sequences and drawn by a camera of their own
//! behind the menu's words [NVForever lockpicking.md §2.1, its `lockpick_view`]:
//!
//! - the lock's `Forward` (1.33 s) brings the plate, cylinder and screwdriver in as the
//!   menu opens, held at its end; then its `Backward`, which turns the cylinder a quarter
//!   turn and moves the screwdriver with it, is posed at the time the lock's turn has
//!   reached (turned halfway: halfway through);
//! - the pin's `Forward` (1.0 s) brings each new pin in from above; a broken pin plays
//!   `Backward` (it twists), then `Left` (its long piece `Pin2` flies off, hidden at the
//!   end), the short piece left in the keyhole until the next pin; leaving with a pin in plays
//!   its `Forward` backwards in half a second;
//! - the pin turns by its own angle from upright only, about the cylinder's axis (the
//!   files' +Y) through the cylinder's centre, its keyhole end first moved onto that axis;
//!   against a lock that stopped short it shakes, more as it wears out.
//!
//! The camera looks along +Y from 70 units in front of the cylinder, aimed 0.7 under its
//! centre, with a 17° field of view [NVForever: fitted to the original's screenshots], the
//! picture moved so that the cylinder's centre is on [`crate::lockpick::CENTRE`], where the
//! touch gestures turn about.

use glam::{Mat4, Vec2, Vec3};
use nvv_render::actors::PosedView;
use nvv_render::{Lighting, Renderer};

/// The camera: this far in front of the cylinder, this field of view, aimed this far under
/// the cylinder's centre [NVForever lockpick_view.rs].
const CAMERA_DISTANCE: f32 = 70.0;
const FOV_DEG: f32 = 17.0;
const AIM_BELOW: f32 = 0.7;
/// A pin taken out as the player leaves: its `Forward` backwards in this long (seconds).
pub const LEAVE_SECONDS: f32 = 0.5;
/// The pin's shake against a stopped lock, degrees: with a new pin, and added as it wears
/// out [NVForever lockpicking.md §2.1, the owner's wish].
const WOBBLE_MIN_DEG: f32 = 0.5;
const WOBBLE_WORN_DEG: f32 = 4.0;

/// What the pin is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PinClip {
    /// A new pin going in (`Forward`).
    In,
    /// Taken out as the player leaves (`Forward` backwards).
    Out,
    /// Broken: it twists (`Backward`), its long piece flies off (`Left`), the short piece
    /// is left.
    Break,
}

/// The lock's state this frame.
#[derive(Clone, Copy, Debug)]
pub struct Shown {
    /// Seconds since the menu opened.
    pub since_open: f32,
    pub clip: PinClip,
    /// Seconds since the pin's clip began.
    pub clip_t: f32,
    /// How far the lock is turned, degrees, and the turn that opens it (NVForever's
    /// `lockpick::FULL_TURN`).
    pub turn: f32,
    pub full_turn: f32,
    /// The pin's angle from upright, degrees (NVForever's angle less half its range).
    pub pin_from_up: f32,
    /// Pushing against a lock that stopped short, and the pin's health (1 new).
    pub strained: bool,
    pub health: f32,
    /// A clock for the shake (seconds).
    pub now: f32,
}

pub struct LockView {
    lock: PosedView,
    pin: PosedView,
    /// The cylinder's centre, the centre of every turn (the models' space).
    centre: Vec3,
    /// The pin moved by this before it turns, so its keyhole end lies on the cylinder's
    /// axis (`keyhole_shift`).
    shift: Vec3,
    cylinder: usize,
    screwdriver: usize,
    pin_node: usize,
    pin_long: Option<usize>,
}

impl LockView {
    /// Reads `actors/lockpick.txt` (nvv-actors --lockpick) and the two models under the
    /// cooked folder `dir`.
    pub fn load(r: &mut Renderer, dir: &std::path::Path) -> Result<LockView, String> {
        let text = std::fs::read_to_string(dir.join(nvv_cooked::actors::ACTOR_DIR).join("lockpick.txt")).map_err(|e| format!("actors/lockpick.txt: {e}"))?;
        let set = nvv_cooked::objects::Objects::read(&text);
        let [lock, pin] = [0, 1].map(|k| set.models.get(k));
        let (Some(lock), Some(pin)) = (lock, pin) else { return Err("actors/lockpick.txt: not two models".into()) };
        let clips = |m: &nvv_cooked::objects::ObjModel| m.seqs.iter().filter_map(|s| Some((s.name.clone(), s.clip.clone()?, s.length))).collect::<Vec<_>>();
        let lock = PosedView::load(r, dir, &lock.skeleton, &lock.model, &clips(lock))?;
        let pin = match PosedView::load(r, dir, &pin.skeleton, &pin.model, &clips(pin)) {
            Ok(p) => p,
            Err(e) => {
                lock.free(r);
                return Err(e);
            }
        };
        let (Some(cylinder), Some(screwdriver), Some(pin_node)) = (lock.bone("lock"), lock.bone("screwdriver"), pin.bone("bobbypin")) else {
            lock.free(r);
            pin.free(r);
            return Err("the lock's models lack the lock, screwdriver or bobbypin node".into());
        };
        // Where the cylinder ends up once in, and the pin's keyhole end once in.
        let centre = lock.pose(Some("Forward"), lock.length("Forward"), &[])[cylinder].w_axis.truncate();
        let tip = pin.pose(Some("Forward"), pin.length("Forward"), &[])[pin_node].w_axis.truncate();
        let d = centre - tip;
        let shift = Vec3::new(d.x, 0.0, d.z);
        let pin_long = pin.bone("Pin2");
        Ok(LockView { lock, pin, centre, shift, cylinder, screwdriver, pin_node, pin_long })
    }

    pub fn free(self, r: &mut Renderer) {
        self.lock.free(r);
        self.pin.free(r);
    }

    /// The cylinder's centre and the pin's move onto its axis (for the log).
    pub fn describe(&self) -> String {
        format!("cylinder at {:.2?}, the pin moved {:.2?} onto its axis", self.centre, self.shift)
    }

    /// The camera's view and projection, the cylinder's centre on `at` (screen pixels of
    /// the 960 x 544 frame).
    pub fn camera(&self, at: Vec2) -> (Mat4, Vec3) {
        let eye = self.centre + Vec3::new(0.0, -CAMERA_DISTANCE, 0.0);
        let aim = self.centre - Vec3::new(0.0, 0.0, AIM_BELOW);
        let view = Mat4::look_at_rh(eye, aim, Vec3::Z);
        let proj = Mat4::perspective_rh_gl(FOV_DEG.to_radians(), 960.0 / 544.0, 1.0, 2000.0);
        let c = proj * view * self.centre.extend(1.0);
        let ndc = Vec2::new(c.x / c.w, c.y / c.w);
        let want = Vec2::new(at.x / 960.0 * 2.0 - 1.0, 1.0 - at.y / 544.0 * 2.0);
        let d = want - ndc;
        (Mat4::from_translation(Vec3::new(d.x, d.y, 0.0)) * proj * view, eye)
    }

    /// Draws the lock and the pin as `s` has them, the cylinder's centre on `at`.
    pub fn draw(&self, r: &mut Renderer, s: &Shown, at: Vec2) {
        let (viewproj, eye) = self.camera(at);
        // A key light from the upper left in front, the rest ambient [NVForever: a key and
        // a fill of its own; the files' lights not read].
        let light = Lighting {
            sun_dir: Vec3::new(-40.0, -60.0, 50.0).normalize(),
            sun_col: Vec3::new(0.95, 0.93, 0.88),
            ambient: Vec3::new(0.42, 0.42, 0.44),
            fog_near: 1.0e6,
            fog_far: 2.0e6,
            ..Lighting::default()
        };
        // The lock: in, then turned by its `Backward` at the turn reached.
        let full = s.full_turn.max(1.0);
        let lock_bones = if s.since_open < self.lock.length("Forward") {
            let m = turn_about(self.centre, s.turn);
            self.lock.pose(Some("Forward"), s.since_open, &[(self.cylinder, m), (self.screwdriver, m)])
        } else {
            self.lock.pose(Some("Backward"), (s.turn / full).clamp(0.0, 1.0) * self.lock.length("Backward"), &[])
        };
        self.lock.draw(r, &viewproj, &Mat4::IDENTITY, eye, &light, &lock_bones, true);
        // The pin: by its own angle from upright only.
        let (clip, t, long) = self.pin_pose(s.clip, s.clip_t);
        let deg = s.pin_from_up + wobble(s.now, s.health, s.strained);
        let mut moves = vec![(self.pin_node, turn_about(self.centre, deg) * Mat4::from_translation(self.shift))];
        if let (false, Some(b)) = (long, self.pin_long) {
            moves.push((b, Mat4::from_scale(Vec3::ZERO)));
        }
        let pin_bones = self.pin.pose(Some(clip), t, &moves);
        self.pin.draw(r, &viewproj, &Mat4::IDENTITY, eye, &light, &pin_bones, false);
    }

    /// The pin's sequence, the time in it, and whether the long piece is still drawn.
    fn pin_pose(&self, clip: PinClip, t: f32) -> (&'static str, f32, bool) {
        match clip {
            PinClip::In => ("Forward", t, true),
            PinClip::Out => {
                let len = self.pin.length("Forward");
                ("Forward", (len - t * len / LEAVE_SECONDS).max(0.0), true)
            }
            PinClip::Break => {
                let twist = self.pin.length("Backward");
                let fly = self.pin.length("Left");
                if t < twist {
                    ("Backward", t, true)
                } else {
                    ("Left", (t - twist).min(fly), t < twist + fly)
                }
            }
        }
    }
}

/// A turn of `deg` degrees about the cylinder's axis (+Y) through `centre`, clockwise as
/// seen from in front (looking along +Y).
fn turn_about(centre: Vec3, deg: f32) -> Mat4 {
    Mat4::from_translation(centre) * Mat4::from_rotation_y(deg.to_radians()) * Mat4::from_translation(-centre)
}

/// The pin's shake under strain, degrees: none while the lock turns freely or rests;
/// against a stopped lock, more as the pin wears out (`health` 1 new, 0 broken). Two sines
/// of unrelated frequencies [NVForever lockpick_view.rs `wobble`].
pub fn wobble(t: f32, health: f32, strained: bool) -> f32 {
    if !strained {
        return 0.0;
    }
    let amp = WOBBLE_MIN_DEG + WOBBLE_WORN_DEG * (1.0 - health.clamp(0.0, 1.0));
    amp * (0.6 * (t * 23.0 * std::f32::consts::TAU).sin() + 0.4 * (t * 37.0 * std::f32::consts::TAU).sin())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_keeps_the_centre_and_turns_clockwise_as_seen() {
        let c = Vec3::new(3.0, -10.0, 5.0);
        let m = turn_about(c, 90.0);
        assert!(m.transform_point3(c).distance(c) < 1e-5);
        // Upright (+Z) from the centre, a quarter turn about +Y goes to +X: to the right
        // as seen looking along +Y with Z up.
        let p = m.transform_point3(c + Vec3::Z);
        assert!((p - (c + Vec3::X)).length() < 1e-5, "{p:?}");
    }

    #[test]
    fn the_shake_only_under_strain_and_more_when_worn() {
        assert_eq!(wobble(0.3, 1.0, false), 0.0);
        let peak = |h: f32| (0..400).map(|i| wobble(i as f32 / 400.0, h, true).abs()).fold(0.0, f32::max);
        assert!(peak(0.1) > peak(1.0) * 3.0);
        assert!(peak(1.0) <= WOBBLE_MIN_DEG + 1e-4);
    }
}
