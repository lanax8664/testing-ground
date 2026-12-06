//! The Pip-Boy on the player's arm, drawn as the game does: the first-person skeleton, the
//! Pip-Boy model (`meshes\pipboy3000\pipboyarm.nif`, its PC textures) and its clip
//! (`_1stperson\locomotion\male\pipboy.kf`), cooked by `nvv-actors --pipboy`; seen from the
//! skeleton's `Camera1st` node looking ahead with the game's `fPipboy1stPersonFOV` (47,
//! horizontal at 4:3 [observed: matches the user's retail screenshot]). Opening plays the clip
//! up to its held pose (frame 5 [observed: the frame that matches the screenshot]); closing
//! plays the rest (the arm going down). The glass shows the menu: a render target the caller
//! draws the 1024 × 768 canvas into, over the part of the texture the glass's coordinates use
//! (u 0..0.753, v 0..0.762 [observed: the glass shape's texture coordinates]).
//!
//! `ui/pipboy.txt` (made with the bake in `fly.rs`) holds where the glass and the three
//! buttons are on the 960 × 544 screen in the held pose, for touch and the button glow.

use crate::actors::{ActorSet, ActorState, Clip};
use crate::{Lighting, RenderTarget, Renderer};
use glam::{Mat4, Vec3, Vec4};
use nvv_cooked::actors::Placed;
use nvv_cooked::interiors::Place;
use std::path::Path;

const PLACE: Place = Place::Interior(0xFFFF_FFFE);
/// The held pose: frame 5 of the 15-a-second clip.
const HOLD: f32 = 5.0 / 15.0;
/// The screen texture: about one texel per screen pixel where the glass is (466 × 354
/// pixels on the Vita's screen, the region 385 × 390 texels) [design: sharp text].
const SCREEN_SIZE: i32 = 1024;
/// How much larger than the game's own view the open Pip-Boy is drawn, about its glass's
/// centre: 1, the game's framing (the 1.3 tried on 2026-11-28 put it too close, "muy
/// encima", the user said); its textures stay full size (1024 screen, unstripped mips),
/// which is what made its text read.
const ZOOM: f32 = 1.0;
/// The glass's centre in the game's view (screen pixels, from `ui/pipboy.txt`).
const GLASS_CENTRE: (f32, f32) = (528.0, 232.0);

/// A point of the game's view as drawn zoomed about the glass's centre (see [`ZOOM`]).
fn zoomed(x: f32, y: f32) -> (f32, f32) {
    (GLASS_CENTRE.0 + (x - GLASS_CENTRE.0) * ZOOM, GLASS_CENTRE.1 + (y - GLASS_CENTRE.1) * ZOOM)
}
/// The glass's texture coordinates reach this far.
const SCREEN_UV: (f32, f32) = (0.753, 0.762);
const FOV_43: f32 = 47.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    /// The glass on the screen (x0, y0, x1, y1) in the held pose.
    pub glass: [f32; 4],
    /// The STATS, ITEMS and DATA buttons' centres.
    pub buttons: [(f32, f32); 3],
}

impl Layout {
    pub fn parse(text: &str) -> Option<Layout> {
        let mut glass = None;
        let mut buttons = [(0.0, 0.0); 3];
        for l in text.lines() {
            let f: Vec<f32> = l.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
            match l.split_whitespace().next() {
                Some("screen") if f.len() == 4 => glass = Some([f[0], f[1], f[2], f[3]]),
                Some("button") if f.len() == 3 && (f[0] as usize) < 3 => buttons[f[0] as usize] = (f[1], f[2]),
                _ => {}
            }
        }
        Some(Layout { glass: glass?, buttons })
    }

    /// A point on the screen as a point on the 1024 × 768 canvas, if it is on the glass.
    pub fn to_canvas(&self, x: f32, y: f32) -> Option<(f32, f32)> {
        let g = self.glass;
        let (u, v) = ((x - g[0]) / (g[2] - g[0]), (y - g[1]) / (g[3] - g[1]));
        ((0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v)).then_some((u * 1024.0, v * 768.0))
    }

    /// The button under a point (0 STATS, 1 ITEMS, 2 DATA) [design: a generous reach].
    pub fn button_at(&self, x: f32, y: f32) -> Option<usize> {
        self.buttons.iter().position(|&(bx, by)| (x - bx).hypot(y - by) < 34.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Hidden,
    Raising,
    Up,
    Lowering,
}

pub struct PipBoyRig {
    set: ActorSet,
    pub screen: RenderTarget,
    pub layout: Layout,
    /// The buttons' glow (`textures\pipboy3000\pipboybtnglow01.dds`).
    pub glow: Option<usize>,
    len: f32,
    t: f32,
    state: State,
}

impl PipBoyRig {
    /// Reads `actors/pipboy.txt` and `ui/pipboy.txt` under the cooked folder `dir`.
    pub fn load(r: &mut Renderer, dir: &Path) -> Result<PipBoyRig, String> {
        let text = std::fs::read_to_string(dir.join("actors").join("pipboy.txt")).map_err(|e| format!("actors/pipboy.txt (nvv-actors --pipboy): {e}"))?;
        let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string())).ok_or(format!("pipboy.txt: no {k}"));
        let mut layout = std::fs::read_to_string(dir.join("ui").join("pipboy.txt")).ok().and_then(|t| Layout::parse(&t)).ok_or("ui/pipboy.txt missing or wrong")?;
        // Where the glass and the buttons are once zoomed.
        let (x0, y0) = zoomed(layout.glass[0], layout.glass[1]);
        let (x1, y1) = zoomed(layout.glass[2], layout.glass[3]);
        layout.glass = [x0, y0, x1, y1];
        for b in layout.buttons.iter_mut() {
            *b = zoomed(b.0, b.1);
        }
        let mut set = ActorSet::empty(r, dir)?;
        let screen = RenderTarget::new(&r.gl, SCREEN_SIZE, SCREEN_SIZE)?;
        for model in [field("model ")?, field("glass ")?] {
            set.placed.push(Placed {
                form_id: 0xFFFF_FFFE,
                place: PLACE,
                pos: [0.0; 3],
                rot: [0.0; 3],
                scale: 1.0,
                skeleton: field("skeleton ")?,
                model,
                anim: Some(field("anim ")?),
                run: None,
                attack: None,
                health: 1,
                damage: 0,
                aggression: 0,
                aggro_radius: 0,
                name: "Pip-Boy".into(),
            });
            set.states.push(ActorState { pos: Vec3::ZERO, rot_z: 0.0, health: 1.0, max_health: 1.0, clip: Clip::Idle, anim_t: 0.0, dead: false, fall: 0.0 });
        }
        set.texture_override.insert(1, screen.texture);
        // Read now, not on the first open (a 567 ms frame on the Vita, observed 2026-11-28).
        set.preload(r);
        let len = set.clip_length(0, Clip::Idle).unwrap_or(0.73);
        let glow = std::fs::read(dir.join("ui").join("pipboy_btnglow.dds")).ok().and_then(|b| {
            let gl = &r.gl;
            r.textures.load_dds(gl, "pipboy_btnglow", &b, 0)
        });
        Ok(PipBoyRig { set, screen, layout, glow, len, t: 0.0, state: State::Hidden })
    }

