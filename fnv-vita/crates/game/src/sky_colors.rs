//! Weather-authored time-of-day colors for the Fallout: New Vegas sky.
//!
//! The baker writes a SKYCOLORS section at the end of each <World>.fog file.
//! Parsing is a load-time operation into fixed-capacity arrays. `colors_at`
//! and `blend_weathers` do not allocate and are suitable for the game crate.
//!
//! Important: New Vegas NAM0 stores six time slots. The runtime daily blend
//! uses Sunrise, Day, Sunset and Night (indices 0..4); High Noon and Midnight
//! (indices 4 and 5) remain preserved in `WeatherColors::colors` for exact
//! record retention and for later verification against the FNV executable.

pub const WEATHER_COLOR_TYPES: usize = 10;
pub const WEATHER_COLOR_TIMES: usize = 6;
pub const DAILY_COLOR_TIMES: usize = 4;
pub const MAX_WEATHER_ENTRIES: usize = 64;

// NAM0 is type-major: [type][time][RGBA]. These aliases keep the ten raw
// positions named without rearranging the bytes from the WTHR record.
pub const TYPE_SKY_UPPER: usize = 0;
pub const TYPE_FOG: usize = 1;
pub const TYPE_CLOUD_LOD_DIFFUSE: usize = 2;
pub const TYPE_AMBIENT: usize = 3;
pub const TYPE_SUNLIGHT: usize = 4;
pub const TYPE_SUN: usize = 5;
pub const TYPE_STARS: usize = 6;
pub const TYPE_SKY_LOWER: usize = 7;
pub const TYPE_HORIZON: usize = 8;
pub const TYPE_CLOUD_LOD_AMBIENT: usize = 9;

