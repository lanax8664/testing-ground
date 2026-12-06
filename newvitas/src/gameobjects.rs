//! The objects that move in place (`actors/objects.txt`, `nvv-actors --objects`): doors
//! that open where they stand, activators that open and close, and the objects scripts
//! play animation groups on (`PlayGroup`: traps, harvestable plants, fans). NVForever's
//! rules say what to play (`Game::anims`: the groups asked, a door's open flag); this plays
//! it (`nvv_game::objanim`), draws them through the renderer (`ActorSet::animated`), plays
//! their sounds and gives the doors' leaves their collision (solid at rest, open or shut;
//! not while they swing: NVForever doors.md §2).

use crate::gamelayer::GameLayer;
use glam::{Mat4, Vec3};
use nvv_cooked::interiors::Place;
use nvv_cooked::objects::{flags, Kind, Objects};
use nvv_game::objanim::{ObjAnims, Out, Start};
use nvv_render::actors::{ActorSet, AnimObject};

/// How often the game's enabled state of the objects here is read again (seconds).
const ENABLED_EVERY: f32 = 0.5;
/// The objects within this of the camera are played and drawn (the draw reaches 6000),
/// looked at again every NEAR_EVERY seconds.
const NEAR_REACH: f32 = 9000.0;
const NEAR_EVERY: f32 = 1.0;
/// Objects whose collision the player meets: within this many units of the feet (plus
/// the object's own size).
const SOLID_NEAR: f32 = 300.0;

pub struct ObjectDriver {
    pub objs: Objects,
    anims: ObjAnims,
    places: Vec<Option<Place>>,
    worlds: Vec<Mat4>,
    hidden: Vec<bool>,
    /// The place shown and the objects in it (their index in `ActorSet::animated` is
    /// their position here).
    shown: Option<Place>,
    /// The objects of the place shown, and those near the camera among them.
    in_place: Vec<usize>,
    here: Vec<usize>,
    near_in: f32,
    enabled_in: f32,
    /// Requests of objects in no cooked place, and of references that are not objects,
    /// counted for the log.
    pub elsewhere: usize,
    pub played: usize,
    /// The last group logged for each object (a script asking every frame is logged once).
    logged: std::collections::HashMap<u32, u16>,
}

impl ObjectDriver {
    pub fn load(dir: &std::path::Path) -> ObjectDriver {
        let objs = Objects::load(dir);
        let places = objs.objs.iter().map(|o| nvv_game::loose::parse_place(&o.place)).collect();
        let worlds = objs.objs.iter().map(|o| nvv_game::loose::placement(o.pos, o.rot, o.scale)).collect();
        let hidden = objs.objs.iter().map(|o| o.flags & flags::HIDDEN != 0).collect();
        let anims = ObjAnims::new(&objs);
        ObjectDriver { objs, anims, places, worlds, hidden, shown: None, in_place: Vec::new(), here: Vec::new(), near_in: 0.0, enabled_in: 0.0, elsewhere: 0, played: 0, logged: Default::default() }
    }

    /// A game was loaded: the objects here are shown again as it has them (the doors at
    /// rest, the groups last asked at their end).
    pub fn reshow(&mut self) {
        self.shown = None;
    }

    /// Whether `r` is one of these objects (drawn here, not as a loose object).
    pub fn has(&self, r: u32) -> bool {
        self.anims.index(r).is_some()
    }

    /// The doors that open in place, for the activation pick: (reference, place, the point
    /// a look picks it by: its leaf's middle, low), and its name.
    pub fn doors(&self) -> Vec<(u32, Place, Vec3, String)> {
        self.objs
            .objs
            .iter()
            .enumerate()
            .filter(|(_, o)| o.kind == Kind::Door)
            .filter_map(|(i, o)| {
                let m = &self.objs.models[o.model];
                let c = Vec3::new((m.min[0] + m.max[0]) * 0.5, (m.min[1] + m.max[1]) * 0.5, m.min[2] + 40.0);
                let name = if o.name.is_empty() { "Door".to_string() } else { o.name.clone() };
                Some((o.form_id, self.places[i]?, self.worlds[i].transform_point3(c), name))
            })
            .collect()
    }