    /// Starts raising it.
    pub fn open(&mut self) {
        if matches!(self.state, State::Hidden | State::Lowering) {
            self.state = State::Raising;
            self.t = self.t.min(HOLD);
        }
    }

    /// Starts lowering it.
    pub fn close(&mut self) {
        if matches!(self.state, State::Raising | State::Up) {
            self.state = State::Lowering;
            self.t = self.t.max(HOLD);
        }
    }

    /// Drawn (raising, up or lowering).
    pub fn visible(&self) -> bool {
        self.state != State::Hidden
    }

    /// Held up (the menu takes input).
    pub fn up(&self) -> bool {
        self.state == State::Up
    }

    /// Moves the clip on by `dt` seconds.
    pub fn update(&mut self, dt: f32) {
        match self.state {
            State::Raising => {
                self.t += dt;
                if self.t >= HOLD {
                    self.t = HOLD;
                    self.state = State::Up;
                }
            }
            State::Lowering => {
                self.t += dt;
                if self.t >= self.len - 0.001 {
                    self.t = 0.0;
                    self.state = State::Hidden;
                }
            }
            _ => {}
        }
        for s in &mut self.set.states {
            s.anim_t = self.t.min(self.len - 0.001);
        }
    }

    /// The texels of the screen texture the glass shows (x, y, width, height), for
    /// `RenderTarget::begin`.
    pub fn screen_region(&self) -> [i32; 4] {
        [0, 0, (SCREEN_UV.0 * SCREEN_SIZE as f32) as i32, (SCREEN_UV.1 * SCREEN_SIZE as f32) as i32]
    }

    /// Draws the Pip-Boy over what is on screen (its own depth), `width` × `height` pixels.
    pub fn draw(&mut self, r: &mut Renderer, width: f32, height: f32) {
        let Some(cam) = self.set.bone_world(0, "Camera1st").map(|m| m.transform_point3(Vec3::ZERO)) else { return };
        let look = cam + Vec3::Y * 50.0;
        let vfov = 2.0 * ((FOV_43.to_radians() * 0.5).tan() * 0.75).atan();
        let vp = Mat4::perspective_rh_gl(vfov, width / height, 1.0, 1000.0) * Mat4::look_at_rh(cam, look, Vec3::Z);
        // Zoomed about the glass's centre, which stays where it is (in clip space).
        let c = (GLASS_CENTRE.0 / width * 2.0 - 1.0, 1.0 - GLASS_CENTRE.1 / height * 2.0);
        let zoom = Mat4::from_cols_array(&[ZOOM, 0.0, 0.0, 0.0, 0.0, ZOOM, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, c.0 * (1.0 - ZOOM), c.1 * (1.0 - ZOOM), 0.0, 1.0]);
        let vp = zoom * vp;
        // Light from above and to the left, a dim ambient (as the bake that matched the
        // screenshot).
        let side = (look - cam).normalize().cross(Vec3::Z).normalize();
        let sun = ((cam - look).normalize() * 0.6 - side * 0.5 + Vec3::new(0.0, 0.0, 0.8)).normalize();
        let light = Lighting { sun_dir: sun, sun_col: Vec3::splat(0.75), ambient: Vec3::splat(0.28), fog_near: 100000.0, fog_far: 200000.0, ..Lighting::default() };
        r.begin_overlay();
        // No culling: the model's bounds are its bind pose's, not the raised arm's.
        self.set.draw(r, PLACE, &vp, &[Vec4::ZERO; 6], cam, &light, 0.0, &|_| {});
        r.end();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_maps_touches() {
        let l = Layout::parse("screen 295 55 761 409\nbutton 0 465 437\nbutton 1 530 437\nbutton 2 594 437\n").unwrap();
        assert_eq!(l.button_at(531.0, 440.0), Some(1));
        assert_eq!(l.button_at(700.0, 440.0), None);
        let (cx, cy) = l.to_canvas(528.0, 232.0).unwrap();
        assert!((cx - 512.0).abs() < 2.0 && (cy - 384.0).abs() < 2.0);
        assert!(l.to_canvas(100.0, 100.0).is_none());
    }
}
