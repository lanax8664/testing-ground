//! The RobCo Reflectron on the Vita (the race and face menu, 1036): the starting faces,
//! hair styles, hair colours, beards and eyes cooked by `nvv-actors --creator`
//! (`actors/creator.txt`), what the player picks among them ([`Pick`]), and the layers the
//! player's third-person body is drawn from for a pick and the armour worn
//! ([`Creator::layers`]). The game is given the pick as a look (race, sex, hair, hair
//! colour, eyes, head parts, the face's FaceGen values: NVForever `fnv_game::chargen::Look`).

use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub race: u32,
    pub female: bool,
    pub npc: u32,
    pub face: String,
    pub body: Option<String>,
    pub hands: Option<String>,
    pub hair: Option<u32>,
    pub colour: Option<[u8; 3]>,
    pub eyes: Option<u32>,
    pub beards: Vec<u32>,
    pub fggs: Vec<f32>,
    pub fgga: Vec<f32>,
    pub fgts: Vec<f32>,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hair {
    pub race: u32,
    pub female: bool,
    pub id: u32,
    pub model: String,
    pub hat: Option<String>,
    pub name: String,
}

/// A face slider (`nvv-actors --creator`): a direction in FaceGen's shape space and the range
/// the authored faces span along it; the face is moved by notches of a twelfth of that range.
#[derive(Clone, Debug, PartialEq)]
pub struct SliderDef {
    pub label: String,
    pub lo: f32,
    pub hi: f32,
    pub dir: Vec<f32>,
}

impl SliderDef {
    /// The change of reading one notch makes.
    pub fn notch(&self) -> f32 {
        (self.hi - self.lo) / 12.0
    }

    fn norm(&self) -> f32 {
        self.dir.iter().map(|x| x * x).sum::<f32>()
    }
}

/// Moves the vertices of a face model by the sliders' share of its cooked deltas
/// (`actors/creator_face/<npc>.nvd`: u16 sliders, u32 vertices, then per slider the vertices'
/// x, y, z as i16 in 1/128 units): slider `j` by `steps[j]` reading units. False when the file
/// does not fit the model.
pub fn apply_face_deltas(mf: &mut nvv_cooked::actors::ModelFile, deltas: &[u8], steps: &[f32]) -> bool {
    use nvv_cooked::actors::VERTEX_BYTES;
    if deltas.len() < 6 {
        return false;
    }
    let (sliders, n) = (u16::from_le_bytes([deltas[0], deltas[1]]) as usize, u32::from_le_bytes([deltas[2], deltas[3], deltas[4], deltas[5]]) as usize);
    if deltas.len() < 6 + sliders * n * 6 || mf.batches.iter().map(|b| b.vertices.len() / VERTEX_BYTES).sum::<usize>() != n {
        return false;
    }
    let mut idx = 0;
    for b in mf.batches.iter_mut() {
        for v in b.vertices.chunks_exact_mut(VERTEX_BYTES) {
            for k in 0..3 {
                let mut d = 0.0;
                for (j, st) in steps.iter().enumerate().take(sliders).filter(|(_, st)| **st != 0.0) {
                    let at = 6 + ((j * n + idx) * 3 + k) * 2;
                    d += st * f32::from(i16::from_le_bytes([deltas[at], deltas[at + 1]])) / 128.0;
                }
                if d != 0.0 {
                    let o = 4 * k;
                    let x = f32::from_le_bytes([v[o], v[o + 1], v[o + 2], v[o + 3]]) + d;
                    v[o..o + 4].copy_from_slice(&x.to_le_bytes());
                }
            }
            idx += 1;
        }
    }
    true
}

/// The most notches a slider moves either way.
pub const NOTCHES: i8 = 5;

#[derive(Clone, Debug, Default)]
pub struct Creator {
    /// The face sliders per sex.
    pub sliders: [Vec<SliderDef>; 2],
    pub colours: Vec<[u8; 3]>,
    /// Playable races per sex: (race, female, default hair, name).
    pub races: Vec<(u32, bool, Option<u32>, String)>,
    pub presets: Vec<Preset>,
    /// By (preset NPC, eyes): the eye layer, and each eyes' name.
    pub eyes: HashMap<(u32, u32), String>,
    pub eye_names: HashMap<u32, String>,
    pub hairs: Vec<Hair>,
    /// Beards: (head part, model, name).
    pub beards: Vec<(u32, String, String)>,
    /// By (armour, female): its layer and what it covers.
    pub armour: HashMap<(u32, bool), (Option<String>, String)>,
    /// By starting face (its NPC): the first-person arms in its skin.
    pub arms: HashMap<u32, String>,
    /// Every control of the game's controls file, per sex (`fslider`).
    pub fsliders: [Vec<FSlider>; 2],
    /// The race's own FaceGen values per (race, female) (`racefg`).
    pub race_fg: HashMap<(u32, bool), Fg>,
    /// By starting face: its head's texture before FaceGen, its `.egt` key and the cooked
    /// face texture it was drawn with (`facetex`).
    pub facetex: HashMap<u32, (String, String, String)>,
    /// Every race's height per sex and its younger race (`raceheight`, @VA05).
    pub race_height: HashMap<u32, ([f32; 2], Option<u32>)>,
}

/// What the player picked: sex, race (index among that sex's races), face (index among the
/// race's starting faces), hair (None: bald), hair colour, beard (None: clean shaven),
/// eyes.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub female: bool,
    pub race: usize,
    pub face: usize,
    pub hair: Option<u32>,
    pub colour: [u8; 3],
    pub beard: Option<u32>,
    pub eyes: Option<u32>,
    /// The face sliders' notches (per slider of the sex; empty: the starting face as it is).
    pub tweak: Vec<i8>,
    /// The face's own FaceGen values when the full menu moved them (else the starting
    /// face's, with `tweak`).
    pub own: Option<Fg>,
}

/// The rows of the menu (the face sliders follow them).
pub const ROWS: [&str; 7] = ["Sex", "Race", "Face", "Hair", "Hair Color", "Facial Hair", "Eyes"];

/// The models the body is drawn from, the hair colour on each (None: as cooked), and the
/// bare body's and hands' layers (whose skins worn layers take).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Drawn {
    pub models: Vec<String>,
    pub tints: Vec<Option<[f32; 3]>>,
    pub body: Option<String>,
    pub hands: Option<String>,
}

fn hex(s: &str) -> Option<u32> {
    u32::from_str_radix(s, 16).ok()
}

fn opt_hex(s: &str) -> Option<u32> {
    if s == "-" {
        None
    } else {
        hex(s)
    }
}

fn floats(s: &str) -> Vec<f32> {
    if s == "-" {
        return Vec::new();
    }
    s.split(',').filter_map(|v| v.parse().ok()).collect()
}

impl Creator {
    pub fn load(cooked: &Path) -> Creator {
        std::fs::read_to_string(cooked.join("actors").join("creator.txt")).map(|t| Creator::read(&t)).unwrap_or_default()
    }