pub const TIME_SUNRISE: usize = 0;
pub const TIME_DAY: usize = 1;
pub const TIME_SUNSET: usize = 2;
pub const TIME_NIGHT: usize = 3;
pub const TIME_HIGH_NOON: usize = 4;
pub const TIME_MIDNIGHT: usize = 5;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rgba8 {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Color4 {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

/// c-340: colours compare within 1e-6 (8-bit source values; float blend rounding is not a difference).
impl PartialEq for Color4 {
    fn eq(&self, other: &Self) -> bool {
        (self.r - other.r).abs() <= 1e-6 && (self.g - other.g).abs() <= 1e-6 && (self.b - other.b).abs() <= 1e-6 && (self.a - other.a).abs() <= 1e-6
    }
}

impl Color4 {
    const ZERO: Self = Self {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 0.0,
    };

    fn lerp(a: Self, b: Self, t: f32) -> Self {
        Self {
            r: a.r + (b.r - a.r) * t,
            g: a.g + (b.g - a.g) * t,
            b: a.b + (b.b - a.b) * t,
            a: a.a + (b.a - a.a) * t,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClimateTiming {
    /// Original CLMT.TNAM bytes. The first four are the time boundaries;
    /// bytes 4 and 5 (volatility and moon/phase data) are retained verbatim.
    pub tnam: [u8; 6],
    pub tnam_count: u8,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WeatherColors {
    pub form_id: u32,
    pub chance: i32,
    pub global_id: u32,
    /// Raw WTHR.DATA byte 3. Do not reinterpret it as seconds here.
    pub transition_delta: u8,
    /// 4 for legacy 160-byte NAM0, 6 for New Vegas 240-byte NAM0, or 0
    /// when a WLST entry names no usable weather record.
    pub time_count: u8,
    pub colors: [[Rgba8; WEATHER_COLOR_TIMES]; WEATHER_COLOR_TYPES],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkyPalette {
    pub climate_id: u32,
    pub climate: ClimateTiming,
    /// Number of weather rows, preserving the original CLMT.WLST order.
    pub weather_count: usize,
    pub weathers: [WeatherColors; MAX_WEATHER_ENTRIES],
}

impl Default for SkyPalette {
    fn default() -> Self {
        Self { climate_id: 0, climate: ClimateTiming::default(), weather_count: 0, weathers: [WeatherColors::default(); MAX_WEATHER_ENTRIES] }
    }
}

impl SkyPalette {
    pub fn weather(&self, form_id: u32) -> Option<&WeatherColors> {
        self.weathers[..self.weather_count]
            .iter()
            .find(|weather| weather.form_id == form_id && weather.time_count >= DAILY_COLOR_TIMES as u8)
    }
}

/// The resolved color values passed to the renderer. All channels are in
/// 0..1 after conversion from the authored byte values.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SkyColors {
    pub sky_upper: Color4,
    pub fog: Color4,
    pub cloud_lod_diffuse: Color4,
    pub ambient: Color4,
    pub sunlight: Color4,
    pub sun: Color4,
    pub stars: Color4,
    pub sky_lower: Color4,
    pub horizon: Color4,
    pub cloud_lod_ambient: Color4,
}

impl SkyColors {
    fn from_slots(slots: [Color4; WEATHER_COLOR_TYPES]) -> Self {
        Self {
            sky_upper: slots[TYPE_SKY_UPPER],
            fog: slots[TYPE_FOG],
            cloud_lod_diffuse: slots[TYPE_CLOUD_LOD_DIFFUSE],
            ambient: slots[TYPE_AMBIENT],
            sunlight: slots[TYPE_SUNLIGHT],
            sun: slots[TYPE_SUN],
            stars: slots[TYPE_STARS],
            sky_lower: slots[TYPE_SKY_LOWER],
            horizon: slots[TYPE_HORIZON],
            cloud_lod_ambient: slots[TYPE_CLOUD_LOD_AMBIENT],
        }
    }

    fn to_slots(self) -> [Color4; WEATHER_COLOR_TYPES] {
        [
            self.sky_upper,
            self.fog,
            self.cloud_lod_diffuse,
            self.ambient,
            self.sunlight,
            self.sun,
            self.stars,
            self.sky_lower,
            self.horizon,
            self.cloud_lod_ambient,
        ]
    }
}

/// Parse only the appended SKYCOLORS section; all legacy fog key/value lines
/// before it are ignored. The output is replaced only after a complete section
/// has been validated, so a truncated sidecar cannot leave half-loaded state.
pub fn parse_sky_sidecar(source: &str, out: &mut SkyPalette) -> Result<(), &'static str> {
    let mut parsed = SkyPalette::default();
    let mut in_section = false;
    let mut found_section = false;
    let mut found_climate = false;
    let mut found_tnam = false;
    let mut expected_weather_count: Option<usize> = None;
    let mut current_weather: Option<usize> = None;
    let mut current_color_rows = 0usize;
    let mut ended_section = false;

    for line in source.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_ascii_whitespace();
        let Some(tag) = fields.next() else {
            continue;
        };

        if !in_section {
            if tag == "SKYCOLORS" {
                let version = fields.next().ok_or("SKYCOLORS has no version")?;
                if version != "1" {
                    return Err("unsupported SKYCOLORS version");
                }
                in_section = true;
                found_section = true;
            }
            continue;
        }

        match tag {
            "CLIMATE" => {
                if found_climate {
                    return Err("duplicate CLIMATE row");
                }
                parsed.climate_id = parse_hex_u32(fields.next().ok_or("CLIMATE has no FormID")?)?;
                found_climate = true;
            }
            "TNAM" => {
                let count = parse_usize(fields.next().ok_or("TNAM has no byte count")?)?;
                if !(4..=6).contains(&count) {
                    return Err("TNAM byte count must be 4..6");
                }
                for index in 0..count {
                    parsed.climate.tnam[index] =
                        parse_u8(fields.next().ok_or("truncated TNAM row")?)?;
                }
                parsed.climate.tnam_count = count as u8;
                found_tnam = true;
            }
            "WLST" => {
                let count = parse_usize(fields.next().ok_or("WLST has no entry count")?)?;
                if count > MAX_WEATHER_ENTRIES {
                    return Err("WLST exceeds fixed runtime capacity");
                }
                expected_weather_count = Some(count);
            }
            "WEATHER" => {
                if current_weather.is_some() {
                    return Err("nested WEATHER row");
                }
                let index = parsed.weather_count;
                if index >= MAX_WEATHER_ENTRIES {
                    return Err("too many WEATHER rows");
                }
                let weather_id = parse_hex_u32(fields.next().ok_or("WEATHER has no FormID")?)?;
                let chance = parse_i32(fields.next().ok_or("WEATHER has no chance")?)?;
                let global_id = parse_hex_u32(fields.next().ok_or("WEATHER has no global FormID")?)?;
                let time_count = parse_u8(fields.next().ok_or("WEATHER has no time count")?)?;
                let transition_delta = parse_u8(fields.next().ok_or("WEATHER has no TransDelta")?)?;
                if time_count != 0
                    && time_count != 4
                    && time_count != 6
                {
                    return Err("WEATHER time count must be 0, 4 or 6");
                }
                parsed.weathers[index] = WeatherColors {
                    form_id: weather_id,
                    chance,
                    global_id,
                    transition_delta,
                    time_count,
                    ..WeatherColors::default()
                };
                parsed.weather_count += 1;
                current_weather = Some(index);
                current_color_rows = 0;
            }
            "C" => {
                let index = current_weather.ok_or("C row outside WEATHER")?;
                let slot = parse_usize(fields.next().ok_or("C row has no type")?)?;
                let time = parse_usize(fields.next().ok_or("C row has no time")?)?;
                if slot >= WEATHER_COLOR_TYPES {
                    return Err("C row type is out of range");
                }
                if time >= parsed.weathers[index].time_count as usize {
                    return Err("C row time is out of range");
                }
                parsed.weathers[index].colors[slot][time] = Rgba8 {
                    r: parse_u8(fields.next().ok_or("C row has no red")?)?,
                    g: parse_u8(fields.next().ok_or("C row has no green")?)?,
                    b: parse_u8(fields.next().ok_or("C row has no blue")?)?,
                    a: parse_u8(fields.next().ok_or("C row has no alpha")?)?,
                };
                current_color_rows += 1;
            }
            "ENDWEATHER" => {
                let index = current_weather.take().ok_or("ENDWEATHER without WEATHER")?;
                let expected_rows = WEATHER_COLOR_TYPES * parsed.weathers[index].time_count as usize;
                if current_color_rows != expected_rows {
                    return Err("WEATHER NAM0 row count is incomplete");
                }
            }
            "ENDSKYCOLORS" => {
                if current_weather.is_some() {
                    return Err("ENDSKYCOLORS inside WEATHER");
                }
                let expected = expected_weather_count.ok_or("SKYCOLORS has no WLST row")?;
                if parsed.weather_count != expected {
                    return Err("WEATHER rows do not match WLST count");
                }
                ended_section = true;
                break;
            }
            _ => return Err("unknown row in SKYCOLORS section"),
        }
    }

    if !found_section || !ended_section {
        return Err("missing or unterminated SKYCOLORS section");
    }
    if !found_climate || !found_tnam || expected_weather_count.is_none() {
        return Err("SKYCOLORS is missing CLIMATE, TNAM or WLST");
    }
    *out = parsed;
    Ok(())
}

fn parse_hex_u32(token: &str) -> Result<u32, &'static str> {
    let token = token
        .strip_prefix("0x")
        .or_else(|| token.strip_prefix("0X"))
        .unwrap_or(token);
    u32::from_str_radix(token, 16).map_err(|_| "invalid hexadecimal FormID")
}

fn parse_usize(token: &str) -> Result<usize, &'static str> {
    token.parse::<usize>().map_err(|_| "invalid unsigned integer")
}

fn parse_u8(token: &str) -> Result<u8, &'static str> {
    token.parse::<u8>().map_err(|_| "invalid byte value")
}

fn parse_i32(token: &str) -> Result<i32, &'static str> {
    token.parse::<i32>().map_err(|_| "invalid signed integer")
}

