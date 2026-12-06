//! Bounded playback of cooked NIF emitters at a fixed sample rate.
use glam::Vec3;
use nvv_cooked::blastfx::{Catalog, Emitter, Frame, SAMPLE_HZ};

pub const MAX_PARTICLES: usize = 384;
const MAX_EMITTERS: usize = 64;
const STEP: f32 = 1.0 / SAMPLE_HZ;

struct Active {
    origin: Vec3,
    model: usize,
    emitter: usize,
    serial: u32,
    sample: usize,
    remainder: f32,
}

struct Particle {
    model: usize,
    emitter: usize,
    serial: u32,
    at: Vec3,
    velocity: Vec3,
    life: f32,
    age: f32,
    radius: f32,
    angle: f32,
    spin: f32,
}

pub struct Sprite<'a> {
    pub at: Vec3,
    pub size: f32,
    pub angle: f32,
    pub color: [f32; 4],
    pub uv: [f32; 4],
    pub texture: &'a str,
    pub blend: [u8; 2],
}

pub struct Player {
    pub defs: Catalog,
    active: Vec<Active>,
    particles: Vec<Particle>,
    seed: u32,
    serial: u32,
    clock: f32,
    pub dropped: usize,
    pub peak: usize,
}

impl Player {
    pub fn new(defs: Catalog) -> Self {
        Self { defs, active: Vec::with_capacity(MAX_EMITTERS), particles: Vec::with_capacity(MAX_PARTICLES), seed: 0xb8af73f1, serial: 0, clock: 0.0, dropped: 0, peak: 0 }
    }

    pub fn play(&mut self, effect: u32, origin: Vec3) -> bool {
        let Some(model) = self.defs.explosions.get(&effect) else { return false };
        let Some(model) = *model else { return true };
        let Some(systems) = self.defs.models.get(model).filter(|s| !s.is_empty()) else { return false };
        // Budget pressure drops new emitters and births rather than drawing an unbounded fallback.
        let fit = systems.len().min(MAX_EMITTERS - self.active.len());
        self.dropped += systems.len() - fit;
        for emitter in 0..fit {
            self.serial = self.serial.wrapping_add(1);
            self.active.push(Active { origin, model, emitter, serial: self.serial, sample: 0, remainder: 0.0 });
        }
        true
    }

    pub fn clear(&mut self) {
        self.active.clear();
        self.particles.clear();
        self.clock = 0.0;
    }

    pub fn step(&mut self, dt: f32) {
        if dt <= 0.0 || !dt.is_finite() || (self.particles.is_empty() && self.active.is_empty()) { return; }
        self.clock += dt.min(0.1);
        while self.clock + 1.0e-6 >= STEP {
            self.clock = (self.clock - STEP).max(0.0);
            let defs = &self.defs;
            self.particles.retain_mut(|p| {
                p.age += STEP;
                if p.age >= p.life { return false; }
                let d = &defs.models[p.model][p.emitter];
                p.velocity = (p.velocity + Vec3::from(d.gravity) * STEP) * (1.0 - d.drag * STEP);
                p.at += p.velocity * STEP;
                p.angle += p.spin * STEP;
                true
            });
            for a in &mut self.active {
                let d = &defs.models[a.model][a.emitter];
                let Some(frame) = d.frames.get(a.sample) else { continue };
                a.sample += 1;
                a.remainder += frame.rate * STEP;
                let births = (a.remainder + 1e-5).floor() as usize;
                a.remainder = (a.remainder - births as f32).max(0.0);
                if births == 0 { continue; }
                let living = self.particles.iter().filter(|p| p.serial == a.serial).count();
                let accept = births.min(d.max as usize - living.min(d.max as usize)).min(MAX_PARTICLES - self.particles.len());
                self.dropped += births - accept;
                for _ in 0..accept {
                    self.particles.push(birth(a, d, frame, &mut self.seed));
                }
            }
            self.active.retain(|a| a.sample < defs.models[a.model][a.emitter].frames.len());
            self.peak = self.peak.max(self.particles.len());
        }
    }

    pub fn sprites(&self) -> impl Iterator<Item = Sprite<'_>> {
        self.particles.iter().filter_map(move |p| {
            let d = &self.defs.models[p.model][p.emitter];
            let life = (p.age / p.life).clamp(0.0, 1.0);
            let n = d.color.len().saturating_sub(1);
            let age = life * n as f32;
            let i = age as usize;
            let color = if let Some(a) = d.color.get(i) {
                let b = d.color.get(i + 1).unwrap_or(a);
                std::array::from_fn(|j| a[j] + (b[j] - a[j]) * age.fract())
            } else {
                [1.0; 4]
            };
            let [grow, fade, scale] = d.grow_fade;
            let growth = if grow > 0.0 { (p.age / grow).min(1.0) } else { 1.0 };
            let shrink = if fade > 0.0 { ((p.life - p.age) / fade).min(1.0) } else { 1.0 };
            let size = p.radius * 2.0 * (scale + (1.0 - scale) * growth.min(shrink));
            if size <= 0.0 || color[3] <= 0.0 { return None; }
            let uv = d.uv.get((life * d.uv.len() as f32) as usize).copied().unwrap_or([0.0, 0.0, 1.0, 1.0]);
            Some(Sprite { at: p.at, size, angle: p.angle, color, uv, texture: &d.texture, blend: d.blend })
        })
    }
}

fn random(seed: &mut u32) -> f32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 17;
    *seed ^= *seed << 5;
    (*seed >> 8) as f32 / 16_777_216.0
}

