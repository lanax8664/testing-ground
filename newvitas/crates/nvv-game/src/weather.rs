//! The weather system, as NVForever's sky follows the original's (docs/spec-notes/world.md
//! §6 "Choosing a weather", `fnv_world::sky`): the climate's weather list, or, inside an
//! overriding weather region (`sky/regions.txt`), that region's (the highest priority);
//! of a list the entries a non-zero global opens (`VNight` by night) win over the ungated
//! ones; a weighted roll picks one whenever the list followed or its open entries change
//! (entering or leaving a region, nightfall, daybreak). A script's weather (SetWeather fades
//! to it, ForceWeather at once) holds until ReleaseWeatherOverride. A change fades over the
//! new weather's transition (30 s for every New Vegas weather).

use nvv_cooked::sky::Choice;
use std::path::Path;

/// An overriding weather region: its areas (worldspace x, y polygons), priority and list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Region {
    pub id: u32,
    pub name: String,
    pub priority: u8,
    /// RDAT flags; bit 0: its weathers replace the climate's while the player is inside.
    pub flags: u8,
    pub areas: Vec<Vec<[f32; 2]>>,
    pub choices: Vec<Choice>,
}

impl Region {
    pub fn overrides(&self) -> bool {
        self.flags & 1 != 0
    }

    /// Whether worldspace point (x, y) lies in one of its areas (even-odd rule).
    pub fn contains(&self, x: f32, y: f32) -> bool {
        self.areas.iter().any(|pts| {
            let n = pts.len();
            let mut inside = false;
            let mut j = n.wrapping_sub(1);
            for i in 0..n {
                let (a, b) = (pts[i], pts[j]);
                if (a[1] > y) != (b[1] > y) && x < (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0] {
                    inside = !inside;
                }
                j = i;
            }
            inside
        })
    }
}

/// Reads `sky/regions.txt` (`nvv-music`).
pub fn read_regions(dir: &Path) -> Vec<Region> {
    let text = std::fs::read_to_string(dir.join("sky").join("regions.txt")).unwrap_or_default();
    let hex = |s: Option<&&str>| s.and_then(|v| u32::from_str_radix(v, 16).ok()).unwrap_or(0);
    let mut out: Vec<Region> = Vec::new();
    for l in text.lines() {
        let f: Vec<&str> = l.split_whitespace().collect();
        match f.first().copied() {
            Some("region") => out.push(Region {
                id: hex(f.get(1)),
                priority: f.get(2).and_then(|v| v.parse().ok()).unwrap_or(0),
                flags: f.get(3).and_then(|v| v.parse().ok()).unwrap_or(0),
                name: f.get(4).unwrap_or(&"-").to_string(),
                ..Default::default()
            }),
            Some("area") => {
                if let Some(r) = out.last_mut() {
                    let v: Vec<f32> = f[1..].iter().filter_map(|x| x.parse().ok()).collect();
                    r.areas.push(v.chunks_exact(2).map(|p| [p[0], p[1]]).collect());
                }
            }
            Some("choice") => {
                if let Some(r) = out.last_mut() {
                    r.choices.push(Choice { weather: hex(f.get(1)), chance: f.get(2).and_then(|v| v.parse().ok()).unwrap_or(0), global: hex(f.get(3)) });
                }
            }
            _ => {}
        }
    }
    out
}

/// The entries of `list` a roll draws from now: those whose global is open win over the
/// ungated ones [NVForever `fnv_world::sky::eligible`].
pub fn eligible(list: &[Choice], global: &dyn Fn(u32) -> Option<f32>) -> Vec<Choice> {
    let gated: Vec<Choice> = list.iter().filter(|c| c.global != 0 && global(c.global).is_some_and(|v| v != 0.0)).copied().collect();
    if !gated.is_empty() {
        return gated;
    }
    list.iter().filter(|c| c.global == 0).copied().collect()
}