    pub fn read(text: &str) -> Creator {
        let mut c = Creator::default();
        for l in text.lines() {
            let f: Vec<&str> = l.split(' ').collect();
            let name = |k: usize| f.get(k..).map(|v| v.join(" ").replace('_', " ")).unwrap_or_default();
            match f.first().copied() {
                Some("colour") if f.len() >= 4 => {
                    if let (Ok(r), Ok(g), Ok(b)) = (f[1].parse(), f[2].parse(), f[3].parse()) {
                        c.colours.push([r, g, b]);
                    }
                }
                Some("raceheight") if f.len() >= 5 => {
                    if let (Some(id), Ok(m), Ok(w)) = (hex(f[1]), f[2].parse(), f[3].parse()) {
                        c.race_height.insert(id, ([m, w], opt_hex(f[4])));
                    }
                }
                Some("race") if f.len() >= 5 => {
                    if let Some(id) = hex(f[1]) {
                        c.races.push((id, f[2] == "1", opt_hex(f[3]), name(4)));
                    }
                }
                Some("preset") if f.len() >= 16 => {
                    let (Some(race), Some(npc)) = (hex(f[1]), hex(f[4])) else { continue };
                    let colour = (f[9] != "-").then(|| {
                        let v: Vec<u8> = f[9].split(',').filter_map(|x| x.parse().ok()).collect();
                        [v.first().copied().unwrap_or(0), v.get(1).copied().unwrap_or(0), v.get(2).copied().unwrap_or(0)]
                    });
                    c.presets.push(Preset {
                        race,
                        female: f[2] == "1",
                        npc,
                        face: f[5].to_string(),
                        body: (f[6] != "-").then(|| f[6].to_string()),
                        hands: (f[7] != "-").then(|| f[7].to_string()),
                        hair: opt_hex(f[8]),
                        colour,
                        eyes: opt_hex(f[10]),
                        beards: if f[11] == "-" { Vec::new() } else { f[11].split(',').filter_map(hex).collect() },
                        fggs: floats(f[12]),
                        fgga: floats(f[13]),
                        fgts: floats(f[14]),
                        name: name(15),
                    });
                }
                Some("slider") if f.len() >= 7 => {
                    if let (Ok(sex), Ok(j), Ok(lo), Ok(hi)) = (f[1].parse::<usize>(), f[2].parse::<usize>(), f[3].parse::<f32>(), f[4].parse::<f32>()) {
                        if sex < 2 && j == c.sliders[sex].len() {
                            c.sliders[sex].push(SliderDef { label: name(6), lo, hi, dir: floats(f[5]) });
                        }
                    }
                }
                Some("eyes") if f.len() >= 4 => {
                    if let (Some(npc), Some(e)) = (hex(f[1]), hex(f[2])) {
                        c.eyes.insert((npc, e), f[3].to_string());
                        c.eye_names.entry(e).or_insert_with(|| name(4));
                    }
                }
                Some("hair") if f.len() >= 6 => {
                    if let (Some(race), Some(id)) = (hex(f[1]), hex(f[3])) {
                        c.hairs.push(Hair { race, female: f[2] == "1", id, model: f[4].to_string(), hat: (f[5] != "-").then(|| f[5].to_string()), name: name(6) });
                    }
                }
                Some("beard") if f.len() >= 3 => {
                    if let Some(id) = hex(f[1]) {
                        c.beards.push((id, f[2].to_string(), name(3)));
                    }
                }
                Some("fslider") if f.len() >= 8 => {
                    if let (Ok(sex), Ok(lo), Ok(hi), Ok(offset)) = (f[1].parse::<usize>(), f[3].parse::<f32>(), f[4].parse::<f32>(), f[5].parse::<f32>()) {
                        let parts = f[6]
                            .split(';')
                            .filter_map(|q| {
                                let (t, d) = q.split_once(':')?;
                                let sp = match t {
                                    "S" => Space::Shape,
                                    "A" => Space::Asym,
                                    "T" => Space::Skin,
                                    _ => return None,
                                };
                                Some((sp, floats(d)))
                            })
                            .collect::<Vec<_>>();
                        let w: Vec<String> = f[7].split('|').map(|x| x.replace('_', " ")).collect();
                        let at = |k: usize| w.get(k).cloned().unwrap_or_default();
                        if sex < 2 && !parts.is_empty() {
                            c.fsliders[sex].push(FSlider { lo, hi, offset, parts, group: at(0), aspect: at(1), low: at(2), high: at(3) });
                        }
                    }
                }
                Some("racefg") if f.len() >= 6 => {
                    if let Some(r) = hex(f[1]) {
                        c.race_fg.insert((r, f[2] == "1"), Fg { fggs: floats(f[3]), fgga: floats(f[4]), fgts: floats(f[5]) }.full());
                    }
                }
                Some("facetex") if f.len() >= 5 => {
                    if let Some(n) = hex(f[1]) {
                        c.facetex.insert(n, (f[2].to_string(), f[3].to_string(), f[4].to_string()));
                    }
                }
                Some("arms") if f.len() >= 3 => {
                    if let Some(npc) = hex(f[1]) {
                        c.arms.insert(npc, f[2].to_string());
                    }
                }
                Some("armour") if f.len() >= 5 => {
                    if let Some(a) = hex(f[1]) {
                        c.armour.insert((a, f[2] == "1"), ((f[3] != "-").then(|| f[3].to_string()), f[4].trim_matches('-').to_string()));
                    }
                }
                _ => {}
            }
        }
        c
    }

    pub fn is_empty(&self) -> bool {
        self.presets.is_empty()
    }

    /// The rows of the menu for a sex: the base rows and its face sliders.
    pub fn rows(&self, female: bool) -> usize {
        ROWS.len() + self.sliders[female as usize].len()
    }

    /// Row `k`'s name (a slider's label without its dash).
    pub fn row_name(&self, female: bool, k: usize) -> String {
        match ROWS.get(k) {
            Some(n) => (*n).to_string(),
            None => self.sliders[female as usize].get(k - ROWS.len()).map(|s| s.label.replace(" - ", " ")).unwrap_or_default(),
        }
    }

    /// Slider `j`'s notches for the pick (0 when it was not moved).
    pub fn notches(&self, p: &Pick, j: usize) -> i8 {
        p.tweak.get(j).copied().unwrap_or(0)
    }

    /// The races of a sex, in their order.
    pub fn races_of(&self, female: bool) -> Vec<&(u32, bool, Option<u32>, String)> {
        self.races.iter().filter(|r| r.1 == female).collect()
    }

    pub fn faces_of(&self, race: u32, female: bool) -> Vec<&Preset> {
        self.presets.iter().filter(|p| p.race == race && p.female == female).collect()
    }

    pub fn hairs_of(&self, race: u32, female: bool) -> Vec<&Hair> {
        self.hairs.iter().filter(|h| h.race == race && h.female == female).collect()
    }

    /// The face picked (falling back to the first one of its race and sex).
    pub fn preset(&self, p: &Pick) -> Option<&Preset> {
        let race = self.races_of(p.female).get(p.race)?.0;
        let faces = self.faces_of(race, p.female);
        faces.get(p.face).or(faces.first()).copied()
    }

    /// The first-person arms of the pick: those of its starting face's skin.
    pub fn arms_of(&self, p: &Pick) -> Option<&str> {
        self.arms.get(&self.preset(p)?.npc).map(String::as_str)
    }

    /// A starting face as it comes (its own hair, colour, beard, eyes).
    pub fn pick_of(&self, female: bool, race: usize, face: usize) -> Option<Pick> {
        let r = self.races_of(female).get(race)?.0;
        let p = *self.faces_of(r, female).get(face)?;
        Some(Pick {
            female,
            race,
            face,
            hair: p.hair.filter(|h| self.hairs_of(r, female).iter().any(|x| x.id == *h)),
            colour: p.colour.unwrap_or([75, 50, 25]),
            beard: if female { None } else { p.beards.first().copied() },
            eyes: p.eyes,
            tweak: Vec::new(),
            own: None,
        })
    }

