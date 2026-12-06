//! Objects that move in place (`actors/objects.txt`, `nvv-actors --objects`): doors that
//! open where they stand (no teleport), activators that open and close like them, and the
//! references scripts play animation groups on (`PlayGroup`: traps, harvestable plants,
//! fans, Helios One's reflectors). Each is drawn on its own from its model's nodes (a
//! skeleton) and its embedded sequences (clips), out of its cell's bake and collision
//! [NVForever: docs/spec-notes/doors.md, activators.md §5].
//!
//! Lines:
//! - `model <key> <skeleton> <model> <min x y z> <max x y z>`: a model's nodes and shapes.
//! - `seq <key> <name> <clip|-> <length> <c|l> <bone,bone..|-> <t:SOUN,..|->`: one of its
//!   sequences (clamped: played once and held; looping), the bones it moves and the sounds
//!   its text keys name (seconds from its start).
//! - `coll <key> <bone> <x y z ...>`: collision triangles under a bone, in the bone's space.
//! - `obj <ref> <base> <place> <x y z> <rx ry rz> <scale> <key> <kind> <flags> <open SOUN>
//!   <close SOUN> <name>`: a placed one.

use std::collections::HashMap;

/// What moves an object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A door that opens in place: its Open and Close sequences follow its open state.
    Door,
    /// An activator with Open and Close sequences: activated, it opens or closes like a
    /// door (NVForever `Game::set_ref_open`, asked as a PlayGroup).
    Activator,
    /// Scripts play its groups (`PlayGroup`).
    Group,
}

impl Kind {
    fn code(self) -> char {
        match self {
            Kind::Door => 'd',
            Kind::Activator => 'a',
            Kind::Group => 'g',
        }
    }

