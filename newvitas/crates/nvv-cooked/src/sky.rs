//! The worldspace's sky as cooked for the Vita (`sky/sky.txt`): climate hours, the climate's
//! weathers with their colours per time of day, cloud layers and image-space grades, and the
//! time-of-day model that turns them into light, fog, sky colours and a colour grade.
//! The model follows NVForever's clean-room notes (`docs/spec-notes/world.md` §6 and
//! `fnv_world::sky` / `fnv_world::imagespace`, GPL-3.0-or-later); each rule carries its tag
//! there ([documented], [observed] or [hypothesis]).

use std::io;

pub const TIMES: usize = 6;
pub const COLOR_TYPES: usize = 10;
pub const SKY_UPPER: usize = 0;
pub const FOG: usize = 1;
pub const AMBIENT: usize = 3;
pub const SUNLIGHT: usize = 4;
pub const SUN: usize = 5;
pub const STARS: usize = 6;
pub const SKY_LOWER: usize = 7;
pub const HORIZON: usize = 8;

pub const SUNRISE: usize = 0;
pub const DAY: usize = 1;
pub const SUNSET: usize = 2;
pub const NIGHT: usize = 3;
pub const HIGH_NOON: usize = 4;

/// Cinematic grade values (IMGS, adapted per time of day).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grade {
    pub saturation: f32,
    pub contrast_avg_lum: f32,
    pub contrast: f32,
    pub brightness: f32,
    pub tint: [f32; 3],
    pub tint_amount: f32,
}

impl Default for Grade {
    fn default() -> Self {
        Grade { saturation: 1.0, contrast_avg_lum: 0.5, contrast: 1.0, brightness: 1.0, tint: [1.0; 3], tint_amount: 0.0 }
    }
}

impl Grade {
    fn lerp(&self, o: &Grade, t: f32) -> Grade {
        let l = |a: f32, b: f32| a + (b - a) * t;
        Grade {
            saturation: l(self.saturation, o.saturation),
            contrast_avg_lum: l(self.contrast_avg_lum, o.contrast_avg_lum),
            contrast: l(self.contrast, o.contrast),
            brightness: l(self.brightness, o.brightness),
            tint: std::array::from_fn(|i| l(self.tint[i], o.tint[i])),
            tint_amount: l(self.tint_amount, o.tint_amount),
        }
    }