/// A weighted draw: `u` in 0..1 picks an entry with probability chance / sum [NVForever
/// `fnv_world::sky::roll`].
pub fn roll(list: &[Choice], u: f32) -> Option<u32> {
    let total: i64 = list.iter().map(|w| w.chance.max(0) as i64).sum();
    if total <= 0 {
        let n = list.len();
        return (n > 0).then(|| list[((u.clamp(0.0, 1.0) * n as f32) as usize).min(n - 1)].weather);
    }
    let mut at = u.clamp(0.0, 0.999_999) as f64 * total as f64;
    for w in list {
        let c = w.chance.max(0) as f64;
        if at < c {
            return Some(w.weather);
        }
        at -= c;
    }
    list.iter().rev().find(|w| w.chance > 0).map(|w| w.weather)
}

/// A script's weather (`fnv_game::weather::WeatherRequest`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Request {
    pub weather: u32,
    pub instant: bool,
    pub hold: bool,
}

/// The weather shown and the one fading out.
pub struct Weather {
    pub regions: Vec<Region>,
    /// The weather shown now (its FormID) and the one before it with how far the change is
    /// (0 to 1).
    pub current: u32,
    pub previous: Option<u32>,
    pub fade: f32,
    /// What the last roll was for: the region followed (None: the climate) and the open
    /// entries.
    rolled_for: Option<(Option<u32>, Vec<u32>)>,
    /// A script's weather and whether it holds against the climate.
    scripted: Option<(u32, bool)>,
    rng: u32,
}

impl Weather {
    pub fn new(regions: Vec<Region>, seed: u32) -> Weather {
        Weather { regions, current: 0, previous: None, fade: 1.0, rolled_for: None, scripted: None, rng: seed | 1 }
    }