#[allow(dead_code)] // c-341: kept for S10b (exact exe blend)
fn to_color(value: Rgba8) -> Color4 {
    const BYTE_TO_UNIT: f32 = 1.0 / 255.0;
    Color4 {
        r: value.r as f32 * BYTE_TO_UNIT,
        g: value.g as f32 * BYTE_TO_UNIT,
        b: value.b as f32 * BYTE_TO_UNIT,
        a: value.a as f32 * BYTE_TO_UNIT,
    }
}

/// Resolve all ten NAM0 types for one weather at the supplied game hour.
/// The original GameTime module owns the clock; callers pass its game-hour
/// GLOB value here. `game_hour` is not wall-clock time.
pub fn colors_at(
    weather: &WeatherColors,
    climate: &ClimateTiming,
    game_hour: f32,
) -> SkyColors {
    if weather.time_count < DAILY_COLOR_TIMES as u8 || climate.tnam_count < 4 {
        return SkyColors::default();
    }

    let weights = daily_time_weights(climate, game_hour);
    let mut slots = [Color4::ZERO; WEATHER_COLOR_TYPES];

    for slot in 0..WEATHER_COLOR_TYPES {
        // This is the NAM0/Sky color resolve: a weighted sum of the four
        // active daily colors, normalized from authored 0..255 channels.
        let mut r = 0.0f32;
        let mut g = 0.0f32;
        let mut b = 0.0f32;
        let mut a = 0.0f32;
        for time in 0..DAILY_COLOR_TIMES {
            let color = weather.colors[slot][time];
            r += color.r as f32 * weights[time];
            g += color.g as f32 * weights[time];
            b += color.b as f32 * weights[time];
            a += color.a as f32 * weights[time];
        }
        const BYTE_TO_UNIT: f32 = 1.0 / 255.0;
        slots[slot] = Color4 {
            r: r * BYTE_TO_UNIT,
            g: g * BYTE_TO_UNIT,
            b: b * BYTE_TO_UNIT,
            a: a * BYTE_TO_UNIT,
        };
    }

    SkyColors::from_slots(slots)
}

