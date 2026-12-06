//! Climate (CLMT), weather (WTHR), image space (IMGS) and image space adapter (IMAD) records,
//! read from their raw subrecords. Layouts and meanings follow NVForever's clean-room notes
//! (`nvforever/docs/spec-notes/world.md` §6, `schemas/fnv/sky.json`, after xEdit's
//! wbDefinitionsFNV.pas); the tags there say what is documented and what is a hypothesis.

use crate::RecordData;

fn f32_at(d: &[u8], i: usize) -> Option<f32> {
    d.get(i..i + 4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn u32_at(d: &[u8], i: usize) -> Option<u32> {
    d.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// A zero-terminated texture path as an archive path (`textures\...`), lower case.
pub fn texture_path(raw: &[u8]) -> Option<String> {
    let text: String = raw.split(|&b| b == 0).next()?.iter().map(|&b| (b as char).to_ascii_lowercase()).collect();
    let text = text.replace('/', "\\");
    let text = text.trim_start_matches('\\');
    if text.is_empty() {
        return None;
    }
    Some(if text.starts_with("textures\\") { text.to_string() } else { format!("textures\\{text}") })
}

/// WRLD → (climate CNAM, image space INAM), global FormIDs.
pub fn world_sky(r: &RecordData, remap: &dyn Fn(u32) -> u32) -> (Option<u32>, Option<u32>) {
    let id = |sig: &[u8; 4]| r.find(sig).and_then(|d| u32_at(&d, 0)).filter(|&v| v != 0).map(remap);
    (id(b"CNAM"), id(b"INAM"))
}

/// One CLMT WLST entry: weather, chance, gating global (0 for none).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WeatherChoice {
    pub weather: u32,
    pub chance: i32,
    pub global: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Climate {
    pub weathers: Vec<WeatherChoice>,
    /// FNAM: the sun's texture.
    pub sun_texture: Option<String>,
    /// TNAM sunrise begin/end and sunset begin/end, hours (stored in 10-minute units).
    pub sunrise: (f32, f32),
    pub sunset: (f32, f32),
}

pub fn climate(r: &RecordData, remap: &dyn Fn(u32) -> u32) -> Option<Climate> {
    if &r.header.sig != b"CLMT" {
        return None;
    }
    let mut c = Climate::default();
    if let Some(w) = r.find(b"WLST") {
        for e in w.chunks_exact(12) {
            let weather = u32_at(e, 0)?;
            let global = u32_at(e, 8)?;
            c.weathers.push(WeatherChoice {
                weather: remap(weather),
                chance: u32_at(e, 4)? as i32,
                global: if global == 0 { 0 } else { remap(global) },
            });
        }
    }
    c.sun_texture = r.find(b"FNAM").and_then(|d| texture_path(&d));
    let t = r.find(b"TNAM").filter(|t| t.len() >= 4)?;
    let h = |b: u8| b as f32 / 6.0;
    c.sunrise = (h(t[0]), h(t[1]));
    c.sunset = (h(t[2]), h(t[3]));
    Some(c)
}

/// Weather colour types in NAM0 order [documented].
pub const SKY_UPPER: usize = 0;
pub const FOG: usize = 1;
pub const AMBIENT: usize = 3;
pub const SUNLIGHT: usize = 4;
pub const SUN: usize = 5;
pub const STARS: usize = 6;
pub const SKY_LOWER: usize = 7;
pub const HORIZON: usize = 8;
pub const COLOR_TYPES: usize = 10;

/// Times of day in a colour set: sunrise, day, sunset, night, high noon, midnight.
pub const TIMES: usize = 6;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Weather {
    pub edid: Option<String>,
    /// `colors[type][time]`, RGB bytes; four-time weathers copy day and night into high noon
    /// and midnight.
    pub colors: [[[u8; 3]; TIMES]; COLOR_TYPES],
    /// Whether NAM0 stores the high-noon and midnight columns.
    pub six_times: bool,
    /// FNAM: day near, day far, night near, night far, day power, night power.
    pub fog: [f32; 6],
    /// DNAM, CNAM, ANAM, BNAM: cloud layers 0-3.
    pub cloud_textures: [Option<String>; 4],
    /// PNAM `cloud_colors[layer][time]`.
    pub cloud_colors: [[[u8; 3]; TIMES]; 4],
    /// `\0IAD`..`\5IAD`: the image space adapter per time of day (0 for none).
    pub adapters: [u32; TIMES],
}

/// Splits a time-major colour list (RGBA bytes, `groups` groups of 4 or 6 times).
fn color_groups<const G: usize>(d: &[u8]) -> Option<([[[u8; 3]; TIMES]; G], bool)> {
    let n = d.len() / 4;
    if n == 0 || n % G != 0 {
        return None;
    }
    let times = n / G;
    if times != 4 && times != 6 {
        return None;
    }
    let mut out = [[[0u8; 3]; TIMES]; G];
    for (g, group) in out.iter_mut().enumerate() {
        for (t, slot) in group.iter_mut().enumerate() {
            let src = if t < times { t } else { t - 3 }; // high noon ← day, midnight ← night
            let o = (g * times + src) * 4;
            *slot = [d[o], d[o + 1], d[o + 2]];
        }
    }
    Some((out, times == 6))
}

pub fn weather(r: &RecordData, remap: &dyn Fn(u32) -> u32) -> Option<Weather> {
    if &r.header.sig != b"WTHR" {
        return None;
    }
    let mut w = Weather { edid: r.edid(), ..Default::default() };
    let (colors, six) = color_groups::<COLOR_TYPES>(&r.find(b"NAM0")?)?;
    w.colors = colors;
    w.six_times = six;
    if let Some(f) = r.find(b"FNAM") {
        for (i, v) in w.fog.iter_mut().enumerate() {
            *v = f32_at(&f, i * 4).unwrap_or(0.0);
        }
    }
    for (i, sig) in [b"DNAM", b"CNAM", b"ANAM", b"BNAM"].iter().enumerate() {
        w.cloud_textures[i] = r.find(sig).and_then(|d| texture_path(&d));
    }
    if let Some((clouds, _)) = r.find(b"PNAM").and_then(|d| color_groups::<4>(&d)) {
        w.cloud_colors = clouds;
    }
    let _ = r.visit(|sig, d| {
        if sig[1..] == *b"IAD" && (sig[0] as usize) < TIMES {
            w.adapters[sig[0] as usize] = u32_at(d, 0).filter(|&v| v != 0).map_or(0, remap);
        }
    });
    Some(w)
}

/// An image space's cinematic grade [documented: field names, xEdit IMGS DNAM].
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

/// IMGS DNAM's cinematic block: byte 100 of a 152-byte DNAM, byte 96 of the 148- and
/// 132-byte ones [observed: NVForever world.md §6].
pub fn image_space(r: &RecordData) -> Option<Grade> {
    if &r.header.sig != b"IMGS" {
        return None;
    }
    let d = r.find(b"DNAM")?;
    let base = if d.len() >= 152 { 100 } else { 96 };
    let at = |i: usize| f32_at(&d, base + 4 * i);
    Some(Grade {
        saturation: at(0)?,
        contrast_avg_lum: at(1)?,
        contrast: at(2)?,
        brightness: at(3)?,
        tint: [at(4)?, at(5)?, at(6)?],
        tint_amount: at(7)?,
    })
}

/// Value × mult + add.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MultAdd {
    pub mult: f32,
    pub add: f32,
}

impl MultAdd {
    pub fn apply(&self, v: f32) -> f32 {
        v * self.mult + self.add
    }
}

/// An IMAD's cinematic tracks at their first key (time 0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Adapter {
    pub saturation: MultAdd,
    pub contrast_avg_lum: MultAdd,
    pub contrast: MultAdd,
    pub brightness: MultAdd,
    /// TNAM's first key: RGB and alpha (the amount).
    pub tint: Option<([f32; 3], f32)>,
}

/// Tracks 0x11-0x14 (adds at +0x40), each a list of (time, value); read in the IMGS order,
/// 0x12 = contrast average luminance, 0x13 = contrast [hypothesis, NVForever world.md §6].
pub fn adapter(r: &RecordData) -> Option<Adapter> {
    if &r.header.sig != b"IMAD" {
        return None;
    }
    let first = |sig: [u8; 4], default: f32| r.find(&sig).and_then(|d| f32_at(&d, 4)).unwrap_or(default);
    let pair = |i: u8| MultAdd { mult: first([i, b'I', b'A', b'D'], 1.0), add: first([i + 0x40, b'I', b'A', b'D'], 0.0) };
    let tint = r.find(b"TNAM").filter(|d| d.len() >= 20).map(|d| {
        ([f32_at(&d, 4).unwrap(), f32_at(&d, 8).unwrap(), f32_at(&d, 12).unwrap()], f32_at(&d, 16).unwrap())
    });
    Some(Adapter { saturation: pair(0x11), contrast_avg_lum: pair(0x12), contrast: pair(0x13), brightness: pair(0x14), tint })
}

impl Grade {
    /// This grade with an adapter: each value × mult + add; the adapter's tint is one more
    /// tint beside the grade's own, colours averaged by their amounts, the larger amount kept
    /// [documented: GECK wiki "ImageSpace Modifiers"; hypothesis that a weather's adapter is
    /// one of them, NVForever world.md §6 "Adapter tint"].
    pub fn adapt(&self, a: &Adapter) -> Grade {
        let (tint, tint_amount) = match a.tint {
            None => (self.tint, self.tint_amount),
            Some((c, alpha)) => {
                let (wb, wa) = (self.tint_amount.max(0.0), alpha.max(0.0));
                if wb + wa > 0.0 {
                    (std::array::from_fn(|i| (self.tint[i] * wb + c[i] * wa) / (wb + wa)), wb.max(wa))
                } else {
                    (self.tint, 0.0)
                }
            }
        };
        Grade {
            saturation: a.saturation.apply(self.saturation),
            contrast_avg_lum: a.contrast_avg_lum.apply(self.contrast_avg_lum),
            contrast: a.contrast.apply(self.contrast),
            brightness: a.brightness.apply(self.brightness),
            tint,
            tint_amount,
        }
    }
}

/// WRLD → (default water height from DNAM bytes 4..8, water type NAM2).
pub fn world_water(r: &RecordData, remap: &dyn Fn(u32) -> u32) -> (Option<f32>, Option<u32>) {
    let height = r.find(b"DNAM").and_then(|d| f32_at(&d, 4));
    let ty = r.find(b"NAM2").and_then(|d| u32_at(&d, 0)).filter(|&v| v != 0).map(remap);
    (height, ty)
}

/// CELL → its own water type (XCWT), if any.
pub fn cell_water_type(r: &RecordData, remap: &dyn Fn(u32) -> u32) -> Option<u32> {
    r.find(b"XCWT").and_then(|d| u32_at(&d, 0)).filter(|&v| v != 0).map(remap)
}

/// A water type's look (WATR) [documented: field names, xEdit; offsets checked against
/// NVCleanWater's DNAM, whose colours sit at bytes 40, 44 and 48].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaterType {
    pub edid: Option<String>,
    /// NNAM noise texture as an archive path.
    pub noise_texture: Option<String>,
    /// ANAM 0-255.
    pub opacity: u8,
    /// FNAM bit 1.
    pub reflective: bool,
    pub sun_power: f32,
    pub reflectivity: f32,
    pub fresnel: f32,
    /// Above-water fog near, far, amount.
    pub fog: [f32; 3],
    pub shallow: [u8; 3],
    pub deep: [u8; 3],
    pub reflection: [u8; 3],
    pub shininess: f32,
    pub noise_uv_scale: f32,
    /// Noise layers: wind direction (degrees) and speed.
    pub wind_direction: [f32; 3],
    pub wind_speed: [f32; 3],
}