    fn from(c: &str) -> Option<Kind> {
        match c {
            "d" => Some(Kind::Door),
            "a" => Some(Kind::Activator),
            "g" => Some(Kind::Group),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Seq {
    pub name: String,
    /// Its clip in `actors/anims` (none when it moves no node: a material or visibility
    /// sequence, kept so a request for it is known).
    pub clip: Option<String>,
    pub length: f32,
    /// Cycle type clamp: played once, its end held. Else it loops.
    pub clamp: bool,
    /// The bones its tracks move (their collision is not solid while it plays).
    pub moves: Vec<u16>,
    /// Sounds its text keys name: (seconds from its start, SOUN).
    pub sounds: Vec<(f32, u32)>,
}

pub type Tri = [[f32; 3]; 3];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ObjModel {
    pub key: String,
    pub skeleton: String,
    pub model: String,
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub seqs: Vec<Seq>,
    /// Collision triangles by bone, in the bone's space.
    pub colls: Vec<(u16, Vec<Tri>)>,
}

impl ObjModel {
    /// The sequence called `name`, either case (the names match only so in places:
    /// `nvpinto_fruited.nif` has `backward`, activators.md §5).
    pub fn seq(&self, name: &str) -> Option<&Seq> {
        self.seqs.iter().find(|s| s.name.eq_ignore_ascii_case(name))
    }
}

/// Placed object flags.
pub mod flags {
    /// Not in the world at the start (initially disabled, or its enable parent off).
    pub const HIDDEN: u32 = 1;
    /// Follows an enable parent (the game shows and hides it).
    pub const TOGGLED: u32 = 2;
    /// A door open by default (ONAM).
    pub const OPEN: u32 = 4;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Obj {
    pub form_id: u32,
    pub base: u32,
    /// `W<world>` or `I<cell>` (as `nvv_cooked::loose`).
    pub place: String,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: f32,
    /// Index into [`Objects::models`].
    pub model: usize,
    pub kind: Kind,
    pub flags: u32,
    /// A door's open and close sounds (SOUN, 0 for none).
    pub open_sound: u32,
    pub close_sound: u32,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Objects {
    pub models: Vec<ObjModel>,
    pub objs: Vec<Obj>,
}

fn fin(v: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        0.0
    }
}

impl Objects {
    pub fn write(&self) -> String {
        let mut o = String::from("NVO1\n");
        for m in &self.models {
            o += &format!(
                "model {} {} {} {:.2} {:.2} {:.2} {:.2} {:.2} {:.2}\n",
                m.key, m.skeleton, m.model, fin(m.min[0]), fin(m.min[1]), fin(m.min[2]), fin(m.max[0]), fin(m.max[1]), fin(m.max[2])
            );
            for s in &m.seqs {
                let moves = if s.moves.is_empty() { "-".to_string() } else { s.moves.iter().map(|b| b.to_string()).collect::<Vec<_>>().join(",") };
                let sounds = if s.sounds.is_empty() { "-".to_string() } else { s.sounds.iter().map(|(t, id)| format!("{:.3}:{id:08X}", fin(*t))).collect::<Vec<_>>().join(",") };
                o += &format!("seq {} {} {} {:.3} {} {moves} {sounds}\n", m.key, s.name.replace(' ', "_"), s.clip.as_deref().unwrap_or("-"), fin(s.length), if s.clamp { 'c' } else { 'l' });
            }
            for (b, tris) in &m.colls {
                if tris.is_empty() {
                    continue;
                }
                o += &format!("coll {} {b}", m.key);
                for t in tris {
                    for v in t {
                        o += &format!(" {:.1} {:.1} {:.1}", fin(v[0]), fin(v[1]), fin(v[2]));
                    }
                }
                o.push('\n');
            }
        }
        for b in &self.objs {
            let Some(m) = self.models.get(b.model) else { continue };
            o += &format!(
                "obj {:08X} {:08X} {} {:.2} {:.2} {:.2} {:.5} {:.5} {:.5} {:.4} {} {} {} {:08X} {:08X} {}\n",
                b.form_id,
                b.base,
                b.place,
                fin(b.pos[0]),
                fin(b.pos[1]),
                fin(b.pos[2]),
                fin(b.rot[0]),
                fin(b.rot[1]),
                fin(b.rot[2]),
                fin(b.scale),
                m.key,
                b.kind.code(),
                b.flags,
                b.open_sound,
                b.close_sound,
                if b.name.is_empty() { "-".to_string() } else { b.name.replace(' ', "_") }
            );
        }
        o
    }

    /// Reads the file; lines it cannot read are skipped.
    pub fn read(text: &str) -> Objects {
        let mut out = Objects::default();
        let mut by_key: HashMap<String, usize> = HashMap::new();
        for line in text.lines() {
            let f: Vec<&str> = line.split(' ').collect();
            let n = |k: usize| f.get(k).and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite());
            let hex = |k: usize| f.get(k).and_then(|v| u32::from_str_radix(v, 16).ok());
            match f.first().copied() {
                Some("model") if f.len() >= 10 => {
                    let (Some(a), Some(b), Some(c), Some(d), Some(e), Some(g)) = (n(4), n(5), n(6), n(7), n(8), n(9)) else { continue };
                    by_key.insert(f[1].to_string(), out.models.len());
                    out.models.push(ObjModel { key: f[1].to_string(), skeleton: f[2].to_string(), model: f[3].to_string(), min: [a, b, c], max: [d, e, g], ..Default::default() });
                }
                Some("seq") if f.len() >= 8 => {
                    let (Some(&m), Some(length)) = (by_key.get(f[1]), n(4)) else { continue };
                    let moves = if f[6] == "-" { Vec::new() } else { f[6].split(',').filter_map(|b| b.parse().ok()).collect() };
                    let sounds = if f[7] == "-" {
                        Vec::new()
                    } else {
                        f[7].split(',').filter_map(|s| {
                            let (t, id) = s.split_once(':')?;
                            Some((t.parse().ok()?, u32::from_str_radix(id, 16).ok()?))
                        }).collect()
                    };
                    out.models[m].seqs.push(Seq { name: f[2].replace('_', " "), clip: (f[3] != "-").then(|| f[3].to_string()), length, clamp: f[5] == "c", moves, sounds });
                }
                Some("coll") if f.len() >= 12 => {
                    let (Some(&m), Some(b)) = (by_key.get(f[1]), f[2].parse::<u16>().ok()) else { continue };
                    let v: Vec<f32> = f[3..].iter().filter_map(|x| x.parse().ok()).collect();
                    let tris = v.chunks_exact(9).map(|c| [[c[0], c[1], c[2]], [c[3], c[4], c[5]], [c[6], c[7], c[8]]]).collect();
                    out.models[m].colls.push((b, tris));
                }
                Some("obj") if f.len() >= 17 => {
                    let (Some(form_id), Some(base), Some(&model), Some(kind)) = (hex(1), hex(2), by_key.get(f[11]), Kind::from(f[12])) else { continue };
                    let (Some(x), Some(y), Some(z), Some(rx), Some(ry), Some(rz), Some(scale)) = (n(4), n(5), n(6), n(7), n(8), n(9), n(10)) else { continue };
                    out.objs.push(Obj {
                        form_id,
                        base,
                        place: f[3].to_string(),
                        pos: [x, y, z],
                        rot: [rx, ry, rz],
                        scale,
                        model,
                        kind,
                        flags: f[13].parse().unwrap_or(0),
                        open_sound: hex(14).unwrap_or(0),
                        close_sound: hex(15).unwrap_or(0),
                        name: if f[16] == "-" { String::new() } else { f[16..].join(" ").replace('_', " ") },
                    });
                }
                _ => {}
            }
        }
        out
    }

    /// Reads `actors/objects.txt` under the cooked folder `dir` (empty without it).
    pub fn load(dir: &std::path::Path) -> Objects {
        std::fs::read_to_string(dir.join(crate::actors::ACTOR_DIR).join("objects.txt")).map(|t| Objects::read(&t)).unwrap_or_default()
    }

    /// The references listed (left out of the cells' bake and collision).
    pub fn refs(text: &str) -> std::collections::HashSet<u32> {
        text.lines().filter_map(|l| l.strip_prefix("obj ")).filter_map(|l| u32::from_str_radix(l.split(' ').next()?, 16).ok()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_reads_back() {
        let o = Objects {
            models: vec![ObjModel {
                key: "ab12".into(),
                skeleton: "ab12.nvb".into(),
                model: "cd34.nvm".into(),
                min: [-60.0, -4.0, 0.0],
                max: [2.0, 4.0, 200.0],
                seqs: vec![
                    Seq { name: "Open".into(), clip: Some("ef56.nvk".into()), length: 1.667, clamp: true, moves: vec![2, 3], sounds: vec![(0.0, 0x0001F1B2)] },
                    Seq { name: "Glow".into(), clip: None, length: 0.5, clamp: false, moves: vec![], sounds: vec![] },
                ],
                colls: vec![(2, vec![[[0.0, 1.0, 2.0], [3.0, 4.0, 5.0], [6.0, 7.0, 8.5]]])],
            }],
            objs: vec![Obj {
                form_id: 0x000CD3F1,
                base: 0x0003940E,
                place: "I00104C1D".into(),
                pos: [10.0, 20.5, -3.0],
                rot: [0.0, 0.0, 1.5708],
                scale: 1.0,
                model: 0,
                kind: Kind::Door,
                flags: flags::OPEN,
                open_sound: 0x0001F1B2,
                close_sound: 0,
                name: "Utility Door".into(),
            }],
        };
        let text = o.write();
        assert_eq!(Objects::read(&text), o);
        assert_eq!(Objects::refs(&text), [0x000CD3F1].into_iter().collect());
        assert_eq!(o.models[0].seq("open").map(|s| s.length), Some(1.667));
    }
}
