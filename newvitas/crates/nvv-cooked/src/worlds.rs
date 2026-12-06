//! The worldspaces cooked (`worlds.txt`): the Mojave first, then the ones its doors lead to
//! (Freeside, The Strip, …), each with its Editor ID, its world map projection and the name
//! the game shows (FULL). A line per worldspace:
//! `W<FormID hex> <Editor ID> <scale>,<x offset>,<y offset>,<centre x>,<centre y> R<root hex>
//! <name>`: the root is the worldspace whose map it is drawn on (its own, or the one its
//! parents' "Use Map Data" leads to: the Mojave for Freeside, Big MT for Higgs Village).
//!
//! The projection puts a position of a child worldspace on its root's map (the Mojave's)
//! [NVForever pipboy.md, World Map: "each position uses its own worldspace's ONAM scale s,
//! cell X offset ox and cell Y offset oy, and bounds NAM0 / NAM9 … Xmap = s * (X - c.x) +
//! c.x + ox"]; the Mojave's is scale 1, offsets 0.

use std::io;

pub const FILE: &str = "worlds.txt";
/// The map markers of the worldspaces other than the Mojave: `W<FormID hex> x y z name`.
pub const PLACES_FILE: &str = "places_worlds.txt";

#[derive(Clone, Debug, PartialEq)]
pub struct WorldInfo {
    pub id: u32,
    pub edid: String,
    pub name: String,
    /// ONAM scale, x and y offsets; the centre of NAM0 / NAM9.
    pub map: [f32; 5],
    /// The worldspace whose map this one is drawn on.
    pub root: u32,
}

/// The Mojave (WastelandNV).
pub const MOJAVE: u32 = 0x000D_A726;

impl WorldInfo {
    /// A position of this worldspace on its root's map (and in the Mojave's coordinates).
    pub fn to_map(&self, x: f32, y: f32) -> (f32, f32) {
        let [s, ox, oy, cx, cy] = self.map;
        (s * (x - cx) + cx + ox, s * (y - cy) + cy + oy)
    }
}

/// No projection: the Mojave's own.
pub const IDENTITY: [f32; 5] = [1.0, 0.0, 0.0, 0.0, 0.0];

pub fn write(worlds: &[WorldInfo]) -> String {
    let mut t = String::new();
    for w in worlds {
        let m = w.map;
        t += &format!("W{:08X} {} {},{},{},{},{} R{:08X} {}\n", w.id, w.edid.replace(' ', "_"), m[0], m[1], m[2], m[3], m[4], w.root, w.name.trim());
    }
    t
}

pub fn read(text: &str) -> io::Result<Vec<WorldInfo>> {
    let bad = |l: &str| io::Error::new(io::ErrorKind::InvalidData, format!("worlds.txt: {l}"));
    let mut out = Vec::new();
    for l in text.lines().filter(|l| !l.trim().is_empty()) {
        let mut f = l.splitn(3, ' ');
        let id = f.next().and_then(|h| h.strip_prefix('W')).and_then(|h| u32::from_str_radix(h, 16).ok()).ok_or_else(|| bad(l))?;
        let edid = f.next().ok_or_else(|| bad(l))?.to_string();
        let rest = f.next().unwrap_or("").trim();
        // The projection, when the line has one (older files have the name alone).
        let (map, name) = match rest.split_once(' ').map_or((rest, ""), |(a, b)| (a, b)) {
            (m, n) => {
                let v: Vec<f32> = m.split(',').filter_map(|x| x.parse().ok()).collect();
                if v.len() == 5 && m.contains(',') {
                    ([v[0], v[1], v[2], v[3], v[4]], n.trim().to_string())
                } else {
                    (IDENTITY, rest.to_string())
                }
            }
        };
        // (an older file: the current game's main worldspace, @GP02)
        let main = crate::game_profile::current().main_world();
        // The map's root, when the line names it (older files: the Mojave's).
        let (root, name) = match name.split_once(' ') {
            Some((r, n)) if r.starts_with('R') && u32::from_str_radix(&r[1..], 16).is_ok() => (u32::from_str_radix(&r[1..], 16).unwrap_or(main), n.trim().to_string()),
            _ if name.starts_with('R') && !name.contains(' ') && u32::from_str_radix(&name[1..], 16).is_ok() => (u32::from_str_radix(&name[1..], 16).unwrap_or(main), String::new()),
            _ => (main, name),
        };
        out.push(WorldInfo { id, edid, name, map, root });
    }
    Ok(out)
}

/// The cooked worldspaces of a cooked folder (none when it has no `worlds.txt`).
pub fn load(dir: &std::path::Path) -> Vec<WorldInfo> {
    std::fs::read_to_string(dir.join(FILE)).ok().and_then(|t| read(&t).ok()).unwrap_or_default()
}

/// The other worldspaces' map markers of a cooked folder: (worldspace, position, name).
pub fn load_places(dir: &std::path::Path) -> Vec<(u32, [f32; 3], String)> {
    std::fs::read_to_string(dir.join(PLACES_FILE))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut f = l.splitn(5, ' ');
            let w = u32::from_str_radix(f.next()?.strip_prefix('W')?, 16).ok()?;
            let x = f.next()?.parse().ok()?;
            let y = f.next()?.parse().ok()?;
            let z = f.next()?.parse().ok()?;
            Some((w, [x, y, z], f.next()?.trim().to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worlds_round_trip() {
        let w = vec![
            WorldInfo { id: 0x000D_A726, edid: "WastelandNV".into(), name: "Mojave Wasteland".into(), map: IDENTITY, root: MOJAVE },
            WorldInfo { id: 0x0013_B308, edid: "TheStripWorldNew".into(), name: "The Strip".into(), map: [1.0, -20500.0, 88000.0, 0.0, 0.0], root: MOJAVE },
            WorldInfo { id: 0x0300_C6FA, edid: "NVDLC03Higgs".into(), name: "Higgs Village".into(), map: IDENTITY, root: 0x0300_0E81 },
        ];
        assert_eq!(read(&write(&w)).unwrap(), w);
        // A file from before the projection.
        let old = read("W0010BEEA FreesideWorld Freeside\n").unwrap();
        assert_eq!((old[0].name.as_str(), old[0].map), ("Freeside", IDENTITY));
    }

    #[test]
    fn a_child_projects_onto_the_root_map() {
        // Freeside: ONAM 0.7, -16000, 103000; NAM0 (-40960, -32768), NAM9 (28672, 49152).
        let f = WorldInfo { id: 0x0010_BEEA, edid: "FreesideWorld".into(), name: "Freeside".into(), map: [0.7, -16000.0, 103000.0, -6144.0, 8192.0], root: MOJAVE };
        let (x, y) = f.to_map(-6144.0, 8192.0);
        assert_eq!((x, y), (-6144.0 - 16000.0, 8192.0 + 103000.0), "the centre moves by the offsets");
        let (x2, _) = f.to_map(-6144.0 + 1000.0, 8192.0);
        assert!((x2 - x - 700.0).abs() < 0.01, "and the rest by the scale");
    }
}