pub fn water_type(r: &RecordData) -> Option<WaterType> {
    if &r.header.sig != b"WATR" {
        return None;
    }
    let mut w = WaterType { edid: r.edid(), opacity: 255, ..Default::default() };
    w.noise_texture = r.find(b"NNAM").and_then(|d| {
        let p = texture_path(&d)?;
        // Some paths start with `Data\`: "textures\data\textures\..." after the prefix rule.
        Some(match p.find(r"data\textures\") {
            Some(i) => p[i + 5..].to_string(),
            None => p,
        })
    });
    w.opacity = r.find(b"ANAM").and_then(|d| d.first().copied()).unwrap_or(255);
    w.reflective = r.find(b"FNAM").and_then(|d| d.first().copied()).is_some_and(|f| f & 2 != 0);
    if let Some(d) = r.find(b"DNAM") {
        let f = |o: usize| f32_at(&d, o).unwrap_or(0.0);
        let c = |o: usize| d.get(o..o + 3).map_or([0; 3], |b| [b[0], b[1], b[2]]);
        w.sun_power = f(16);
        w.reflectivity = f(20);
        w.fresnel = f(24);
        w.fog = [f(32), f(36), f(132)];
        w.shallow = c(40);
        w.deep = c(44);
        w.reflection = c(48);
        w.wind_direction = [f(100), f(104), f(108)];
        w.wind_speed = [f(112), f(116), f(120)];
        w.noise_uv_scale = f(136);
        w.shininess = f(156);
    }
    Some(w)
}

/// CELL → its image space (XCIM), if any.
pub fn cell_image_space(r: &RecordData, remap: &dyn Fn(u32) -> u32) -> Option<u32> {
    r.find(b"XCIM").and_then(|d| u32_at(&d, 0)).filter(|&v| v != 0).map(remap)
}