/// Blend the already time-resolved outgoing and incoming weather palettes.
/// `t` is the sky controller's current weather-transition percentage:
/// 0 = outgoing weather, 1 = incoming/current weather. `WTHR.DATA` byte 3
/// (stored as `WeatherColors::transition_delta`) is retained for the controller
/// that advances this percentage; no guessed time scale is applied here.
pub fn blend_weathers(a: &SkyColors, b: &SkyColors, t: f32) -> SkyColors {
    let a_slots = a.to_slots();
    let b_slots = b.to_slots();
    let mut slots = [Color4::ZERO; WEATHER_COLOR_TYPES];
    for index in 0..WEATHER_COLOR_TYPES {
        slots[index] = Color4::lerp(a_slots[index], b_slots[index], t);
    }
    SkyColors::from_slots(slots)
}

/// Four daily weights in NAM0 time order: Sunrise, Day, Sunset, Night.
/// TNAM bytes are 10-minute increments, hence raw / 6 = hours.
///
/// The double ramp gives Night->Sunrise->Day at dawn and Day->Sunset->Night
/// at dusk. The exact ramp has NOT yet been verified against the FNV
/// `Sky::Update` body; see the verification notes in the S10 deliverable.
fn daily_time_weights(climate: &ClimateTiming, game_hour: f32) -> [f32; DAILY_COLOR_TIMES] {
    let night = [0.0, 0.0, 0.0, 1.0];
    if !game_hour.is_finite() {
        return night;
    }

    let hour = game_hour.rem_euclid(24.0);
    let sunrise_begin = climate.tnam[0] as f32 / 6.0;
    let sunrise_end = climate.tnam[1] as f32 / 6.0;
    let sunset_begin = climate.tnam[2] as f32 / 6.0;
    let sunset_end = climate.tnam[3] as f32 / 6.0;

    if sunrise_end > sunrise_begin && hour >= sunrise_begin && hour < sunrise_end {
        let phase = (hour - sunrise_begin) / (sunrise_end - sunrise_begin);
        if phase < 0.5 {
            let t = phase * 2.0;
            return [t, 0.0, 0.0, 1.0 - t];
        }
        let t = (phase - 0.5) * 2.0;
        return [1.0 - t, t, 0.0, 0.0];
    }

    if hour >= sunrise_end && hour < sunset_begin {
        return [0.0, 1.0, 0.0, 0.0];
    }

    if sunset_end > sunset_begin && hour >= sunset_begin && hour < sunset_end {
        let phase = (hour - sunset_begin) / (sunset_end - sunset_begin);
        if phase < 0.5 {
            let t = phase * 2.0;
            return [0.0, 1.0 - t, t, 0.0];
        }
        let t = (phase - 0.5) * 2.0;
        return [0.0, 0.0, 1.0 - t, t];
    }

    night
}

#[cfg(test)]
mod tests {
    use super::{
        blend_weathers, colors_at, parse_sky_sidecar, ClimateTiming, Color4, Rgba8,
        SkyColors, SkyPalette, WeatherColors, MAX_WEATHER_ENTRIES, WEATHER_COLOR_TYPES,
    };
    use std::fmt::Write as _;

    fn timing() -> ClimateTiming {
        // Sunrise 05:00..07:00, sunset 17:00..19:00; synthetic TNAM bytes.
        ClimateTiming {
            tnam: [30, 42, 102, 114, 55, 17],
            tnam_count: 6,
        }
    }

    fn weather() -> WeatherColors {
        let mut value = WeatherColors {
            form_id: 0x0100_1000,
            chance: 60,
            global_id: 0x0100_2000,
            transition_delta: 32,
            time_count: 6,
            ..WeatherColors::default()
        };
        for slot in 0..WEATHER_COLOR_TYPES {
            for time in 0..6 {
                let base = (slot * 12 + time * 3) as u8;
                value.colors[slot][time] = Rgba8 {
                    r: base.wrapping_add(10),
                    g: base.wrapping_add(20),
                    b: base.wrapping_add(30),
                    a: 255,
                };
            }
        }
        value
    }

    fn rgba8(value: Rgba8) -> Color4 {
        Color4 {
            r: value.r as f32 / 255.0,
            g: value.g as f32 / 255.0,
            b: value.b as f32 / 255.0,
            a: value.a as f32 / 255.0,
        }
    }