    /// The grade as one affine map of display colours, `M · c + b`, M row-major in the first
    /// nine values and b in the last three. Order: saturation around the luminance, a tint
    /// towards luminance × tint colour, brightness as a factor, contrast around the average
    /// luminance [hypothesis, NVForever world.md §6]. Each step is affine in the colour, so
    /// the whole grade costs the shader one 3×3 multiply and an add.
    pub fn affine(&self) -> [f32; 12] {
        const LUM: [f32; 3] = [0.2125, 0.7154, 0.0721];
        // Saturation: c' = l + s (c − l) = s c + (1 − s) l.
        let mut m = [[0f32; 3]; 3];
        for (r, row) in m.iter_mut().enumerate() {
            for (c, v) in row.iter_mut().enumerate() {
                *v = (1.0 - self.saturation) * LUM[c] + if r == c { self.saturation } else { 0.0 };
            }
        }
        // Tint: c'' = (1 − a) c' + a (L · c') t.
        let a = self.tint_amount.clamp(0.0, 1.0);
        let lum_row: [f32; 3] = std::array::from_fn(|c| (0..3).map(|r| LUM[r] * m[r][c]).sum());
        for (r, row) in m.iter_mut().enumerate() {
            for (c, v) in row.iter_mut().enumerate() {
                *v = (1.0 - a) * *v + a * self.tint[r] * lum_row[c];
            }
        }
        // Brightness then contrast: k ((b c'') − avg) + avg.
        let k = self.contrast;
        let s = self.brightness * k;
        let off = self.contrast_avg_lum * (1.0 - k);
        let mut out = [0f32; 12];
        for r in 0..3 {
            for c in 0..3 {
                out[r * 3 + c] = m[r][c] * s;
            }
            out[9 + r] = off;
        }
        out
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkyWeather {
    pub name: String,
    /// The WTHR's FormID (load order), what scripts and weather lists name; 0 in an old file.
    pub id: u32,
    /// Seconds a change to it takes (the WTHR's transition delta), 0 when unknown.
    pub transition: f32,
    /// Shown only at night: the climate gates it by the global `VNight`, which the game's
    /// NightQuestScript sets from 21:00 to 4:18 [observed: NVForever world.md §6].
    pub night_only: bool,
    /// `colors[type][time]`, RGB bytes (display values).
    pub colors: [[[u8; 3]; TIMES]; COLOR_TYPES],
    /// Whether the weather has its own high-noon column (the model blends it in at 12:00).
    pub six_times: bool,
    /// Cooked texture names of the cloud layers 0-3 (None: the layer is not drawn).
    pub cloud_textures: [Option<String>; 4],
    pub cloud_colors: [[[u8; 3]; TIMES]; 4],
    /// The worldspace's grade with this weather's adapter for each time of day.
    pub grades: [Grade; TIMES],
    /// Its fog (WTHR FNAM): day near, day far, night near, night far, in game units; all 0
    /// when unknown (an old file): the drawing's own distances then.
    pub fog: [f32; 4],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkyData {
    pub sunrise: (f32, f32),
    pub sunset: (f32, f32),
    /// Cooked texture name of the sun disc.
    pub sun_texture: Option<String>,
    pub weathers: Vec<SkyWeather>,
    /// The climate's weather list (CLMT WLST): each weather with its chance and the
    /// global that gates it (0: none).
    pub climate: Vec<Choice>,
}

/// A weather list entry (climate WLST, region RDWT).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    pub weather: u32,
    pub chance: i32,
    pub global: u32,
}

fn opt(s: &Option<String>) -> &str {
    s.as_deref().unwrap_or("-")
}

impl SkyData {
    pub fn write(&self) -> String {
        let mut o = String::from("NVS1\n");
        o += &format!("sun {} {} {} {}\n", self.sunrise.0, self.sunrise.1, self.sunset.0, self.sunset.1);
        o += &format!("sun_texture {}\n", opt(&self.sun_texture));
        for w in &self.weathers {
            o += &format!("weather {} {} {} {:08X} {}\n", w.name, w.night_only as u8, w.six_times as u8, w.id, w.transition);
            for (t, set) in w.colors.iter().enumerate() {
                o += &format!("color {t}");
                for c in set {
                    o += &format!(" {} {} {}", c[0], c[1], c[2]);
                }
                o += "\n";
            }
            for (l, set) in w.cloud_colors.iter().enumerate() {
                o += &format!("cloud {l} {}", opt(&w.cloud_textures[l]));
                for c in set {
                    o += &format!(" {} {} {}", c[0], c[1], c[2]);
                }
                o += "\n";
            }
            if w.fog.iter().any(|&v| v != 0.0) {
                o += &format!("fog {} {} {} {}
", w.fog[0], w.fog[1], w.fog[2], w.fog[3]);
            }
            for (t, g) in w.grades.iter().enumerate() {
                o += &format!(
                    "grade {t} {} {} {} {} {} {} {} {}\n",
                    g.saturation, g.contrast_avg_lum, g.contrast, g.brightness, g.tint[0], g.tint[1], g.tint[2], g.tint_amount
                );
            }
        }
        for c in &self.climate {
            o += &format!("climate {:08X} {} {:08X}\n", c.weather, c.chance, c.global);
        }
        o
    }

    pub fn read(text: &str) -> io::Result<SkyData> {
        let bad = |what: &str| io::Error::new(io::ErrorKind::InvalidData, format!("sky.txt: {what}"));
        let mut lines = text.lines();
        if lines.next() != Some("NVS1") {
            return Err(bad("not an NVS1 file"));
        }
        let mut sky = SkyData::default();
        let name = |s: &str| if s == "-" { None } else { Some(s.to_string()) };
        for line in lines {
            let f: Vec<&str> = line.split_whitespace().collect();
            let num = |i: usize| f.get(i).and_then(|v| v.parse::<f32>().ok()).ok_or_else(|| bad(line));
            let byte = |i: usize| f.get(i).and_then(|v| v.parse::<u8>().ok()).ok_or_else(|| bad(line));
            match f.first().copied() {
                Some("sun") => {
                    sky.sunrise = (num(1)?, num(2)?);
                    sky.sunset = (num(3)?, num(4)?);
                }
                Some("sun_texture") => sky.sun_texture = f.get(1).and_then(|s| name(s)),
                Some("climate") => {
                    let hex = |i: usize| f.get(i).and_then(|v| u32::from_str_radix(v, 16).ok()).ok_or_else(|| bad(line));
                    sky.climate.push(Choice { weather: hex(1)?, chance: f.get(2).and_then(|v| v.parse().ok()).ok_or_else(|| bad(line))?, global: hex(3)? });
                }
                Some("weather") => sky.weathers.push(SkyWeather {
                    name: f.get(1).ok_or_else(|| bad(line))?.to_string(),
                    id: f.get(4).and_then(|v| u32::from_str_radix(v, 16).ok()).unwrap_or(0),
                    transition: f.get(5).and_then(|v| v.parse().ok()).unwrap_or(0.0),
                    night_only: byte(2)? != 0,
                    six_times: byte(3)? != 0,
                    colors: [[[0; 3]; TIMES]; COLOR_TYPES],
                    cloud_textures: Default::default(),
                    cloud_colors: [[[0; 3]; TIMES]; 4],
                    grades: [Grade::default(); TIMES],
                    fog: [0.0; 4],
                }),
                Some("fog") => {
                    let fog = [num(1)?, num(2)?, num(3)?, num(4)?];
                    sky.weathers.last_mut().ok_or_else(|| bad(line))?.fog = fog;
                }
                Some(kind @ ("color" | "cloud" | "grade")) => {
                    let w = sky.weathers.last_mut().ok_or_else(|| bad(line))?;
                    let i = byte(1)? as usize;
                    match kind {
                        "color" if i < COLOR_TYPES => {
                            for t in 0..TIMES {
                                w.colors[i][t] = [byte(2 + t * 3)?, byte(3 + t * 3)?, byte(4 + t * 3)?];
                            }
                        }
                        "cloud" if i < 4 => {
                            w.cloud_textures[i] = f.get(2).and_then(|s| name(s));
                            for t in 0..TIMES {
                                w.cloud_colors[i][t] = [byte(3 + t * 3)?, byte(4 + t * 3)?, byte(5 + t * 3)?];
                            }
                        }
                        "grade" if i < TIMES => {
                            w.grades[i] = Grade {
                                saturation: num(2)?,
                                contrast_avg_lum: num(3)?,
                                contrast: num(4)?,
                                brightness: num(5)?,
                                tint: [num(6)?, num(7)?, num(8)?],
                                tint_amount: num(9)?,
                            };
                        }
                        _ => return Err(bad(line)),
                    }
                }
                Some(_) => return Err(bad(line)),
                None => {}
            }
        }
        Ok(sky)
    }

    /// The weather shown at `hour` without the weather system: the climate's weather gated
    /// (by `VNight`) between 21:00 and 4:18, else its ungated one; in a file without the
    /// climate's list, a night-only weather at night, else the first other one.
    pub fn weather_at(&self, hour: f32) -> Option<&SkyWeather> {
        let h = hour.rem_euclid(24.0);
        let night = !(4.3..21.0).contains(&h);
        if !self.climate.is_empty() {
            let gated = self.climate.iter().find(|c| c.global != 0 && night).or_else(|| self.climate.iter().find(|c| c.global == 0));
            if let Some(w) = gated.and_then(|c| self.weathers.iter().find(|w| w.id == c.weather)) {
                return Some(w);
            }
        }
        let pick = self.weathers.iter().find(|w| w.night_only && night);
        pick.or_else(|| self.weathers.iter().find(|w| !w.night_only))
    }

    /// The index of weather `id` among the cooked ones.
    pub fn index_of(&self, id: u32) -> Option<usize> {
        self.weathers.iter().position(|w| w.id == id)
    }

    /// Blend weights of two times of day at `hour`: piecewise linear between midnight (0 h,
    /// read as night), sunrise begin (night), mid-sunrise (sunrise), sunrise end (day), 12 h
    /// (high noon, or day without that column), sunset begin (day), mid-sunset (sunset),
    /// sunset end (night), 24 h [hypothesis, with the observed high-noon rule:
    /// NVForever `fnv_world::sky::keys_at`].
    pub fn keys_at(&self, hour: f32, six: bool) -> [(usize, f32); 2] {
        let noon = if six { HIGH_NOON } else { DAY };
        let sr_mid = (self.sunrise.0 + self.sunrise.1) / 2.0;
        let ss_mid = (self.sunset.0 + self.sunset.1) / 2.0;
        let keys = [
            (0.0, NIGHT),
            (self.sunrise.0, NIGHT),
            (sr_mid, SUNRISE),
            (self.sunrise.1, DAY),
            (12.0, noon),
            (self.sunset.0, DAY),
            (ss_mid, SUNSET),
            (self.sunset.1, NIGHT),
            (24.0, NIGHT),
        ];
        let h = hour.rem_euclid(24.0);
        for w in keys.windows(2) {
            let ((t0, k0), (t1, k1)) = (w[0], w[1]);
            if h >= t0 && h <= t1 {
                let f = if t1 > t0 { (h - t0) / (t1 - t0) } else { 0.0 };
                return [(k0, 1.0 - f), (k1, f)];
            }
        }
        [(NIGHT, 1.0), (NIGHT, 0.0)]
    }

    /// The fog distances (near, far) of `w` at `hour` as the Vita draws them, `base` its own
    /// (the near where its fog starts, the far where it hides the end of what is drawn). The
    /// weather's (WTHR FNAM), day to night as the light [hypothesis: as its colours]: a fog
    /// that closes within the drawn reach is drawn as the weather has it (Sierra Madre's
    /// 4,096, the toxic cloud's 768, a hazy day's 30,000); a clearer one (the Mojave's
    /// 0-200,000) as `base`, so the end of the drawn world stays hidden. Linear, the
    /// weather's fog power left out [design]. None: the weather has no fog cooked.
    pub fn fog_at(&self, w: &SkyWeather, hour: f32, base: (f32, f32)) -> Option<(f32, f32)> {
        if w.fog.iter().all(|&v| v == 0.0) {
            return None;
        }
        let day = self.day_factor(hour);
        let near = w.fog[2] + (w.fog[0] - w.fog[2]) * day;
        let far = w.fog[3] + (w.fog[1] - w.fog[3]) * day;
        if !(far > near + 1.0) || far >= base.1 {
            return Some(base);
        }
        Some((near.min(far - 1.0), far))
    }

    /// 1 in full day, 0 at night, linear across sunrise and sunset [hypothesis].
    pub fn day_factor(&self, hour: f32) -> f32 {
        let h = hour.rem_euclid(24.0);
        let ramp = |a: f32, b: f32| if b > a { ((h - a) / (b - a)).clamp(0.0, 1.0) } else { (h >= a) as u8 as f32 };
        (ramp(self.sunrise.0, self.sunrise.1) - ramp(self.sunset.0, self.sunset.1)).clamp(0.0, 1.0)
    }

    /// Unit vector towards the sun (x east, y north, z up): it rises due east at sunrise
    /// begin and sets due west at sunset end along a path `south` radians south of the
    /// east-west line, below the horizon at night at the night's own rate [hypothesis fitted
    /// to screenshots at Goodsprings with south = 9°: NVForever `sky::sun_direction`].
    pub fn sun_direction(&self, hour: f32, south: f32) -> [f32; 3] {
        use std::f32::consts::PI;
        let (rise, set) = (self.sunrise.0, self.sunset.1);
        let day = (set - rise).clamp(1e-3, 24.0 - 1e-3);
        let t = (hour - rise).rem_euclid(24.0);
        let theta = if t <= day { PI * t / day } else { PI + PI * (t - day) / (24.0 - day) };
        let (s, co) = theta.sin_cos();
        let k = -south.tan();
        let n = (co * co + k * k + s * s).sqrt();
        [co / n, k / n, s / n]
    }
}

impl SkyWeather {
    /// A colour type at `hour`, display RGB in 0..1, blended on the stored bytes [observed:
    /// NVForever world.md §6 "High noon"].
    pub fn color(&self, sky: &SkyData, ty: usize, hour: f32) -> [f32; 3] {
        blend(&self.colors[ty], sky.keys_at(hour, self.six_times))
    }

    pub fn cloud_color(&self, sky: &SkyData, layer: usize, hour: f32) -> [f32; 3] {
        blend(&self.cloud_colors[layer], sky.keys_at(hour, self.six_times))
    }

    /// The grade at `hour`, blended between the two times' adapted grades.
    pub fn grade(&self, sky: &SkyData, hour: f32) -> Grade {
        let [(k0, w0), (k1, w1)] = sky.keys_at(hour, self.six_times);
        self.grades[k0].lerp(&self.grades[k1], if w0 + w1 > 0.0 { w1 / (w0 + w1) } else { 0.0 })
    }
}

fn blend(set: &[[u8; 3]; TIMES], keys: [(usize, f32); 2]) -> [f32; 3] {
    let mut out = [0f32; 3];
    for (k, w) in keys {
        for (i, o) in out.iter_mut().enumerate() {
            *o += w * set[k][i] as f32 / 255.0;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SkyData {
        let mut w = SkyWeather {
            id: 0x0001_0000,
            transition: 30.0,
            name: "Test".into(),
            night_only: false,
            colors: [[[0; 3]; TIMES]; COLOR_TYPES],
            six_times: true,
            cloud_textures: [None, None, None, Some("abc.dds".into())],
            cloud_colors: [[[7; 3]; TIMES]; 4],
            grades: [Grade::default(); TIMES],
            fog: [1200.0, 40000.0, 600.0, 20000.0],
        };
        w.colors[SKY_UPPER][DAY] = [50, 71, 135];
        w.colors[SKY_UPPER][HIGH_NOON] = [72, 91, 159];
        w.grades[DAY].tint = [1.0, 0.74, 0.05];
        w.grades[DAY].tint_amount = 0.39;
        SkyData { sunrise: (6.0, 8.0), sunset: (18.0, 20.0), sun_texture: Some("sun.dds".into()), weathers: vec![w], climate: Vec::new() }
    }

    #[test]
    fn a_weathers_fog_shows_when_it_closes_within_the_drawn_reach() {
        let mut sky = sample();
        sky.sunrise = (6.0, 8.0);
        sky.sunset = (18.0, 20.0);
        let base = (9000.0, 30000.0);
        let mut w = sky.weathers[0].clone();
        // Sierra Madre's: as the weather has it, day and night.
        w.fog = [256.0, 4096.0, 512.0, 4096.0];
        assert_eq!(sky.fog_at(&w, 12.0, base), Some((256.0, 4096.0)));
        assert_eq!(sky.fog_at(&w, 0.0, base), Some((512.0, 4096.0)));
        // The Mojave's clear sky reaches past what is drawn: the drawing's own fog.
        w.fog = [-10.0, 200000.0, -10.0, 200000.0];
        assert_eq!(sky.fog_at(&w, 12.0, base), Some(base));
        // None cooked: none.
        w.fog = [0.0; 4];
        assert_eq!(sky.fog_at(&w, 12.0, base), None);
    }

    #[test]
    fn text_round_trip() {
        let s = sample();
        assert_eq!(SkyData::read(&s.write()).unwrap(), s);
    }

    #[test]
    fn noon_uses_high_noon_column() {
        let s = sample();
        let w = &s.weathers[0];
        let noon = w.color(&s, SKY_UPPER, 12.0);
        assert!((noon[0] - 72.0 / 255.0).abs() < 1e-5);
        let ten = w.color(&s, SKY_UPPER, 10.0);
        assert!((ten[0] - (50.0 + 22.0 * 0.5) / 255.0).abs() < 1e-5);
    }

    #[test]
    fn identity_grade_is_identity() {
        let a = Grade::default().affine();
        let m = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
        for i in 0..12 {
            assert!((a[i] - m[i]).abs() < 1e-6, "{i}: {}", a[i]);
        }
    }

    #[test]
    fn affine_matches_steps() {
        let g = Grade { saturation: 1.1, contrast_avg_lum: 0.2, contrast: 1.1, brightness: 1.3, tint: [0.99, 0.66, 0.03], tint_amount: 0.39 };
        let c = [0.4f32, 0.5, 0.6];
        let lum = |c: [f32; 3]| 0.2125 * c[0] + 0.7154 * c[1] + 0.0721 * c[2];
        let l = lum(c);
        let s: [f32; 3] = std::array::from_fn(|i| l + g.saturation * (c[i] - l));
        let l2 = lum(s);
        let t: [f32; 3] = std::array::from_fn(|i| s[i] * (1.0 - g.tint_amount) + g.tint_amount * l2 * g.tint[i]);
        let want: [f32; 3] = std::array::from_fn(|i| (t[i] * g.brightness - g.contrast_avg_lum) * g.contrast + g.contrast_avg_lum);
        let a = g.affine();
        for r in 0..3 {
            let got = a[r * 3] * c[0] + a[r * 3 + 1] * c[1] + a[r * 3 + 2] * c[2] + a[9 + r];
            assert!((got - want[r]).abs() < 1e-5, "{r}: {got} vs {}", want[r]);
        }
    }

    #[test]
    fn night_weather_at_night() {
        let mut s = sample();
        let mut n = s.weathers[0].clone();
        n.name = "Night".into();
        n.night_only = true;
        s.weathers.insert(0, n);
        assert_eq!(s.weather_at(23.0).unwrap().name, "Night");
        assert_eq!(s.weather_at(3.0).unwrap().name, "Night");
        assert_eq!(s.weather_at(10.0).unwrap().name, "Test");
        assert_eq!(s.weather_at(4.5).unwrap().name, "Test");
    }
}
