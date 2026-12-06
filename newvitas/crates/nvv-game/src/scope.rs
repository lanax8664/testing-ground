//! A scoped weapon's picture, as the original draws it: the shapes of the weapon's MOD3
//! model (cooked by `nvv-actors --scopes` into `weapon/scopes/`), masks and reticles over
//! the view, multiply filters tinting it, additive glare and filters adding to it; 920 of
//! the model's units to the screen's height, black outside the mask's extent [NVForever
//! weapon-scopes.md §3]. The sway (§5) moves the view under the picture, not the picture.

use nvv_render::ui::Ui;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The model's units in the screen's height [NVForever weapon-scopes.md §3].
const UNITS_HIGH: f32 = 920.0;

struct Part {
    src: u8,
    dst: u8,
    texture: Option<String>,
    verts: Vec<([f32; 4], [f32; 4])>,
}

pub struct Picture {
    pub key: String,
    bars: f32,
    parts: Vec<Part>,
}

impl Picture {
    pub fn shapes(&self) -> usize {
        self.parts.len()
    }
}

/// Every scoped weapon's picture, read on first use.
#[derive(Default)]
pub struct Scopes {
    dir: PathBuf,
    by_weapon: HashMap<u32, String>,
    pictures: HashMap<String, Option<Picture>>,
    textures: HashMap<String, Option<usize>>,
}

impl Scopes {
    /// The list of `<cooked>/weapon/scopes/list.txt`; empty without one.
    pub fn load(cooked: &Path) -> Scopes {
        let dir = cooked.join("weapon").join("scopes");
        let text = std::fs::read_to_string(dir.join("list.txt")).unwrap_or_default();
        let by_weapon = text
            .lines()
            .filter_map(|l| {
                let mut w = l.split_whitespace();
                Some((u32::from_str_radix(w.next()?, 16).ok()?, w.next()?.to_string()))
            })
            .collect();
        Scopes { dir, by_weapon, ..Default::default() }
    }

    pub fn count(&self) -> usize {
        self.by_weapon.len()
    }

    /// `weapon`'s picture, read the first time it is asked for.
    pub fn picture(&mut self, weapon: u32) -> Option<&Picture> {
        let key = self.by_weapon.get(&weapon)?.clone();
        let dir = self.dir.clone();
        self.pictures.entry(key.clone()).or_insert_with(|| parse(&key, &std::fs::read_to_string(dir.join(format!("{key}.txt"))).ok()?)).as_ref()
    }

    /// Draws `weapon`'s picture; false when it has none (the plain lens is drawn instead).
    pub fn draw(&mut self, ui: &mut Ui, r: &mut nvv_render::Renderer, cooked: &Path, weapon: u32) -> bool {
        if self.picture(weapon).is_none() {
            return false;
        }
        let key = self.by_weapon[&weapon].clone();
        let names: Vec<String> = self.pictures[&key].as_ref().map(|p| p.parts.iter().filter_map(|q| q.texture.clone()).collect()).unwrap_or_default();
        for n in names {
            self.textures.entry(n.clone()).or_insert_with(|| {
                let bytes = nvv_cooked::read_texture(cooked, &n)?;
                let gl = &r.gl;
                r.textures.load_dds(gl, &n, &bytes, 0)
            });
        }
        let Some(p) = self.pictures[&key].as_ref() else { return false };
        let k = 544.0 / UNITS_HIGH;
        for part in &p.parts {
            let tex = part.texture.as_ref().and_then(|t| self.textures.get(t).copied().flatten());
            if part.texture.is_some() && tex.is_none() {
                continue;
            }
            let verts: Vec<([f32; 4], [f32; 4])> = part.verts.iter().map(|([x, z, u, v], c)| ([480.0 + x * k, 272.0 - z * k, *u, *v], *c)).collect();
            ui.triangles(tex, part.src, part.dst, &verts);
        }
        // The mask's frame is 16:10; the Vita's wider screen is black beyond it.
        if p.bars > 0.0 {
            let w = (480.0 - p.bars * k).max(0.0);
            if w > 0.0 {
                ui.rect(0.0, 0.0, w + 1.0, 544.0, [0.0, 0.0, 0.0, 1.0]);
                ui.rect(960.0 - w - 1.0, 0.0, w + 1.0, 544.0, [0.0, 0.0, 0.0, 1.0]);
            }
        }
        true
    }
}