    /// Row `row` moved by `step` (-1, +1): the pick after it. Sex, race and face start
    /// from a starting face as it comes; the others change that one thing.
    pub fn step(&self, p: &Pick, row: usize, step: i32) -> Pick {
        let wrap = |i: usize, n: usize| -> usize {
            if n == 0 {
                0
            } else {
                ((i as i32 + step).rem_euclid(n as i32)) as usize
            }
        };
        let race_id = self.races_of(p.female).get(p.race).map_or(0, |r| r.0);
        match row {
            0 => self.pick_of(!p.female, p.race.min(self.races_of(!p.female).len().saturating_sub(1)), 0).unwrap_or_else(|| p.clone()),
            // Another race keeps the face's own values (the race's baseline changes under
            // them) [NVForever character-creator.md §6].
            1 => self.pick_of(p.female, wrap(p.race, self.races_of(p.female).len()), 0).map(|n| Pick { own: Some(self.own_of(p)), ..n }).unwrap_or_else(|| p.clone()),
            2 => self.pick_of(p.female, p.race, wrap(p.face, self.faces_of(race_id, p.female).len())).unwrap_or_else(|| p.clone()),
            3 => {
                // Bald first, then the race's styles.
                let hairs = self.hairs_of(race_id, p.female);
                let at = p.hair.and_then(|h| hairs.iter().position(|x| x.id == h)).map_or(0, |i| i + 1);
                let next = wrap(at, hairs.len() + 1);
                Pick { hair: if next == 0 { None } else { Some(hairs[next - 1].id) }, ..p.clone() }
            }
            4 => {
                // A colour not in the list (a starting face's own): the list from its start.
                let next = match self.colours.iter().position(|c| *c == p.colour) {
                    Some(at) => wrap(at, self.colours.len()),
                    None if step > 0 => 0,
                    None => self.colours.len().saturating_sub(1),
                };
                Pick { colour: self.colours.get(next).copied().unwrap_or(p.colour), ..p.clone() }
            }
            5 if !p.female => {
                let at = p.beard.and_then(|b| self.beards.iter().position(|x| x.0 == b)).map_or(0, |i| i + 1);
                let next = wrap(at, self.beards.len() + 1);
                Pick { beard: if next == 0 { None } else { Some(self.beards[next - 1].0) }, ..p.clone() }
            }
            k if k >= ROWS.len() => {
                let j = k - ROWS.len();
                if j >= self.sliders[p.female as usize].len() {
                    return p.clone();
                }
                let mut t = p.tweak.clone();
                t.resize(self.sliders[p.female as usize].len(), 0);
                t[j] = (t[j] + step as i8).clamp(-NOTCHES, NOTCHES);
                // Back to no tweak at all when every slider is where the face has it.
                if t.iter().all(|&n| n == 0) {
                    t.clear();
                }
                Pick { tweak: t, ..p.clone() }
            }
            6 => {
                let Some(pre) = self.preset(p) else { return p.clone() };
                let mut eyes: Vec<u32> = self.eyes.keys().filter(|(n, _)| *n == pre.npc).map(|(_, e)| *e).collect();
                eyes.sort();
                let at = p.eyes.and_then(|e| eyes.iter().position(|x| *x == e)).unwrap_or(0);
                Pick { eyes: eyes.get(wrap(at, eyes.len())).copied(), ..p.clone() }
            }
            _ => p.clone(),
        }
    }

    /// What row `row` shows for the pick.
    pub fn value(&self, p: &Pick, row: usize) -> String {
        let race = self.races_of(p.female).get(p.race).map(|r| (r.0, r.3.clone()));
        match row {
            0 => if p.female { "Female" } else { "Male" }.into(),
            1 => race.map(|r| r.1).unwrap_or_default(),
            2 => format!("{}", p.face + 1),
            3 => match p.hair {
                None => "Bald".into(),
                Some(h) => self.hairs.iter().find(|x| x.id == h).map(|x| x.name.clone()).unwrap_or_default(),
            },
            // The colour's place in the palette (the panel shows a swatch of it).
            4 => match self.colours.iter().position(|c| *c == p.colour) {
                Some(i) => format!("{}/{}", i + 1, self.colours.len()),
                None => format!("{},{},{}", p.colour[0], p.colour[1], p.colour[2]),
            },
            5 if p.female => "-".into(),
            5 => match p.beard {
                None => "Clean Shaven".into(),
                Some(b) => self.beards.iter().find(|x| x.0 == b).map(|x| x.2.clone()).unwrap_or_default(),
            },
            6 => p.eyes.and_then(|e| self.eye_names.get(&e).cloned()).unwrap_or_default(),
            // A slider: where its notch is on a scale of eleven places.
            k => {
                let n = self.notches(p, k.saturating_sub(ROWS.len()));
                (-NOTCHES..=NOTCHES).map(|x| if x == n { 'O' } else if x == 0 { '|' } else { '.' }).collect()
            }
        }
    }

    /// The layers the body is drawn from for pick `p` wearing `armour` (the game's
    /// equipped armour; one without a cooked layer is left out).
    pub fn layers(&self, p: &Pick, armour: &[u32]) -> Option<Drawn> {
        let pre = self.preset(p)?;
        let worn: Vec<(&Option<String>, &String)> = armour.iter().filter_map(|a| self.armour.get(&(*a, p.female))).map(|(m, f)| (m, f)).collect();
        let flags: String = worn.iter().map(|(_, f)| f.as_str()).collect();
        let has = |c: char| flags.contains(c);
        // Hair colour as HCLR tints it: texture × 2 × colour.
        let tint = Some(p.colour.map(|v| v as f32 / 255.0 * 2.0));
        let mut d = Drawn { body: pre.body.clone(), hands: pre.hands.clone(), ..Default::default() };
        let mut push = |m: Option<String>, t: Option<[f32; 3]>| {
            if let Some(m) = m {
                d.models.push(m);
                d.tints.push(t);
            }
        };
        if !has('x') {
            push(Some(pre.face.clone()), None);
            push(p.eyes.and_then(|e| self.eyes.get(&(pre.npc, e)).cloned()), None);
            if !has('n') {
                let hair = p.hair.and_then(|h| self.hairs.iter().find(|x| x.id == h && x.female == p.female));
                push(hair.map(|h| if has('t') { h.hat.clone().unwrap_or_else(|| h.model.clone()) } else { h.model.clone() }), tint);
            }
            if !p.female {
                push(p.beard.and_then(|b| self.beards.iter().find(|x| x.0 == b)).map(|b| b.1.clone()), tint);
            }
        }
        if !has('b') {
            push(pre.body.clone(), None);
        }
        if !has('h') {
            push(pre.hands.clone(), None);
        }
        for (m, _) in worn {
            push(m.clone(), None);
        }
        Some(d)
    }

    /// The game's look for the pick: race, sex, hair, colour, eyes, head parts (the face's
    /// brows kept, its beard replaced by the pick's) and the face's FaceGen values.
    pub fn look(&self, p: &Pick) -> Option<(u32, bool, Option<u32>, [u8; 3], Option<u32>, Vec<u32>, [Vec<f32>; 3])> {
        let pre = self.preset(p)?;
        let race = self.races_of(p.female).get(p.race)?.0;
        let _ = pre;
        let own = self.own_of(p);
        Some((race, p.female, p.hair, p.colour, p.eyes, p.beard.into_iter().collect(), [own.fggs, own.fgga, own.fgts]))
    }

    /// The face's shape values (`fggs`) moved by the sliders' notches: along each slider's
    /// direction by the change of its reading (FaceGen's controls are linear).
    pub fn tweaked(&self, p: &Pick, fggs: &[f32]) -> Vec<f32> {
        let mut v = fggs.to_vec();
        v.resize(50, 0.0);
        for (j, s) in self.sliders[p.female as usize].iter().enumerate() {
            let by = f32::from(self.notches(p, j)) * s.notch();
            let norm = s.norm();
            if by == 0.0 || norm < 1e-9 {
                continue;
            }
            for (x, d) in v.iter_mut().zip(&s.dir) {
                *x += by * d / norm;
            }
        }
        v
    }