    /// One frame: the game's requests, the doors' states, the clocks, the sounds, and what
    /// the renderer draws in `place`. Returns lines for the log.
    pub fn frame(&mut self, game: &mut GameLayer, place: Place, dt: f32, actors: &mut ActorSet, sound: &mut nvv_game::sound::GameSound, ear: Vec3, forward: Vec3) -> Vec<String> {
        let mut log = Vec::new();
        let mut out = Out::default();
        let entered = self.shown != Some(place);
        if entered {
            self.shown = Some(place);
            self.in_place = (0..self.objs.objs.len()).filter(|&i| self.places[i] == Some(place)).collect();
            self.here.clear();
            self.near_in = 0.0;
            self.enabled_in = 0.0;
            let doors = self.in_place.iter().filter(|&&i| self.objs.objs[i].kind == Kind::Door).count();
            if !self.in_place.is_empty() {
                log.push(format!("Objects that move here: {} ({doors} doors that open in place)", self.in_place.len()));
            }
        }
        // Those near the camera are the ones played and drawn (the Mojave holds 895: going
        // through all of them each frame cost the frame time, 2026-11-30); looked at again
        // every NEAR_EVERY.
        self.near_in -= dt;
        if self.near_in <= 0.0 {
            self.near_in = NEAR_EVERY;
            let near: Vec<usize> = self.in_place.iter().copied().filter(|&i| self.worlds[i].w_axis.truncate().distance(ear) < NEAR_REACH).collect();
            if near != self.here {
                for &i in near.iter().filter(|i| !self.here.contains(i)) {
                    let r = self.objs.objs[i].form_id;
                    self.anims.states[i].door = None;
                    if self.objs.objs[i].kind != Kind::Door {
                        let asked = game.anim_asked(r);
                        self.anims.show_asked(&self.objs, i, asked.as_ref().map(|(g, n)| (*g, n.as_str())));
                    }
                }
                self.here = near;
                actors.animated = self
                    .here
                    .iter()
                    .map(|&i| {
                        let m = &self.objs.models[self.objs.objs[i].model];
                        AnimObject { place, world: self.worlds[i], skeleton: m.skeleton.clone(), model: m.model.clone(), clip: None, shown: !self.hidden[i] }
                    })
                    .collect();
                self.enabled_in = 0.0;
            }
        }
        // The groups scripts asked for.
        let (reqs, resets) = game.take_anim_requests();
        for r in resets {
            self.anims.reset(r);
        }
        for (r, group, name, flag) in reqs {
            let drawn = self.anims.index(r).is_some_and(|i| self.here.contains(&i));
            let known = match name.as_deref() {
                Some(n) => self.anims.request(&self.objs, r, group, n, Start::from_flag(flag), drawn, &mut out),
                None => false,
            };
            if known {
                self.played += 1;
                if drawn && self.logged.insert(r, group) != Some(group) {
                    let i = self.anims.index(r).unwrap_or(0);
                    log.push(format!("Object {} ({r:08X}) plays {}", self.label(i), name.as_deref().unwrap_or("?")));
                }
            } else {
                self.elsewhere += 1;
                out.playing.push((r, None));
            }
        }
        // The game shows and hides them.
        self.enabled_in -= dt;
        let check = self.enabled_in <= 0.0;
        if check {
            self.enabled_in = ENABLED_EVERY;
        }
        for (k, &i) in self.here.iter().enumerate() {
            let o = &self.objs.objs[i];
            if check && game.running() {
                self.hidden[i] = !game.ref_enabled(o.form_id);
            }
            if o.kind == Kind::Door {
                let open = game.ref_open(o.form_id, o.flags & flags::OPEN != 0);
                let was = self.anims.door_opens(i);
                let seen = self.anims.states[i].door.is_some();
                self.anims.door_state(&self.objs, i, open, &mut out);
                if seen && was != open {
                    log.push(format!("Door {} ({:08X}) {}", self.label(i), o.form_id, if open { "opens" } else { "closes" }));
                }
            }
            self.anims.step(&self.objs, i, dt, &mut out);
            if let Some(a) = actors.animated.get_mut(k) {
                a.shown = !self.hidden[i];
                a.clip = self.anims.pose(&self.objs, i).map(|(c, t, clamp)| (c.to_string(), t, clamp));
            }
        }
        for (r, g) in out.playing {
            game.set_anim_playing(r, g);
        }
        for (r, n) in out.missing {
            game.anim_not_in_model(r, &n);
            log.push(format!("Object {r:08X} has no sequence {n}"));
        }
        for (i, s) in out.sounds {
            let at = self.worlds[i].w_axis.truncate();
            sound.scripted(s, Some(at), ear, forward);
        }
        log
    }

    fn label(&self, i: usize) -> String {
        let o = &self.objs.objs[i];
        if o.name.is_empty() {
            format!("{:08X}", o.base)
        } else {
            o.name.clone()
        }
    }

    /// The collision triangles of the objects near `feet` as they stand now (a swinging
    /// door's leaf left out), added to `out`.
    pub fn walls(&self, actors: &mut ActorSet, feet: Vec3, out: &mut Vec<[Vec3; 3]>) {
        for (k, &i) in self.here.iter().enumerate() {
            if self.hidden[i] {
                continue;
            }
            let o = &self.objs.objs[i];
            let m = &self.objs.models[o.model];
            if m.colls.is_empty() {
                continue;
            }
            let size = (Vec3::from(m.max) - Vec3::from(m.min)).length() * 0.5 * o.scale;
            let centre = self.worlds[i].transform_point3((Vec3::from(m.min) + Vec3::from(m.max)) * 0.5);
            if centre.distance(feet) > SOLID_NEAR + size {
                continue;
            }
            let Some(bones) = actors.object_bones(k) else { continue };
            let loose = self.anims.loose_bones(&self.objs, i);
            for (b, tris) in &m.colls {
                if loose.contains(b) {
                    continue;
                }
                let Some(w) = bones.get(*b as usize) else { continue };
                for t in tris {
                    out.push(t.map(|v| w.transform_point3(Vec3::from(v))));
                }
            }
        }
    }
}