fn parse(key: &str, text: &str) -> Option<Picture> {
    let mut p = Picture { key: key.to_string(), bars: 0.0, parts: Vec::new() };
    let mut verts: Vec<([f32; 4], [f32; 4])> = Vec::new();
    for line in text.lines() {
        let mut w = line.split_whitespace();
        let f = |w: &mut std::str::SplitWhitespace| w.next().and_then(|s| s.parse::<f32>().ok()).unwrap_or(0.0);
        match w.next() {
            Some("bars") => p.bars = f(&mut w),
            Some("part") => {
                let src = w.next()?.parse().ok()?;
                let dst = w.next()?.parse().ok()?;
                let texture = w.next().filter(|t| *t != "-").map(str::to_string);
                verts.clear();
                p.parts.push(Part { src, dst, texture, verts: Vec::new() });
            }
            Some("v") => {
                let a = [f(&mut w), f(&mut w), f(&mut w), f(&mut w)];
                let c = [f(&mut w), f(&mut w), f(&mut w), f(&mut w)];
                verts.push((a, c));
            }
            Some("t") => {
                let part = p.parts.last_mut()?;
                for _ in 0..3 {
                    let i: usize = w.next()?.parse().ok()?;
                    part.verts.push(*verts.get(i)?);
                }
            }
            _ => {}
        }
    }
    (!p.parts.is_empty()).then_some(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scope_file_reads_as_triangles_in_order() {
        let text = "bars 740.0\npart 1 2 - Filter\nv 0 0 0 0 1 0 0 1\nv 1 0 0 0 1 0 0 1\nv 0 1 0 0 1 0 0 1\nt 0 1 2\npart 6 7 abc.dds Reticle\nv 0 0 0 0 1 1 1 1\nv 2 0 1 0 1 1 1 1\nv 0 2 0 1 1 1 1 1\nv 2 2 1 1 1 1 1 1\nt 0 1 2\nt 1 3 2\n";
        let p = parse("k", text).unwrap();
        assert_eq!(p.bars, 740.0);
        assert_eq!(p.shapes(), 2);
        assert_eq!((p.parts[0].src, p.parts[0].dst, p.parts[0].texture.as_deref()), (1, 2, None));
        assert_eq!(p.parts[1].texture.as_deref(), Some("abc.dds"));
        assert_eq!(p.parts[1].verts.len(), 6);
        assert_eq!(p.parts[1].verts[4].0, [2.0, 2.0, 1.0, 1.0]);
    }
}

/// The scope's wobble, `meshes\characters\weaponwobbles\scopewobble.nif`: its camera's two
/// rotation curves (X: up and down, Z: sideways), quadratic keys (time s, radians, forward
/// and backward tangents), a 5 s loop [observed: fnvtool nif decode, 2026-12-02;
/// NVForever weapon-scopes.md §5].
const WOBBLE_X: [(f32, f32, f32, f32); 11] = [
    (0.0, 0.0, 0.0, 0.0),
    (0.0333, -0.000186, -0.000142, -0.002556),
    (0.6333, -0.022330, -0.026467, -0.027938),
    (1.2667, -0.054591, -0.046329, -0.039014),
    (1.8, -0.107672, 0.0, 0.0),
    (2.5333, 0.010625, 0.013367, 0.009721),
    (3.0667, 0.014230, 0.0, 0.0),
    (3.7, -0.013070, 0.0, 0.0),
    (4.4, -0.008248, 0.007229, 0.005852),
    (4.9667, 0.000011, 0.0, 0.0),
    (5.0, 0.0, 0.0, 0.0),
];
const WOBBLE_Z: [(f32, f32, f32, f32); 11] = [
    (0.0, 0.0, 0.0, 0.0),
    (0.0333, 0.003043, 0.002367, 0.042599),
    (0.6333, 0.113900, 0.0, 0.0),
    (1.2667, 0.026693, -0.086433, -0.072786),
    (1.8, -0.045319, 0.0, 0.0),
    (2.5333, 0.005138, 0.089131, 0.064823),
    (3.0667, 0.108635, 0.0, 0.0),
    (3.7, 0.009312, -0.094638, -0.104600),
    (4.4, -0.090603, 0.0, 0.0),
    (4.9667, -0.002704, 0.037625, 0.002213),
    (5.0, 0.0, 0.0, 0.0),
];
/// The curves' widest point from the middle (Z's 0.1139 rad): scaled to the sway's radius.
const WOBBLE_PEAK: f32 = 0.113_900;

fn curve(keys: &[(f32, f32, f32, f32)], t: f32) -> f32 {
    let t = t.rem_euclid(5.0);
    let k = keys.windows(2).find(|w| t <= w[1].0).unwrap_or(&keys[keys.len() - 2..]);
    let ((t0, v0, out0, _), (t1, v1, _, in1)) = (k[0], k[1]);
    let s = ((t - t0) / (t1 - t0).max(1e-6)).clamp(0.0, 1.0);
    let (s2, s3) = (s * s, s * s * s);
    // Hermite, the tangents per key interval.
    (2.0 * s3 - 3.0 * s2 + 1.0) * v0 + (s3 - 2.0 * s2 + s) * out0 + (-2.0 * s3 + 3.0 * s2) * v1 + (s3 - s2) * in1
}

/// The view's turn `t` seconds after the scope came up, (up, sideways) in degrees, for a
/// player spread `psp`: the sway circle's diameter is PSp × 5.955°, times
/// `fGunWobbleMultScope` (1.0) and `fNonAttackGunWobbleMult` (0.5) while not attacking
/// [documented: GECK wiki "Gun Spread Formula (New Vegas)"; NVForever weapon-scopes.md §5].
pub fn sway(t: f32, psp: f32, attacking: bool) -> (f32, f32) {
    let radius = psp.max(0.0) * 5.955 * 0.5 * 1.0 * if attacking { 1.0 } else { 0.5 };
    let k = radius / WOBBLE_PEAK;
    (curve(&WOBBLE_X, t) * k, curve(&WOBBLE_Z, t) * k)
}

#[cfg(test)]
mod sway_tests {
    use super::*;

    #[test]
    fn the_sway_passes_its_keys_and_stays_in_its_circle() {
        assert!((curve(&WOBBLE_Z, 0.6333) - 0.1139).abs() < 1e-4);
        assert!((curve(&WOBBLE_X, 1.8) + 0.107672).abs() < 1e-4);
        assert_eq!(curve(&WOBBLE_X, 5.0), curve(&WOBBLE_X, 0.0));
        // PSp 1: radius 2.98°, halved while not attacking.
        let widest = (0..500).map(|i| sway(i as f32 * 0.01, 1.0, true)).map(|(a, b)| a.abs().max(b.abs())).fold(0.0, f32::max);
        assert!(widest > 2.9 && widest < 3.2, "{widest}");
        let calm = (0..500).map(|i| sway(i as f32 * 0.01, 1.0, false)).map(|(a, b)| a.abs().max(b.abs())).fold(0.0, f32::max);
        assert!((calm - widest * 0.5).abs() < 0.01);
    }
}
