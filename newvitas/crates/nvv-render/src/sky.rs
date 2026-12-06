//! The cooked sky (`cooked/sky`): the game's sky dome and cloud dome coloured by the climate's
//! weather at the time of day, the sun disc, and the light, fog and colour grade the world is
//! drawn with. Data and rules: `nvv_cooked::sky`.

use crate::{GpuPart, Lighting, Renderer, SkyPaint};
use glam::{Mat4, Quat, Vec3};
use nvv_cooked::sky::{self as model, SkyData};
use nvv_cooked::CookedCell;
use nvv_mesh::{Alpha, Part};
use std::path::Path;

/// The sun's path leans this far south of the east-west line [hypothesis, NVForever
/// world.md §6, fitted at Goodsprings].
const SUN_SOUTH_DEG: f32 = 9.0;
/// The sun quad's half-size as a fraction of its distance (the texture has a soft rim).
const SUN_HALF_SIZE: f32 = 0.06;

pub struct Sky {
    pub data: SkyData,
    /// Dome (cell 0) and cloud layers 0-3 (cells 1-4).
    parts: Vec<(u8, GpuPart)>,
    /// Per weather, the texture of each cloud layer.
    cloud_textures: Vec<[Option<usize>; 4]>,
    sun_texture: Option<usize>,
    sun_quad: Option<GpuPart>,
    /// Dome radius in model units (scaled to the far distance when drawn).
    radius: f32,
}

/// What the sky gives a frame.
#[derive(Clone, Debug)]
pub struct SkyFrame {
    pub weather: usize,
    /// The weather fading out and how far the change is (0 to 1): its clouds are drawn
    /// fading out under the new ones'.
    pub previous: Option<(usize, f32)>,
    pub hour: f32,
    pub light: Lighting,
    pub clear: [f32; 4],
    horizon: [f32; 3],
    lower: [f32; 3],
    upper: [f32; 3],
    sun_color: [f32; 3],
    sun_dir: Vec3,
    clouds: [[f32; 3]; 4],
}

impl Sky {
    /// Loads `dir/sky/sky.txt` and `sky.nvc` and uploads the domes and textures; None when
    /// the folder has no sky.
    pub fn load(r: &mut Renderer, dir: &Path) -> Option<Result<Sky, String>> {
        let text = std::fs::read_to_string(dir.join("sky").join("sky.txt")).ok()?;
        Some(Self::load_from(r, dir, &text))
    }

    fn load_from(r: &mut Renderer, dir: &Path, text: &str) -> Result<Sky, String> {
        let data = SkyData::read(text).map_err(|e| e.to_string())?;
        let bytes = std::fs::read(dir.join("sky").join("sky.nvc")).map_err(|e| format!("sky.nvc: {e}"))?;
        let cooked = CookedCell::from_bytes(&bytes).map_err(|e| format!("sky.nvc: {e}"))?;
        let mut parts = Vec::new();
        let mut radius: f32 = 1.0;
        for b in &cooked.batches {
            let part = r.upload_cooked(&b.vertices, &b.indices, None, Alpha::Blend)?;
            if b.cell == 0 {
                radius = radius.max(b.radius);
            }
            parts.push((b.cell, part));
        }
        let load_tex = |r: &mut Renderer, name: &Option<String>| -> Option<usize> {
            let name = name.as_ref()?;
            if let Some(known) = r.textures.lookup(name) {
                return known;
            }
            let bytes = nvv_cooked::read_texture(dir, name)?;
            let gl = &r.gl;
            r.textures.load_dds(gl, name, &bytes, 0)
        };
        let cloud_textures = data.weathers.iter().map(|w| std::array::from_fn(|l| load_tex(r, &w.cloud_textures[l]))).collect();
        let sun_texture = load_tex(r, &data.sun_texture);
        let sun_quad = sun_texture.map(|_| {
            let part = Part {
                positions: vec![[-1.0, -1.0, 0.0], [1.0, -1.0, 0.0], [1.0, 1.0, 0.0], [-1.0, 1.0, 0.0]],
                normals: vec![[0.0, 0.0, 1.0]; 4],
                uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
                colors: vec![[255; 4]; 4],
                indices: vec![0, 1, 2, 0, 2, 3],
                ..Default::default()
            };
            r.upload_part(&part, None)
        });
        let sun_quad = sun_quad.transpose()?;
        Ok(Sky { data, parts, cloud_textures, sun_texture, sun_quad, radius })
    }