    /// The notches of a look's face on top of the starting face it is nearest to.
    fn notches_of(&self, female: bool, pre: &Preset, fggs: &[f32]) -> Vec<i8> {
        let mut out: Vec<i8> = self
            .sliders[female as usize]
            .iter()
            .map(|s| {
                let d: f32 = s.dir.iter().enumerate().map(|(i, x)| x * (fggs.get(i).copied().unwrap_or(0.0) - pre.fggs.get(i).copied().unwrap_or(0.0))).sum();
                (d / s.notch().max(1e-6)).round().clamp(-f32::from(NOTCHES), f32::from(NOTCHES)) as i8
            })
            .collect();
        if out.iter().all(|&n| n == 0) {
            out.clear();
        }
        out
    }

    /// The pick a look stands for: its race and sex, the starting face whose shape it has
    /// (nearest), and its own hair, colour, beard and eyes.
    pub fn pick_for(&self, race: u32, female: bool, hair: Option<u32>, colour: Option<[u8; 3]>, eyes: Option<u32>, parts: &[u32], fggs: &[f32]) -> Option<Pick> {
        let ri = self.races_of(female).iter().position(|r| r.0 == race)?;
        let faces = self.faces_of(race, female);
        let dist = |p: &Preset| p.fggs.iter().zip(fggs).map(|(a, b)| (a - b) * (a - b)).sum::<f32>();
        let face = faces.iter().enumerate().min_by(|a, b| dist(a.1).total_cmp(&dist(b.1))).map_or(0, |(i, _)| i);
        let tweak = faces.get(face).map(|pre| self.notches_of(female, pre, fggs)).unwrap_or_default();
        Some(Pick { female, race: ri, face, hair, colour: colour.unwrap_or([75, 50, 25]), beard: parts.iter().copied().find(|h| self.beards.iter().any(|b| b.0 == *h)), eyes, tweak, own: None })
    }
}

/// Which FaceGen values a control moves: the 50 symmetric shape values (FGGS), the 30
/// asymmetric ones (FGGA) or the 50 texture values (FGTS) [NVForever character-creator.md §2.3].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Shape,
    Asym,
    Skin,
}

/// A face's FaceGen values.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Fg {
    pub fggs: Vec<f32>,
    pub fgga: Vec<f32>,
    pub fgts: Vec<f32>,
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

impl Fg {
    /// Every array at its full length (missing values 0).
    pub fn full(mut self) -> Fg {
        self.fggs.resize(50, 0.0);
        self.fgga.resize(30, 0.0);
        self.fgts.resize(50, 0.0);
        self
    }

    pub fn of(&self, s: Space) -> &[f32] {
        match s {
            Space::Shape => &self.fggs,
            Space::Asym => &self.fgga,
            Space::Skin => &self.fgts,
        }
    }

    pub fn of_mut(&mut self, s: Space) -> &mut Vec<f32> {
        match s {
            Space::Shape => &mut self.fggs,
            Space::Asym => &mut self.fgga,
            Space::Skin => &mut self.fgts,
        }
    }

    fn zip(&self, o: &Fg, f: impl Fn(f32, f32) -> f32) -> Fg {
        let (a, b) = (self.clone().full(), o.clone().full());
        let z = |x: &[f32], y: &[f32]| x.iter().zip(y).map(|(p, q)| f(*p, *q)).collect::<Vec<f32>>();
        Fg { fggs: z(&a.fggs, &b.fggs), fgga: z(&a.fgga, &b.fgga), fgts: z(&a.fgts, &b.fgts) }
    }

    pub fn plus(&self, o: &Fg) -> Fg {
        self.zip(o, |a, b| a + b)
    }

    pub fn minus(&self, o: &Fg) -> Fg {
        self.zip(o, |a, b| a - b)
    }

    /// `self` blended towards `o` by `t`.
    pub fn blend(&self, o: &Fg, t: f32) -> Fg {
        self.zip(o, |a, b| a + (b - a) * t)
    }

    /// The 80 shape values, symmetric then asymmetric: the cooked modes' order.
    pub fn shape80(&self) -> Vec<f32> {
        let f = self.clone().full();
        f.fggs.into_iter().chain(f.fgga).collect()
    }
}

/// One control of the game's controls file (`facegen\si.ctl`): a direction per space it
/// moves (age moves shape and texture together), the reading's offset, and the range the
/// authored faces span along it [NVForever character-creator.md §3].
#[derive(Clone, Debug, PartialEq)]
pub struct FSlider {
    pub lo: f32,
    pub hi: f32,
    pub offset: f32,
    pub parts: Vec<(Space, Vec<f32>)>,
    pub group: String,
    pub aspect: String,
    pub low: String,
    pub high: String,
}

impl FSlider {
    pub fn space(&self) -> Space {
        self.parts[0].0
    }

    /// The age control (its two parts).
    pub fn is_age(&self) -> bool {
        self.parts.len() > 1
    }

    pub fn label(&self) -> String {
        if self.aspect.is_empty() {
            self.group.clone()
        } else {
            format!("{} {}", self.group, self.aspect)
        }
    }

    /// The reading: direction · (own + race values) + offset.
    pub fn value(&self, own: &Fg, race: Option<&Fg>) -> f32 {
        let (sp, d) = &self.parts[0];
        dot(own.of(*sp), d) + race.map_or(0.0, |r| dot(r.of(*sp), d)) + self.offset
    }

    /// The reading set to `v`: the own values moved along each part's direction.
    pub fn set(&self, own: &mut Fg, race: Option<&Fg>, v: f32) {
        let by = v - self.value(own, race);
        for (sp, d) in &self.parts {
            let norm = dot(d, d);
            if norm < 1e-9 {
                continue;
            }
            let c = own.of_mut(*sp);
            c.resize(c.len().max(d.len()), 0.0);
            for (x, dd) in c.iter_mut().zip(d) {
                *x += by * dd / norm;
            }
        }
    }

    /// The reading as a share of the range (0..1).
    pub fn fraction(&self, own: &Fg, race: Option<&Fg>) -> f32 {
        if self.hi <= self.lo {
            return 0.5;
        }
        ((self.value(own, race) - self.lo) / (self.hi - self.lo)).clamp(0.0, 1.0)
    }

    pub fn set_fraction(&self, own: &mut Fg, race: Option<&Fg>, f: f32) {
        self.set(own, race, self.lo + f.clamp(0.0, 1.0) * (self.hi - self.lo));
    }
}

/// The menu's tabs [NVForever character-creator.md §4: basics, face, detail, skin, hair,
/// eyes].
pub const TABS: [&str; 6] = ["GENERAL", "SHAPE", "DETAIL", "TONE", "HAIR", "EYES"];

/// A row of a tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Sex,
    Race,
    Face,
    /// The region whose sliders follow (shape, detail and tone tabs).
    Region,
    /// A control of [`Creator::fsliders`] (the age on the general tab).
    Slider(usize),
    Hair,
    HairColour,
    /// Fine-tuning the hair colour: red, green, blue.
    Channel(usize),
    Beard,
    Eyes,
}

/// What the menu may change, by the script function that opened it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Limit {
    /// ShowRaceMenu: everything.
    #[default]
    All,
    /// ShowBarberMenu: the hair, its colour and the beard.
    Barber,
    /// ShowPlasticSurgeonMenu (Old World Blues' Auto-Doc): the face (its shape, skin,
    /// eyes, the starting faces), not the hair or beard, the race or sex.
    Surgeon,
}

impl Limit {
    /// `new` with what this limit keeps from `old` (Random on a limited menu).
    pub fn keep(self, old: &Pick, mut new: Pick) -> Pick {
        match self {
            Limit::All => new,
            Limit::Barber => {
                let mut p = old.clone();
                (p.hair, p.colour, p.beard) = (new.hair, new.colour, new.beard);
                p
            }
            Limit::Surgeon => {
                (new.female, new.race, new.hair, new.colour, new.beard) = (old.female, old.race, old.hair, old.colour, old.beard);
                new
            }
        }
    }
}

