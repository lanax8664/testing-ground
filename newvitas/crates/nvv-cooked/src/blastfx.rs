//! CPU-ready sprite emitters for explosions, sampled on the PC from the local NIFs.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const FILE: &str = "combat/explosion_fx.json.gz";
pub const TEXTURES: &str = "combat/explosion_tex";
pub const SAMPLE_HZ: f32 = 60.0;
pub const MAX_EMISSION_SECONDS: f32 = 12.0;
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Catalog {
    /// A present entry with no model is an authored invisible effect.
    pub explosions: BTreeMap<u32, Option<usize>>,
    pub models: Vec<Vec<Emitter>>,
}

impl Catalog {
    pub fn read(file: impl std::io::Read) -> serde_json::Result<Self> {
        serde_json::from_reader(std::io::BufReader::new(flate2::read::GzDecoder::new(file)))
    }

    pub fn write(&self, file: impl std::io::Write) -> std::io::Result<()> {
        let mut compressed = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        serde_json::to_writer(&mut compressed, self)?;
        compressed.finish()?;
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Frame {
    pub rate: f32,
    pub offset: [f32; 3],
    pub axis: [[f32; 3]; 3],
    pub speed: f32,
    pub radius: f32,
    pub life: f32,
    pub declination: f32,
    pub planar_angle: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Emitter {
    pub texture: String,
    /// NiAlphaProperty's source and destination factors, in NIF enum order.
    pub blend: [u8; 2],
    pub max: u16,
    /// 0 point, 1 box, 2 sphere, 3 cylinder, 4 sampled mesh vertices.
    pub shape: u8,
    pub volume: [f32; 3],
    pub points: Vec<[f32; 3]>,
    /// Speed, radius, life, declination and planar-angle spread.
    pub variation: [f32; 5],
    /// Angle, angle range, angular velocity and velocity range.
    pub spin: [f32; 4],
    pub spin_random_sign: bool,
    pub gravity: [f32; 3],
    pub drag: f32,
    /// Seconds to grow and shrink, followed by the scale at full size.
    pub grow_fade: [f32; 3],
    pub color: Vec<[f32; 4]>,
    /// Frame rectangles in (u0, v0, u1, v1) texture coordinates.
    pub uv: Vec<[f32; 4]>,
    pub frames: Vec<Frame>,
}
