//! The player's body for the third-person view (cooked by `nvv-actors --firstperson`,
//! `actors/player.txt`): the player's appearance with the weapon at its `Weapon` node,
//! standing or moving in one of four directions walking or running, the weapon type's aim
//! laid over the upper body (or its attack or reload while they play).

use crate::actors::{ActorSet, ActorState, Clip};
use crate::{Lighting, Renderer};
use glam::{Mat4, Vec3, Vec4};
use nvv_cooked::actors::Placed;
use nvv_cooked::interiors::Place;
use std::collections::HashMap;
use std::path::Path;

const PLACE: Place = Place::Interior(0xFFFF_FFFB);
pub(crate) const PLAYER_BODY_REF: u32 = 0xFFFF_FFFB;
const BASES: [&str; 21] = [
    "idle", "forward", "fastforward", "backward", "left", "right", "sneakidle",
    "sneakforward", "sneakbackward", "sneakleft", "sneakright", "fastbackward", "fastleft",
    "fastright", "jump", "land", "swimidle", "swimforward", "swimbackward", "swimleft", "swimright",
];

/// What the legs do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Legs {
    Idle = 0,
    Forward = 1,
    FastForward = 2,
    Backward = 3,
    Left = 4,
    Right = 5,
    /// Crouched (sneaking).
    SneakIdle = 6,
    SneakForward = 7,
    SneakBackward = 8,
    SneakLeft = 9,
    SneakRight = 10,
    FastBackward,
    FastLeft,
    FastRight,
    Jump,
    Land,
    SwimIdle,
    SwimForward,
    SwimBackward,
    SwimLeft,
    SwimRight,
    Furniture,
}

#[derive(Default)]
pub struct Locomotion {
    air: f32,
    landing: f32,
}