/// The menu while open: the pick, where the player is, what Undo takes back, the look it
/// opened with (Reset), and whether Done asks "are you sure".
#[derive(Clone, Debug, PartialEq)]
pub struct RaceMenu {
    pub pick: Pick,
    /// What it may change.
    pub limit: Limit,
    pub tab: usize,
    pub row: usize,
    /// The region chosen on the shape, detail and tone tabs.
    pub region: [usize; 3],
    pub undo: Vec<Pick>,
    pub start: Pick,
    pub confirm: bool,
    /// Done chosen on the confirmation (true: yes).
    pub yes: bool,
}

impl RaceMenu {
    pub fn new(pick: Pick) -> RaceMenu {
        RaceMenu { start: pick.clone(), pick, limit: Limit::All, tab: 0, row: 0, region: [0; 3], undo: Vec::new(), confirm: false, yes: true }
    }

    /// Remembers the pick before a change (64 deep; a run of steps on one row is one change).
    pub fn remember(&mut self, before: &Pick, same_run: bool) {
        if same_run {
            return;
        }
        self.undo.push(before.clone());
        if self.undo.len() > 64 {
            self.undo.remove(0);
        }
    }
}

/// Which tab a texture control shows on: the eyes' (eyes, sockets, lids, liner, shadow), the
/// hair's (beard shading, brows) or the tone's (the rest).
fn skin_tab(group: &str) -> usize {
    let g = group.to_ascii_lowercase();
    if g.contains("brow") || g.contains("beard") {
        4
    } else if g.starts_with("eye") {
        5
    } else {
        3
    }
}

impl Creator {
    /// The face's own values: the menu's, else the starting face's with its notches.
    pub fn own_of(&self, p: &Pick) -> Fg {
        if let Some(o) = &p.own {
            return o.clone().full();
        }
        match self.preset(p) {
            Some(pre) => Fg { fggs: self.tweaked(p, &pre.fggs), fgga: pre.fgga.clone(), fgts: pre.fgts.clone() }.full(),
            None => Fg::default().full(),
        }
    }

    /// The race's own values for the pick's race and sex.
    pub fn race_of(&self, p: &Pick) -> Option<&Fg> {
        let r = self.races_of(p.female).get(p.race)?.0;
        self.race_fg.get(&(r, p.female))
    }

    /// How far the face's 80 shape values are from the starting face's (its cooked model's
    /// and its eyes'): the steps for its modes (`<npc>.fgm`).
    pub fn face_steps(&self, p: &Pick) -> Option<Vec<f32>> {
        let pre = self.preset(p)?;
        let base = Fg { fggs: pre.fggs.clone(), fgga: pre.fgga.clone(), fgts: Vec::new() };
        Some(self.own_of(p).minus(&base).shape80())
    }

    /// The 80 shape values a hair or a beard is fitted to (they are cooked unfitted): the
    /// race's and the face's own.
    pub fn part_steps(&self, p: &Pick) -> Vec<f32> {
        let own = self.own_of(p);
        match self.race_of(p) {
            Some(r) => own.plus(r).shape80(),
            None => own.shape80(),
        }
    }

    /// The face's 50 texture values, own and race (its skin).
    pub fn skin_fgts(&self, p: &Pick) -> Vec<f32> {
        let own = self.own_of(p);
        match self.race_of(p) {
            Some(r) => own.plus(r).fgts,
            None => own.fgts,
        }
    }

    /// Whether the full menu can be offered (the controls were cooked).
    pub fn full_menu(&self) -> bool {
        !self.fsliders[0].is_empty()
    }

