//! The Pip-Boy's radio (`cooked/radio`, made by `nvv-radio`, docs/spec-notes/radio.md).
//!
//! Live (the game layer running, the station's placed reference known): each line the
//! station says is asked of the game as the last one ends (`Radio::update`'s `next`, the
//! game's `radio_next`), so its conditions see the story as it stands: Radio New Vegas's
//! news follows the Courier's deeds, as in the game (its 154 news lines are conditioned on
//! globals and quest variables, FalloutNV.esm, read 2026-12-02). A song is its cooked file
//! (`song` lines), a DJ line its voice in the voice pack.
//!
//! Otherwise each station's cooked run of lines (songs and DJ lines from a new game, each a
//! file and its length, half a second apart), looping.
//!
//! A station runs on whether it is heard or not [design: radio.md §6 "it runs on from then,
//! heard or not"]; tuning in joins the line on the air at the point it has reached (the
//! stream is moved on without decoding, `Mixer::play_stream_from`). A station with a range
//! is heard within it, outside (Black Mountain Radio 50,000 units, Camp Guardian 5,000); the
//! others everywhere. While the radio plays, the place's music is turned down (radio.md,
//! audio.md §13.2 item 9).

use glam::Vec3;
use nvv_audio::Shared;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Gap between two lines (radio.md §5 "half a second of silence") [design].
const GAP: f32 = 0.5;
pub const RADIO_GAIN: f32 = 0.9;
/// A live station with nothing to say asks again after this many seconds [design].
const RETRY: f64 = 10.0;
/// Lines a live station may move on by in one frame (a long frame, a station behind).
const CATCH_UP: usize = 8;

/// A line the game gives a live station: its parts in turn, each a file (under the cooked
/// folder, or `pak:<part>:<offset>:<length>` in the voice pack; None: silent for its
/// length), its seconds and gain. `song`: the line is a song, its file the cooked one.
#[derive(Clone, Debug, Default)]
pub struct LiveLine {
    pub info: u32,
    pub song: bool,
    pub parts: Vec<(Option<String>, f32, f32)>,
}

impl LiveLine {
    fn seconds(&self) -> f32 {
        self.parts.iter().map(|p| p.1).sum()
    }
}

struct Live {
    line: LiveLine,
    /// Counts the station's lines (tells a line said again from the one before).
    seq: u64,
    started: f64,
}

pub struct Station {
    pub edid: String,
    pub name: String,
    pub pos: Vec3,
    /// Heard within this distance; 0: everywhere.
    pub radius: f32,
    /// The station's placed reference (0: unknown, the cooked loop plays).
    pub reference: u32,
    lines: Vec<(String, f32, f32)>,
    /// Start of each line within the loop (seconds).
    starts: Vec<f32>,
    total: f32,
    /// Where in its loop the station was at the game's start [design: spread apart].
    offset: f32,
    live: Option<Live>,
    /// When a live station with nothing to say asks again.
    retry: f64,
    /// Saying a conversation a script started (`StartRadioConversation`, played by the
    /// caller): its programme waits until it is over.
    held: bool,
}

impl Station {
    /// The line on the air `t` seconds into the game, and how far into it (None in a gap).
    pub fn at(&self, t: f64) -> (usize, Option<f32>) {
        if self.total <= 0.0 {
            return (0, None);
        }
        let x = ((t + self.offset as f64) % self.total as f64) as f32;
        let i = self.starts.partition_point(|&s| s <= x).saturating_sub(1);
        let into = x - self.starts[i];
        (i, (into < self.lines[i].1).then_some(into))
    }

    /// The live line's part on the air at `t` and how far into it (None in a gap or with no
    /// line).
    fn live_at(&self, t: f64) -> Option<(u64, usize, f32)> {
        let l = self.live.as_ref()?;
        let mut into = (t - l.started) as f32;
        for (k, p) in l.line.parts.iter().enumerate() {
            if into < p.1 {
                return Some((l.seq, k, into.max(0.0)));
            }
            into -= p.1;
        }
        None
    }
}

/// Asks the game for a station's next line: (its placed reference, the line it said last).
pub type NextLine<'a> = &'a mut dyn FnMut(u32, Option<u32>) -> Option<LiveLine>;