    fn next_unit(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng % 1_000_000) as f32 / 1_000_000.0
    }

    /// Starts over in another worldspace: the next roll comes at once (no fade from the
    /// last world's weather), a script's weather let go.
    pub fn reset(&mut self) {
        self.current = 0;
        self.previous = None;
        self.fade = 1.0;
        self.rolled_for = None;
        self.scripted = None;
    }

    /// The overriding region at (x, y): the highest priority among those containing it.
    pub fn region_at(&self, x: f32, y: f32) -> Option<&Region> {
        self.regions.iter().filter(|r| r.overrides() && !r.choices.is_empty() && r.contains(x, y)).max_by_key(|r| r.priority)
    }

    /// Goes to `weather`: at once, or fading from the one shown.
    fn show(&mut self, weather: u32, instant: bool) {
        if weather == self.current && self.fade >= 1.0 {
            return;
        }
        if instant || self.current == 0 {
            self.previous = None;
            self.fade = 1.0;
        } else if weather != self.current {
            self.previous = Some(self.current);
            self.fade = 0.0;
        }
        self.current = weather;
    }

    /// One step: the player at worldspace (x, y) (outside), `climate` the climate's list,
    /// `global` the game's globals, a script's `request` and `release`, `transition` the
    /// seconds a change to a weather takes, `dt` real seconds. Returns a line when the
    /// weather changed (for the log).
    #[allow(clippy::too_many_arguments)]
    pub fn update(&mut self, x: f32, y: f32, climate: &[Choice], global: &dyn Fn(u32) -> Option<f32>, request: Option<Request>, release: bool, transition: &dyn Fn(u32) -> f32, dt: f32) -> Option<String> {
        let mut said = None;
        if let Some(r) = request {
            self.scripted = Some((r.weather, r.hold));
            self.show(r.weather, r.instant);
            said = Some(format!("a script's weather {:08X} ({})", r.weather, if r.instant { "at once" } else { "fading" }));
        }
        if release {
            self.scripted = None;
            self.rolled_for = None;
            said = Some("the script's weather released".into());
        }
        if self.scripted.is_none() || self.scripted.is_some_and(|s| !s.1) {
            let region = self.region_at(x, y).map(|r| (r.id, r.name.clone(), r.choices.clone()));
            let list = region.as_ref().map_or(climate.to_vec(), |r| r.2.clone());
            let open = eligible(&list, global);
            let key = (region.as_ref().map(|r| r.0), open.iter().map(|c| c.weather).collect::<Vec<_>>());
            if self.rolled_for.as_ref() != Some(&key) {
                let why = match &self.rolled_for {
                    None => "at the start",
                    Some((was, _)) if *was != key.0 && key.0.is_some() => "on entering the region",
                    Some((was, _)) if *was != key.0 => "on leaving a weather region",
                    _ => "as the weathers open to it changed",
                };
                // Only the very first weather comes at once.
                let first = self.current == 0;
                self.rolled_for = Some(key);
                let u = self.next_unit();
                if let Some(w) = roll(&open, u) {
                    // A script's SetWeather without the override gives way here.
                    self.scripted = None;
                    self.show(w, first);
                    said = Some(format!("{:08X} from {} {why}", w, region.as_ref().map_or("the climate".to_string(), |r| r.1.clone())));
                }
            }
        }
        if self.previous.is_some() {
            let len = transition(self.current).max(0.1);
            self.fade = (self.fade + dt / len).min(1.0);
            if self.fade >= 1.0 {
                self.previous = None;
            }
        }
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAR: u32 = 0xFFC88;
    const NIGHT: u32 = 0x176574;
    const VNIGHT: u32 = 0x176537;
    const SEARCHLIGHT: u32 = 0x1000;

    fn climate() -> Vec<Choice> {
        vec![Choice { weather: NIGHT, chance: 100, global: VNIGHT }, Choice { weather: CLEAR, chance: 100, global: 0 }]
    }

    fn regions() -> Vec<Region> {
        vec![Region { id: 7, name: "NVSearchlightRegion".into(), priority: 100, flags: 1, areas: vec![vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]]], choices: vec![Choice { weather: SEARCHLIGHT, chance: 100, global: 0 }] }]
    }

    #[test]
    fn the_climate_by_day_and_night_and_a_region_overrides_it() {
        let mut w = Weather::new(regions(), 5);
        let day = |_: u32| Some(0.0);
        let night = |_: u32| Some(1.0);
        let t = |_: u32| 30.0;
        w.update(500.0, 500.0, &climate(), &day, None, false, &t, 0.1);
        assert_eq!((w.current, w.previous), (CLEAR, None), "the day weather at once at the start");
        w.update(500.0, 500.0, &climate(), &night, None, false, &t, 0.1);
        assert_eq!((w.current, w.previous), (NIGHT, Some(CLEAR)), "nightfall fades to the night weather");
        for _ in 0..400 {
            w.update(500.0, 500.0, &climate(), &night, None, false, &t, 0.1);
        }
        assert_eq!((w.previous, w.fade), (None, 1.0), "done in 30 s");
        w.update(50.0, 50.0, &climate(), &night, None, false, &t, 0.1);
        assert_eq!(w.current, SEARCHLIGHT, "inside the region its weather");
        w.update(500.0, 50.0, &climate(), &night, None, false, &t, 0.1);
        assert_eq!(w.current, NIGHT, "out of it the climate's again");
    }

    #[test]
    fn a_forced_weather_holds_until_released() {
        let mut w = Weather::new(regions(), 9);
        let day = |_: u32| Some(0.0);
        let t = |_: u32| 30.0;
        w.update(500.0, 500.0, &climate(), &day, None, false, &t, 0.1);
        w.update(500.0, 500.0, &climate(), &day, Some(Request { weather: 0xABC, instant: true, hold: true }), false, &t, 0.1);
        assert_eq!((w.current, w.previous), (0xABC, None));
        // Into the region and out: the forced weather stays.
        w.update(50.0, 50.0, &climate(), &day, None, false, &t, 0.1);
        assert_eq!(w.current, 0xABC);
        w.update(500.0, 500.0, &climate(), &day, None, true, &t, 0.1);
        assert_eq!(w.current, CLEAR, "released: the climate's again, fading");
        assert_eq!(w.previous, Some(0xABC));
    }

    #[test]
    fn a_point_in_a_region_polygon() {
        let r = &regions()[0];
        assert!(r.contains(50.0, 50.0));
        assert!(!r.contains(150.0, 50.0));
    }
}