impl Locomotion {
    /// Forward and right are actual body movement in units per second, including VATS runs.
    pub fn step(&mut self, movement: [f32; 2], grounded: bool, swimming: bool, sneak: bool, running_speed: f32, seconds: f32) -> Legs {
        use Legs::*;
        let [forward, right] = movement;
        let speed = forward.hypot(right);
        let direction = if forward.abs() >= right.abs() { usize::from(forward < 0.0) } else { 2 + usize::from(right > 0.0) };
        if swimming {
            self.air = 0.0;
            self.landing = 0.0;
            return if speed < 15.0 { SwimIdle } else { [SwimForward, SwimBackward, SwimLeft, SwimRight][direction] };
        }
        if !grounded {
            self.air += seconds;
            self.landing = 0.0;
            return Jump;
        }
        if std::mem::take(&mut self.air) >= 0.35 {
            self.landing = 0.35;
        }
        if self.landing > 0.0 {
            self.landing -= seconds;
            return Land;
        }
        if speed < 20.0 {
            if sneak { SneakIdle } else { Idle }
        } else if sneak {
            [SneakForward, SneakBackward, SneakLeft, SneakRight][direction]
        } else if speed >= running_speed {
            [FastForward, FastBackward, FastLeft, FastRight][direction]
        } else {
            [Forward, Backward, Left, Right][direction]
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attack {
    Standard,
    Left,
    Power,
}

impl Legs {
    pub fn sneaking(self) -> bool {
        (6..=10).contains(&(self as usize))
    }
}

/// What the arms do over them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arms {
    /// Holding the weapon out, with the camera's pitch in radians.
    Aim(f32),
    Attack(Attack, f32),
    Melee(Attack, f32),
    Throw(f32, bool),
    Equip(f32, bool),
    Holster(f32, bool),
    ReloadOpen(f32),
    /// The reload's progress (`0..1`).
    Reload(f32),
    /// Nothing over the legs (the weapon away).
    None,
}

pub struct PlayerBody {
    set: ActorSet,
    base: Vec<Option<String>>,
    armed: Vec<Option<String>>,
    furniture: Option<String>,
    /// The furniture clip's time when set from outside (getting on or off).
    held_t: Option<f32>,
    defaults: HashMap<&'static str, TimedClip>,
    actions: HashMap<&'static str, TimedClip>,
    weapon: Option<String>,
    legs: Legs,
    t: f32,
    clock: f32,
}

#[derive(Clone)]
struct TimedClip {
    name: String,
    length: f32,
}

const ACTIONS: &[&str] = &[
    "aim", "aimup", "aimdown", "sneakaim", "attack", "attackleft", "attackpower",
    "reload", "reloadstart", "equip", "unequip",
];

impl PlayerBody {
    /// Reads `actors/player.txt` under the cooked folder `dir`.
    pub fn load(r: &mut Renderer, dir: &Path) -> Result<PlayerBody, String> {
        let text = std::fs::read_to_string(dir.join("actors").join("player.txt")).map_err(|e| format!("actors/player.txt (nvv-actors --firstperson): {e}"))?;
        let extra = std::fs::read_to_string(dir.join("actors/player_locomotion.txt")).unwrap_or_default();
        let field = |k: &str| extra.lines().chain(text.lines()).filter_map(|l| l.split_once(' '))
            .find_map(|(key, value)| (key == k).then(|| value.trim().to_string()));
        let skeleton = field("skeleton").ok_or("player.txt: no skeleton")?;
        let model = field("model").ok_or("player.txt: no model")?;
        let idle = field("idle").ok_or("player.txt: no idle clip")?;
        let scale = field("scale").and_then(|s| s.parse().ok()).unwrap_or(1.0);
        let mut set = ActorSet::empty(r, dir)?;
        set.placed.push(Placed {
            form_id: PLAYER_BODY_REF, place: PLACE, pos: [0.0; 3], rot: [0.0; 3], scale, skeleton, model,
            anim: Some(idle), run: None, attack: None, health: 1, damage: 0, aggression: 0,
            aggro_radius: 0, name: "Player".into(),
        });
        set.states.push(ActorState { pos: Vec3::ZERO, rot_z: 0.0, health: 1.0, max_health: 1.0, clip: Clip::Idle, anim_t: 0.0, dead: false, fall: 0.0 });
        let base: Vec<_> = BASES.iter().map(|key| field(key).filter(|name| set.preload_clip(name).is_some())).collect();
        set.preload(r);
        let defaults: HashMap<_, _> = ACTIONS.iter().filter_map(|&key| {
            let name = field(key)?;
            let length = set.preload_clip(&name)?;
            Some((key, TimedClip { name, length }))
        }).collect();
        let weapon = field("weapon");
        Ok(Self { set, base, armed: vec![None; BASES.len()], furniture: None, held_t: None, actions: defaults.clone(), defaults, weapon, legs: Legs::Idle, t: 0.0, clock: 0.0 })
    }

    /// Holds another weapon: its model and its body clips (`tp_forward` … `tp_right` for
    /// the legs, `tp_aim`, `tp_attack`, `tp_reload` laid over; a missing one keeps the one
    /// before). Reads them now.
    pub fn set_weapon(&mut self, r: &mut Renderer, model: Option<&str>, clips: &std::collections::HashMap<String, String>) {
        self.armed = BASES.iter().map(|key| clips.get(&format!("tp_{key}")).filter(|name| self.set.preload_clip(name).is_some()).cloned()).collect();
        self.actions = ACTIONS.iter().filter_map(|&key| {
            let name = clips.get(&format!("tp_{key}"))?.clone();
            let length = self.set.preload_clip(&name)?;
            Some((key, TimedClip { name, length }))
        }).collect();
        if self.actions.is_empty() && model.is_some() && clips.is_empty() {
            self.actions.clone_from(&self.defaults);
        }
        self.weapon = model.map(str::to_string);
        self.set.held.remove(&0);
        if let Some(model) = &self.weapon {
            self.set.held.insert(0, model.clone());
        }
        self.set.forget_poses();
        self.set.preload(r);
        let equip = clips.get("tp_equip").or_else(|| clips.get("fp_equip")).map(String::as_str);
        self.set.set_bone_rest_from_clip(0, "Weapon", equip);
    }

    pub fn attack_duration(&self) -> f32 {
        self.actions.get("attack").map_or(1.0, |c| c.length.max(0.05))
    }

    /// The set the body is drawn from (an idle laid over it, what is cut from it).
    pub fn set_mut(&mut self) -> &mut ActorSet {
        &mut self.set
    }

    /// Draws the body from these layers (the player's own look, the Reflectron's pick, the
    /// armour worn), or from its cooked model with None.
    pub fn set_layers(&mut self, layers: Option<crate::actors::Layers>) {
        for i in 0..self.set.placed.len() {
            match &layers {
                Some(l) => {
                    self.set.layers.insert(i, l.clone());
                }
                None => {
                    self.set.layers.remove(&i);
                }
            }
        }
    }

    /// Whether it is drawn from layers.
    pub fn layered(&self) -> bool {
        !self.set.layers.is_empty()
    }

    /// The loop the body plays on furniture (`Legs::Furniture`), read now; None when it gets
    /// up.
    pub fn set_furniture(&mut self, clip: Option<&str>) {
        let clip = clip.filter(|c| self.set.preload_clip(c).is_some()).map(str::to_string);
        if clip != self.furniture {
            self.t = 0.0;
            // Getting on, the loop and getting off play in frames of their own: cut, not
            // blended (NVForever furniture.md §7); from standing it blends in.
            if clip.is_some() && self.furniture.is_some() {
                self.set.cut(0);
            }
        }
        self.furniture = clip;
    }

    /// Holds the furniture clip at time `t` (getting on or off plays once, timed by the
    /// world); None lets it run (the loop).
    pub fn hold_time(&mut self, t: Option<f32>) {
        self.held_t = t;
    }

    /// Moves the body to `feet` facing `yaw` (radians from +x, counter-clockwise), the legs
    /// doing `legs` (their clip moved on by `dt`), the arms `arms`.
    pub fn update(&mut self, feet: Vec3, yaw: f32, legs: Legs, arms: Arms, dt: f32) {
        if legs != self.legs {
            // Off furniture: the body stands turned another way than the clip's frame, so
            // a blend would swing it round.
            if self.legs == Legs::Furniture {
                self.set.cut(0);
            }
            self.legs = legs;
            self.t = 0.0;
        }
        self.t += dt;
        if let Some(t) = self.held_t.filter(|_| legs == Legs::Furniture) {
            self.t = t;
        }
        self.clock += dt;
        let i = legs as usize;
        // Placements turn clockwise from north (+y).
        let rot_z = std::f32::consts::FRAC_PI_2 - yaw;
        let in_hand = match arms {
            Arms::None => false,
            Arms::Equip(_, hand) | Arms::Holster(_, hand) | Arms::Throw(_, hand) => hand,
            _ => true,
        };
        let base = if legs == Legs::Furniture {
            self.furniture.as_ref()
        } else {
            self.armed[i].as_ref().filter(|_| in_hand).or(self.base[i].as_ref()).or_else(|| self.base[match legs {
                Legs::FastBackward => Legs::Backward,
                Legs::FastLeft => Legs::Left,
                Legs::FastRight => Legs::Right,
                _ => Legs::Idle,
            } as usize].as_ref())
        };
        let placement = &mut self.set.placed[0];
        placement.pos = feet.to_array();
        if placement.anim.as_ref() != base {
            placement.anim = base.cloned();
        }
        let st = &mut self.set.states[0];
        st.pos = feet;
        st.rot_z = rot_z;
        st.anim_t = self.t;
        let (key, time, relative) = match arms {
            Arms::Aim(_) if legs.sneaking() => ("sneakaim", self.t, false),
            Arms::Aim(pitch) if pitch > 0.22 => ("aimup", self.t, false),
            Arms::Aim(pitch) if pitch < -0.22 => ("aimdown", self.t, false),
            Arms::Aim(_) => ("aim", self.t, false),
            Arms::Attack(attack, t) | Arms::Melee(attack, t) => (match attack { Attack::Standard => "attack", Attack::Left => "attackleft", Attack::Power => "attackpower" }, t, false),
            Arms::Throw(t, _) => ("attack", t, false),
            Arms::Reload(k) => ("reload", k, true),
            Arms::ReloadOpen(k) => ("reloadstart", k, true),
            Arms::Equip(k, _) => ("equip", k, true),
            Arms::Holster(k, _) => ("unequip", k, true),
            Arms::None => ("", 0.0, false),
        };
        let fallback = match key {
            "attackleft" | "attackpower" => "attack",
            "reloadstart" => "reload",
            "" => "",
            _ if in_hand => "aim",
            _ => "",
        };
        let over = self.actions.get(key).or_else(|| self.actions.get(fallback)).map(|c| {
            let t = if relative { time * c.length } else { time };
            let t = if key.ends_with("aim") || key.starts_with("aim") { t } else { t.min((c.length - 0.001).max(0.0)) };
            (c.name.clone(), t)
        });
        if in_hand {
            if let Some(model) = &self.weapon {
                self.set.held.entry(0).or_insert_with(|| model.clone());
            }
        } else {
            self.set.held.remove(&0);
        }
        if let Some(o) = over {
            self.set.overlay.insert(0, o);
        } else {
            self.set.overlay.remove(&0);
        }
        if matches!(arms, Arms::Throw(..) | Arms::Melee(..)) {
            self.set.overlay_whole.insert(0);
        } else {
            self.set.overlay_whole.remove(&0);
        }
    }

    /// Draws the body in the world.
    pub fn draw(&mut self, r: &mut Renderer, viewproj: &Mat4, planes: &[Vec4; 6], camera: Vec3, light: &Lighting) {
        self.set.draw(r, PLACE, viewproj, planes, camera, light, self.clock, &|_| {});
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_selects_jump_landing_swim_and_real_movement() {
        let mut m = Locomotion::default();
        assert_eq!(m.step([220.0, 0.0], true, false, false, 180.0, 0.03), Legs::FastForward);
        assert_eq!(m.step([0.0, -210.0], true, false, false, 180.0, 0.03), Legs::FastLeft);
        for _ in 0..4 {
            assert_eq!(m.step([0.0; 2], false, false, false, 180.0, 0.1), Legs::Jump);
        }
        assert_eq!(m.step([60.0, 0.0], true, false, false, 180.0, 0.03), Legs::Land);
        assert_eq!(m.step([-50.0, 0.0], false, true, false, 180.0, 0.03), Legs::SwimBackward);
        assert_eq!(m.step([0.0; 2], true, false, true, 180.0, 0.03), Legs::SneakIdle);
    }
}
