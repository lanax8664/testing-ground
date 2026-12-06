//! Interior cells and the doors between places (`interiors/interiors.txt`), cooked with the
//! interiors' geometry (`interiors/<FormID>.nvc`). A door is a reference with a teleport
//! (XTEL: the destination door, and the position and rotation the player arrives at)
//! [documented: xEdit REFR XTEL; NVForever world.md].

use std::io;

/// Where a door stands or leads: the worldspace's exterior, or an interior cell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Exterior(u32),
    Interior(u32),
}

impl Place {
    fn write(&self) -> String {
        match self {
            Place::Exterior(w) => format!("W{w:08X}"),
            Place::Interior(c) => format!("I{c:08X}"),
        }
    }

    fn read(s: &str) -> Option<Place> {
        let (kind, hex) = s.split_at(1);
        let v = u32::from_str_radix(hex, 16).ok()?;
        match kind {
            "W" => Some(Place::Exterior(v)),
            "I" => Some(Place::Interior(v)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Interior {
    pub cell: u32,
    pub name: String,
    /// XCLL: ambient, directional and fog colours (bytes), fog near/far, directional
    /// rotation xy and z (degrees). Defaults when the cell has none.
    pub ambient: [u8; 3],
    pub directional: [u8; 3],
    pub fog: [u8; 3],
    pub fog_near: f32,
    pub fog_far: f32,
    pub rotation_xy: i32,
    pub rotation_z: i32,
    /// Light baked into the vertex colours at half strength (`LIGHT_BAKE_SCALE`): draw with
    /// ambient 2 and no directional light.
    pub baked: bool,
    /// The cell's image space (XCIM) grade, if any.
    pub grade: Option<crate::sky::Grade>,
    /// The name the game shows (FULL), empty when it has none.
    pub full: String,
}

/// Baked vertex colours hold the light sum divided by this (sums up to 2 survive in a byte).
pub const LIGHT_BAKE_SCALE: f32 = 2.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Door {
    /// The door reference.
    pub form_id: u32,
    pub at: Place,
    pub pos: [f32; 3],
    pub to: Place,
    /// Where the player arrives, and facing (z rotation, radians).
    pub dest_pos: [f32; 3],
    pub dest_rot_z: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct InteriorData {
    pub interiors: Vec<Interior>,
    pub doors: Vec<Door>,
}

impl InteriorData {
    pub fn write(&self) -> String {
        let mut o = String::from("NVI1\n");
        for i in &self.interiors {
            o += &format!(
                "interior {:08X} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}\n",
                i.cell,
                if i.name.is_empty() { "-" } else { &i.name },
                i.ambient[0], i.ambient[1], i.ambient[2],
                i.directional[0], i.directional[1], i.directional[2],
                i.fog[0], i.fog[1], i.fog[2],
                i.fog_near, i.fog_far, i.rotation_xy, i.rotation_z,
                i.baked as u8,
                match &i.grade {
                    None => "-".to_string(),
                    Some(g) => format!(
                        "{},{},{},{},{},{},{},{}",
                        g.saturation, g.contrast_avg_lum, g.contrast, g.brightness, g.tint[0], g.tint[1], g.tint[2], g.tint_amount
                    ),
                },
                i.full
            );
        }
        for d in &self.doors {
            o += &format!(
                "door {:08X} {} {} {} {} {} {} {} {} {}\n",
                d.form_id,
                d.at.write(),
                d.pos[0], d.pos[1], d.pos[2],
                d.to.write(),
                d.dest_pos[0], d.dest_pos[1], d.dest_pos[2],
                d.dest_rot_z
            );
        }
        o
    }

    pub fn read(text: &str) -> io::Result<InteriorData> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, format!("interiors.txt: {what}"));
        let mut lines = text.lines();
        if lines.next() != Some("NVI1") {
            return Err(bad("not an NVI1 file"));
        }
        let mut d = InteriorData::default();
        for line in lines {
            let f: Vec<&str> = line.split_whitespace().collect();
            let num = |i: usize| f.get(i).and_then(|v| v.parse::<f32>().ok()).ok_or_else(|| bad(line));
            let byte = |i: usize| f.get(i).and_then(|v| v.parse::<u8>().ok()).ok_or_else(|| bad(line));
            let hex = |i: usize| f.get(i).and_then(|v| u32::from_str_radix(v, 16).ok()).ok_or_else(|| bad(line));
            let place = |i: usize| f.get(i).and_then(|v| Place::read(v)).ok_or_else(|| bad(line));
            match f.first().copied() {
                Some("interior") => d.interiors.push(Interior {
                    cell: hex(1)?,
                    name: f.get(2).filter(|s| **s != "-").map_or(String::new(), |s| s.to_string()),
                    ambient: [byte(3)?, byte(4)?, byte(5)?],
                    directional: [byte(6)?, byte(7)?, byte(8)?],
                    fog: [byte(9)?, byte(10)?, byte(11)?],
                    fog_near: num(12)?,
                    fog_far: num(13)?,
                    rotation_xy: num(14)? as i32,
                    rotation_z: num(15)? as i32,
                    baked: byte(16)? != 0,
                    grade: match f.get(17).copied() {
                        None | Some("-") => None,
                        Some(g) => {
                            let v: Vec<f32> = g.split(',').filter_map(|x| x.parse().ok()).collect();
                            if v.len() != 8 {
                                return Err(bad(line));
                            }
                            Some(crate::sky::Grade {
                                saturation: v[0],
                                contrast_avg_lum: v[1],
                                contrast: v[2],
                                brightness: v[3],
                                tint: [v[4], v[5], v[6]],
                                tint_amount: v[7],
                            })
                        }
                    },
                    full: f.get(18..).map_or(String::new(), |r| r.join(" ")),
                }),
                Some("door") => d.doors.push(Door {
                    form_id: hex(1)?,
                    at: place(2)?,
                    pos: [num(3)?, num(4)?, num(5)?],
                    to: place(6)?,
                    dest_pos: [num(7)?, num(8)?, num(9)?],
                    dest_rot_z: num(10)?,
                }),
                Some(_) => return Err(bad(line)),
                None => {}
            }
        }
        Ok(d)
    }

    pub fn interior(&self, cell: u32) -> Option<&Interior> {
        self.interiors.iter().find(|i| i.cell == cell)
    }
}

/// File name of a cooked interior.
pub fn file_name(cell: u32) -> String {
    format!("{cell:08X}.nvc")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trip() {
        let d = InteriorData {
            interiors: vec![Interior {
                cell: 0x0010_4C7D,
                name: "GSProspectorSaloonInterior".into(),
                ambient: [40, 35, 30],
                directional: [80, 70, 60],
                fog: [10, 10, 12],
                fog_near: 500.0,
                fog_far: 6000.0,
                rotation_xy: 45,
                rotation_z: 30,
                baked: true,
                grade: Some(crate::sky::Grade { saturation: 0.82, tint: [1.0, 0.71, 0.27], tint_amount: 0.4, ..Default::default() }),
                full: "Prospector Saloon".into(),
            }],
            doors: vec![Door {
                form_id: 0x0010_6372,
                at: Place::Exterior(0x000D_A726),
                pos: [-68506.0, 4550.0, 8390.0],
                to: Place::Interior(0x0010_4C7D),
                dest_pos: [-432.0, 240.0, 3456.0],
                dest_rot_z: 1.5,
            }],
        };
        assert_eq!(InteriorData::read(&d.write()).unwrap(), d);
    }
}
