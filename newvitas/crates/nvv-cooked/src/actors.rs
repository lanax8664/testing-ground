//! Cooked actors (`actors/`): skeletons, actor models in their skeleton's bind pose with four
//! bone influences per vertex, idle clips sampled per bone, and the placed actors.
//!
//! - `skeletons/<name>.nvb`: bones (name, parent, bind transform relative to the parent).
//! - `models/<name>.nvm`: the palette (skeleton bone per palette slot), textures and batches
//!   of 36-byte vertices: position 3 f32, normal 3 i8 + pad, uv 2 f32, colour 4 u8, palette
//!   slots 4 u8, weights 4 u8 (sum 255).
//! - `anims/<name>.nvk`: frames per second, frame count, the skeleton bones the clip moves,
//!   then per frame and bone a rotation (w, x, y, z) and a translation, relative to the parent.
//! - `actors.txt`: one placed actor per line.
//!
//! All binary files are packed (`crate::pack`).

use std::io;

pub const ACTOR_DIR: &str = "actors";
pub const VERTEX_BYTES: usize = 36;
/// Palette slots per model at most (uniforms of the skinning shader).
pub const MAX_PALETTE: usize = 64;

/// Translation, rotation (w, x, y, z) and uniform scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub t: [f32; 3],
    pub q: [f32; 4],
    pub s: f32,
}

impl Pose {
    pub const IDENTITY: Pose = Pose { t: [0.0; 3], q: [1.0, 0.0, 0.0, 0.0], s: 1.0 };
}

