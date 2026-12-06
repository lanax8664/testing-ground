//! Searching bodies and the player's few items: what each placed actor carries
//! (`actors/loot.txt`, made by `nvv-actors --loot`), taken all at once with CROSS from a
//! dead actor in reach; Stimpaks (used with RIGHT, healing as the record says: so much a
//! second for so many seconds), caps, and rounds of every kind (those of the weapon in hand
//! go to its reserve).

use glam::Vec3;
use nvv_cooked::interiors::Place;
use nvv_render::actors::ActorSet;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// A body can be searched this near (horizontally) [hypothesis: as talking].
pub const SEARCH_REACH: f32 = 170.0;

/// The dead actor in reach of `feet` looking along `dir` (the nearest, ahead first).
pub fn body_in_reach(actors: &ActorSet, place: Place, feet: Vec3, dir: Vec3) -> Option<usize> {
    body_in_reach_among(actors, 0..actors.placed.len(), place, feet, dir)
}

/// [`body_in_reach`] among the actors `candidates` names (those near the player).
pub fn body_in_reach_among(actors: &ActorSet, candidates: impl IntoIterator<Item = usize>, place: Place, feet: Vec3, dir: Vec3) -> Option<usize> {
    let flat = Vec3::new(dir.x, dir.y, 0.0).normalize_or_zero();
    candidates
        .into_iter()
        .filter(|&i| i < actors.placed.len())
        .filter(|&i| actors.placed[i].place == place && actors.states[i].dead)
        .filter_map(|i| {
            let to = actors.states[i].pos - feet;
            let d = Vec3::new(to.x, to.y, 0.0).length();
            if d > SEARCH_REACH || to.z.abs() > 200.0 {
                return None;
            }
            let ahead = Vec3::new(to.x, to.y, 0.0).normalize_or_zero().dot(flat).max(0.0);
            Some((i, d * (1.0 - 0.5 * ahead)))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// Stimpaks the player starts with [hypothesis: Doc Mitchell's gift].
pub const START_STIMPAKS: u32 = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct StimpakDef {
    /// Health a second, and for how long.
    pub heal: f32,
    pub seconds: f32,
    pub sound: Option<String>,
}

/// A placed container that holds something (`actors/containers.txt`).
#[derive(Clone, Debug, PartialEq)]
pub struct Container {
    pub id: u32,
    pub place: Place,
    pub pos: Vec3,
    pub name: String,
    /// Its lock's level (0-100) while it is locked.
    pub lock: Option<u8>,
}

pub struct Loot {
    /// What each body or container holds, by reference.
    bodies: HashMap<u32, Vec<(String, u32)>>,
    pub containers: Vec<Container>,
    pub stimpak: StimpakDef,
    /// Bodies already searched.
    pub taken: HashSet<u32>,
}

/// What the player carries besides the weapon's own rounds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Items {
    pub stimpaks: u32,
    pub caps: u32,
    /// Rounds for other weapons, by short name.
    pub ammo: BTreeMap<String, u32>,
    /// Bobby pins (picking locks).
    pub pins: u32,
}

/// Bobby pins at the start [design: the game has the player find them].
pub const START_PINS: u32 = 10;

/// A Stimpak working: health still to come and its rate.
#[derive(Clone, Copy, Debug, Default)]
pub struct Healing {
    pub left: f32,
    pub rate: f32,
}

impl Healing {
    /// Health to add this frame.
    pub fn step(&mut self, dt: f32) -> f32 {
        let h = (self.rate * dt).min(self.left);
        self.left -= h;
        h
    }
}

impl Loot {
    pub fn parse(text: &str) -> Loot {
        let mut bodies = HashMap::new();
        let mut stimpak = StimpakDef { heal: 5.0, seconds: 6.0, sound: None };
        for l in text.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.first() == Some(&"stimpak") && f.len() >= 4 {
                stimpak = StimpakDef { heal: f[1].parse().unwrap_or(5.0), seconds: f[2].parse().unwrap_or(6.0), sound: (f[3] != "-").then(|| format!("sound/{}", f[3])) };
                continue;
            }
            let Some(r) = f.first().and_then(|r| u32::from_str_radix(r, 16).ok()) else { continue };
            let items: Vec<(String, u32)> = f[1..].chunks(2).filter_map(|c| Some((c.first()?.to_string(), c.get(1)?.parse().ok()?))).collect();
            bodies.insert(r, items);
        }
        Loot { bodies, containers: Vec::new(), stimpak, taken: HashSet::new() }
    }

    /// Adds the containers of `actors/containers.txt` (`<REF> <W|I><cell> x y z name`, then
    /// `items <kind> <count>...`).
    pub fn add_containers(&mut self, text: &str) {
        let mut last: Option<u32> = None;
        for l in text.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.first() == Some(&"lock") {
                if let (Some(c), Some(l)) = (self.containers.last_mut(), f.get(1).and_then(|x| x.parse().ok())) {
                    c.lock = Some(l);
                }
                continue;
            }
            if f.first() == Some(&"items") {
                if let Some(id) = last.take() {
                    let items = f[1..].chunks(2).filter_map(|c| Some((c.first()?.to_string(), c.get(1)?.parse().ok()?))).collect();
                    self.bodies.insert(id, items);
                }
                continue;
            }
            if f.len() < 6 {
                continue;
            }
            let (Some(id), Some(place)) = (u32::from_str_radix(f[0], 16).ok(), place_of(f[1])) else { continue };
            let n = |i: usize| f[i].parse::<f32>().unwrap_or(0.0);
            self.containers.push(Container { id, place, pos: Vec3::new(n(2), n(3), n(4)), name: f[5..].join(" ").replace('_', " "), lock: None });
            last = Some(id);
        }
    }

    /// The container in reach of `feet` looking along `dir` that still holds something.
    pub fn container_in_reach(&self, place: Place, feet: Vec3, dir: Vec3) -> Option<usize> {
        self.container_in_reach_among(0..self.containers.len(), place, feet, dir)
    }

    /// [`Loot::container_in_reach`] among the containers `candidates` names (those near
    /// the player).
    pub fn container_in_reach_among(&self, candidates: impl IntoIterator<Item = usize>, place: Place, feet: Vec3, dir: Vec3) -> Option<usize> {
        let flat = Vec3::new(dir.x, dir.y, 0.0).normalize_or_zero();
        candidates
            .into_iter()
            .filter_map(|i| self.containers.get(i).map(|c| (i, c)))
            .filter(|(_, c)| c.place == place)
            .filter_map(|(i, c)| {
                let to = c.pos - feet;
                let d = Vec3::new(to.x, to.y, 0.0).length();
                if d > SEARCH_REACH || to.z.abs() > 200.0 || !self.has(c.id) {
                    return None;
                }
                let ahead = Vec3::new(to.x, to.y, 0.0).normalize_or_zero().dot(flat);
                // In front only (a box behind the player is not "in reach").
                (ahead > 0.3).then_some((i, d * (1.0 - 0.5 * ahead)))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    }

    /// Reads `actors/loot.txt` under the cooked folder (an empty table without it).
    pub fn load(dir: &Path) -> Loot {
        let mut l = Loot::parse(&std::fs::read_to_string(dir.join("actors").join("loot.txt")).unwrap_or_default());
        l.add_containers(&std::fs::read_to_string(dir.join("actors").join("containers.txt")).unwrap_or_default());
        l
    }

    pub fn body_count(&self) -> usize {
        self.bodies.len()
    }

    /// Whether actor `form_id`'s body still holds something.
    pub fn has(&self, form_id: u32) -> bool {
        !self.taken.contains(&form_id) && self.bodies.contains_key(&form_id)
    }

    /// Takes everything from `form_id`'s body into `items` (rounds of `ammo`, the weapon's
    /// short name, go to `reserve`); returns what was taken, for a message. Empty when the
    /// body holds nothing (or was searched).
    pub fn take(&mut self, form_id: u32, ammo: &str, reserve: &mut u32, items: &mut Items) -> Vec<(String, u32)> {
        if !self.taken.insert(form_id) {
            return Vec::new();
        }
        let got = self.bodies.get(&form_id).cloned().unwrap_or_default();
        for (kind, n) in &got {
            match kind.as_str() {
                "stimpak" => items.stimpaks += n,
                "caps" => items.caps += n,
                k => {
                    let a = k.strip_prefix("ammo:").unwrap_or(k);
                    if !ammo.is_empty() && a == ammo {
                        *reserve += n;
                    } else {
                        *items.ammo.entry(a.to_string()).or_default() += n;
                    }
                }
            }
        }
        got
    }

    /// A message for what was taken: `+24 9mm, +1 Stimpak, +15 caps`, or `Empty`.
    pub fn describe(got: &[(String, u32)]) -> String {
        if got.is_empty() {
            return "Empty".to_string();
        }
        got.iter()
            .map(|(k, n)| match k.as_str() {
                "stimpak" => format!("+{n} Stimpak{}", if *n == 1 { "" } else { "s" }),
                "caps" => format!("+{n} caps"),
                k => format!("+{n} {}", k.strip_prefix("ammo:").unwrap_or(k).replace('_', " ")),
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn place_of(s: &str) -> Option<Place> {
    let v = u32::from_str_radix(s.get(1..)?, 16).ok()?;
    match s.as_bytes().first()? {
        b'W' => Some(Place::Exterior(v)),
        b'I' => Some(Place::Interior(v)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containers_in_reach_and_searched_once() {
        let mut l = Loot::parse("");
        l.add_containers("00081DC8 I00081D1F 3421 -70 0 Metal_Box\nitems caps 9\n000822FB I00081D1F 3008 1088 1 Filing_Cabinets\nitems ammo:20ga 3\n");
        assert_eq!(l.containers.len(), 2);
        assert_eq!(l.containers[0].name, "Metal Box");
        let place = Place::Interior(0x0008_1D1F);
        let feet = Vec3::new(3421.0, -170.0, 0.0);
        assert_eq!(l.container_in_reach(place, feet, Vec3::Y), Some(0));
        assert_eq!(l.container_in_reach(place, feet, -Vec3::Y), None, "behind");
        let (mut reserve, mut items) = (0, Items::default());
        assert_eq!(Loot::describe(&l.take(0x0008_1DC8, "9mm", &mut reserve, &mut items)), "+9 caps");
        assert_eq!(l.container_in_reach(place, feet, Vec3::Y), None, "searched");
    }

    const TEXT: &str = "stimpak 5 6 abc.wav\n00080770 ammo:9mm 24 stimpak 1 caps 15\n00083502 ammo:E_Cell 8\n";

    #[test]
    fn taking_fills_the_reserve_and_items_once() {
        let mut l = Loot::parse(TEXT);
        assert_eq!(l.stimpak, StimpakDef { heal: 5.0, seconds: 6.0, sound: Some("sound/abc.wav".into()) });
        let (mut reserve, mut items) = (10, Items::default());
        assert!(l.has(0x0008_0770));
        let got = l.take(0x0008_0770, "9mm", &mut reserve, &mut items);
        assert_eq!(reserve, 34);
        assert_eq!((items.stimpaks, items.caps), (1, 15));
        assert_eq!(Loot::describe(&got), "+24 9mm, +1 Stimpak, +15 caps");
        assert!(!l.has(0x0008_0770));
        assert!(l.take(0x0008_0770, "9mm", &mut reserve, &mut items).is_empty(), "searched once");
        l.take(0x0008_3502, "9mm", &mut reserve, &mut items);
        assert_eq!(items.ammo.get("E_Cell"), Some(&8));
        assert_eq!(Loot::describe(&[]), "Empty");
    }

    #[test]
    fn a_stimpak_heals_over_its_time() {
        let mut h = Healing { left: 30.0, rate: 5.0 };
        let total: f32 = (0..300).map(|_| h.step(1.0 / 30.0)).sum();
        assert!((total - 30.0).abs() < 1e-3);
        assert_eq!(h.step(0.1), 0.0);
    }
}