    /// Triangles drawn per frame (dome, clouds, sun).
    pub fn triangle_count(&self) -> usize {
        self.parts.iter().map(|(_, p)| p.triangles()).sum::<usize>() + self.sun_quad.as_ref().map_or(0, |p| p.triangles())
    }

    /// Light, fog, sky colours and grade at `hour` (0..24). `base` gives the fog distances.
    pub fn frame(&self, hour: f32, base: &Lighting) -> Option<SkyFrame> {
        let d = &self.data;
        let w = d.weather_at(hour)?;
        let index = d.weathers.iter().position(|x| std::ptr::eq(x, w))?;
        Some(self.frame_of(hour, base, index, None))
    }

    /// [`Sky::frame`] for weather `index` (the weather system's), during a change from
    /// `previous` (its index and how far the change is, 0 to 1): every colour, the light,
    /// the fog and the grade crossfade.
    pub fn frame_of(&self, hour: f32, base: &Lighting, index: usize, previous: Option<(usize, f32)>) -> SkyFrame {
        let d = &self.data;
        let w = &d.weathers[index.min(d.weathers.len() - 1)];
        let from = previous.and_then(|(p, k)| Some((d.weathers.get(p)?, k.clamp(0.0, 1.0))));
        let mix3 = |now: [f32; 3], was: Option<[f32; 3]>, k: f32| match was {
            Some(a) => [a[0] + (now[0] - a[0]) * k, a[1] + (now[1] - a[1]) * k, a[2] + (now[2] - a[2]) * k],
            None => now,
        };
        let k = from.map_or(1.0, |f| f.1);
        let col = |ty: usize| mix3(w.color(d, ty, hour), from.map(|f| f.0.color(d, ty, hour)), k);
        let sun = Vec3::from(d.sun_direction(hour, SUN_SOUTH_DEG.to_radians()));
        // By night the light comes from the moon, opposite the sun [hypothesis: NVForever
        // draws the moon there]; the weather's night sunlight colour is its light.
        let light_dir = if sun.z >= 0.0 { sun } else { -sun };
        let fog = col(model::FOG);
        // The weather's fog distances, crossfaded from the last weather's as its colours.
        let base_fog = (base.fog_near, base.fog_far);
        let dist = |x: &model::SkyWeather| d.fog_at(x, hour, base_fog).unwrap_or(base_fog);
        let (fog_near, fog_far) = match from {
            Some((f, k)) => {
                let (a, b) = (dist(f), dist(w));
                (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k)
            }
            None => dist(w),
        };
        let light = Lighting {
            sun_dir: light_dir,
            sun_col: Vec3::from(col(model::SUNLIGHT)),
            ambient: Vec3::from(col(model::AMBIENT)),
            fog_col: Vec3::from(fog),
            fog_near,
            fog_far,
            grade: {
                let now = w.grade(d, hour).affine();
                match from {
                    Some((f, k)) => {
                        let was = f.grade(d, hour).affine();
                        std::array::from_fn(|i| was[i] + (now[i] - was[i]) * k)
                    }
                    None => now,
                }
            },
            ..Lighting::default()
        };
        SkyFrame {
            weather: index,
            previous: previous.filter(|_| from.is_some()),
            hour,
            light,
            clear: [fog[0], fog[1], fog[2], 1.0],
            horizon: col(model::HORIZON),
            lower: col(model::SKY_LOWER),
            upper: col(model::SKY_UPPER),
            sun_color: col(model::SUN),
            sun_dir: sun,
            clouds: std::array::from_fn(|l| w.cloud_color(d, l, hour)),
        }
    }

    /// The horizon colour at this frame's hour (what reflective water mirrors).
    pub fn horizon(f: &SkyFrame) -> [f32; 3] {
        f.horizon
    }

    pub fn weather_name(&self, f: &SkyFrame) -> &str {
        &self.data.weathers[f.weather].name
    }

