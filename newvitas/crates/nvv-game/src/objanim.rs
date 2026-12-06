//! What the objects that move in place show (`nvv_cooked::objects`): the groups scripts ask
//! for (`PlayGroup`, NVForever `Game::anims`), and doors swinging with their open state.
//! The rules are NVForever's engine rules (docs/spec-notes/activators.md §5.3, doors.md
//! §2):
//! - a clamped sequence plays once and holds its end, then counts as ended; a looping one
//!   loops until another group replaces it;
//! - flags 1 and 2 start a group at once from its beginning; flag 0 waits for what plays (a
//!   group played once until it ends, a loop until its cycle ends); a loop asked for again
//!   while it plays goes on;
//! - an object not drawn takes the latest request as it would show it when drawn (a group
//!   played once at its end, a loop from its start) and plays nothing meanwhile;
//! - a group its model lacks changes nothing (the game is told: `not_in_model`);
//! - a door at rest stands in its stored pose closed, at the end of "Open" open; told to
//!   close while opening (or the reverse) it turns back from the same fraction of the other
//!   sequence; while it swings its moving parts are not solid.

use nvv_cooked::objects::{Kind, ObjModel, Objects};
use std::collections::HashMap;

/// How a group starts (PlayGroup's flag).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    Normal,
    Immediate,
    ImmediateLoop,
}

impl Start {
    pub fn from_flag(f: i32) -> Start {
        match f {
            1 => Start::Immediate,
            2 => Start::ImmediateLoop,
            _ => Start::Normal,
        }
    }
}

/// A group in play: its sequence (index in the model's), seconds into it, its code.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Playing {
    pub seq: usize,
    pub t: f32,
    pub group: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Closed,
    Opening,
    Open,
    Closing,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Door {
    pub phase: Phase,
    pub t: f32,
}

#[derive(Clone, Debug, Default)]
pub struct State {
    /// What it shows (none: its stored pose).
    pub shown: Option<Playing>,
    /// Whether `shown` still plays (a clamped one that ended holds its end, not playing).
    pub live: bool,
    /// A flag-0 request waiting for the current cycle to end.
    pub queued: Option<Playing>,
    /// A door's swing (doors only), once its open state was seen.
    pub door: Option<Door>,
}

/// What a step or a request asks of the game and the sound.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Out {
    /// (reference, group now playing, or None: nothing plays) for `ObjectAnims::set_playing`.
    pub playing: Vec<(u32, Option<u16>)>,
    /// (reference, sequence name) its model lacks, for `ObjectAnims::not_in_model`.
    pub missing: Vec<(u32, String)>,
    /// (object index, SOUN) to play where the object stands.
    pub sounds: Vec<(usize, u32)>,
}

pub struct ObjAnims {
    pub states: Vec<State>,
    by_ref: HashMap<u32, usize>,
}

fn seq_len(m: &ObjModel, s: usize) -> f32 {
    m.seqs.get(s).map_or(0.0, |s| s.length.max(0.0))
}

impl ObjAnims {
    pub fn new(objs: &Objects) -> ObjAnims {
        ObjAnims { states: vec![State::default(); objs.objs.len()], by_ref: objs.objs.iter().enumerate().map(|(i, o)| (o.form_id, i)).collect() }
    }

    pub fn index(&self, r: u32) -> Option<usize> {
        self.by_ref.get(&r).copied()
    }

    /// A script asked object `r` for group `group` (sequence `name`). `drawn`: the object
    /// is in the place shown (its time runs); else it takes the request as it would be
    /// shown when drawn. False when `r` is not an object here (the caller tells the game
    /// nothing plays).
    pub fn request(&mut self, objs: &Objects, r: u32, group: u16, name: &str, start: Start, drawn: bool, out: &mut Out) -> bool {
        let Some(i) = self.index(r) else { return false };
        let m = &objs.models[objs.objs[i].model];
        let Some(seq) = m.seqs.iter().position(|s| s.name.eq_ignore_ascii_case(name)) else {
            out.missing.push((r, name.to_string()));
            out.playing.push((r, None));
            return true;
        };
        let st = &mut self.states[i];
        let new = Playing { seq, t: 0.0, group };
        if m.seqs[seq].clip.is_none() {
            // Nothing to move (a material sequence): ended at once, the pose kept.
            out.playing.push((r, None));
            return true;
        }
        if !drawn {
            st.shown = Some(Playing { t: if m.seqs[seq].clamp { seq_len(m, seq) } else { 0.0 }, ..new });
            st.live = false;
            st.queued = None;
            out.playing.push((r, None));
            return true;
        }
        match (start, st.shown) {
            // The same group played once, asked again while it holds its end (a script asking
            // every frame while IsAnimPlaying reads 0): it stays at its end.
            (Start::Normal, Some(p)) if !st.live && p.seq == seq && m.seqs[seq].clamp => {
                out.playing.push((r, None));
                return true;
            }
            (Start::Normal, Some(p)) if st.live && p.seq == seq && !m.seqs[seq].clamp => {
                // The loop asked for again goes on.
                st.queued = None;
            }
            (Start::Normal, Some(_)) if st.live => st.queued = Some(new),
            _ => {
                st.shown = Some(new);
                st.live = true;
                st.queued = None;
                self.passed(objs, i, -1.0, 0.0, out);
            }
        }
        out.playing.push((r, Some(group)));
        true
    }