    /// The regions of a tab's space, in the file's order (the age control left out).
    pub fn regions(&self, female: bool, tab: usize) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for s in &self.fsliders[female as usize] {
            if s.is_age() || !self.slider_on_tab(s, tab) {
                continue;
            }
            if !out.contains(&s.group) {
                out.push(s.group.clone());
            }
        }
        out
    }

    fn slider_on_tab(&self, s: &FSlider, tab: usize) -> bool {
        match (s.space(), tab) {
            _ if s.is_age() => tab == 0,
            (Space::Shape, 1) | (Space::Asym, 2) => true,
            (Space::Skin, t) => skin_tab(&s.group) == t,
            _ => false,
        }
    }

    /// A tab's rows.
    /// The tabs the menu shows (those with rows under its limit), in their order.
    pub fn menu_tabs(&self, m: &RaceMenu) -> Vec<usize> {
        let tabs: Vec<usize> = (0..TABS.len()).filter(|&t| !self.tab_rows(&RaceMenu { tab: t, ..m.clone() }).is_empty()).collect();
        if tabs.is_empty() {
            vec![0]
        } else {
            tabs
        }
    }

    /// The rows of the menu's tab, as its limit allows.
    pub fn tab_rows(&self, m: &RaceMenu) -> Vec<Row> {
        let rows = self.tab_rows_all(m);
        match m.limit {
            Limit::All => rows,
            Limit::Barber => rows.into_iter().filter(|r| matches!(r, Row::Hair | Row::HairColour | Row::Channel(_) | Row::Beard)).collect(),
            Limit::Surgeon => rows.into_iter().filter(|r| !matches!(r, Row::Sex | Row::Race | Row::Hair | Row::HairColour | Row::Channel(_) | Row::Beard)).collect(),
        }
    }

    fn tab_rows_all(&self, m: &RaceMenu) -> Vec<Row> {
        let female = m.pick.female;
        let sl = &self.fsliders[female as usize];
        let mut rows = Vec::new();
        match m.tab {
            0 => {
                rows.extend([Row::Sex, Row::Race, Row::Face]);
                rows.extend(sl.iter().position(FSlider::is_age).map(Row::Slider));
            }
            1..=3 => {
                let regions = self.regions(female, m.tab);
                let region = regions.get(m.region[m.tab - 1].min(regions.len().saturating_sub(1)));
                if !regions.is_empty() {
                    rows.push(Row::Region);
                }
                rows.extend(sl.iter().enumerate().filter(|(_, s)| !s.is_age() && self.slider_on_tab(s, m.tab) && Some(&s.group) == region).map(|(j, _)| Row::Slider(j)));
            }
            4 => {
                rows.extend([Row::Hair, Row::HairColour, Row::Channel(0), Row::Channel(1), Row::Channel(2)]);
                if !female {
                    rows.push(Row::Beard);
                }
                rows.extend(sl.iter().enumerate().filter(|(_, s)| !s.is_age() && self.slider_on_tab(s, 4)).map(|(j, _)| Row::Slider(j)));
            }
            _ => {
                rows.push(Row::Eyes);
                rows.extend(sl.iter().enumerate().filter(|(_, s)| !s.is_age() && self.slider_on_tab(s, 5)).map(|(j, _)| Row::Slider(j)));
            }
        }
        rows
    }

    /// A row's label.
    pub fn row_label(&self, m: &RaceMenu, row: Row) -> String {
        match row {
            Row::Sex => "Sex".into(),
            Row::Race => "Race".into(),
            Row::Face => "Face Preset".into(),
            Row::Region => "Region".into(),
            Row::Slider(j) => self.fsliders[m.pick.female as usize].get(j).map(|s| if s.is_age() { "Age".into() } else { s.label() }).unwrap_or_default(),
            Row::Hair => "Hair".into(),
            Row::HairColour => "Hair Color".into(),
            Row::Channel(k) => ["Hair Red", "Hair Green", "Hair Blue"][k.min(2)].into(),
            Row::Beard => "Facial Hair".into(),
            Row::Eyes => "Eyes".into(),
        }
    }

    /// A row's value (a slider's: its two ends, the age's: in years).
    pub fn row_value(&self, m: &RaceMenu, row: Row) -> String {
        let p = &m.pick;
        match row {
            Row::Sex => self.value(p, 0),
            Row::Race => self.value(p, 1),
            Row::Face => format!("{}/{}", p.face + 1, self.races_of(p.female).get(p.race).map_or(0, |r| self.faces_of(r.0, p.female).len())),
            Row::Region => {
                let regions = self.regions(p.female, m.tab);
                let k = m.region[m.tab.clamp(1, 3) - 1].min(regions.len().saturating_sub(1));
                format!("{} {}/{}", regions.get(k).cloned().unwrap_or_default(), k + 1, regions.len())
            }
            Row::Slider(j) => match self.fsliders[p.female as usize].get(j) {
                Some(s) if s.is_age() => format!("{:.0}", s.value(&self.own_of(p), self.race_of(p))),
                Some(s) => format!("{} / {}", s.low, s.high),
                None => String::new(),
            },
            Row::Hair => self.value(p, 3),
            Row::HairColour => self.value(p, 4),
            Row::Channel(k) => format!("{}", p.colour[k.min(2)]),
            Row::Beard => self.value(p, 5),
            Row::Eyes => self.value(p, 6),
        }
    }

    /// Where a row's bar stands (0..1), for the rows drawn as sliders.
    pub fn row_fraction(&self, p: &Pick, row: Row) -> Option<f32> {
        match row {
            Row::Slider(j) => self.fsliders[p.female as usize].get(j).map(|s| s.fraction(&self.own_of(p), self.race_of(p))),
            Row::Channel(k) => Some(f32::from(p.colour[k.min(2)]) / 255.0),
            _ => None,
        }
    }

    /// Where the race alone puts a slider (its tick on the bar).
    pub fn race_fraction(&self, p: &Pick, row: Row) -> Option<f32> {
        let Row::Slider(j) = row else { return None };
        let s = self.fsliders[p.female as usize].get(j)?;
        Some(s.fraction(&Fg::default().full(), self.race_of(p)))
    }

    /// Row `row` changed by `step` (a slider by `step` fortieths of its range; a list by
    /// `step` places). Region rows move the menu's region.
    pub fn change(&self, m: &mut RaceMenu, row: Row, step: i32) {
        let p = m.pick.clone();
        let next = match row {
            Row::Sex => self.step(&p, 0, step),
            Row::Race => self.step(&p, 1, step),
            Row::Face => self.step(&p, 2, step),
            Row::Hair => self.step(&p, 3, step),
            Row::HairColour => self.step(&p, 4, step),
            Row::Beard => self.step(&p, 5, step),
            Row::Eyes => self.step(&p, 6, step),
            Row::Region => {
                let n = self.regions(p.female, m.tab).len().max(1) as i32;
                let k = &mut m.region[m.tab.clamp(1, 3) - 1];
                *k = ((*k as i32 + step).rem_euclid(n)) as usize;
                return;
            }
            Row::Channel(k) => {
                let mut c = p.colour;
                c[k.min(2)] = (i32::from(c[k.min(2)]) + step * 4).clamp(0, 255) as u8;
                Pick { colour: c, ..p.clone() }
            }
            Row::Slider(j) => {
                let Some(s) = self.fsliders[p.female as usize].get(j) else { return };
                let mut own = self.own_of(&p);
                let f = s.fraction(&own, self.race_of(&p)) + step as f32 / 40.0;
                s.set_fraction(&mut own, self.race_of(&p), f);
                Pick { own: Some(own), tweak: Vec::new(), ..p.clone() }
            }
        };
        m.pick = next;
    }

    /// A slider row set to share `f` of its range (a touch on its bar).
    pub fn set_row_fraction(&self, m: &mut RaceMenu, row: Row, f: f32) {
        let p = m.pick.clone();
        match row {
            Row::Slider(j) => {
                let Some(s) = self.fsliders[p.female as usize].get(j) else { return };
                let mut own = self.own_of(&p);
                s.set_fraction(&mut own, self.race_of(&p), f);
                m.pick = Pick { own: Some(own), tweak: Vec::new(), ..p };
            }
            Row::Channel(k) => {
                let mut c = p.colour;
                c[k.min(2)] = (f.clamp(0.0, 1.0) * 255.0).round() as u8;
                m.pick = Pick { colour: c, ..p };
            }
            _ => {}
        }
    }

    /// A random face of the pick's race and sex [NVForever character-creator.md §6: two
    /// authored faces blended at a random point, the first's hair, colour, beard and brows,
    /// one of the race's eyes]. `r` gives uniform numbers in [0, 1).
    pub fn randomize(&self, p: &Pick, mut r: impl FnMut() -> f32) -> Pick {
        let Some(race) = self.races_of(p.female).get(p.race).map(|x| x.0) else { return p.clone() };
        let faces = self.faces_of(race, p.female);
        if faces.is_empty() {
            return p.clone();
        }
        let pick = |r: f32| ((r * faces.len() as f32) as usize).min(faces.len() - 1);
        let (a, b) = (pick(r()), pick(r()));
        let Some(mut n) = self.pick_of(p.female, p.race, a) else { return p.clone() };
        let fa = Fg { fggs: faces[a].fggs.clone(), fgga: faces[a].fgga.clone(), fgts: faces[a].fgts.clone() };
        let fb = Fg { fggs: faces[b].fggs.clone(), fgga: faces[b].fgga.clone(), fgts: faces[b].fgts.clone() };
        n.own = Some(fa.blend(&fb, r()));
        let mut eyes: Vec<u32> = self.eyes.keys().filter(|(k, _)| *k == faces[a].npc).map(|(_, e)| *e).collect();
        eyes.sort();
        if !eyes.is_empty() {
            n.eyes = Some(eyes[((r() * eyes.len() as f32) as usize).min(eyes.len() - 1)]);
        }
        n
    }
}

/// Recomputes a cooked model's vertex normals from its triangles (each vertex the
/// area-weighted sum of its faces' normals), after its vertices were moved by FaceGen.
pub fn recompute_normals(mf: &mut nvv_cooked::actors::ModelFile) {
    use nvv_cooked::actors::VERTEX_BYTES;
    let f = |v: &[u8], o: usize| f32::from_le_bytes([v[o], v[o + 1], v[o + 2], v[o + 3]]);
    for b in mf.batches.iter_mut() {
        let n = b.vertices.len() / VERTEX_BYTES;
        let pos: Vec<[f32; 3]> = b.vertices.chunks_exact(VERTEX_BYTES).map(|v| [f(v, 0), f(v, 4), f(v, 8)]).collect();
        let mut acc = vec![[0.0f32; 3]; n];
        for t in b.indices.chunks_exact(3) {
            let (i, j, k) = (t[0] as usize, t[1] as usize, t[2] as usize);
            if i >= n || j >= n || k >= n {
                continue;
            }
            let (a, bb, c) = (pos[i], pos[j], pos[k]);
            let e1 = [bb[0] - a[0], bb[1] - a[1], bb[2] - a[2]];
            let e2 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let nn = [e1[1] * e2[2] - e1[2] * e2[1], e1[2] * e2[0] - e1[0] * e2[2], e1[0] * e2[1] - e1[1] * e2[0]];
            for v in [i, j, k] {
                for q in 0..3 {
                    acc[v][q] += nn[q];
                }
            }
        }
        for (v, a) in b.vertices.chunks_exact_mut(VERTEX_BYTES).zip(&acc) {
            let len = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt();
            if len < 1e-12 {
                continue;
            }
            for q in 0..3 {
                v[12 + q] = ((a[q] / len) * 127.0).round().clamp(-127.0, 127.0) as i8 as u8;
            }
        }
    }
}

