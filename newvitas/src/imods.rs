//! The game's image space modifiers on the Vita (IMAD, cooked by `nvv-actors --imads` into
//! `ui/imads.txt`): those NVForever's scripts apply (ApplyImageSpaceModifier: the opening's
//! wake-up from white, fades to black or white) and the player's hit, played over the
//! picture as the Vita can: their saturation, contrast, brightness and tint as one more
//! colour grade after the world's, and their fade colour over the screen; their blur and
//! double vision by copies of the picture laid over it (`nvv_render::ui::ScreenFx`, only
//! while one asks for them). Radial blur and depth of field are left out.
//!
//! Key times run 0 to 1 of the duration (NVForever image-modifiers.md §2); a modifier that
//! is not Animatable stays at its first keys until removed.

use std::collections::HashMap;
use std::path::Path;

/// One cooked IMAD.
#[derive(Clone, Debug, Default)]
pub struct Imad {
    pub duration: f32,
    pub animatable: bool,
    pub name: String,
    tracks: HashMap<String, Vec<f32>>,
}

impl Imad {
    /// Track `name` with `stride` floats a key at time `t` (0 to 1), linearly between keys.
    fn at(&self, name: &str, stride: usize, t: f32) -> Option<Vec<f32>> {
        let k = self.tracks.get(name)?;
        let n = k.len() / stride;
        if n == 0 {
            return None;
        }
        let key = |i: usize| &k[i * stride..(i + 1) * stride];
        if t <= key(0)[0] {
            return Some(key(0)[1..].to_vec());
        }
        for i in 1..n {
            let (a, b) = (key(i - 1), key(i));
            if t <= b[0] {
                let f = if b[0] > a[0] { (t - a[0]) / (b[0] - a[0]) } else { 1.0 };
                return Some((1..stride).map(|j| a[j] + (b[j] - a[j]) * f).collect());
            }
        }
        Some(key(n - 1)[1..].to_vec())
    }
}

#[derive(Default)]
pub struct Imads {
    by_id: HashMap<u32, Imad>,
}

/// What the modifiers on screen do this frame.
#[derive(Clone, Copy, Debug)]
pub struct Effect {
    pub saturation: f32,
    pub contrast: f32,
    pub brightness: f32,
    pub tint: [f32; 3],
    pub tint_amount: f32,
    /// Over the whole screen: RGB and alpha.
    pub fade: [f32; 4],
    /// Blur radius (0-7) and double vision strength (0-1): the highest of the modifiers'
    /// [documented: GECK wiki "ImageSpace Modifiers"].
    pub blur: f32,
    pub double: f32,
}

impl Default for Effect {
    fn default() -> Self {
        Effect { saturation: 1.0, contrast: 1.0, brightness: 1.0, tint: [1.0; 3], tint_amount: 0.0, fade: [0.0; 4], blur: 0.0, double: 0.0 }
    }
}

impl Effect {
    pub fn is_none(&self) -> bool {
        (self.saturation - 1.0).abs() < 1e-3 && (self.contrast - 1.0).abs() < 1e-3 && (self.brightness - 1.0).abs() < 1e-3 && self.tint_amount < 1e-3 && self.fade[3] < 1e-3
    }

    /// Another modifier on top: multiplied values, the stronger tint and fade.
    pub fn add(&mut self, o: &Effect) {
        self.saturation *= o.saturation;
        self.contrast *= o.contrast;
        self.brightness *= o.brightness;
        if o.tint_amount > self.tint_amount {
            self.tint = o.tint;
            self.tint_amount = o.tint_amount;
        }
        if o.fade[3] > self.fade[3] {
            self.fade = o.fade;
        }
        self.blur = self.blur.max(o.blur);
        self.double = self.double.max(o.double);
    }

    /// The grade as an affine map (row-major 3 × 3, then the offset), as the world's.
    pub fn affine(&self) -> [f32; 12] {
        nvv_cooked::sky::Grade { saturation: self.saturation, contrast_avg_lum: 0.5, contrast: self.contrast, brightness: self.brightness, tint: self.tint, tint_amount: self.tint_amount }.affine()
    }
}

/// `after` applied after `first`: both affine maps (row-major 3 × 3, then the offset).
pub fn compose(after: &[f32; 12], first: &[f32; 12]) -> [f32; 12] {
    let mut out = [0f32; 12];
    for r in 0..3 {
        for c in 0..3 {
            out[r * 3 + c] = (0..3).map(|k| after[r * 3 + k] * first[k * 3 + c]).sum();
        }
        out[9 + r] = (0..3).map(|k| after[r * 3 + k] * first[9 + k]).sum::<f32>() + after[9 + r];
    }
    out
}