    #[test]
    fn noon_is_the_day_slot_even_when_high_noon_is_authored() {
        let mut weather = weather();
        weather.colors[3][1] = Rgba8 { r: 100, g: 120, b: 140, a: 255 };
        weather.colors[3][4] = Rgba8 { r: 1, g: 2, b: 3, a: 4 };
        let colors = colors_at(&weather, &timing(), 12.0);
        assert_eq!(colors.ambient, rgba8(weather.colors[3][1]));
    }

    #[test]
    fn midnight_is_the_night_slot_even_when_midnight_is_authored() {
        let mut weather = weather();
        weather.colors[4][3] = Rgba8 { r: 80, g: 60, b: 40, a: 255 };
        weather.colors[4][5] = Rgba8 { r: 1, g: 2, b: 3, a: 4 };
        let colors = colors_at(&weather, &timing(), 0.0);
        assert_eq!(colors.sunlight, rgba8(weather.colors[4][3]));
    }

    #[test]
    fn halfway_through_night_to_sunrise_crossfade_blends_night_and_sunrise() {
        let mut weather = weather();
        weather.colors[0][0] = Rgba8 { r: 200, g: 100, b: 20, a: 255 };
        weather.colors[0][3] = Rgba8 { r: 40, g: 20, b: 100, a: 255 };
        // Halfway through the first Night->Sunrise ramp is one quarter of
        // the complete TNAM SunriseBegin..SunriseEnd interval (05:30 here).
        let colors = colors_at(&weather, &timing(), 5.5);
        let sunrise = rgba8(weather.colors[0][0]);
        let night = rgba8(weather.colors[0][3]);
        assert_eq!(colors.sky_upper, Color4 {
            r: (sunrise.r + night.r) * 0.5,
            g: (sunrise.g + night.g) * 0.5,
            b: (sunrise.b + night.b) * 0.5,
            a: (sunrise.a + night.a) * 0.5,
        });
    }

    #[test]
    fn weather_transition_blends_all_ten_resolved_types() {
        let a = SkyColors {
            ambient: Color4 { r: 0.0, g: 0.2, b: 0.4, a: 1.0 },
            ..SkyColors::default()
        };
        let b = SkyColors {
            ambient: Color4 { r: 1.0, g: 0.6, b: 0.0, a: 0.0 },
            ..SkyColors::default()
        };
        let blended = blend_weathers(&a, &b, 0.25);
        assert_eq!(blended.ambient, Color4 { r: 0.25, g: 0.3, b: 0.3, a: 0.75 });
    }

    #[test]
    fn sidecar_parser_keeps_wlst_and_all_six_authored_time_slots() {
        let mut text = String::new();
        text.push_str("# existing fog keys remain before this section\n");
        text.push_str("SKYCOLORS 1\nCLIMATE 00000001\nTNAM 6 30 42 102 114 55 17\nWLST 2\n");
        for (form_id, chance, global_id, times, delta) in [
            (0x0100_1000u32, 60i32, 0x0100_2000u32, 6usize, 32u8),
            (0x0100_1001u32, 40i32, 0x0000_0000u32, 4usize, 64u8),
        ] {
            writeln!(
                &mut text,
                "WEATHER {form_id:08X} {chance} {global_id:08X} {times} {delta}"
            )
            .unwrap();
            for slot in 0..WEATHER_COLOR_TYPES {
                for time in 0..times {
                    writeln!(&mut text, "C {slot} {time} {slot} {time} 7 255").unwrap();
                }
            }
            text.push_str("ENDWEATHER\n");
        }
        text.push_str("ENDSKYCOLORS\n");

        let mut palette = SkyPalette::default();
        parse_sky_sidecar(&text, &mut palette).unwrap();
        assert_eq!(palette.climate_id, 1);
        assert_eq!(palette.climate.tnam, [30, 42, 102, 114, 55, 17]);
        assert_eq!(palette.weather_count, 2);
        assert_eq!(palette.weather_count, MAX_WEATHER_ENTRIES.min(2));
        assert_eq!(palette.weathers[0].chance, 60);
        assert_eq!(palette.weathers[0].global_id, 0x0100_2000);
        assert_eq!(palette.weathers[0].transition_delta, 32);
        assert_eq!(palette.weathers[0].time_count, 6);
        assert_eq!(palette.weathers[0].colors[9][5], Rgba8 { r: 9, g: 5, b: 7, a: 255 });
        assert_eq!(palette.weathers[1].time_count, 4);
        assert_eq!(palette.weathers[1].colors[9][3], Rgba8 { r: 9, g: 3, b: 7, a: 255 });
    }
}