    /// Object `i` is shown again (a place entered, a game loaded) with the group the game
    /// last asked of it (`ObjectAnims::asked`): a clamped one at its end, a loop from its
    /// start; none: its stored pose.
    pub fn show_asked(&mut self, objs: &Objects, i: usize, asked: Option<(u16, &str)>) {
        let m = &objs.models[objs.objs[i].model];
        let st = &mut self.states[i];
        st.queued = None;
        st.live = false;
        st.shown = asked.and_then(|(group, name)| {
            let seq = m.seqs.iter().position(|s| s.name.eq_ignore_ascii_case(name) && s.clip.is_some())?;
            let clamp = m.seqs[seq].clamp;
            Some(Playing { seq, t: if clamp { seq_len(m, seq) } else { 0.0 }, group })
        });
        st.live = st.shown.is_some_and(|p| !m.seqs[p.seq].clamp);
    }

    /// The game's open state of door `i`: at rest the first time it is seen, else it swings
    /// toward it (its sound plays).
    pub fn door_state(&mut self, objs: &Objects, i: usize, open: bool, out: &mut Out) {
        let o = &objs.objs[i];
        if o.kind != Kind::Door {
            return;
        }
        let m = &objs.models[o.model];
        let (open_end, close_end) = (m.seq("Open").map_or(0.0, |s| s.length.max(0.0)), m.seq("Close").map_or(0.0, |s| s.length.max(0.0)));
        let st = &mut self.states[i];
        let Some(d) = st.door.as_mut() else {
            st.door = Some(if open { Door { phase: Phase::Open, t: open_end } } else { Door { phase: Phase::Closed, t: close_end } });
            return;
        };
        let frac = |t: f32, end: f32| if end > 0.0 { (t / end).clamp(0.0, 1.0) } else { 1.0 };
        let started = match (d.phase, open) {
            (Phase::Closed, true) => {
                *d = Door { phase: Phase::Opening, t: 0.0 };
                true
            }
            (Phase::Open, false) => {
                *d = Door { phase: Phase::Closing, t: 0.0 };
                true
            }
            (Phase::Closing, true) => {
                *d = Door { phase: Phase::Opening, t: (1.0 - frac(d.t, close_end)) * open_end };
                false
            }
            (Phase::Opening, false) => {
                *d = Door { phase: Phase::Closing, t: (1.0 - frac(d.t, open_end)) * close_end };
                false
            }
            _ => false,
        };
        if started {
            let name = if open { "Open" } else { "Close" };
            let keyed = m.seq(name).is_some_and(|s| !s.sounds.is_empty());
            // The sequence's own sound keys, else the door's open or close sound.
            if keyed {
                let d = *d;
                self.door_keys(objs, i, d, -1.0, 0.0, out);
            } else {
                let s = if open { o.open_sound } else { o.close_sound };
                if s != 0 {
                    out.sounds.push((i, s));
                }
            }
        }
    }

    fn door_keys(&self, objs: &Objects, i: usize, d: Door, from: f32, to: f32, out: &mut Out) {
        let m = &objs.models[objs.objs[i].model];
        let name = match d.phase {
            Phase::Opening | Phase::Open => "Open",
            Phase::Closing | Phase::Closed => "Close",
        };
        if let Some(s) = m.seq(name) {
            for &(t, id) in &s.sounds {
                if t > from && t <= to {
                    out.sounds.push((i, id));
                }
            }
        }
    }

    /// The sound keys object `i`'s group passes going from `from` to `to` seconds.
    fn passed(&self, objs: &Objects, i: usize, from: f32, to: f32, out: &mut Out) {
        let Some(p) = self.states[i].shown else { return };
        let m = &objs.models[objs.objs[i].model];
        for &(t, id) in &m.seqs[p.seq].sounds {
            if t > from && t <= to {
                out.sounds.push((i, id));
            }
        }
    }