impl Imads {
    pub fn load(cooked: &Path) -> Imads {
        let text = std::fs::read_to_string(cooked.join("ui").join("imads.txt")).unwrap_or_default();
        let mut by_id = HashMap::new();
        let mut cur: Option<(u32, Imad)> = None;
        for l in text.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            match f.first().copied() {
                Some("imad") if f.len() >= 4 => {
                    if let Some((id, m)) = cur.take() {
                        by_id.insert(id, m);
                    }
                    let Ok(id) = u32::from_str_radix(f[1], 16) else { continue };
                    cur = Some((id, Imad { duration: f[2].parse().unwrap_or(1.0), animatable: f[3] == "1", name: f.get(4).copied().unwrap_or("").to_string(), tracks: HashMap::new() }));
                }
                Some("k") if f.len() >= 3 => {
                    if let Some((_, m)) = cur.as_mut() {
                        m.tracks.insert(f[1].to_string(), f[2..].iter().filter_map(|x| x.parse().ok()).collect());
                    }
                }
                _ => {}
            }
        }
        if let Some((id, m)) = cur.take() {
            by_id.insert(id, m);
        }
        crate::info!("Image space modifiers: {} cooked", by_id.len());
        Imads { by_id }
    }

    pub fn name(&self, id: u32) -> String {
        self.by_id.get(&id).map_or(format!("{id:08X}"), |m| m.name.clone())
    }

    /// The effect of modifier `id` `elapsed` seconds after it was applied.
    pub fn effect_of(&self, id: u32, elapsed: f32) -> Option<Effect> {
        let m = self.by_id.get(&id)?;
        let t = if m.animatable && m.duration > 0.0 { (elapsed / m.duration).clamp(0.0, 1.0) } else { 0.0 };
        let one = |name: &str, default: f32| m.at(name, 2, t).and_then(|v| v.first().copied()).unwrap_or(default);
        // Each cinematic value is the multiply of 1 plus the add [hypothesis: on the
        // world's own as a stage after it, NVForever world.md §6].
        let tint = m.at("tint", 5, t);
        let fade = m.at("fade", 5, t);
        Some(Effect {
            saturation: (one("sat_m", 1.0) + one("sat_a", 0.0)).max(0.0),
            contrast: (one("con_m", 1.0) + one("con_a", 0.0)).max(0.0),
            brightness: (one("bri_m", 1.0) + one("bri_a", 0.0)).max(0.0),
            tint: tint.as_ref().map_or([1.0; 3], |v| [v[0], v[1], v[2]]),
            tint_amount: tint.as_ref().map_or(0.0, |v| v[3].clamp(0.0, 1.0)),
            fade: fade.map_or([0.0; 4], |v| [v[0], v[1], v[2], v[3].clamp(0.0, 1.0)]),
            blur: one("blur", 0.0).max(0.0),
            double: one("dv", 0.0).max(0.0),
        })
    }

    /// The effect of every modifier on screen: (id, seconds since applied).
    pub fn effect(&self, active: &[(u32, f32)]) -> Effect {
        let mut e = Effect::default();
        for &(id, t) in active {
            if let Some(x) = self.effect_of(id, t) {
                e.add(&x);
            }
        }
        e
    }
}

/// The blood on the screen (NVForever docs/spec-notes/screen-splatter.md): what the
/// original puts there when the player is hurt [documented: GECK wiki ClearScreenBlood,
/// "clears all blood present on the screen after taking damage"] and what scripts ask
/// for with TriggerScreenSplatter. Splats of the game's atlas (`ui/screenblood.nvi`, the
/// colour texture with the shape texture's alpha, 2 x 2 cells), each `fBloodSplatterMin
/// /MaxSize` of the screen's width, its opacity from one of the two ranges, fading from
/// its start over `fBloodSplatterDuration`, anywhere on the screen, under the HUD; a hurt
/// adds `ceil(lost / maximum × iBloodSplatterMaxCount)` (at least one) while fewer than
/// that many are on the screen [hypothesis throughout, NVForever's rule §4].
pub struct ScreenBlood {
    tex: Option<usize>,
    splats: Vec<Splat>,
    set: HashMap<String, f32>,
    rng: u32,
}