pub struct Radio {
    pub stations: Vec<Station>,
    /// The songs a live station may play, by line: (file, seconds, gain).
    songs: HashMap<u32, (String, f32, f32)>,
    mixer: Shared,
    dir: PathBuf,
    /// Seconds since the game started.
    clock: f64,
    pub tuned: Option<usize>,
    /// The part playing (station, line, part) and its mixer id, filled in by the worker.
    line: Option<(usize, u64, usize)>,
    id: Arc<Mutex<Option<u32>>>,
    generation: Arc<Mutex<u32>>,
}

impl Radio {
    pub fn parse(text: &str, dir: &Path, mixer: Shared) -> Radio {
        let mut stations: Vec<Station> = Vec::new();
        let mut songs = HashMap::new();
        for l in text.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            match f.first().copied() {
                Some("station") if f.len() >= 9 => {
                    let n = |i: usize| f[i].parse::<f32>().unwrap_or(0.0);
                    stations.push(Station {
                        edid: f[2].to_string(),
                        name: f[8..].join(" "),
                        pos: Vec3::new(n(3), n(4), n(5)),
                        radius: n(6),
                        reference: 0,
                        lines: Vec::new(),
                        starts: Vec::new(),
                        total: 0.0,
                        offset: 0.0,
                        live: None,
                        retry: 0.0,
                        held: false,
                    });
                }
                Some("line") if f.len() >= 5 => {
                    if let (Some(s), Ok(secs)) = (stations.last_mut(), f[3].parse::<f32>()) {
                        s.starts.push(s.total);
                        s.total += secs + GAP;
                        s.lines.push((f[2].to_string(), secs, f[4].parse().unwrap_or(1.0)));
                    }
                }
                // `ref <n> <reference, hex>`: the station's placed reference.
                Some("ref") if f.len() >= 3 => {
                    if let (Some(s), Ok(r)) = (f[1].parse::<usize>().ok().and_then(|n| stations.get_mut(n)), u32::from_str_radix(f[2], 16)) {
                        s.reference = r;
                    }
                }
                // `song <line, hex> <file> <seconds> <gain>`.
                Some("song") if f.len() >= 5 => {
                    if let (Ok(info), Ok(secs)) = (u32::from_str_radix(f[1], 16), f[3].parse::<f32>()) {
                        songs.insert(info, (f[2].to_string(), secs, f[4].parse().unwrap_or(1.0)));
                    }
                }
                _ => {}
            }
        }
        for (k, s) in stations.iter_mut().enumerate() {
            s.offset = (k as f32 * 977.0) % s.total.max(1.0);
        }
        Radio { stations, songs, mixer, dir: dir.to_path_buf(), clock: 0.0, tuned: None, line: None, id: Default::default(), generation: Default::default() }
    }

    /// Reads `radio/stations.txt` under the cooked folder (no stations without it).
    pub fn load(dir: &Path, mixer: Shared) -> Radio {
        let text = std::fs::read_to_string(dir.join("radio").join("stations.txt")).unwrap_or_default();
        Radio::parse(&text, dir, mixer)
    }

    /// The stations heard at `pos` (`outside`: in the worldspace; ranged stations only reach
    /// there).
    pub fn audible(&self, pos: Vec3, outside: bool) -> Vec<usize> {
        (0..self.stations.len()).filter(|&i| self.heard(i, pos, outside)).collect()
    }

    fn heard(&self, i: usize, pos: Vec3, outside: bool) -> bool {
        let s = &self.stations[i];
        s.radius <= 0.0 || (outside && s.pos.truncate().distance(pos.truncate()) <= s.radius)
    }

    /// Whether station `i` has a cooked programme (a station quiet in a new game has none:
    /// with the game layer it is listed once the game enables it).
    pub fn has_programme(&self, i: usize) -> bool {
        self.stations.get(i).is_some_and(|s| !s.lines.is_empty())
    }

    /// Whether the radio is playing (for the place's music).
    pub fn on(&self) -> bool {
        self.tuned.is_some()
    }

    fn stop_line(&mut self) {
        *self.generation.lock().unwrap_or_else(|p| p.into_inner()) += 1;
        if let Some(id) = self.id.lock().unwrap_or_else(|p| p.into_inner()).take() {
            self.mixer.lock().unwrap_or_else(|p| p.into_inner()).stop(id);
        }
        self.line = None;
    }

    /// Tunes to station `i` (None: off).
    pub fn tune(&mut self, i: Option<usize>) {
        self.stop_line();
        self.tuned = i.filter(|&i| i < self.stations.len());
    }

    /// The stations (placed references) saying a conversation a script started: it
    /// interrupts the programme's line on the air, whose end script then does not run, and
    /// the programme goes on afresh once it is over (NVForever radio.md §5, GECK wiki
    /// StartRadioConversation "interrupt the broadcast with the new conversation").
    pub fn set_held(&mut self, refs: &[u32]) {
        for i in 0..self.stations.len() {
            let s = &mut self.stations[i];
            let held = s.reference != 0 && refs.contains(&s.reference);
            let starts = held && !s.held;
            if starts {
                s.live = None;
            }
            if !held && s.held {
                s.retry = 0.0;
            }
            s.held = held;
            if starts && self.tuned == Some(i) {
                self.stop_line();
            }
        }
    }

    /// The station whose placed reference is `reference`.
    pub fn by_reference(&self, reference: u32) -> Option<usize> {
        (reference != 0).then(|| self.stations.iter().position(|s| s.reference == reference)).flatten()
    }

    /// Live station `i` moves on to the lines the game gives it as the ones on the air end.
    fn advance(&mut self, i: usize, next: &mut dyn FnMut(u32, Option<u32>) -> Option<LiveLine>) {
        let clock = self.clock;
        for _ in 0..CATCH_UP {
            let s = &mut self.stations[i];
            let (after, start, seq) = match &s.live {
                Some(l) => (Some(l.line.info), l.started + (l.line.seconds() + GAP) as f64, l.seq + 1),
                None => (None, clock, 0),
            };
            if clock < start || (s.live.is_none() && clock < s.retry) {
                return;
            }
            // Far behind (a long pause): it goes on from now.
            let start = if clock - start > 60.0 { clock } else { start };
            match next(s.reference, after) {
                Some(mut line) => {
                    if line.song {
                        line.parts = self.songs.get(&line.info).map(|(f, secs, g)| vec![(Some(f.clone()), *secs, *g)]).unwrap_or_default();
                    }
                    self.stations[i].live = Some(Live { line, seq, started: start });
                }
                None => {
                    s.live = None;
                    s.retry = clock + RETRY;
                    return;
                }
            }
        }
    }

    /// One frame: the clock moves on; with `next` (the game running) the live stations move
    /// on; the tuned station's line on the air is played (read on a worker, joined where the
    /// station has got to); a ranged station out of reach is lost. Returns a line for the log
    /// when something changes.
    pub fn update(&mut self, dt: f32, pos: Vec3, outside: bool, spawn: &dyn Fn(Box<dyn FnOnce() + Send>), next: Option<NextLine>) -> Option<String> {
        self.clock += dt as f64;
        let live = next.is_some();
        if let Some(next) = next {
            for i in 0..self.stations.len() {
                // A ranged station runs its lines (and their scripts) only within its range:
                // Camp Guardian's lines ShowMessage their words ("Bravo, come in, Bravo"),
                // which filled the corner far from it (2026-12-02).
                if self.stations[i].reference != 0 && !self.stations[i].held && self.heard(i, pos, outside) {
                    self.advance(i, next);
                }
            }
        }
        let i = self.tuned?;
        if !self.heard(i, pos, outside) {
            let name = self.stations[i].name.clone();
            self.tune(None);
            return Some(format!("radio: {name} lost (out of range)"));
        }
        let s = &self.stations[i];
        let (key, into, file, secs, gain) = if live && s.reference != 0 {
            match s.live_at(self.clock) {
                Some((seq, k, into)) => {
                    let (file, secs, gain) = s.live.as_ref().map(|l| l.line.parts[k].clone()).unwrap_or_default();
                    ((i, seq, k), Some(into), file, secs, gain)
                }
                None => ((i, u64::MAX, 0), None, None, 0.0, 1.0),
            }
        } else {
            let (line, into) = s.at(self.clock);
            let (file, secs, gain) = s.lines.get(line).cloned().unwrap_or_default();
            ((i, line as u64, 0), into, Some(file), secs, gain)
        };
        if self.line == Some(key) {
            return None;
        }
        let (Some(into), Some(file)) = (into, file) else {
            if self.line.is_some() {
                self.stop_line();
            }
            return None;
        };
        self.stop_line();
        self.line = Some(key);
        // "pak:<part>:<offset>:<length>": a voice in `voice/voices.<part>` (`nvv-voicepak`).
        let slice = file.strip_prefix("pak:").and_then(|r| {
            let mut f = r.split(':');
            Some((f.next()?.parse::<u16>().ok()?, f.next()?.parse::<u64>().ok()?, f.next()?.parse::<usize>().ok()?))
        });
        let (path, ext) = match slice {
            Some((part, ..)) => (self.dir.join("voice").join(format!("voices.{part:03}")), "ogg".to_string()),
            None => (self.dir.join(&file), file.rsplit('.').next().unwrap_or("ogg").to_string()),
        };
        let (slot, mixer, gen_now, gens) = (self.id.clone(), self.mixer.clone(), *self.generation.lock().unwrap_or_else(|p| p.into_inner()), self.generation.clone());
        spawn(Box::new(move || {
            let bytes = match slice {
                Some((_, off, len)) => crate::sound::read_slice(&path, off, len),
                None => std::fs::read(&path).ok(),
            };
            let Some(bytes) = bytes else { return };
            // Opened and wound on here, then started under the lock at once.
            let Ok(prep) = nvv_audio::Mixer::prepare_stream(bytes.into(), &ext, into) else { return };
            let mut m = mixer.lock().unwrap_or_else(|p| p.into_inner());
            if *gens.lock().unwrap_or_else(|p| p.into_inner()) != gen_now {
                return; // another line by now
            }
            let id = m.add_prepared(prep, gain * RADIO_GAIN, false, nvv_audio::Volume::Radio);
            *slot.lock().unwrap_or_else(|p| p.into_inner()) = Some(id);
        }));
        let what = if live && self.stations[i].reference != 0 {
            self.stations[i].live.as_ref().map_or(String::new(), |l| format!("line {:08X} part {}", l.line.info, key.2))
        } else {
            format!("line {}", key.1)
        };
        Some(format!("radio: {} {what} ({file}, {secs:.0} s) from {into:.1} s", self.stations[i].name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "station 0 RadioNewVegasTA 2073 3707 7403 0 0 Radio New Vegas\nline 0 radio/a.ogg 10.0 1.0\nline 0 radio/b.ogg 20.0 1.0\nstation 1 RadioBlackMountainTA 1422 5301 8765 50000 5 Black Mountain Radio\nline 1 radio/c.ogg 5.0 1.0\n";

    #[test]
    fn stations_loop_their_lines_and_have_ranges() {
        let r = Radio::parse(TEXT, Path::new("."), nvv_audio::Mixer::shared());
        assert_eq!(r.stations.len(), 2);
        assert_eq!(r.stations[0].name, "Radio New Vegas");
        let s = &r.stations[0]; // offset 0
        assert_eq!(s.at(3.0), (0, Some(3.0)));
        assert_eq!(s.at(10.2), (0, None), "the gap");
        assert_eq!(s.at(12.0).0, 1);
        assert_eq!(s.at(31.0 + 4.0), (0, Some(4.0)), "it loops after 31 s");
        assert_eq!(r.audible(Vec3::new(1422.0, 40000.0, 0.0), true), vec![0, 1]);
        assert_eq!(r.audible(Vec3::new(1422.0, 60000.0, 0.0), true), vec![0]);
        assert_eq!(r.audible(Vec3::new(1422.0, 5301.0, 0.0), false), vec![0], "ranged stations reach only outside");
    }

    #[test]
    fn live_stations_ask_the_game_for_each_line_as_the_last_ends() {
        let text = format!("{TEXT}ref 0 0010C0A1\nsong 00000777 radio/song.mp3 30.0 1.0\n");
        let mut r = Radio::parse(&text, Path::new("."), nvv_audio::Mixer::shared());
        assert_eq!(r.stations[0].reference, 0x0010_C0A1);
        assert_eq!(r.stations[1].reference, 0, "no ref: the cooked loop");
        let asked = std::cell::RefCell::new(Vec::new());
        let mut next = |station: u32, after: Option<u32>| {
            asked.borrow_mut().push((station, after));
            Some(match after {
                None => LiveLine { info: 0x100, song: false, parts: vec![(Some("pak:0:0:10".into()), 4.0, 1.0), (None, 2.0, 1.0)] },
                Some(_) => LiveLine { info: 0x777, song: true, parts: Vec::new() },
            })
        };
        let spawn = |_: Box<dyn FnOnce() + Send>| {};
        r.update(1.0, Vec3::ZERO, true, &spawn, Some(&mut next));
        assert_eq!(asked.borrow().as_slice(), &[(0x0010_C0A1, None)]);
        assert_eq!(r.stations[0].live_at(r.clock), Some((0, 0, 0.0)));
        assert_eq!(r.stations[0].live_at(r.clock + 5.0), Some((0, 1, 1.0)), "the second part");
        // The DJ line (6 s) and the gap are over: the song the game names next.
        r.update(6.6, Vec3::ZERO, true, &spawn, Some(&mut next));
        assert_eq!(asked.borrow().last(), Some(&(0x0010_C0A1, Some(0x100))));
        let l = r.stations[0].live.as_ref().unwrap();
        assert_eq!((l.seq, l.line.parts.len(), l.line.parts[0].1), (1, 1, 30.0), "the song's cooked file and length");
        assert_eq!(asked.borrow().len(), 2, "station 1 has no reference: never asked");
    }

    #[test]
    fn a_ranged_live_station_runs_only_within_its_range() {
        let mut r = Radio::parse(&format!("{TEXT}ref 1 00000BBB\n"), Path::new("."), nvv_audio::Mixer::shared());
        let n = std::cell::Cell::new(0);
        let mut next = |_: u32, _: Option<u32>| {
            n.set(n.get() + 1);
            Some(LiveLine { info: 1, song: false, parts: vec![(None, 1.0, 1.0)] })
        };
        let spawn = |_: Box<dyn FnOnce() + Send>| {};
        r.update(0.1, Vec3::new(1422.0, 60000.0, 0.0), true, &spawn, Some(&mut next));
        r.update(0.1, Vec3::new(1422.0, 5301.0, 0.0), false, &spawn, Some(&mut next));
        assert_eq!(n.get(), 0, "out of range, or inside");
        r.update(0.1, Vec3::new(1422.0, 40000.0, 0.0), true, &spawn, Some(&mut next));
        assert_eq!(n.get(), 1);
    }

    #[test]
    fn a_live_station_with_nothing_to_say_asks_again_later() {
        let mut r = Radio::parse(&format!("{TEXT}ref 0 00000AAA\n"), Path::new("."), nvv_audio::Mixer::shared());
        let mut n = 0;
        let mut next = |_: u32, _: Option<u32>| {
            n += 1;
            None
        };
        let spawn = |_: Box<dyn FnOnce() + Send>| {};
        r.update(0.1, Vec3::ZERO, true, &spawn, Some(&mut next));
        r.update(1.0, Vec3::ZERO, true, &spawn, Some(&mut next));
        r.update(10.0, Vec3::ZERO, true, &spawn, Some(&mut next));
        assert_eq!(n, 2);
    }

    #[test]
    fn a_conversation_interrupts_the_programme_which_starts_afresh_after() {
        let mut r = Radio::parse(&format!("{TEXT}ref 0 00000AAA\n"), Path::new("."), nvv_audio::Mixer::shared());
        let asked = std::cell::RefCell::new(Vec::new());
        let mut next = |_: u32, after: Option<u32>| {
            asked.borrow_mut().push(after);
            Some(LiveLine { info: 7, song: false, parts: vec![(None, 5.0, 1.0)] })
        };
        let spawn = |_: Box<dyn FnOnce() + Send>| {};
        r.update(0.1, Vec3::ZERO, true, &spawn, Some(&mut next));
        r.set_held(&[0xAAA]);
        r.update(20.0, Vec3::ZERO, true, &spawn, Some(&mut next));
        assert_eq!(asked.borrow().len(), 1, "held: nothing asked");
        r.set_held(&[]);
        r.update(0.1, Vec3::ZERO, true, &spawn, Some(&mut next));
        assert_eq!(*asked.borrow(), vec![None, None], "afresh: the interrupted line is not ended");
    }
}