    /// Advances object `i` by `dt` seconds.
    pub fn step(&mut self, objs: &Objects, i: usize, dt: f32, out: &mut Out) {
        let o = &objs.objs[i];
        let m = &objs.models[o.model];
        let dt = dt.max(0.0);
        if let Some(d) = self.states[i].door {
            let end = match d.phase {
                Phase::Opening => m.seq("Open").map_or(0.0, |s| s.length.max(0.0)),
                Phase::Closing => m.seq("Close").map_or(0.0, |s| s.length.max(0.0)),
                _ => return,
            };
            let to = d.t + dt;
            self.door_keys(objs, i, d, d.t, to, out);
            let st = &mut self.states[i];
            st.door = Some(if to >= end {
                Door { phase: if d.phase == Phase::Opening { Phase::Open } else { Phase::Closed }, t: end }
            } else {
                Door { t: to, ..d }
            });
            return;
        }
        let st = &self.states[i];
        let (Some(p), true) = (st.shown, st.live) else { return };
        let s = &m.seqs[p.seq];
        let len = s.length.max(0.0);
        let to = p.t + dt;
        if s.clamp {
            self.passed(objs, i, p.t, to.min(len), out);
            let st = &mut self.states[i];
            if to >= len {
                st.shown = Some(Playing { t: len, ..p });
                st.live = false;
                match st.queued.take() {
                    Some(q) => {
                        st.shown = Some(q);
                        st.live = true;
                        out.playing.push((o.form_id, Some(q.group)));
                        self.passed(objs, i, -1.0, 0.0, out);
                    }
                    None => out.playing.push((o.form_id, None)),
                }
            } else {
                st.shown = Some(Playing { t: to, ..p });
            }
        } else if len <= 0.0 {
            // A loop of no length: whatever waits starts.
            let st = &mut self.states[i];
            if let Some(q) = st.queued.take() {
                st.shown = Some(q);
                out.playing.push((o.form_id, Some(q.group)));
            }
        } else {
            let wrapped = to >= len;
            if wrapped {
                self.passed(objs, i, p.t, len, out);
                let st = &mut self.states[i];
                match st.queued.take() {
                    Some(q) => {
                        st.shown = Some(q);
                        out.playing.push((o.form_id, Some(q.group)));
                        self.passed(objs, i, -1.0, 0.0, out);
                        return;
                    }
                    None => {
                        let t = to.rem_euclid(len);
                        st.shown = Some(Playing { t, ..p });
                        self.passed(objs, i, -1.0, t, out);
                    }
                }
            } else {
                self.passed(objs, i, p.t, to, out);
                self.states[i].shown = Some(Playing { t: to, ..p });
            }
        }
    }