    /// Draws the dome, the sun and the cloud layers around `camera`, inside `far`, on the far
    /// plane. Call after the opaque world (`cooked::draw_world` does).
    pub fn draw(&self, r: &mut Renderer, f: &SkyFrame, camera: Vec3, far: f32) {
        let scale = far * 0.5 / self.radius;
        let model = Mat4::from_scale_rotation_translation(Vec3::splat(scale), Quat::IDENTITY, camera);
        for (cell, part) in &self.parts {
            if *cell == 0 {
                r.draw_sky(part, &model, SkyPaint::Dome { horizon: f.horizon, lower: f.lower, upper: f.upper, color: [1.0; 4] });
            }
        }
        if let Some(tex) = self.sun_texture.filter(|_| f.sun_dir.z > -0.1) {
            if let Some(q) = &self.sun_quad {
                let dist = far * 0.45;
                let at = camera + f.sun_dir * dist;
                let rot = Quat::from_rotation_arc(Vec3::Z, -f.sun_dir);
                let m = Mat4::from_scale_rotation_translation(Vec3::splat(dist * SUN_HALF_SIZE), rot, at);
                let c = f.sun_color;
                r.draw_sky(q, &m, SkyPaint::Textured { texture: tex, color: [c[0], c[1], c[2], 1.0] });
            }
        }
        // The clouds: during a change the old weather's fading out under the new one's
        // coming in.
        let (now, was) = match f.previous {
            Some((p, k)) => (k, Some((p, 1.0 - k))),
            None => (1.0, None),
        };
        for (cell, part) in &self.parts {
            let layer = (*cell as usize).wrapping_sub(1);
            if layer < 4 {
                if let Some((p, a)) = was {
                    if let Some(tex) = self.cloud_textures.get(p).and_then(|t| t[layer]) {
                        let c = self.data.weathers[p].cloud_color(&self.data, layer, f.hour);
                        r.draw_sky(part, &model, SkyPaint::Textured { texture: tex, color: [c[0], c[1], c[2], a] });
                    }
                }
                if let Some(tex) = self.cloud_textures[f.weather][layer] {
                    let c = f.clouds[layer];
                    r.draw_sky(part, &model, SkyPaint::Textured { texture: tex, color: [c[0], c[1], c[2], now] });
                }
            }
        }
    }
}

/// The light of an interior cell (XCLL): ambient and directional colours, the directional
/// light's rotation (xy about the vertical, z up from the horizontal, degrees [hypothesis:
/// xEdit names only]), and its fog (none when far is not beyond near). No grade.
pub fn interior_light(i: &nvv_cooked::interiors::Interior) -> (Lighting, [f32; 4]) {
    let c = |v: [u8; 3]| Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32) / 255.0;
    let (yaw, pitch) = ((i.rotation_xy as f32).to_radians(), (i.rotation_z as f32).to_radians());
    let dir = Vec3::new(pitch.cos() * yaw.sin(), pitch.cos() * yaw.cos(), pitch.sin().abs().max(0.2)).normalize();
    let fog = c(i.fog);
    let (near, far) = if i.fog_far > i.fog_near + 1.0 { (i.fog_near.max(0.0), i.fog_far) } else { (1.0e6, 2.0e6) };
    let grade = i.grade.map_or(crate::NO_GRADE, |g| g.affine());
    let light = if i.baked {
        let s = nvv_cooked::interiors::LIGHT_BAKE_SCALE;
        Lighting { sun_dir: dir, sun_col: Vec3::ZERO, ambient: Vec3::splat(s), fog_col: fog, fog_near: near, fog_far: far, grade, ..Lighting::default() }
    } else {
        Lighting { sun_dir: dir, sun_col: c(i.directional), ambient: c(i.ambient), fog_col: fog, fog_near: near, fog_far: far, grade, ..Lighting::default() }
    };
    (light, [fog.x, fog.y, fog.z, 1.0])
}

/// The light actors take in an interior: the cell's own XCLL ambient and directional light
/// (the baked vertex light is the static geometry's only), its fog and grade.
pub fn interior_actor_light(i: &nvv_cooked::interiors::Interior) -> Lighting {
    let mut plain = i.clone();
    plain.baked = false;
    interior_light(&plain).0
}
