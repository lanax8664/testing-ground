//! The weather's rain and lightning, only where the game's own weather has them
//! (`sky/weather_fx.txt`, `nvv-actors --weatherfx`; NVForever docs/spec-notes/world.md §6):
//! in the masters only Honest Hearts' two Zion storms are Rainy and flash. Nothing rains
//! anywhere else.
//!
//! - Rain falls outdoors while the weather is a Rainy one, from when its change has passed
//!   its precipitation fade-in byte (of 255) and, changing away from it, until the change
//!   passes its fade-out byte [NVForever: hypothesis from the field names]. The original
//!   draws it with the rain model a script moves onto the player (particles New Vitas does
//!   not run); here streaks fall about the camera instead [design].
//! - Lightning flashes in a weather with a lightning frequency that is Rainy or has a
//!   thunder sound, over the lightning fade bytes; the next flash 0.5 to 1.5 times 4 +
//!   36 × (1 − frequency ÷ 255) seconds off; a flash adds the lightning colour to the light
//!   for 0.35 s with a weaker second pulse; one of the weather's thunder sounds follows
//!   after 1 to 4 s [NVForever weather_fx: hypotheses there].

use glam::{Mat4, Vec3};
use std::collections::HashMap;
use std::path::Path;

struct Fx {
    rainy: bool,
    precip: (u8, u8),
    lightning: bool,
    frequency: u8,
    flash_fade: (u8, u8),
    color: Vec3,
    thunder: Vec<u32>,
    name: String,
}

const DROPS: usize = 260;
/// The box about the camera the drops fall in (half width, above, below), game units.
const SPREAD: f32 = 700.0;
const ABOVE: f32 = 650.0;
const BELOW: f32 = 350.0;
/// How fast a drop falls (units per second) and the streak it leaves (units).
const FALL: f32 = 1100.0;
const STREAK: f32 = 46.0;
const FLASH_SECONDS: f32 = 0.35;

pub struct WeatherFx {
    fx: HashMap<u32, Fx>,
    drops: Vec<Vec3>,
    rng: u32,
    /// Rain now, 0 to 1.
    pub amount: f32,
    flash_age: Option<f32>,
    flash_color: Vec3,
    next_flash: f32,
    thunder_at: Option<(f32, u32)>,
    raining: bool,
}

impl WeatherFx {
    pub fn load(cooked: &Path) -> WeatherFx {
        let mut fx = HashMap::new();
        for l in std::fs::read_to_string(cooked.join("sky").join("weather_fx.txt")).unwrap_or_default().lines() {
            let f: Vec<&str> = l.split(' ').collect();
            if f.len() < 14 || f[0] != "wfx" {
                continue;
            }
            let b = |k: usize| f[k].parse::<u8>().unwrap_or(0);
            let Ok(id) = u32::from_str_radix(f[1], 16) else { continue };
            fx.insert(
                id,
                Fx {
                    rainy: b(2) != 0,
                    precip: (b(3), b(4)),
                    lightning: b(5) != 0,
                    frequency: b(6),
                    flash_fade: (b(7), b(8)),
                    color: Vec3::new(b(9) as f32, b(10) as f32, b(11) as f32) / 255.0,
                    thunder: if f[12] == "-" { Vec::new() } else { f[12].split(',').filter_map(|s| u32::from_str_radix(s, 16).ok()).collect() },
                    name: f[13].to_string(),
                },
            );
        }
        WeatherFx { fx, drops: Vec::new(), rng: 0x6A09_E667, amount: 0.0, flash_age: None, flash_color: Vec3::ZERO, next_flash: 0.0, thunder_at: None, raining: false }
    }

    pub fn len(&self) -> usize {
        self.fx.len()
    }