#[derive(Clone, Debug, PartialEq)]
pub struct SkeletonBone {
    pub name: String,
    pub parent: Option<u16>,
    pub bind: Pose,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkeletonFile {
    pub bones: Vec<SkeletonBone>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ActorBatch {
    pub texture: u16,
    /// 0 opaque, 1 alpha test (`alpha_ref`), 2 blend.
    pub alpha: u8,
    pub alpha_ref: u8,
    pub vertices: Vec<u8>,
    pub indices: Vec<u16>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModelFile {
    /// Skeleton bone of each palette slot.
    pub palette: Vec<u16>,
    pub textures: Vec<String>,
    pub batches: Vec<ActorBatch>,
    /// Bounds in the skeleton's bind space.
    pub min: [f32; 3],
    pub max: [f32; 3],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AnimFile {
    pub fps: f32,
    /// Skeleton bones the clip moves.
    pub bones: Vec<u16>,
    /// `frames[f][k]`: the pose of `bones[k]` at frame `f`.
    pub frames: Vec<Vec<Pose>>,
}

/// A placed actor.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub form_id: u32,
    /// `W<world>` outside, `I<cell>` in an interior (as `interiors::Place`).
    pub place: crate::interiors::Place,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    pub scale: f32,
    pub skeleton: String,
    pub model: String,
    /// Idle clip; `-` for none.
    pub anim: Option<String>,
    /// Running and attacking clips.
    pub run: Option<String>,
    pub attack: Option<String>,
    /// Health, the damage of one attack, AIDT aggression (0 unaggressive, 1 aggressive,
    /// 2 very aggressive, 3 frenzied) and aggro radius (game units, 0 for none).
    pub health: i32,
    pub damage: i32,
    pub aggression: u8,
    pub aggro_radius: u32,
    pub name: String,
}

fn w_u16(w: &mut Vec<u8>, v: u16) {
    w.extend_from_slice(&v.to_le_bytes());
}
fn w_u32(w: &mut Vec<u8>, v: u32) {
    w.extend_from_slice(&v.to_le_bytes());
}
fn w_f32(w: &mut Vec<u8>, v: f32) {
    w.extend_from_slice(&v.to_le_bytes());
}
fn w_str(w: &mut Vec<u8>, s: &str) {
    w_u16(w, s.len() as u16);
    w.extend_from_slice(s.as_bytes());
}
fn w_pose(w: &mut Vec<u8>, p: &Pose) {
    for v in p.t.iter().chain(p.q.iter()) {
        w_f32(w, *v);
    }
    w_f32(w, p.s);
}

struct R<'a>(&'a [u8]);
impl R<'_> {
    fn bytes(&mut self, n: usize) -> io::Result<&[u8]> {
        if self.0.len() < n {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "actor file too short"));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.bytes(1)?[0])
    }
    fn u16(&mut self) -> io::Result<u16> {
        let b = self.bytes(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> io::Result<u32> {
        let b = self.bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn f32(&mut self) -> io::Result<f32> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn str(&mut self) -> io::Result<String> {
        let n = self.u16()? as usize;
        Ok(String::from_utf8_lossy(self.bytes(n)?).into_owned())
    }
    fn pose(&mut self) -> io::Result<Pose> {
        let t = [self.f32()?, self.f32()?, self.f32()?];
        let q = [self.f32()?, self.f32()?, self.f32()?, self.f32()?];
        Ok(Pose { t, q, s: self.f32()? })
    }
    fn magic(&mut self, m: &[u8; 4]) -> io::Result<()> {
        if self.bytes(4)? != m {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not the expected actor file"));
        }
        Ok(())
    }
}

impl SkeletonFile {
    pub fn to_packed(&self) -> Vec<u8> {
        let mut w = b"NVB1".to_vec();
        w_u16(&mut w, self.bones.len() as u16);
        for b in &self.bones {
            w_str(&mut w, &b.name);
            w_u16(&mut w, b.parent.unwrap_or(u16::MAX));
            w_pose(&mut w, &b.bind);
        }
        crate::pack(&w)
    }

    pub fn from_bytes(bytes: &[u8]) -> io::Result<SkeletonFile> {
        let raw = crate::unpack(bytes)?;
        let mut r = R(&raw);
        r.magic(b"NVB1")?;
        let n = r.u16()? as usize;
        let mut bones = Vec::with_capacity(n);
        for _ in 0..n {
            let name = r.str()?;
            let parent = r.u16()?;
            bones.push(SkeletonBone { name, parent: (parent != u16::MAX).then_some(parent), bind: r.pose()? });
        }
        Ok(SkeletonFile { bones })
    }
}

/// The alpha byte's flag of a dismemberment cap batch: not drawn on an intact actor, drawn
/// where its body part is gone ([`PartsFile`] says which part each of its triangles is).
pub const ALPHA_CAP: u8 = 0x80;

/// A triangle with no body part.
pub const NO_PART: u16 = 0xFFFF;

/// The body part of each triangle of a model's batches (`actors/parts/<model>.nvp`), read
/// when a part of an actor goes (`nvv-actors` writes it beside the model): 0-14 the parts,
/// 1xx a section cap (the severed piece's end), 2xx a torso cap (the stump's), x000 a torso
/// section (what stays of the limb's root), [`NO_PART`] where the shape had no partitions
/// [NVForever dismemberment.md §2.5]. One list a batch, one entry a triangle, in index order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PartsFile {
    pub batches: Vec<Vec<u16>>,
}

impl PartsFile {
    pub fn to_packed(&self) -> Vec<u8> {
        let mut w = b"NVP1".to_vec();
        w_u32(&mut w, self.batches.len() as u32);
        for b in &self.batches {
            w_u32(&mut w, b.len() as u32);
            for &p in b {
                w_u16(&mut w, p);
            }
        }
        crate::pack(&w)
    }

    pub fn from_bytes(bytes: &[u8]) -> io::Result<PartsFile> {
        let raw = crate::unpack(bytes)?;
        let mut r = R(&raw);
        r.magic(b"NVP1")?;
        let n = r.u32()? as usize;
        let mut batches = Vec::with_capacity(n);
        for _ in 0..n {
            let m = r.u32()? as usize;
            let mut b = Vec::with_capacity(m);
            for _ in 0..m {
                b.push(r.u16()?);
            }
            batches.push(b);
        }
        Ok(PartsFile { batches })
    }
}

impl ModelFile {
    pub fn to_packed(&self) -> Vec<u8> {
        let mut w = b"NVM1".to_vec();
        w_u16(&mut w, self.palette.len() as u16);
        for &p in &self.palette {
            w_u16(&mut w, p);
        }
        w_u16(&mut w, self.textures.len() as u16);
        for t in &self.textures {
            w_str(&mut w, t);
        }
        for v in self.min.iter().chain(self.max.iter()) {
            w_f32(&mut w, *v);
        }
        w_u32(&mut w, self.batches.len() as u32);
        for b in &self.batches {
            w_u16(&mut w, b.texture);
            w.push(b.alpha);
            w.push(b.alpha_ref);
            w_u32(&mut w, (b.vertices.len() / VERTEX_BYTES) as u32);
            w_u32(&mut w, b.indices.len() as u32);
            w.extend_from_slice(&b.vertices);
            for &i in &b.indices {
                w_u16(&mut w, i);
            }
        }
        crate::pack(&w)
    }

    pub fn from_bytes(bytes: &[u8]) -> io::Result<ModelFile> {
        let raw = crate::unpack(bytes)?;
        let mut r = R(&raw);
        r.magic(b"NVM1")?;
        let mut m = ModelFile::default();
        let n = r.u16()? as usize;
        for _ in 0..n {
            m.palette.push(r.u16()?);
        }
        let n = r.u16()? as usize;
        for _ in 0..n {
            m.textures.push(r.str()?);
        }
        for k in 0..3 {
            m.min[k] = r.f32()?;
        }
        for k in 0..3 {
            m.max[k] = r.f32()?;
        }
        let n = r.u32()? as usize;
        for _ in 0..n {
            let texture = r.u16()?;
            let alpha = r.u8()?;
            let alpha_ref = r.u8()?;
            let nv = r.u32()? as usize;
            let ni = r.u32()? as usize;
            let vertices = r.bytes(nv * VERTEX_BYTES)?.to_vec();
            let mut indices = Vec::with_capacity(ni);
            for _ in 0..ni {
                indices.push(r.u16()?);
            }
            m.batches.push(ActorBatch { texture, alpha, alpha_ref, vertices, indices });
        }
        Ok(m)
    }
}

impl AnimFile {
    pub fn to_packed(&self) -> Vec<u8> {
        let mut w = b"NVK1".to_vec();
        w_f32(&mut w, self.fps);
        w_u32(&mut w, self.frames.len() as u32);
        w_u16(&mut w, self.bones.len() as u16);
        for &b in &self.bones {
            w_u16(&mut w, b);
        }
        for f in &self.frames {
            for p in f {
                w_pose(&mut w, p);
            }
        }
        crate::pack(&w)
    }

    pub fn from_bytes(bytes: &[u8]) -> io::Result<AnimFile> {
        let raw = crate::unpack(bytes)?;
        let mut r = R(&raw);
        r.magic(b"NVK1")?;
        let fps = r.f32()?;
        let nf = r.u32()? as usize;
        let nb = r.u16()? as usize;
        let mut bones = Vec::with_capacity(nb);
        for _ in 0..nb {
            bones.push(r.u16()?);
        }
        let mut frames = Vec::with_capacity(nf);
        for _ in 0..nf {
            let mut f = Vec::with_capacity(nb);
            for _ in 0..nb {
                f.push(r.pose()?);
            }
            frames.push(f);
        }
        Ok(AnimFile { fps, bones, frames })
    }
}

/// Packs one vertex.
#[allow(clippy::too_many_arguments)]
pub fn pack_vertex(out: &mut Vec<u8>, p: [f32; 3], n: [f32; 3], uv: [f32; 2], c: [u8; 4], slots: [u8; 4], weights: [f32; 4]) {
    for v in p {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in n {
        out.push(((v.clamp(-1.0, 1.0) * 127.0).round() as i8) as u8);
    }
    out.push(0);
    for v in uv {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&c);
    out.extend_from_slice(&slots);
    // Weights as bytes summing to 255 (the largest takes the rounding).
    let mut wb = weights.map(|w| (w.clamp(0.0, 1.0) * 255.0).round() as i32);
    let diff = 255 - wb.iter().sum::<i32>();
    wb[0] = (wb[0] + diff).clamp(0, 255);
    out.extend(wb.iter().map(|&w| w as u8));
}

impl Placed {
    pub fn line(&self) -> String {
        let place = match self.place {
            crate::interiors::Place::Exterior(w) => format!("W{w:08X}"),
            crate::interiors::Place::Interior(c) => format!("I{c:08X}"),
        };
        format!(
            "{:08X} {place} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {} {}",
            self.form_id,
            self.pos[0], self.pos[1], self.pos[2],
            self.rot[0], self.rot[1], self.rot[2],
            self.scale,
            self.skeleton,
            self.model,
            self.anim.as_deref().unwrap_or("-"),
            self.run.as_deref().unwrap_or("-"),
            self.attack.as_deref().unwrap_or("-"),
            self.health,
            self.damage,
            self.aggression,
            self.aggro_radius,
            if self.name.is_empty() { "-" } else { &self.name }
        )
    }

    pub fn parse(line: &str) -> Option<Placed> {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 19 {
            return None;
        }
        let num = |i: usize| f[i].parse::<f32>().ok();
        let place = {
            let (k, h) = f[1].split_at(1);
            let v = u32::from_str_radix(h, 16).ok()?;
            match k {
                "W" => crate::interiors::Place::Exterior(v),
                "I" => crate::interiors::Place::Interior(v),
                _ => return None,
            }
        };
        Some(Placed {
            form_id: u32::from_str_radix(f[0], 16).ok()?,
            place,
            pos: [num(2)?, num(3)?, num(4)?],
            rot: [num(5)?, num(6)?, num(7)?],
            scale: num(8)?,
            skeleton: f[9].to_string(),
            model: f[10].to_string(),
            anim: (f[11] != "-").then(|| f[11].to_string()),
            run: (f[12] != "-").then(|| f[12].to_string()),
            attack: (f[13] != "-").then(|| f[13].to_string()),
            health: f[14].parse().ok()?,
            damage: f[15].parse().ok()?,
            aggression: f[16].parse().ok()?,
            aggro_radius: f[17].parse().ok()?,
            name: if f[18] == "-" { String::new() } else { f[18..].join(" ") },
        })
    }
}

/// Reads `actors.txt`.
pub fn read_placed(text: &str) -> Vec<Placed> {
    text.lines().filter_map(Placed::parse).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_round_trip() {
        let s = SkeletonFile {
            bones: vec![
                SkeletonBone { name: "Bip01".into(), parent: None, bind: Pose::IDENTITY },
                SkeletonBone { name: "Bip01 Head".into(), parent: Some(0), bind: Pose { t: [0.0, 0.4, 112.8], q: [0.7, 0.0, 0.7, 0.0], s: 1.0 } },
            ],
        };
        assert_eq!(SkeletonFile::from_bytes(&s.to_packed()).unwrap(), s);
        let mut v = Vec::new();
        pack_vertex(&mut v, [1.0, 2.0, 3.0], [0.0, 0.0, 1.0], [0.5, 0.5], [255; 4], [1, 2, 0, 0], [0.7, 0.3, 0.0, 0.0]);
        assert_eq!(v.len(), VERTEX_BYTES);
        assert_eq!(v[32] as u32 + v[33] as u32, 255);
        let m = ModelFile {
            palette: vec![0, 1],
            textures: vec!["a.dds".into()],
            batches: vec![ActorBatch { texture: 0, alpha: 1, alpha_ref: 128, vertices: v, indices: vec![0, 0, 0] }],
            min: [0.0; 3],
            max: [1.0; 3],
        };
        assert_eq!(ModelFile::from_bytes(&m.to_packed()).unwrap(), m);
        let a = AnimFile { fps: 15.0, bones: vec![1], frames: vec![vec![Pose::IDENTITY], vec![Pose::IDENTITY]] };
        assert_eq!(AnimFile::from_bytes(&a.to_packed()).unwrap(), a);
        let p = Placed {
            form_id: 0x104C0D,
            place: crate::interiors::Place::Interior(0x103DF9),
            pos: [1.0, 2.0, 3.0],
            rot: [0.0, 0.0, 1.5],
            scale: 1.0,
            skeleton: "s".into(),
            model: "m".into(),
            anim: Some("k".into()),
            run: Some("r".into()),
            attack: None,
            health: 150,
            damage: 4,
            aggression: 1,
            aggro_radius: 500,
            name: "Doc Mitchell".into(),
        };
        assert_eq!(Placed::parse(&p.line()).unwrap(), p);
    }
}