fn birth(a: &Active, d: &Emitter, f: &Frame, seed: &mut u32) -> Particle {
    let [x, y, z] = f.axis.map(Vec3::from);
    let mut rand = || random(seed);
    let mesh = d.shape == 4 && !d.points.is_empty();
    let point = if mesh {
        Vec3::from(d.points[(rand() * d.points.len() as f32) as usize])
    } else {
        let turn = rand() * std::f32::consts::TAU;
        let (s, c) = turn.sin_cos();
        let height = rand() * 2.0 - 1.0;
        let q = match d.shape {
            1 => Vec3::new(rand()-0.5, rand()-0.5, height*0.5),
            2 => Vec3::new(s * (1.0-height*height).sqrt(), c * (1.0-height*height).sqrt(), height) * rand().cbrt(),
            3 => { let radius = rand().sqrt(); Vec3::new(s*radius, c*radius, height*0.5) }
            _ => Vec3::ZERO,
        };
        let v = q * Vec3::from(d.volume);
        x*v.x + y*v.y + z*v.z
    };
    let mut vary = |value: f32, spread: f32| value + spread * (rand() * 2.0 - 1.0);
    let speed = vary(f.speed, d.variation[0]);
    let radius = vary(f.radius, d.variation[1]).clamp(0.01, 10000.0);
    let life = vary(f.life, d.variation[2]).clamp(STEP, 12.0);
    let (ds, dc) = vary(f.declination, d.variation[3]).sin_cos();
    let (ps, pc) = vary(f.planar_angle, d.variation[4]).sin_cos();
    let angle = vary(d.spin[0], d.spin[1]);
    let spin = vary(d.spin[2], d.spin[3]) * if d.spin_random_sign && rand() < 0.5 { -1.0 } else { 1.0 };
    Particle { model: a.model, emitter: a.emitter, serial: a.serial, at: a.origin + Vec3::from(f.offset) + point,
        velocity: (x * (ds * pc) + y * (ds * ps) + z * dc) * speed, life, age: 0.0, radius, angle, spin }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_waits_for_the_authored_frame_and_keeps_a_fixed_budget() {
        let frames = vec![
            Frame { rate: 0.0, offset: [1.0, 0.0, 0.0], axis: [Vec3::X.to_array(), Vec3::Y.to_array(), Vec3::Z.to_array()], speed: 5.0, radius: 8.0, life: 0.3, declination: 0.0, planar_angle: 0.0 },
            Frame { rate: 6000.0, offset: [1.0, 0.0, 0.0], axis: [Vec3::X.to_array(), Vec3::Y.to_array(), Vec3::Z.to_array()], speed: 5.0, radius: 8.0, life: 0.3, declination: 0.0, planar_angle: 0.0 },
        ];
        let d = Emitter { texture: "smoke.dds".into(), blend: [6,7], max: 96, shape: 0, volume: [0.0; 3], points: Vec::new(),
            variation: [0.0;5], spin: [0.0;4], spin_random_sign: false, gravity: [0.0;3], drag: 0.0, grow_fade: [0.0,0.0,1.0],
            color: vec![[1.0;4], [1.0,1.0,1.0,0.0]], uv: vec![[0.0,0.0,0.5,1.0],[0.5,0.0,1.0,1.0]], frames };
        let mut fx = Player::new(Catalog { explosions: [(1, Some(0)), (2, None)].into(), models: vec![vec![d; 20]] });
        assert!(fx.play(2, Vec3::ZERO));
        assert!(!fx.play(3, Vec3::ZERO));
        assert!(fx.play(1, Vec3::ZERO));
        fx.step(STEP);
        assert_eq!(fx.sprites().count(), 0);
        fx.step(STEP);
        assert_eq!(fx.sprites().count(), MAX_PARTICLES);
        for _ in 0..14 { fx.step(STEP); }
        let s = fx.sprites().next().unwrap();
        assert!(s.at.z > 0.0 && s.color[3] < 0.5 && s.uv[0] == 0.5);
        for _ in 0..10 { fx.step(STEP); }
        assert_eq!(fx.sprites().count(), 0);
        assert!(fx.dropped > 0);
    }

    #[test]
    #[ignore = "requires NVV_EXPLOSION_CATALOG pointing to the user's cooked explosion_fx.json.gz"]
    fn spawn_and_age_every_cooked_explosion_model() {
        let path = std::env::var_os("NVV_EXPLOSION_CATALOG").expect("cooked catalog path");
        let defs = Catalog::read(std::fs::File::open(path).unwrap()).unwrap();
        // These two records use the original short flash/smoke pulse and a grenade launcher.
        for id in [17516, 1409813] {
            let model = defs.explosions.get(&id).copied().flatten().expect("vanilla grenade model");
            assert!(defs.models[model].len() >= 4);
        }
        let mut model_ids = std::collections::BTreeMap::new();
        for (&effect, &index) in &defs.explosions {
            if let Some(index) = index { model_ids.entry(index).or_insert(effect); }
        }
        assert_eq!(model_ids.len(), defs.models.len());
        let mut fx = Player::new(defs);
        for (model, effect) in model_ids {
            let mut drawn = 0;
            fx.clear();
            assert!(fx.play(effect, Vec3::ZERO));
            for _ in 0..(SAMPLE_HZ as usize * 25) {
                fx.step(STEP);
                assert!(fx.particles.len() <= MAX_PARTICLES);
                for s in fx.sprites() {
                    assert!(s.at.is_finite() && s.size.is_finite() && s.angle.is_finite());
                    drawn += 1;
                }
            }
            assert!(drawn > 0, "model {model}, explosion {effect:08X} never became visible");
            assert!(fx.active.is_empty() && fx.particles.is_empty());
        }
    }
}