    fn random(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng >> 8) as f32 / (1u32 << 24) as f32
    }

    /// How far a change shows a weather's effect: `fade` of the change (0 to 1) from
    /// `previous` to `current`, the effect's fade-in and fade-out bytes.
    fn share(&self, current: u32, previous: Option<u32>, fade: f32, pick: impl Fn(&Fx) -> Option<(u8, u8)>) -> f32 {
        let now = self.fx.get(&current).and_then(&pick).map_or(0.0, |(fin, _)| match previous {
            None => 1.0,
            Some(_) => {
                let start = fin as f32 / 255.0;
                ((fade - start) / (1.0 - start).max(0.05)).clamp(0.0, 1.0)
            }
        });
        let before = previous.and_then(|p| self.fx.get(&p)).and_then(&pick).map_or(0.0, |(_, fout)| {
            let end = (fout as f32 / 255.0).max(0.05);
            (1.0 - fade / end).clamp(0.0, 1.0)
        });
        now.max(before)
    }

    /// One frame of the weather shown (`current`, changing from `previous` by `fade`),
    /// outdoors or not. Back: the thunder sounds to play now, and a log line.
    pub fn frame(&mut self, current: u32, previous: Option<u32>, fade: f32, outdoors: bool, dt: f32) -> (Vec<u32>, Option<String>) {
        let mut log = None;
        let rain = if outdoors { self.share(current, previous, fade, |f| f.rainy.then_some(f.precip)) } else { 0.0 };
        self.amount = rain;
        if (rain > 0.0) != self.raining {
            self.raining = rain > 0.0;
            let name = self.fx.get(&current).or_else(|| previous.and_then(|p| self.fx.get(&p))).map_or("?".to_string(), |f| f.name.clone());
            log = Some(format!("Rain: {} ({name})", if self.raining { "starts" } else { "stops" }));
        }
        let mut thunder = Vec::new();
        if let Some(a) = self.flash_age.as_mut() {
            *a += dt;
            if *a > FLASH_SECONDS {
                self.flash_age = None;
            }
        }
        if let Some((t, s)) = self.thunder_at.as_mut() {
            *t -= dt;
            if *t <= 0.0 {
                thunder.push(*s);
                self.thunder_at = None;
            }
        }
        let flashes = if outdoors { self.share(current, previous, fade, |f| f.lightning.then_some(f.flash_fade)) } else { 0.0 };
        let fx = self.fx.get(&current).filter(|f| f.lightning).or_else(|| previous.and_then(|p| self.fx.get(&p)).filter(|f| f.lightning));
        if let (true, Some(f)) = (flashes > 0.0, fx) {
            let (freq, color, sounds) = (f.frequency, f.color, f.thunder.clone());
            self.next_flash -= dt;
            if self.next_flash <= 0.0 {
                let mean = 4.0 + 36.0 * (1.0 - freq as f32 / 255.0);
                self.next_flash = mean * (0.5 + self.random());
                self.flash_age = Some(0.0);
                self.flash_color = color * flashes;
                if !sounds.is_empty() {
                    let k = ((self.random() * sounds.len() as f32) as usize).min(sounds.len() - 1);
                    self.thunder_at = Some((1.0 + 3.0 * self.random(), sounds[k]));
                }
            }
        } else {
            self.next_flash = self.next_flash.max(2.0);
        }
        (thunder, log)
    }

    /// The light with a lightning flash added (the colour on the ambient, falling off with
    /// a second, weaker pulse).
    pub fn lit(&self, mut l: nvv_render::Lighting) -> nvv_render::Lighting {
        if let Some(a) = self.flash_age {
            let k = (1.0 - a / FLASH_SECONDS).max(0.0);
            let second = if (0.12..0.22).contains(&a) { 0.5 } else { 0.0 };
            l.ambient += self.flash_color * (k * 0.7 + second * 0.4);
        }
        l
    }

    /// The streaks of rain about the camera at `eye`, drawn over the view (`viewproj`).
    pub fn draw(&mut self, ui: &mut nvv_render::ui::Ui, viewproj: &Mat4, eye: Vec3, dt: f32) {
        if self.amount <= 0.0 {
            return;
        }
        while self.drops.len() < DROPS {
            let p = Vec3::new((self.random() * 2.0 - 1.0) * SPREAD, (self.random() * 2.0 - 1.0) * SPREAD, -BELOW + self.random() * (ABOVE + BELOW));
            self.drops.push(eye + p);
        }
        let shown = (DROPS as f32 * self.amount) as usize;
        let alpha = 0.32 * self.amount.sqrt();
        for k in 0..self.drops.len() {
            let mut d = self.drops[k];
            d.z -= FALL * dt;
            d.x += 40.0 * dt;
            // Kept in the box about the camera: a drop that leaves it comes in on the other side.
            for (c, e) in [(&mut d.x, eye.x), (&mut d.y, eye.y)] {
                if *c - e > SPREAD {
                    *c -= 2.0 * SPREAD;
                } else if e - *c > SPREAD {
                    *c += 2.0 * SPREAD;
                }
            }
            if d.z < eye.z - BELOW || d.z > eye.z + ABOVE + 200.0 {
                d.z = eye.z + ABOVE - self.random() * 100.0;
            }
            self.drops[k] = d;
            if k >= shown {
                continue;
            }
            let (a, b) = (*viewproj * d.extend(1.0), *viewproj * (d + Vec3::new(-2.0, 0.0, STREAK)).extend(1.0));
            if a.w <= 5.0 || b.w <= 5.0 {
                continue;
            }
            let (ax, ay) = ((a.x / a.w * 0.5 + 0.5) * 960.0, (1.0 - (a.y / a.w * 0.5 + 0.5)) * 544.0);
            let (bx, by) = ((b.x / b.w * 0.5 + 0.5) * 960.0, (1.0 - (b.y / b.w * 0.5 + 0.5)) * 544.0);
            if !(-10.0..970.0).contains(&ax) || !(-50.0..600.0).contains(&ay.min(by)) {
                continue;
            }
            let w = (1.6 * 300.0 / a.w).clamp(1.0, 2.5);
            ui.rect((ax + bx) * 0.5 - w * 0.5, ay.min(by), w, (ay - by).abs().max(2.0), [0.78, 0.8, 0.84, alpha]);
        }
    }
}