/// A face's colour from FaceGen's texture modes (a `.egt`: "FREGT003", rows, columns,
/// symmetric and asymmetric mode counts, 64-byte header, then per mode a scale and the red,
/// green and blue images, i8, the image's first row the texture's bottom [NVForever
/// facegen.rs and actors.md §4]): `rgba` (`w` × `h`, top row first) plus Σ fgts × scale ×
/// image, sampled bilinearly. False when the file cannot be read.
pub fn egt_face(rgba: &mut [u8], w: usize, h: usize, egt: &[u8], fgts: &[f32]) -> bool {
    let u = |o: usize| egt.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
    if egt.get(..8) != Some(b"FREGT003".as_slice()) {
        return false;
    }
    let (Some(rows), Some(cols), Some(sym), Some(asym)) = (u(8), u(12), u(16), u(20)) else { return false };
    let n = rows * cols;
    if n == 0 || rows > 4096 || cols > 4096 || egt.len() < 64 + (sym + asym) * (4 + 3 * n) || rgba.len() < w * h * 4 {
        return false;
    }
    let mut off = vec![0.0f32; n * 3];
    for (m, &c) in fgts.iter().enumerate().take(sym) {
        let o = 64 + m * (4 + 3 * n);
        let scale = f32::from_le_bytes([egt[o], egt[o + 1], egt[o + 2], egt[o + 3]]);
        let wgt = c * scale;
        if wgt == 0.0 {
            continue;
        }
        for k in 0..3 {
            let img = &egt[o + 4 + k * n..o + 4 + (k + 1) * n];
            for (i, &v) in img.iter().enumerate() {
                off[i * 3 + k] += wgt * f32::from(v as i8);
            }
        }
    }
    let at = |x: usize, y: usize, k: usize| off[(y * cols + x) * 3 + k];
    for y in 0..h {
        let fy = (((h - 1 - y) as f32 + 0.5) * rows as f32 / h as f32 - 0.5).clamp(0.0, (rows - 1) as f32);
        let (y0, ty) = (fy.floor() as usize, fy - fy.floor());
        let y1 = (y0 + 1).min(rows - 1);
        for x in 0..w {
            let fx = ((x as f32 + 0.5) * cols as f32 / w as f32 - 0.5).clamp(0.0, (cols - 1) as f32);
            let (x0, tx) = (fx.floor() as usize, fx - fx.floor());
            let x1 = (x0 + 1).min(cols - 1);
            let p = (y * w + x) * 4;
            for k in 0..3 {
                let top = at(x0, y0, k) * (1.0 - tx) + at(x1, y0, k) * tx;
                let bot = at(x0, y1, k) * (1.0 - tx) + at(x1, y1, k) * tx;
                let o = top * (1.0 - ty) + bot * ty;
                rgba[p + k] = (f32::from(rgba[p + k]) + o).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "colour 75 50 25
colour 20 20 20
race 00000019 0 0000A0B1 Caucasian
race 00000019 1 - Caucasian
preset 00000019 0 0 0000C001 face1.nvm body1.nvm hands1.nvm 0000A0B1 84,70,46 00004252 0000BEA1 0.1,0.2 - 0.3 Preset_One
preset 00000019 0 1 0000C002 face2.nvm body2.nvm hands2.nvm - - 00004252 - 0.9,0.9 - 0.3 Preset_Two
preset 00000019 1 0 0000C003 face3.nvm body3.nvm hands3.nvm - - - - - - - Her
eyes 0000C001 00004252 eye1.nvm Blue
eyes 0000C001 00004253 eye1b.nvm Green
hair 00000019 0 0000A0B1 hair1.nvm hat1.nvm Smooth_Wave
beard 0000BEA1 beard1.nvm Goatee
armour 0000AA01 0 suit.nvm b
armour 0000AA02 0 helmet.nvm xn
slider 0 0 -6.000 6.000 1,0,0 Face_-_thin_/_wide
slider 0 1 0.000 12.000 0,2 Nose_-_short_/_long
";

    #[test]
    fn reads_steps_and_layers() {
        let c = Creator::read(TEXT);
        assert_eq!(c.presets.len(), 3);
        let p = c.pick_of(false, 0, 0).unwrap();
        assert_eq!((p.hair, p.beard, p.eyes, p.colour), (Some(0xA0B1), Some(0xBEA1), Some(0x4252), [84, 70, 46]));
        let d = c.layers(&p, &[]).unwrap();
        assert_eq!(d.models, vec!["face1.nvm", "eye1.nvm", "hair1.nvm", "beard1.nvm", "body1.nvm", "hands1.nvm"]);
        assert!(d.tints[2].is_some() && d.tints[0].is_none());
        // A suit covers the body; a helmet the head.
        assert_eq!(c.layers(&p, &[0xAA01]).unwrap().models, vec!["face1.nvm", "eye1.nvm", "hair1.nvm", "beard1.nvm", "hands1.nvm", "suit.nvm"]);
        assert_eq!(c.layers(&p, &[0xAA02]).unwrap().models, vec!["body1.nvm", "hands1.nvm", "helmet.nvm"]);
        // Rows.
        assert_eq!(c.step(&p, 2, 1).face, 1);
        assert_eq!(c.step(&p, 3, 1).hair, None, "after the one style: bald");
        assert_eq!(c.step(&p, 5, 1).beard, None);
        assert_eq!(c.step(&p, 6, 1).eyes, Some(0x4253));
        assert_eq!(c.step(&p, 4, 1).colour, [75, 50, 25]);
        assert!(c.step(&p, 0, 1).female);
        assert_eq!(c.value(&p, 3), "Smooth Wave");
        // A look back to its pick.
        let back = c.pick_for(0x19, false, Some(0xA0B1), Some([84, 70, 46]), Some(0x4252), &[0xBEA1], &[0.9, 0.9]).unwrap();
        assert_eq!(back.face, 1);
        assert_eq!(back.beard, Some(0xBEA1));
    }

    #[test]
    fn face_deltas_move_the_vertices() {
        use nvv_cooked::actors::{pack_vertex, ActorBatch, ModelFile, VERTEX_BYTES};
        let mut vertices = Vec::new();
        for x in [0.0f32, 10.0] {
            pack_vertex(&mut vertices, [x, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 0.0], [255; 4], [0; 4], [1.0, 0.0, 0.0, 0.0]);
        }
        let mut mf = ModelFile { batches: vec![ActorBatch { texture: 0, alpha: 0, alpha_ref: 0, vertices, indices: vec![0, 1, 0] }], ..Default::default() };
        // Two sliders, two vertices: slider 1 moves vertex 1 by (0, 64, 0)/128 per unit.
        let mut d: Vec<u8> = Vec::new();
        d.extend(2u16.to_le_bytes());
        d.extend(2u32.to_le_bytes());
        for j in 0..2 {
            for v in 0..2 {
                for k in 0..3 {
                    let val: i16 = if j == 1 && v == 1 && k == 1 { 64 } else { 0 };
                    d.extend(val.to_le_bytes());
                }
            }
        }
        assert!(apply_face_deltas(&mut mf, &d, &[0.0, 4.0]));
        let y = |v: usize| f32::from_le_bytes(mf.batches[0].vertices[v * VERTEX_BYTES + 4..v * VERTEX_BYTES + 8].try_into().unwrap());
        assert_eq!((y(0), y(1)), (0.0, 2.0));
        // A file for another model is refused.
        assert!(!apply_face_deltas(&mut mf, &d[..8], &[1.0]));
    }

    #[test]
    fn sliders_move_the_face_and_come_back_from_it() {
        let c = Creator::read(TEXT);
        assert_eq!(c.rows(false), ROWS.len() + 2);
        assert_eq!(c.rows(true), ROWS.len());
        assert_eq!(c.row_name(false, ROWS.len()), "Face thin / wide");
        let p = c.pick_of(false, 0, 0).unwrap();
        // Two notches of the first slider (a notch is a twelfth of its 12 units): the first
        // coefficient moves by 2 and the look carries it.
        let q = c.step(&c.step(&p, ROWS.len(), 1), ROWS.len(), 1);
        assert_eq!(q.tweak, vec![2, 0]);
        let look = c.look(&q).unwrap();
        assert!((look.6[0][0] - (0.1 + 2.0)).abs() < 1e-4, "{:?}", look.6[0]);
        // The second slider's direction is (0, 2): a notch of 1 moves the reading by 1, so the
        // coefficient by 1 x 2 / 4.
        let r = c.step(&p, ROWS.len() + 1, -1);
        assert_eq!(r.tweak, vec![0, -1]);
        assert!((c.look(&r).unwrap().6[0][1] - (0.2 - 0.5)).abs() < 1e-4);
        // Back to where it was: no tweak.
        assert!(c.step(&r, ROWS.len() + 1, 1).tweak.is_empty());
        // Nobody can go past five notches.
        let mut m = p.clone();
        for _ in 0..9 {
            m = c.step(&m, ROWS.len(), 1);
        }
        assert_eq!(m.tweak[0], NOTCHES);
        // A look's face gives its notches back (on the starting face it is nearest to).
        let second = c.pick_of(false, 0, 1).unwrap();
        let t = c.step(&second, ROWS.len() + 1, -1);
        let fggs = c.look(&t).unwrap().6[0].clone();
        let back = c.pick_for(0x19, false, Some(0xA0B1), Some([84, 70, 46]), Some(0x4252), &[0xBEA1], &fggs).unwrap();
        assert_eq!((back.face, back.tweak), (1, vec![0, -1]));
        // The bars: eleven places, the middle marked, the notch's place a letter O.
        assert_eq!(c.value(&q, ROWS.len()), ".....|.O...");
        assert_eq!(c.value(&p, ROWS.len()), ".....O.....");
    }

    /// With the real cooked data (`NVV_COOKED`): a slider moves the face's vertices through
    /// its modes, the hair follows, the skin changes.
    #[test]
    #[ignore]
    fn cooked_face_morphs() {
        let dir = std::path::PathBuf::from(std::env::var("NVV_COOKED").unwrap_or("cooked".into()));
        let c = Creator::load(&dir);
        assert!(c.full_menu(), "no controls cooked");
        let p = c.pick_of(false, 0, 0).unwrap();
        let mut m = RaceMenu::new(p.clone());
        // The Auto-Doc changes the face only; the barber the hair only.
        let surgeon = RaceMenu { limit: Limit::Surgeon, ..m.clone() };
        for t in c.menu_tabs(&surgeon) {
            assert!(c.tab_rows(&RaceMenu { tab: t, ..surgeon.clone() }).iter().all(|r| !matches!(r, Row::Sex | Row::Race | Row::Hair | Row::Beard)));
        }
        let barber = RaceMenu { limit: Limit::Barber, ..m.clone() };
        assert_eq!(c.menu_tabs(&barber), vec![4]);
        let mut other = p.clone();
        other.female = !p.female;
        other.hair = Some(0xDEAD);
        let kept = Limit::Surgeon.keep(&p, other.clone());
        assert_eq!((kept.female, kept.hair), (p.female, p.hair));
        let cut = Limit::Barber.keep(&p, other);
        assert_eq!((cut.female, cut.hair), (p.female, Some(0xDEAD)));
        m.tab = 1;
        let rows = c.tab_rows(&m);
        let r = rows.iter().copied().find(|r| matches!(r, Row::Slider(_))).unwrap();
        for _ in 0..8 {
            c.change(&mut m, r, 1);
        }
        let steps = c.face_steps(&m.pick).unwrap();
        assert!(steps.iter().any(|x| x.abs() > 0.05), "steps {steps:?}");
        let pre = c.preset(&m.pick).unwrap();
        let fgm = std::fs::read(dir.join("actors/creator_face").join(format!("{:08X}.fgm", pre.npc))).unwrap();
        let bytes = nvv_cooked::texpak::read_actor_file(&dir, "models", &pre.face).unwrap();
        let mut mf = nvv_cooked::actors::ModelFile::from_bytes(&bytes).unwrap();
        let before = mf.clone();
        assert!(apply_face_deltas(&mut mf, &fgm, &steps));
        recompute_normals(&mut mf);
        let moved = mf.batches.iter().zip(&before.batches).map(|(a, b)| a.vertices.chunks(36).zip(b.vertices.chunks(36)).filter(|(x, y)| x[..12] != y[..12]).count()).sum::<usize>();
        eprintln!("{}: {} rows on SHAPE, {moved} vertices moved", c.row_label(&m, r), rows.len());
        assert!(moved > 50);
        // The hair follows.
        if let Some(h) = m.pick.hair.and_then(|h| c.hairs.iter().find(|x| x.id == h)) {
            let fgm = std::fs::read(dir.join("actors/creator_face").join(format!("{}.fgm", h.model))).unwrap();
            let mut hm = nvv_cooked::actors::ModelFile::from_bytes(&nvv_cooked::texpak::read_actor_file(&dir, "models", &h.model).unwrap()).unwrap();
            assert!(apply_face_deltas(&mut hm, &fgm, &c.part_steps(&m.pick)), "hair modes fit");
        }
        // The skin.
        m.tab = 3;
        let rows = c.tab_rows(&m);
        let r = rows.iter().copied().find(|r| matches!(r, Row::Slider(_))).unwrap();
        for _ in 0..10 {
            c.change(&mut m, r, 1);
        }
        let (tex, egt, _) = c.facetex.get(&pre.npc).unwrap().clone();
        let egt = std::fs::read(dir.join("actors/creator_face").join(format!("{egt}.egt"))).unwrap();
        let mut rgba = vec![128u8; 64 * 64 * 4];
        let t = std::time::Instant::now();
        assert!(egt_face(&mut rgba, 64, 64, &egt, &c.skin_fgts(&m.pick)));
        eprintln!("skin ({} on TONE, texture {tex}) in {:?}", c.row_label(&m, r), t.elapsed());
        assert!(rgba.iter().any(|&v| v != 128));
        let look = c.look(&m.pick).unwrap();
        assert_eq!((look.6[0].len(), look.6[1].len(), look.6[2].len()), (50, 30, 50));
    }
}

impl Creator {
    /// The player's height against the default (1.0) for `race` and sex: the race's RACE
    /// DATA height; with `young` (SetPCYoung 1) its younger race's (YNAM) [documented: GECK
    /// wiki SetPCYoung, "the player uses the younger race"; FO3 CaucasianChild 0.8]. 1.0
    /// for a race not cooked.
    pub fn race_size(&self, race: u32, female: bool, young: bool) -> f32 {
        let race = if young { self.race_height.get(&race).and_then(|r| r.1).unwrap_or(race) } else { race };
        self.race_height.get(&race).map_or(1.0, |r| r.0[female as usize])
    }
}

#[cfg(test)]
mod race_height_tests {
    use super::*;

    #[test]
    fn young_takes_the_younger_race_height() {
        let c = Creator::read("raceheight 00000019 1.000 1.000 000042C2\nraceheight 000042C2 0.800 0.800 -\n");
        assert_eq!(c.race_size(0x19, false, false), 1.0);
        assert_eq!(c.race_size(0x19, true, true), 0.8);
        assert_eq!(c.race_size(0x42C2, false, false), 0.8);
        assert_eq!(c.race_size(0x1234, false, true), 1.0);
    }
}