    /// What object `i` shows: its clip, seconds into it and whether it holds at its end
    /// (none: its stored pose).
    pub fn pose<'a>(&self, objs: &'a Objects, i: usize) -> Option<(&'a str, f32, bool)> {
        let m = &objs.models[objs.objs[i].model];
        if let Some(d) = self.states[i].door {
            let name = match d.phase {
                Phase::Closed => return None,
                Phase::Opening | Phase::Open => "Open",
                Phase::Closing => "Close",
            };
            let s = m.seq(name)?;
            return Some((s.clip.as_deref()?, d.t, true));
        }
        let p = self.states[i].shown?;
        let s = &m.seqs[p.seq];
        Some((s.clip.as_deref()?, p.t, s.clamp))
    }

    /// The bones of object `i` that are not solid now: a swinging door's moving parts.
    pub fn loose_bones<'a>(&self, objs: &'a Objects, i: usize) -> &'a [u16] {
        let m = &objs.models[objs.objs[i].model];
        match self.states[i].door {
            Some(Door { phase: Phase::Opening, .. }) => m.seq("Open").map_or(&[], |s| &s.moves[..]),
            Some(Door { phase: Phase::Closing, .. }) => m.seq("Close").map_or(&[], |s| &s.moves[..]),
            _ => &[],
        }
    }

    /// Whether door `i` is open or opening.
    pub fn door_opens(&self, i: usize) -> bool {
        matches!(self.states[i].door, Some(Door { phase: Phase::Open | Phase::Opening, .. }))
    }

    /// Forget what object `r` shows (`Reset3DState`).
    pub fn reset(&mut self, r: u32) {
        if let Some(i) = self.index(r) {
            let door = self.states[i].door;
            self.states[i] = State { door, ..State::default() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nvv_cooked::objects::{Obj, Seq};

    fn set(kind: Kind) -> Objects {
        let seq = |name: &str, len: f32, clamp: bool, sound: Option<(f32, u32)>| Seq { name: name.into(), clip: Some(format!("{name}.nvk")), length: len, clamp, moves: vec![1], sounds: sound.into_iter().collect() };
        Objects {
            models: vec![ObjModel {
                key: "k".into(),
                skeleton: "k.nvb".into(),
                model: "k.nvm".into(),
                seqs: vec![seq("Open", 1.0, true, Some((0.0, 0x10))), seq("Close", 2.0, true, None), seq("Forward", 0.5, true, Some((0.25, 0x11))), seq("Left", 1.0, false, None)],
                ..Default::default()
            }],
            objs: vec![Obj { form_id: 0x100, base: 1, place: "W0".into(), pos: [0.0; 3], rot: [0.0; 3], scale: 1.0, model: 0, kind, flags: 0, open_sound: 0x20, close_sound: 0x21, name: String::new() }],
        }
    }

    #[test]
    fn a_clamped_group_plays_once_and_holds_its_end() {
        let o = set(Kind::Group);
        let mut a = ObjAnims::new(&o);
        let mut out = Out::default();
        assert!(a.request(&o, 0x100, 3, "forward", Start::Immediate, true, &mut out));
        assert_eq!(out.playing, vec![(0x100, Some(3))]);
        a.step(&o, 0, 0.3, &mut out);
        assert_eq!(out.sounds, vec![(0, 0x11)], "its sound key passed");
        a.step(&o, 0, 0.3, &mut out);
        assert_eq!(out.playing.last(), Some(&(0x100, None)), "ended");
        assert_eq!(a.pose(&o, 0), Some(("Forward.nvk", 0.5, true)));
        assert!(!a.request(&o, 0x999, 3, "Forward", Start::Immediate, true, &mut out), "not an object here");
    }

    #[test]
    fn flag_0_waits_for_the_cycle_and_a_loop_goes_on() {
        let o = set(Kind::Group);
        let mut a = ObjAnims::new(&o);
        let mut out = Out::default();
        a.request(&o, 0x100, 5, "Left", Start::Immediate, true, &mut out);
        a.step(&o, 0, 0.4, &mut out);
        a.request(&o, 0x100, 5, "Left", Start::Normal, true, &mut out);
        a.step(&o, 0, 0.2, &mut out);
        assert_eq!(a.pose(&o, 0).map(|p| (p.0, (p.1 * 10.0).round())), Some(("Left.nvk", 6.0)), "the loop went on");
        a.request(&o, 0x100, 3, "Forward", Start::Normal, true, &mut out);
        a.step(&o, 0, 0.2, &mut out);
        assert_eq!(a.pose(&o, 0).map(|p| p.0), Some("Left.nvk"), "waits for the cycle's end");
        a.step(&o, 0, 0.3, &mut out);
        assert_eq!(a.pose(&o, 0).map(|p| p.0), Some("Forward.nvk"));
    }

    #[test]
    fn not_drawn_or_lacking_the_group() {
        let o = set(Kind::Group);
        let mut a = ObjAnims::new(&o);
        let mut out = Out::default();
        a.request(&o, 0x100, 3, "Forward", Start::Immediate, false, &mut out);
        assert_eq!(out.playing, vec![(0x100, None)]);
        assert_eq!(a.pose(&o, 0), Some(("Forward.nvk", 0.5, true)), "shown at its end");
        a.request(&o, 0x100, 4, "Backward", Start::Immediate, true, &mut out);
        assert_eq!(out.missing, vec![(0x100, "Backward".to_string())]);
        assert_eq!(a.pose(&o, 0).map(|p| p.0), Some("Forward.nvk"), "unchanged");
        a.show_asked(&o, 0, Some((5, "left")));
        assert_eq!(a.pose(&o, 0), Some(("Left.nvk", 0.0, false)), "a loop from its start");
    }

    #[test]
    fn a_door_swings_turns_back_and_rests() {
        let o = set(Kind::Door);
        let mut a = ObjAnims::new(&o);
        let mut out = Out::default();
        a.door_state(&o, 0, false, &mut out);
        assert_eq!(a.pose(&o, 0), None, "closed: its stored pose");
        a.door_state(&o, 0, true, &mut out);
        assert_eq!(out.sounds, vec![(0, 0x10)], "Open's own sound key");
        assert_eq!(a.loose_bones(&o, 0), &[1]);
        a.step(&o, 0, 0.25, &mut out);
        a.door_state(&o, 0, false, &mut out);
        // A quarter open: three quarters of Close are left.
        assert_eq!(a.pose(&o, 0), Some(("Close.nvk", 1.5, true)));
        a.step(&o, 0, 1.0, &mut out);
        assert_eq!(a.pose(&o, 0), None);
        assert!(a.loose_bones(&o, 0).is_empty());
        a.door_state(&o, 0, true, &mut out);
        a.step(&o, 0, 2.0, &mut out);
        assert_eq!(a.pose(&o, 0), Some(("Open.nvk", 1.0, true)));
        assert!(a.door_opens(0));
        out.sounds.clear();
        a.door_state(&o, 0, false, &mut out);
        assert_eq!(out.sounds, vec![(0, 0x21)], "Close has no key: the door's close sound");
    }
}