struct Splat {
    x: f32,
    y: f32,
    side: f32,
    cell: u8,
    opacity: f32,
    age: f32,
    life: f32,
}

impl ScreenBlood {
    pub fn load(r: &mut nvv_render::Renderer, cooked: &Path) -> ScreenBlood {
        let ui = cooked.join("ui");
        let set: HashMap<String, f32> = std::fs::read_to_string(ui.join("screenblood.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let (k, v) = l.split_once(' ')?;
                Some((k.to_string(), v.trim().parse().ok()?))
            })
            .collect();
        let tex = std::fs::read(ui.join("screenblood.nvi")).ok().filter(|b| b.len() > 12 && &b[0..4] == b"NVI1").and_then(|b| {
            let w = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
            let h = u32::from_le_bytes([b[8], b[9], b[10], b[11]]);
            let gl = &r.gl;
            r.textures.load_rgba(gl, "screen_blood", w, h, &b[12..])
        });
        crate::info!("Screen blood: {} settings, atlas {}", set.len(), tex.is_some());
        ScreenBlood { tex, splats: Vec::new(), set, rng: 0x9E37_79B9 }
    }

    fn get(&self, k: &str, default: f32) -> f32 {
        self.set.get(k).copied().unwrap_or(default)
    }

    fn rand(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng % 1_000_000) as f32 / 1_000_000.0
    }

    /// A call's splats: `count` of them for `duration` seconds (the setting's when None),
    /// sized and made opaque by the factors.
    pub fn add(&mut self, count: u32, duration: Option<f32>, size: f32, opacity: f32) {
        let life = duration.unwrap_or_else(|| self.get("fBloodSplatterDuration", 20.0)).max(0.1);
        let (smin, smax) = (self.get("fBloodSplatterMinSize", 0.12), self.get("fBloodSplatterMaxSize", 0.18));
        for _ in 0..count.min(1000) {
            let side = 960.0 * (smin + (smax - smin) * self.rand()) * size;
            let second = self.rand() < self.get("fBloodSplatterOpacityChance", 0.3);
            let (omin, omax) = if second {
                (self.get("fBloodSplatterMinOpacity2", 0.3), self.get("fBloodSplatterMaxOpacity2", 0.6))
            } else {
                (self.get("fBloodSplatterMinOpacity", 0.5), self.get("fBloodSplatterMaxOpacity", 1.0))
            };
            let o = (omin + (omax - omin) * self.rand()) * opacity;
            let (x, y) = (self.rand() * (960.0 - side).max(1.0), self.rand() * (544.0 - side).max(1.0));
            let cell = (self.rand() * 4.0) as u8 % 4;
            self.splats.push(Splat { x, y, side, cell, opacity: o, age: 0.0, life });
        }
    }

    /// The player hurt: `lost` of `max` health.
    pub fn hurt(&mut self, lost: f32, max: f32) {
        let cap = self.get("iBloodSplatterMaxCount", 25.0).max(1.0);
        let share = (lost / max.max(1.0)).clamp(0.0, 1.0);
        let want = (share * cap).ceil().max(1.0) as usize;
        let room = (cap as usize).saturating_sub(self.splats.len());
        self.add(want.min(room) as u32, None, 1.0, 1.0);
    }

    pub fn clear(&mut self) {
        self.splats.clear();
    }

    pub fn update(&mut self, dt: f32) {
        for s in self.splats.iter_mut() {
            s.age += dt;
        }
        self.splats.retain(|s| s.age < s.life);
    }

    pub fn draw(&self, ui: &mut nvv_render::ui::Ui) {
        let Some(tex) = self.tex else { return };
        for s in &self.splats {
            let a = (s.opacity * (1.0 - s.age / s.life)).clamp(0.0, 1.0);
            if a <= 0.005 {
                continue;
            }
            let (cx, cy) = ((s.cell % 2) as f32 * 0.5, (s.cell / 2) as f32 * 0.5);
            ui.image(tex, s.x, s.y, s.side, s.side, [cx, cy, cx + 0.5, cy + 0.5], [1.0, 1.0, 1.0, a]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composing_with_identity_changes_nothing() {
        let id = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];
        let g = [0.5, 0.1, 0.0, 0.0, 1.2, 0.0, 0.2, 0.0, 0.9, 0.05, -0.1, 0.0];
        assert_eq!(compose(&id, &g), g);
        assert_eq!(compose(&g, &id), g);
    }
}
