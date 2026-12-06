//! A worldspace's water surfaces as cooked for the Vita (`water/water.txt`): the water types it
//! uses and every exterior cell whose water lies above some of its land. A cell has water
//! when CELL DATA bit 1 is set, at XCLW or else the worldspace's default height (WRLD DNAM),
//! of type XCWT or else WRLD NAM2 [hypothesis: NVForever world.md §6 "Water"].

use std::io;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaterLook {
    pub name: String,
    pub shallow: [u8; 3],
    pub deep: [u8; 3],
    pub reflection: [u8; 3],
    /// Whether it reflects the sky (WATR FNAM bit 1); otherwise its reflection colour.
    pub reflective: bool,
    pub reflectivity: f32,
    pub fresnel: f32,
    /// Above-water fog amount: how opaque the deep colour is (0-1).
    pub fog_amount: f32,
    pub shininess: f32,
    /// Cooked noise texture name.
    pub noise_texture: Option<String>,
    /// Units per noise texture repeat.
    pub noise_uv_scale: f32,
    /// Noise layers: wind direction (degrees) and speed.
    pub wind_direction: [f32; 3],
    pub wind_speed: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaterCell {
    pub grid: (i32, i32),
    pub height: f32,
    /// Index into [`WaterData::types`].
    pub look: u16,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaterData {
    pub types: Vec<WaterLook>,
    pub cells: Vec<WaterCell>,
}

impl WaterData {
    pub fn write(&self) -> String {
        let mut o = String::from("NVW1\n");
        for t in &self.types {
            o += &format!(
                "type {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}\n",
                t.name,
                t.shallow[0], t.shallow[1], t.shallow[2],
                t.deep[0], t.deep[1], t.deep[2],
                t.reflection[0], t.reflection[1], t.reflection[2],
                t.reflective as u8,
                t.reflectivity,
                t.fresnel,
                t.fog_amount,
                t.shininess,
                t.noise_texture.as_deref().unwrap_or("-"),
                t.noise_uv_scale,
                t.wind_direction[0], t.wind_direction[1], t.wind_direction[2],
                t.wind_speed[0], t.wind_speed[1], t.wind_speed[2],
            );
        }
        for c in &self.cells {
            o += &format!("cell {} {} {} {}\n", c.grid.0, c.grid.1, c.height, c.look);
        }
        o
    }

    pub fn read(text: &str) -> io::Result<WaterData> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, format!("water.txt: {what}"));
        let mut lines = text.lines();
        if lines.next() != Some("NVW1") {
            return Err(bad("not an NVW1 file"));
        }
        let mut w = WaterData::default();
        for line in lines {
            let f: Vec<&str> = line.split_whitespace().collect();
            let num = |i: usize| f.get(i).and_then(|v| v.parse::<f32>().ok()).ok_or_else(|| bad(line));
            let byte = |i: usize| f.get(i).and_then(|v| v.parse::<u8>().ok()).ok_or_else(|| bad(line));
            match f.first().copied() {
                Some("type") => w.types.push(WaterLook {
                    name: f.get(1).ok_or_else(|| bad(line))?.to_string(),
                    shallow: [byte(2)?, byte(3)?, byte(4)?],
                    deep: [byte(5)?, byte(6)?, byte(7)?],
                    reflection: [byte(8)?, byte(9)?, byte(10)?],
                    reflective: byte(11)? != 0,
                    reflectivity: num(12)?,
                    fresnel: num(13)?,
                    fog_amount: num(14)?,
                    shininess: num(15)?,
                    noise_texture: f.get(16).filter(|s| **s != "-").map(|s| s.to_string()),
                    noise_uv_scale: num(17)?,
                    wind_direction: [num(18)?, num(19)?, num(20)?],
                    wind_speed: [num(21)?, num(22)?, num(23)?],
                }),
                Some("cell") => w.cells.push(WaterCell {
                    grid: (num(1)? as i32, num(2)? as i32),
                    height: num(3)?,
                    look: num(4)? as u16,
                }),
                Some(_) => return Err(bad(line)),
                None => {}
            }
        }
        if w.cells.iter().any(|c| c.look as usize >= w.types.len()) {
            return Err(bad("a cell names a missing type"));
        }
        Ok(w)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trip() {
        let w = WaterData {
            types: vec![WaterLook {
                name: "NVCleanWater".into(),
                shallow: [52, 75, 66],
                deep: [22, 41, 34],
                reflection: [21, 32, 23],
                reflective: true,
                reflectivity: 0.6,
                fresnel: 0.75,
                fog_amount: 0.75,
                shininess: 500.0,
                noise_texture: Some("abc.dds".into()),
                noise_uv_scale: 1000.0,
                wind_direction: [180.0, 10.0, 67.0],
                wind_speed: [0.065, 0.033, 0.029],
            }],
            cells: vec![WaterCell { grid: (13, 9), height: 2600.0, look: 0 }, WaterCell { grid: (-2, 40), height: -2300.0, look: 0 }],
        };
        assert_eq!(WaterData::read(&w.write()).unwrap(), w);
    }
}
