//! Scene-graph extraction for static FNV meshes (bs_version 34).
//! std only, no unsafe. Per-block errors collected; never panics on bad data.

use crate::{block_bytes, parse_texture_set, Nif, NifError};
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct Scene {
    pub roots: Vec<usize>,
    pub nodes: Vec<SceneNode>,
    pub errors: Vec<(usize, String)>,
}

#[derive(Debug, Clone)]
pub enum SceneNode {
    Node(NodeData),
    Shape(ShapeData),
    Other,
}

#[derive(Debug, Clone, Copy)]
pub struct Transform {
    pub translation: [f32; 3],
    pub rotation: [[f32; 3]; 3], // row-major after load
    pub scale: f32,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            translation: [0.0; 3],
            rotation: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            scale: 1.0,
        }
    }
}

impl Transform {
    /// Compose child-to-parent: out = parent * local  (v' = R·(s·v) + t)
    pub fn mul(&self, child: &Transform) -> Transform {
        let mut r = [[0.0f32; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                r[i][j] = self.rotation[i][0] * child.rotation[0][j]
                    + self.rotation[i][1] * child.rotation[1][j]
                    + self.rotation[i][2] * child.rotation[2][j];
            }
        }
        let mut t = [0.0f32; 3];
        for i in 0..3 {
            t[i] = self.rotation[i][0] * child.translation[0] * self.scale
                + self.rotation[i][1] * child.translation[1] * self.scale
                + self.rotation[i][2] * child.translation[2] * self.scale
                + self.translation[i];
        }
        Transform {
            translation: t,
            rotation: r,
            scale: self.scale * child.scale,
        }
    }

    pub fn transform_point(&self, p: [f32; 3]) -> [f32; 3] {
        let s = self.scale;
        [
            self.rotation[0][0] * p[0] * s
                + self.rotation[0][1] * p[1] * s
                + self.rotation[0][2] * p[2] * s
                + self.translation[0],
            self.rotation[1][0] * p[0] * s
                + self.rotation[1][1] * p[1] * s
                + self.rotation[1][2] * p[2] * s
                + self.translation[1],
            self.rotation[2][0] * p[0] * s
                + self.rotation[2][1] * p[1] * s
                + self.rotation[2][2] * p[2] * s
                + self.translation[2],
        ]
    }

    pub fn transform_normal(&self, n: [f32; 3]) -> [f32; 3] {
        // rotation only (assume uniform scale)
        let mut out = [
            self.rotation[0][0] * n[0] + self.rotation[0][1] * n[1] + self.rotation[0][2] * n[2],
            self.rotation[1][0] * n[0] + self.rotation[1][1] * n[1] + self.rotation[1][2] * n[2],
            self.rotation[2][0] * n[0] + self.rotation[2][1] * n[1] + self.rotation[2][2] * n[2],
        ];
        let len = (out[0] * out[0] + out[1] * out[1] + out[2] * out[2]).sqrt();
        if len > 1e-8 {
            out[0] /= len;
            out[1] /= len;
            out[2] /= len;
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct NodeData {
    pub name: Option<String>,
    pub flags: u32,
    pub transform: Transform,
    pub children: Vec<i32>,
    pub properties: Vec<i32>,
    pub extra_data: Vec<i32>,
}

#[derive(Debug, Clone)]
pub struct ShapeData {
    pub name: Option<String>,
    pub flags: u32,
    pub transform: Transform,
    pub properties: Vec<i32>,
    pub data: i32,
    pub skin: i32,
}

#[derive(Debug, Clone, Default)]
pub struct Mesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub colors: Vec<[f32; 4]>,
    pub uvs: Vec<[f32; 2]>,
    pub triangles: Vec<[u16; 3]>,
}

#[derive(Debug, Clone)]
pub struct Material {
    pub textures: Vec<String>,
    pub shader_flags: u32,
    pub shader_flags2: u32,
    pub alpha: Option<(u16, u8)>,
    pub two_sided: bool,
    pub vertex_colors: bool,
    pub decal: bool,
    pub glow: bool,
    pub emissive: [f32; 3],
    pub alpha_mul: f32,
    /// c-040 (round 16): NiZBufferProperty flags (bit 0 z-test, bit 1 z-write); None = not present (engine default: test+write)
    pub zbuf: Option<u16>,
}

impl Default for Material {
    fn default() -> Self {
        Self {
            textures: Vec::new(),
            shader_flags: 0,
            shader_flags2: 0,
            alpha: None,
            two_sided: false,
            vertex_colors: false,
            decal: false,
            glow: false,
            emissive: [0.0; 3],
            alpha_mul: 1.0,
            zbuf: None,
        }
    }
}

// ---------- cursor ----------
struct Cur<'a> {
    d: &'a [u8],
    p: usize,
}
impl<'a> Cur<'a> {
    fn new(d: &'a [u8]) -> Self {
        Self { d, p: 0 }
    }
    fn need(&self, n: usize) -> Result<(), NifError> {
        if self.d.len().saturating_sub(self.p) < n {
            Err(NifError::Eof {
                at: self.p,
                need: n,
            })
        } else {
            Ok(())
        }
    }
    fn u8(&mut self) -> Result<u8, NifError> {
        self.need(1)?;
        let v = self.d[self.p];
        self.p += 1;
        Ok(v)
    }
    fn u16(&mut self) -> Result<u16, NifError> {
        self.need(2)?;
        let v = u16::from_le_bytes([self.d[self.p], self.d[self.p + 1]]);
        self.p += 2;
        Ok(v)
    }
    #[allow(dead_code)]
    fn i16(&mut self) -> Result<i16, NifError> {
        Ok(self.u16()? as i16)
    }
    fn u32(&mut self) -> Result<u32, NifError> {
        self.need(4)?;
        let v = u32::from_le_bytes([
            self.d[self.p],
            self.d[self.p + 1],
            self.d[self.p + 2],
            self.d[self.p + 3],
        ]);
        self.p += 4;
        Ok(v)
    }
    fn i32(&mut self) -> Result<i32, NifError> {
        Ok(self.u32()? as i32)
    }
    fn f32(&mut self) -> Result<f32, NifError> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn skip(&mut self, n: usize) -> Result<(), NifError> {
        self.need(n)?;
        self.p += n;
        Ok(())
    }
    fn vec3(&mut self) -> Result<[f32; 3], NifError> {
        Ok([self.f32()?, self.f32()?, self.f32()?])
    }
    fn mat33(&mut self) -> Result<[[f32; 3]; 3], NifError> {
        // file is column-major: m11 m21 m31 m12 m22 m32 m13 m23 m33
        let m11 = self.f32()?;
        let m21 = self.f32()?;
        let m31 = self.f32()?;
        let m12 = self.f32()?;
        let m22 = self.f32()?;
        let m32 = self.f32()?;
        let m13 = self.f32()?;
        let m23 = self.f32()?;
        let m33 = self.f32()?;
        Ok([[m11, m12, m13], [m21, m22, m23], [m31, m32, m33]])
    }
    fn string_idx(&mut self, nif: &Nif) -> Result<Option<String>, NifError> {
        let i = self.i32()?;
        if i < 0 {
            return Ok(None);
        }
        Ok(nif.strings.get(i as usize).cloned())
    }
    fn ref_array(&mut self) -> Result<Vec<i32>, NifError> {
        let n = self.u32()? as usize;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(self.i32()?);
        }
        Ok(v)
    }
    fn sized_string(&mut self) -> Result<String, NifError> {
        let len = self.u32()? as usize;
        self.need(len)?;
        let b = &self.d[self.p..self.p + len];
        self.p += len;
        let end = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        Ok(String::from_utf8_lossy(&b[..end]).into_owned())
    }
}

fn assert_consumed(c: &Cur, block_len: usize, bi: usize, errors: &mut Vec<(usize, String)>) {
    if c.p != block_len {
        errors.push((
            bi,
            format!("size mismatch: expected {block_len}, consumed {}", c.p),
        ));
    }
}

// ---------- parsers ----------

fn parse_object_net(c: &mut Cur, nif: &Nif) -> Result<(Option<String>, Vec<i32>, i32), NifError> {
    let name = c.string_idx(nif)?;
    let extra = c.ref_array()?;
    let controller = c.i32()?;
    Ok((name, extra, controller))
}

fn parse_av_object(
    c: &mut Cur,
    nif: &Nif,
) -> Result<(Option<String>, u32, Transform, Vec<i32>, Vec<i32>, i32), NifError> {
    let (name, extra, _ctrl) = parse_object_net(c, nif)?;
    let flags = c.u32()?;
    let translation = c.vec3()?;
    // c-025: NiAVObject rotation is stored transposed relative to our row-major v' = R·v. Proof: the saloon ceiling
    // fan's blades came out vertical (area-weighted |nz| 0.14); transposed they are horizontal (0.78). Owner saw
    // misplaced kit pieces + a tilted fan on the device (v13 screenshots, logs/screens/).
    let stored = c.mat33()?;
    let mut rotation = stored;
    if std::env::var("FNV_NIF_NOT").is_err() { for i in 0..3 { for j in 0..3 { rotation[i][j] = stored[j][i]; } } }
    let scale = c.f32()?;
    let properties = c.ref_array()?;
    let collision = c.i32()?;
    Ok((
        name,
        flags,
        Transform {
            translation,
            rotation,
            scale,
        },
        properties,
        extra,
        collision,
    ))
}

fn parse_node_block(
    c: &mut Cur,
    nif: &Nif,
    type_name: &str,
) -> Result<NodeData, NifError> {
    let (name, flags, transform, properties, extra, _coll) = parse_av_object(c, nif)?;
    let children = c.ref_array()?;
    let _effects = c.ref_array()?;
    // optional extra fields for specialised nodes — skip remaining by not asserting yet
    // BSMultiBoundNode, BSOrderedNode, etc. have trailing fields; we leave them unread
    // and let assert_consumed report if the lead wants strictness. For bake we only
    // need children/transform.
    let _ = type_name;
    Ok(NodeData {
        name,
        flags,
        transform,
        children,
        properties,
        extra_data: extra,
    })
}

fn parse_shape_block(c: &mut Cur, nif: &Nif) -> Result<ShapeData, NifError> {
    let (name, flags, transform, properties, _extra, _coll) = parse_av_object(c, nif)?;
    let data = c.i32()?;
    let skin = c.i32()?;
    let num_mat = c.u32()? as usize;
    for _ in 0..num_mat {
        let _ = c.string_idx(nif)?;
    }
    for _ in 0..num_mat {
        let _ = c.i32()?;
    }
    let _active = c.i32()?;
    let _needs = c.u8()?;
    Ok(ShapeData {
        name,
        flags,
        transform,
        properties,
        data,
        skin,
    })
}

pub fn parse_scene(nif: &Nif, bytes: &[u8]) -> Scene {
    let mut nodes = Vec::with_capacity(nif.blocks.len());
    let mut errors = Vec::new();

    for (bi, info) in nif.blocks.iter().enumerate() {
        let blk = block_bytes(nif, bytes, bi);
        let mut c = Cur::new(blk);
        let tn = info.type_name.as_str();
        let node = if tn == "NiNode"
            || tn == "BSFadeNode"
            || tn == "RootCollisionNode"
            || tn == "BSMultiBoundNode"
            || tn == "BSOrderedNode"
            || tn == "NiBillboardNode"
            || tn == "NiSwitchNode"
            || tn == "BSValueNode"
            || tn == "NiLODNode"
            || tn == "BSLeafAnimNode"
            || tn == "BSTreeNode"
        {
            match parse_node_block(&mut c, nif, tn) {
                Ok(nd) => {
                    // specialised nodes may have extra trailing fields — do not
                    // force full consumption for them; only for plain NiNode/BSFadeNode
                    if tn == "NiNode" || tn == "BSFadeNode" || tn == "RootCollisionNode" {
                        assert_consumed(&c, blk.len(), bi, &mut errors);
                    }
                    SceneNode::Node(nd)
                }
                Err(e) => {
                    errors.push((bi, e.to_string()));
                    SceneNode::Other
                }
            }
        } else if tn == "NiTriShape" || tn == "NiTriStrips" {
            match parse_shape_block(&mut c, nif) {
                Ok(sd) => {
                    assert_consumed(&c, blk.len(), bi, &mut errors);
                    SceneNode::Shape(sd)
                }
                Err(e) => {
                    errors.push((bi, e.to_string()));
                    SceneNode::Other
                }
            }
        } else {
            SceneNode::Other
        };
        nodes.push(node);
    }

    let roots: Vec<usize> = nif
        .roots
        .iter()
        .filter(|&&r| r >= 0)
        .map(|&r| r as usize)
        .collect();

    Scene {
        roots,
        nodes,
        errors,
    }
}

pub fn parse_mesh(nif: &Nif, bytes: &[u8], data_block: usize) -> Result<Mesh, NifError> {
    if data_block >= nif.blocks.len() {
        return Err(NifError::Other("data block OOB".into()));
    }
    let info = &nif.blocks[data_block];
    let blk = block_bytes(nif, bytes, data_block);
    let mut c = Cur::new(blk);
    let mut mesh = Mesh::default();

    let _group = c.i32()?;
    let nv = c.u16()? as usize;
    let _keep = c.u8()?;
    let _comp = c.u8()?;
    let has_v = c.u8()? != 0;
    if has_v {
        mesh.positions.reserve(nv);
        for _ in 0..nv {
            mesh.positions.push(c.vec3()?);
        }
    } else {
        mesh.positions.resize(nv, [0.0; 3]);
    }

    let bs_flags = c.u16()?;
    let num_uv = (bs_flags & 1) as usize;
    let has_tangents = (bs_flags & 0x1000) != 0;

    let has_n = c.u8()? != 0;
    if has_n {
        mesh.normals.reserve(nv);
        for _ in 0..nv {
            mesh.normals.push(c.vec3()?);
        }
        if has_tangents {
            c.skip(nv * 12)?; // tangents
            c.skip(nv * 12)?; // bitangents
        }
    }

    let _center = c.vec3()?;
    let _radius = c.f32()?;

    let has_c = c.u8()? != 0;
    if has_c {
        mesh.colors.reserve(nv);
        for _ in 0..nv {
            mesh.colors
                .push([c.f32()?, c.f32()?, c.f32()?, c.f32()?]);
        }
    }

    if num_uv > 0 {
        mesh.uvs.reserve(nv);
        for _ in 0..nv {
            mesh.uvs.push([c.f32()?, c.f32()?]);
        }
        // extra UV sets
        for _ in 1..num_uv {
            c.skip(nv * 8)?;
        }
    }

    let _cons = c.u16()?;
    let _add = c.i32()?;
    let _num_tri = c.u16()?;

    if info.type_name == "NiTriShapeData" {
        let _pts = c.u32()?;
        let has_t = c.u8()? != 0;
        if has_t {
            let ntri = _num_tri as usize;
            for _ in 0..ntri {
                let a = c.u16()?;
                let b = c.u16()?;
                let cc = c.u16()?;
                if a != b && b != cc && a != cc {
                    mesh.triangles.push([a, b, cc]);
                }
            }
        }
        let nmg = c.u16()? as usize;
        for _ in 0..nmg {
            let n = c.u16()? as usize;
            c.skip(n * 2)?;
        }
    } else if info.type_name == "NiTriStripsData" {
        let nstrips = c.u16()? as usize;
        let mut lens = Vec::with_capacity(nstrips);
        for _ in 0..nstrips {
            lens.push(c.u16()? as usize);
        }
        let has_p = c.u8()? != 0;
        if has_p {
            for (si, &len) in lens.iter().enumerate() {
                let mut strip = Vec::with_capacity(len);
                for _ in 0..len {
                    strip.push(c.u16()?);
                }
                // convert strip → triangles; flip winding on odd strips
                for i in 0..len.saturating_sub(2) {
                    let (a, b, cc) = if (i + si) % 2 == 0 {
                        (strip[i], strip[i + 1], strip[i + 2])
                    } else {
                        (strip[i + 1], strip[i], strip[i + 2])
                    };
                    if a != b && b != cc && a != cc {
                        mesh.triangles.push([a, b, cc]);
                    }
                }
            }
        }
    } else {
        return Err(NifError::Other(format!(
            "not geom data: {}",
            info.type_name
        )));
    }

    if c.p != blk.len() {
        return Err(NifError::Size {
            block: data_block,
            expected: blk.len() as u32,
            consumed: c.p,
        });
    }
    Ok(mesh)
}

// FNV NIFs use 20.2.0.7 / User 11 / Bethesda version 34. These readers follow
// NifTools nif.xml: NiSkinInstance, NiSkinData, NiSkinPartition, BoneData,
// SkinPartition, NiTransform and NiBound (the pre-SSE partition layout).
#[derive(Clone, Debug)]
struct SkinBoneData {
    /// NiSkinData::BoneData Skin Transform: skinned-object space -> bone space.
    skin_to_bone: Transform,
    weights: Vec<(usize, f32)>,
}

#[derive(Clone, Debug)]
struct SkinInstanceData {
    data_ref: i32,
    partition_ref: i32,
    skeleton_root: i32,
    bone_refs: Vec<i32>,
}

fn skin_error(message: impl Into<String>) -> NifError {
    NifError::Other(format!("skin: {}", message.into()))
}

fn bounded_count(value: u32, what: &str, max: usize) -> Result<usize, NifError> {
    let value = value as usize;
    if value > max {
        return Err(skin_error(format!("{what} count {value} exceeds {max}")));
    }
    Ok(value)
}

/// NiTransform is Matrix33, Translation, Scale (nif.xml). Matrix33 uses the
/// same on-disk column-major convention as NiAVObject::Rotation above.
fn read_skin_transform(c: &mut Cur<'_>) -> Result<Transform, NifError> {
    let stored = c.mat33()?;
    let mut rotation = stored;
    if std::env::var("FNV_NIF_NOT").is_err() {
        for i in 0..3 {
            for j in 0..3 {
                rotation[i][j] = stored[j][i];
            }
        }
    }
    Ok(Transform {
        rotation,
        translation: c.vec3()?,
        scale: c.f32()?,
    })
}

fn inverse_transform(value: &Transform) -> Option<Transform> {
    if !value.scale.is_finite() || value.scale.abs() < 1.0e-8 {
        return None;
    }
    let mut rotation = [[0.0f32; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            rotation[i][j] = value.rotation[j][i];
        }
    }
    let mut translation = [0.0f32; 3];
    for i in 0..3 {
        translation[i] = -(rotation[i][0] * value.translation[0]
            + rotation[i][1] * value.translation[1]
            + rotation[i][2] * value.translation[2]) / value.scale;
    }
    Some(Transform { translation, rotation, scale: 1.0 / value.scale })
}

fn parse_skin_instance(
    nif: &Nif,
    bytes: &[u8],
    skin_block: usize,
) -> Result<SkinInstanceData, NifError> {
    let info = nif.blocks.get(skin_block)
        .ok_or_else(|| skin_error("NiSkinInstance block index out of range"))?;
    let is_dismember = match info.type_name.as_str() {
        "NiSkinInstance" => false,
        "BSDismemberSkinInstance" => true,
        other => return Err(skin_error(format!("block {skin_block} is {other}, not a supported skin instance"))),
    };
    let mut c = Cur::new(block_bytes(nif, bytes, skin_block));
    let data_ref = c.i32()?;
    let partition_ref = c.i32()?;
    let skeleton_root = c.i32()?;
    let count = bounded_count(c.u32()?, "NiSkinInstance bones", 4096)?;
    let mut bone_refs = Vec::with_capacity(count);
    for _ in 0..count {
        bone_refs.push(c.i32()?);
    }
    // Fallout 3 / New Vegas BSDismemberSkinInstance appends one u32 count
    // followed by (Part Flag:u16, Body Part:u16) entries. They affect runtime
    // gore visibility, not bind-pose vertex transforms.
    if is_dismember {
        let partitions = bounded_count(c.u32()?, "BSDismember partitions", 256)?;
        for _ in 0..partitions { c.u16()?; c.u16()?; }
    }
    if c.p != c.d.len() {
        return Err(skin_error(format!("NiSkinInstance block has {} trailing bytes", c.d.len() - c.p)));
    }
    Ok(SkinInstanceData { data_ref, partition_ref, skeleton_root, bone_refs })
}

fn parse_skin_data(
    nif: &Nif,
    bytes: &[u8],
    data_block: usize,
) -> Result<(Transform, Vec<SkinBoneData>), NifError> {
    let info = nif.blocks.get(data_block)
        .ok_or_else(|| skin_error("NiSkinData block index out of range"))?;
    if info.type_name != "NiSkinData" {
        return Err(skin_error(format!("block {data_block} is {}, not NiSkinData", info.type_name)));
    }
    let block = block_bytes(nif, bytes, data_block);
    let mut c = Cur::new(block);
    let skin_transform = read_skin_transform(&mut c)?;
    let count = bounded_count(c.u32()?, "NiSkinData bones", 4096)?;
    let has_vertex_weights = c.u8()? != 0;
    let mut bones = Vec::with_capacity(count);
    for _ in 0..count {
        let skin_to_bone = read_skin_transform(&mut c)?;
        let _bound_center = c.vec3()?;
        let _bound_radius = c.f32()?;
        let weight_count = c.u16()? as usize;
        let mut weights = Vec::with_capacity(if has_vertex_weights { weight_count } else { 0 });
        if has_vertex_weights {
            for _ in 0..weight_count {
                let vertex = c.u16()? as usize;
                let weight = c.f32()?;
                if weight.is_finite() && weight > 0.0 {
                    weights.push((vertex, weight));
                }
            }
        }
        bones.push(SkinBoneData { skin_to_bone, weights });
    }
    if c.p != block.len() {
        return Err(skin_error(format!("NiSkinData block has {} trailing bytes", block.len() - c.p)));
    }
    Ok((skin_transform, bones))
}

/// Decode partition influences and remap partition-local faces to geometry
/// vertex indices. A present partition is authoritative: NiSkinData weights
/// are used only when the instance has no NiSkinPartition.
fn parse_partition_data(
    nif: &Nif,
    bytes: &[u8],
    partition_block: usize,
    vertex_count: usize,
) -> Result<(Vec<Vec<(usize, f32)>>, Vec<[u16; 3]>), NifError> {
    let info = nif.blocks.get(partition_block)
        .ok_or_else(|| skin_error("NiSkinPartition block index out of range"))?;
    if info.type_name != "NiSkinPartition" {
        return Err(skin_error(format!("block {partition_block} is {}, not NiSkinPartition", info.type_name)));
    }
    let block = block_bytes(nif, bytes, partition_block);
    let mut c = Cur::new(block);
    let partition_count = bounded_count(c.u32()?, "NiSkinPartition partitions", 4096)?;
    let mut influences = vec![Vec::<(usize, f32)>::new(); vertex_count];
    let mut triangles = Vec::<[u16; 3]>::new();

    for partition_index in 0..partition_count {
        let local_vertices = c.u16()? as usize;
        let triangle_count = c.u16()? as usize;
        let local_bones = c.u16()? as usize;
        let strip_count = c.u16()? as usize;
        let weights_per_vertex = c.u16()? as usize;
        if local_bones > 256 || weights_per_vertex > 16 {
            return Err(skin_error(format!("partition {partition_index} has unreasonable dimensions")));
        }

        let mut bone_map = Vec::with_capacity(local_bones);
        for _ in 0..local_bones {
            bone_map.push(c.u16()? as usize);
        }

        let has_vertex_map = c.u8()? != 0;
        let mut vertex_map = Vec::with_capacity(local_vertices);
        if has_vertex_map {
            for _ in 0..local_vertices {
                vertex_map.push(c.u16()? as usize);
            }
        } else {
            vertex_map.extend(0..local_vertices);
        }

        let has_weights = c.u8()? != 0;
        let influence_slots = local_vertices.checked_mul(weights_per_vertex)
            .ok_or_else(|| skin_error("partition influence count overflow"))?;
        let mut weights = Vec::with_capacity(if has_weights { influence_slots } else { 0 });
        if has_weights {
            for _ in 0..influence_slots {
                weights.push(c.f32()?);
            }
        }

        let mut strip_lengths = Vec::with_capacity(strip_count);
        for _ in 0..strip_count {
            strip_lengths.push(c.u16()? as usize);
        }
        let has_faces = c.u8()? != 0;
        if has_faces && strip_count != 0 {
            for length in strip_lengths {
                let mut strip = Vec::with_capacity(length);
                for _ in 0..length {
                    strip.push(c.u16()? as usize);
                }
                for i in 0..length.saturating_sub(2) {
                    let (a, b, d) = if i % 2 == 0 {
                        (strip[i], strip[i + 1], strip[i + 2])
                    } else {
                        (strip[i + 1], strip[i], strip[i + 2])
                    };
                    append_partition_triangle(&mut triangles, &vertex_map, vertex_count, [a, b, d]);
                }
            }
        } else if has_faces {
            for _ in 0..triangle_count {
                let face = [c.u16()? as usize, c.u16()? as usize, c.u16()? as usize];
                append_partition_triangle(&mut triangles, &vertex_map, vertex_count, face);
            }
        }

        let has_bone_indices = c.u8()? != 0;
        let mut bone_indices = Vec::with_capacity(if has_bone_indices { influence_slots } else { 0 });
        if has_bone_indices {
            for _ in 0..influence_slots {
                bone_indices.push(c.u8()? as usize);
            }
        }

        if has_weights && has_bone_indices {
            for local_vertex in 0..local_vertices {
                let Some(&mesh_vertex) = vertex_map.get(local_vertex) else { continue };
                if mesh_vertex >= vertex_count { continue; }
                for slot in 0..weights_per_vertex {
                    let at = local_vertex * weights_per_vertex + slot;
                    let weight = weights[at];
                    if !weight.is_finite() || weight <= 0.0 { continue; }
                    if let Some(&global_bone) = bone_map.get(bone_indices[at]) {
                        influences[mesh_vertex].push((global_bone, weight));
                    }
                }
            }
        }
    }

    if c.p != block.len() {
        return Err(skin_error(format!("NiSkinPartition block has {} trailing bytes", block.len() - c.p)));
    }
    Ok((influences, triangles))
}

fn append_partition_triangle(
    output: &mut Vec<[u16; 3]>,
    vertex_map: &[usize],
    vertex_count: usize,
    local: [usize; 3],
) {
    let mut mapped = [0u16; 3];
    for axis in 0..3 {
        let Some(&vertex) = vertex_map.get(local[axis]) else { return };
        if vertex >= vertex_count || vertex > u16::MAX as usize { return; }
        mapped[axis] = vertex as u16;
    }
    if mapped[0] != mapped[1] && mapped[1] != mapped[2] && mapped[0] != mapped[2] {
        output.push(mapped);
    }
}

/// Node transforms in the NIF's own model coordinate system (root transforms
/// are retained here; world_shapes applies the renderer's root replacement).
pub fn node_world_transforms(scene: &Scene) -> HashMap<String, Transform> {
    fn visit(
        scene: &Scene,
        index: usize,
        parent: &Transform,
        path: &mut Vec<usize>,
        output: &mut HashMap<String, Transform>,
    ) {
        if index >= scene.nodes.len() || path.contains(&index) { return; }
        let SceneNode::Node(node) = &scene.nodes[index] else { return };
        let world = parent.mul(&node.transform);
        if let Some(name) = node.name.as_ref() {
            output.insert(name.clone(), world);
        }
        path.push(index);
        for &child in &node.children {
            if child >= 0 { visit(scene, child as usize, &world, path, output); }
        }
        path.pop();
    }

    let mut output = HashMap::new();
    let mut path = Vec::new();
    let identity = Transform::default();
    for &root in &scene.roots {
        visit(scene, root, &identity, &mut path, &mut output);
    }
    output
}

fn parent_node_name(scene: &Scene, target: usize) -> Option<String> {
    fn find(
        scene: &Scene,
        index: usize,
        target: usize,
        path: &mut Vec<usize>,
    ) -> Option<String> {
        if index >= scene.nodes.len() || path.contains(&index) { return None; }
        let SceneNode::Node(node) = &scene.nodes[index] else { return None };
        path.push(index);
        for &child in &node.children {
            if child < 0 { continue; }
            let child = child as usize;
            if child == target {
                path.pop();
                return node.name.clone();
            }
            if let Some(name) = find(scene, child, target, path) {
                path.pop();
                return Some(name);
            }
        }
        path.pop();
        None
    }

    let mut path = Vec::new();
    for &root in &scene.roots {
        if root == target { return None; }
        if let Some(name) = find(scene, root, target, &mut path) {
            return Some(name);
        }
    }
    None
}

fn shape_world_transform(scene: &Scene, target: usize) -> Option<Transform> {
    fn visit(
        scene: &Scene,
        index: usize,
        parent: &Transform,
        target: usize,
        path: &mut Vec<usize>,
    ) -> Option<Transform> {
        if index >= scene.nodes.len() || path.contains(&index) { return None; }
        match &scene.nodes[index] {
            SceneNode::Node(node) => {
                if node.name.as_deref().map_or(false, |name| name.contains("EditorMarker"))
                    || node.flags & 1 != 0 { return None; }
                let is_root = scene.roots.contains(&index) && std::env::var("FNV_ROOT_KEEP").is_err();
                let world = if is_root { *parent } else { parent.mul(&node.transform) };
                path.push(index);
                for &child in &node.children {
                    if child >= 0 {
                        if let Some(found) = visit(scene, child as usize, &world, target, path) {
                            path.pop();
                            return Some(found);
                        }
                    }
                }
                path.pop();
                None
            }
            SceneNode::Shape(shape) if index == target => {
                if shape.flags & 1 != 0
                    || shape.name.as_deref().map_or(false, |name| name.contains("EditorMarker")) {
                    None
                } else {
                    Some(parent.mul(&shape.transform))
                }
            }
            _ => None,
        }
    }

    let mut path = Vec::new();
    let identity = Transform::default();
    for &root in &scene.roots {
        if let Some(found) = visit(scene, root, &identity, target, &mut path) {
            return Some(found);
        }
    }
    None
}

/// Apply resolved bind-pose matrices to a geometry vertex buffer. Keeping this
/// operation independent from NIF block parsing allows synthetic tests.
fn apply_skin_matrices(
    mesh: &Mesh,
    bone_matrices: &[Transform],
    influences: &[Vec<(usize, f32)>],
) -> Result<Mesh, NifError> {
    if influences.len() != mesh.positions.len() {
        return Err(skin_error("influence count does not match mesh vertex count"));
    }
    let mut posed = mesh.clone();
    for vertex in 0..mesh.positions.len() {
        let vertex_weights = &influences[vertex];
        let has_weight = vertex_weights.iter()
            .any(|(bone, weight)| *bone < bone_matrices.len() && weight.is_finite() && *weight > 0.0);
        if !has_weight {
            return Err(skin_error(format!("vertex {vertex} has no valid bone weights")));
        }
        let source_position = mesh.positions[vertex];
        let source_normal = mesh.normals.get(vertex).copied().unwrap_or([0.0, 0.0, 1.0]);
        let mut position = [0.0f32; 3];
        let mut normal = [0.0f32; 3];
        for &(bone_index, raw_weight) in vertex_weights {
            if bone_index >= bone_matrices.len() || !raw_weight.is_finite() || raw_weight <= 0.0 {
                continue;
            }
            // Preserve serialized weights exactly; the engine does not renormalize them.
            let weight = raw_weight;
            let matrix = &bone_matrices[bone_index];
            let p = matrix.transform_point(source_position);
            let n = matrix.transform_normal(source_normal);
            for axis in 0..3 {
                position[axis] += p[axis] * weight;
                normal[axis] += n[axis] * weight;
            }
        }
        posed.positions[vertex] = position;
        if vertex < posed.normals.len() {
            let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
            posed.normals[vertex] = if length > 1.0e-8 {
                [normal[0] / length, normal[1] / length, normal[2] / length]
            } else { source_normal };
        }
    }
    Ok(posed)
}

/// Return one skinned shape's vertices in bind pose and model coordinates.
/// `external_bones` substitutes a separate actor skeleton by matching node
/// names; pass None for flags, banners and other self-contained skinned models.
///
/// Gamebryo's documented matrix is
/// RootParentToSkin * BoneToRootParent * SkinToBone. BoneToRootParent is the
/// current bone world transform factored by the inverse root-parent transform.
/// See the original NiSkinInstance help and NifTools nif.xml.
pub fn bind_pose_mesh(
    nif: &Nif,
    bytes: &[u8],
    scene: &Scene,
    shape_index: usize,
    external_bones: Option<&HashMap<String, Transform>>,
) -> Result<Mesh, NifError> {
    let shape = match scene.nodes.get(shape_index) {
        Some(SceneNode::Shape(shape)) if shape.skin >= 0 => shape,
        _ => return Err(skin_error("shape index is not skinned")),
    };
    let mut mesh = parse_mesh(nif, bytes, shape.data as usize)?;
    // Morph target 0 is the base vertex stream. Apply it before the
    // NiSkinInstance matrices below, which transform the source vertices from
    // skin space through each bone and back into the skinned object's space.
    if let Some(morph_data) = geom_morph_data_for_shape(nif, bytes, shape_index) {
        if let Ok(positions) = parse_morph_base_positions(
            nif, bytes, morph_data, mesh.positions.len(),
        ) {
            mesh.positions = positions;
        }
    }
    let instance = parse_skin_instance(nif, bytes, shape.skin as usize)?;
    if instance.data_ref < 0 {
        return Err(skin_error("NiSkinInstance has no NiSkinData"));
    }
    let (root_parent_to_skin, skin_bones) = parse_skin_data(nif, bytes, instance.data_ref as usize)?;
    if instance.bone_refs.len() != skin_bones.len() {
        return Err(skin_error(format!("NiSkinInstance has {} bones but NiSkinData has {}", instance.bone_refs.len(), skin_bones.len())));
    }

    let local_nodes = node_world_transforms(scene);
    let skeleton_root_name = if instance.skeleton_root >= 0 {
        match scene.nodes.get(instance.skeleton_root as usize) {
            Some(SceneNode::Node(node)) => node.name.as_deref(),
            _ => None,
        }
    } else { None };
    let root_parent_world = skeleton_root_name
        .and_then(|_| parent_node_name(scene, instance.skeleton_root as usize))
        .and_then(|name| external_bones.and_then(|m| m.get(&name)).or_else(|| local_nodes.get(&name)))
        .copied()
        .unwrap_or_default();
    let root_parent_inverse = inverse_transform(&root_parent_world)
        .ok_or_else(|| skin_error("skeleton root parent has a singular transform"))?;

    let mut bone_matrices = Vec::with_capacity(instance.bone_refs.len());
    for (bone_index, &bone_ref) in instance.bone_refs.iter().enumerate() {
        if bone_ref < 0 { return Err(skin_error(format!("negative bone reference at index {bone_index}"))); }
        let name = match scene.nodes.get(bone_ref as usize) {
            Some(SceneNode::Node(node)) => node.name.as_deref(),
            _ => None,
        }.ok_or_else(|| skin_error(format!("bone {bone_index} is not a named NiNode")))?;
        let bone_world = external_bones.and_then(|m| m.get(name))
            .or_else(|| local_nodes.get(name))
            .copied()
            .ok_or_else(|| skin_error(format!("bone node {name:?} is absent from both skeletons")))?;
        let bone_to_root_parent = root_parent_inverse.mul(&bone_world);
        bone_matrices.push(
            root_parent_to_skin.mul(&bone_to_root_parent).mul(&skin_bones[bone_index].skin_to_bone)
        );
    }

    let (influences, partition_triangles) = if instance.partition_ref >= 0 {
        // Match NifSkope: a present partition is authoritative; NiSkinData
        // per-bone weights are ignored in this branch.
        parse_partition_data(nif, bytes, instance.partition_ref as usize, mesh.positions.len())?
    } else {
        let mut weights = vec![Vec::new(); mesh.positions.len()];
        for (bone_index, bone) in skin_bones.iter().enumerate() {
            for &(vertex, weight) in &bone.weights {
                if vertex < weights.len() && weight.is_finite() && weight > 0.0 {
                    weights[vertex].push((bone_index, weight));
                }
            }
        }
        (weights, Vec::new())
    };

    let mut posed = apply_skin_matrices(&mesh, &bone_matrices, &influences)?;
    if instance.partition_ref >= 0 {
        posed.triangles = partition_triangles;
    }
    let shape_world = shape_world_transform(scene, shape_index)
        .ok_or_else(|| skin_error("skinned shape is not reachable from a visible scene root"))?;
    for position in &mut posed.positions { *position = shape_world.transform_point(*position); }
    for normal in &mut posed.normals { *normal = shape_world.transform_normal(*normal); }
    Ok(posed)
}
/// Return the NiMorphData block attached to a shape by a NiGeomMorpherController.
///
/// FNV's 20.2.0.7 NiGeomMorpherController extends NiMorpherController, which extends NiTimeController:
/// Next Controller, Flags, Frequency, Phase, Start Time, Stop Time, Target,
/// NiMorpherController::Data, Always Update. The Target pointer is a block index.
/// We scan the controller blocks rather than relying on the ObjectNET controller
/// link, which parse_av_object intentionally does not currently retain.
fn geom_morph_data_for_shape(nif: &Nif, bytes: &[u8], shape_index: usize) -> Option<usize> {
    let target_shape = i32::try_from(shape_index).ok()?;
    for (bi, info) in nif.blocks.iter().enumerate() {
        if info.type_name != "NiGeomMorpherController" {
            continue;
        }
        let mut c = Cur::new(block_bytes(nif, bytes, bi));
        let parsed = (|| -> Result<(i32, i32), NifError> {
            let _next_controller = c.i32()?;
            let _flags = c.u16()?;
            for _ in 0..4 {
                let _ = c.f32()?;
            }
            let target = c.i32()?;
            let data = c.i32()?;
            let _always_update = c.u8()?;
            Ok((target, data))
        })();
        if let Ok((target, data)) = parsed {
            if target == target_shape && data >= 0 {
                let data_index = data as usize;
                if nif.blocks.get(data_index).map(|b| b.type_name.as_str()) == Some("NiMorphData") {
                    return Some(data_index);
                }
            }
        }
    }
    None
}

/// Read the first Morph target from NiMorphData. NifXML defines each Morph as
/// Num Keys, Interpolation, scalar keys, then Num Vertices Vector3 values.
/// Morph[0] is the original/base shape; later targets are the animated morphs.
/// The returned positions are deliberately applied before the shape transform.
fn parse_morph_base_positions(
    nif: &Nif,
    bytes: &[u8],
    data_block: usize,
    expected_vertices: usize,
) -> Result<Vec<[f32; 3]>, NifError> {
    let info = nif
        .blocks
        .get(data_block)
        .ok_or_else(|| NifError::Other("NiMorphData block OOB".into()))?;
    if info.type_name != "NiMorphData" {
        return Err(NifError::Other("morph reference is not NiMorphData".into()));
    }
    let blk = block_bytes(nif, bytes, data_block);
    let mut c = Cur::new(blk);
    let num_morphs = c.u32()? as usize;
    let num_vertices = c.u32()? as usize;
    let relative_targets = c.u8()?;
    if relative_targets > 1 {
        return Err(NifError::Other(format!("invalid NiMorphData Relative Targets {relative_targets}")));
    }
    if num_morphs == 0 {
        return Err(NifError::Other("NiMorphData has no morph targets".into()));
    }
    if num_vertices != expected_vertices {
        return Err(NifError::Other(format!(
            "NiMorphData has {num_vertices} vertices, geometry has {expected_vertices}"
        )));
    }
    let vector_bytes = num_vertices
        .checked_mul(12)
        .ok_or_else(|| NifError::Other("NiMorphData vector byte count overflow".into()))?;
    // Every Morph has an 8-byte key header (even when Num Keys is zero) and
    // exactly Num Vertices vectors. Reject impossible counts before looping.
    let min_morph_bytes = 8usize
        .checked_add(vector_bytes)
        .ok_or_else(|| NifError::Other("NiMorphData morph size overflow".into()))?;
    let min_total = num_morphs
        .checked_mul(min_morph_bytes)
        .ok_or_else(|| NifError::Other("NiMorphData total size overflow".into()))?;
    if min_total > c.d.len().saturating_sub(c.p) {
        return Err(NifError::Other("NiMorphData counts exceed block length".into()));
    }

    let mut base = Vec::with_capacity(num_vertices);
    for morph_index in 0..num_morphs {
        let num_keys = c.u32()? as usize;
        // Unlike KeyGroup, Morph serializes Interpolation unconditionally.
        let interpolation = c.u32()?;
        let key_stride = match interpolation {
            0 | 1 | 4 => 8, // no-interp/linear/euler: time + value
            2 => 16,        // time + value + forward + backward
            3 => 20,        // time + value + TBC
            other => {
                return Err(NifError::Other(format!(
                    "unsupported NiMorphData interpolation {other}"
                )))
            }
        };
        let key_bytes = num_keys
            .checked_mul(key_stride)
            .ok_or_else(|| NifError::Other("NiMorphData key byte count overflow".into()))?;
        c.skip(key_bytes)?;
        if morph_index == 0 {
            base.reserve(num_vertices);
            for _ in 0..num_vertices {
                base.push(c.vec3()?);
            }
        } else {
            c.skip(vector_bytes)?;
        }
    }
    if c.p != blk.len() {
        return Err(NifError::Size {
            block: data_block,
            expected: blk.len() as u32,
            consumed: c.p,
        });
    }
    Ok(base)
}
fn morph_bounds_text(positions: &[[f32; 3]]) -> String {
    if positions.is_empty() {
        return "empty".to_owned();
    }
    let (mut lo, mut hi) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3]);
    for position in positions {
        for axis in 0..3 {
            if position[axis].is_finite() {
                lo[axis] = lo[axis].min(position[axis]);
                hi[axis] = hi[axis].max(position[axis]);
            }
        }
    }
    if (0..3).any(|axis| !lo[axis].is_finite() || !hi[axis].is_finite()) {
        return "non-finite".to_owned();
    }
    format!(
        "[{:.3},{:.3},{:.3}]-[{:.3},{:.3},{:.3}]",
        lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]
    )
}

/// Generic FNV_MORPH_DEBUG detail for any shape targeted by a
/// NiGeomMorpherController. Bounds are measured in the shape's source space,
/// immediately before and after replacing its vertices with Morph[0].
pub fn geom_morph_debug_info(
    nif: &Nif,
    bytes: &[u8],
    scene: &Scene,
    shape_index: usize,
) -> Option<String> {
    let shape = match scene.nodes.get(shape_index)? {
        SceneNode::Shape(shape) => shape,
        _ => return None,
    };
    let morph_data = geom_morph_data_for_shape(nif, bytes, shape_index)?;

    // Include inherited node properties so the diagnostic reports the same
    // effective texture/alpha state used by world_meshes and the baker.
    let properties = world_shapes_inner(nif, bytes, scene, true)
        .into_iter()
        .find(|(index, _, _)| *index == shape_index)
        .map(|(_, _, properties)| properties)
        .unwrap_or_else(|| shape.properties.clone());
    let mat = material(nif, bytes, &properties);
    let (vertices, color_count, black_rgb, zero_alpha, before, after) =
        match parse_mesh(nif, bytes, shape.data as usize) {
            Ok(mesh) => {
                let before = morph_bounds_text(&mesh.positions);
                let color_count = mesh.colors.len();
                let black_rgb = mesh.colors.iter().filter(|color| {
                    color[0].abs() <= 1.0e-6
                        && color[1].abs() <= 1.0e-6
                        && color[2].abs() <= 1.0e-6
                }).count();
                let zero_alpha = mesh.colors.iter().filter(|color| color[3] <= 1.0e-6).count();
                let after = match parse_morph_base_positions(
                    nif, bytes, morph_data, mesh.positions.len(),
                ) {
                    Ok(positions) => morph_bounds_text(&positions),
                    Err(error) => format!("ERROR({error})"),
                };
                (mesh.positions.len(), color_count, black_rgb, zero_alpha, before, after)
            }
            Err(error) => (
                0,
                0,
                0,
                0,
                format!("ERROR({error})"),
                "unavailable".to_owned(),
            ),
        };
    let texture = mat.textures.first().map(String::as_str).unwrap_or("<none>");
    Some(format!(
        "data={morph_data} vertices={vertices} before={before} after={after} colors={color_count} black_rgb={black_rgb} zero_alpha={zero_alpha} shader_vertex_colors={} texture={:?} alpha={:?}",
        mat.vertex_colors, texture, mat.alpha
    ))
}
/// Geometry-facing walk: emit all visible shapes with accumulated transforms,
/// and skin the skinned ones using their own NIF skeleton by default.
/// Use this instead of pairing world_shapes() with raw parse_mesh() when
/// extracting geometry. FNV_SKIP_SKINNED=1 restores the old skip behavior.
pub fn world_meshes(
    nif: &Nif,
    bytes: &[u8],
    scene: &Scene,
) -> Vec<(usize, Vec<i32>, Mesh)> {
    let mut output = Vec::new();
    let include_skinned = std::env::var("FNV_SKIP_SKINNED").ok().as_deref() != Some("1");
    for (shape_index, world, properties) in world_shapes_inner(nif, bytes, scene, include_skinned) {
        let Some(SceneNode::Shape(shape)) = scene.nodes.get(shape_index) else { continue };
        let mesh = if shape.skin >= 0 {
            bind_pose_mesh(nif, bytes, scene, shape_index, None)
        } else {
            parse_mesh(nif, bytes, shape.data as usize).map(|mut mesh| {
                if let Some(morph_data) = geom_morph_data_for_shape(nif, bytes, shape_index) {
                    match parse_morph_base_positions(nif, bytes, morph_data, mesh.positions.len()) {
                        Ok(positions) => {
                            if std::env::var_os("FNV_MORPH_DEBUG").is_some() {
                                eprintln!(
                                    "MORPH-BASE shape={shape_index} data={morph_data} vertices={}",
                                    positions.len()
                                );
                            }
                            mesh.positions = positions;
                        }
                        Err(e) => {
                            if std::env::var_os("FNV_MORPH_DEBUG").is_some() {
                                eprintln!("MORPH-BASE-ERROR shape={shape_index} data={morph_data}: {e}");
                            }
                        }
                    }
                }
                for position in &mut mesh.positions { *position = world.transform_point(*position); }
                for normal in &mut mesh.normals { *normal = world.transform_normal(*normal); }
                mesh
            })
        };
        if let Ok(mesh) = mesh {
            output.push((shape_index, properties, mesh));
        }
    }
    output
}

/// Resolve the base map of an older NiTexturingProperty. FNV's Bethesda shader
/// path remains preferred; this is only used when no BSShaderTextureSet supplied
/// a texture. NiTexturingProperty::Base Texture is a TexDesc whose first field is
/// a NiSourceTexture reference.
fn texturing_property_base_path(nif: &Nif, bytes: &[u8], property_block: usize) -> Option<String> {
    let mut c = Cur::new(block_bytes(nif, bytes, property_block));
    let _ = parse_object_net(&mut c, nif).ok()?;
    let _flags = c.u16().ok()?;
    let _apply_mode = c.u32().ok()?;
    let texture_count = c.u32().ok()?;
    if texture_count == 0 || c.u8().ok()? == 0 {
        return None;
    }
    let source_ref = c.i32().ok()?;
    if source_ref < 0 {
        return None;
    }
    let source_index = source_ref as usize;
    let source_info = nif.blocks.get(source_index)?;
    if source_info.type_name != "NiSourceTexture" {
        return None;
    }
    let mut source = Cur::new(block_bytes(nif, bytes, source_index));
    let _ = parse_object_net(&mut source, nif).ok()?;
    if source.u8().ok()? == 0 {
        return None;
    }
    let path = source.sized_string().ok()?;
    if path.is_empty() { None } else { Some(path) }
}

pub fn material(nif: &Nif, bytes: &[u8], properties: &[i32]) -> Material {
    let mut mat = Material::default();
    for &pref in properties {
        if pref < 0 {
            continue;
        }
        let pi = pref as usize;
        if pi >= nif.blocks.len() {
            continue;
        }
        let tn = nif.blocks[pi].type_name.as_str();
        let blk = block_bytes(nif, bytes, pi);
        let mut c = Cur::new(blk);

        if tn == "BSShaderPPLightingProperty" {
            let _ = parse_object_net(&mut c, nif);
            let _shade = c.u16().unwrap_or(0);
            let _stype = c.u32().unwrap_or(0);
            mat.shader_flags = c.u32().unwrap_or(0);
            mat.shader_flags2 = c.u32().unwrap_or(0);
            let _env = c.f32().unwrap_or(0.0);
            let _clamp = c.u32().unwrap_or(0);
            let tex_ref = c.i32().unwrap_or(-1);
            // remaining fields optional
            if tex_ref >= 0 {
                let ti = tex_ref as usize;
                if ti < nif.blocks.len() && nif.blocks[ti].type_name == "BSShaderTextureSet" {
                    if let Ok(ts) = parse_texture_set(block_bytes(nif, bytes, ti)) {
                        mat.textures = ts;
                    }
                }
            }
            // flags
            // F3SF1 has no glow bit (nifxml BSShaderFlags; round 7 S-2): glow = texture-set slot 2 present
            if mat.textures.get(2).map_or(false, |t| !t.is_empty()) {
                mat.glow = true;
            }
            if mat.shader_flags & (1 << 26) != 0 || mat.shader_flags & (1 << 27) != 0 {
                mat.decal = true;
            }
            if mat.shader_flags2 & (1 << 5) != 0 {
                mat.vertex_colors = true;
            }
        } else if tn == "BSShaderNoLightingProperty" {
            let _ = parse_object_net(&mut c, nif);
            let _ = c.u16();
            let _ = c.u32();
            mat.shader_flags = c.u32().unwrap_or(0);
            mat.shader_flags2 = c.u32().unwrap_or(0);
            let _ = c.f32();
            let _ = c.u32();
            if let Ok(fname) = c.sized_string() {
                mat.textures = vec![fname];
            }
        } else if tn == "NiTexturingProperty" && mat.textures.is_empty() {
            if let Some(path) = texturing_property_base_path(nif, bytes, pi) {
                mat.textures.push(path);
            }
        } else if tn == "NiAlphaProperty" {
            let _ = parse_object_net(&mut c, nif);
            let flags = c.u16().unwrap_or(0);
            let thresh = c.u8().unwrap_or(0);
            mat.alpha = Some((flags, thresh));
        } else if tn == "NiZBufferProperty" {
            let _ = parse_object_net(&mut c, nif);
            mat.zbuf = c.u16().ok(); // followed by u32 function (>= 20.1.0.3), not needed
        } else if tn == "NiStencilProperty" {
            let _ = parse_object_net(&mut c, nif);
            let flags = c.u16().unwrap_or(0);
            let draw_mode = (flags >> 10) & 3;
            if draw_mode == 3 {
                mat.two_sided = true;
            }
        } else if tn == "NiMaterialProperty" {
            let _ = parse_object_net(&mut c, nif);
            let _spec = c.vec3().unwrap_or([0.0; 3]);
            mat.emissive = c.vec3().unwrap_or([0.0; 3]);
            let _gloss = c.f32().unwrap_or(0.0);
            mat.alpha_mul = c.f32().unwrap_or(1.0);
            let _emult = c.f32().unwrap_or(1.0);
        }
    }
    mat
}

/// Walk visible shape nodes and accumulate transforms. This internal variant
/// lets world_meshes opt in to skinned shapes without changing legacy callers.
fn world_shapes_inner(
    nif: &Nif,
    bytes: &[u8],
    scene: &Scene,
    include_skinned: bool,
) -> Vec<(usize, Transform, Vec<i32>)> {
    let mut out = Vec::new();

    fn walk(
        scene: &Scene,
        idx: usize,
        parent: &Transform,
        inherited_props: &[i32],
        include_skinned: bool,
        out: &mut Vec<(usize, Transform, Vec<i32>)>,
    ) {
        if idx >= scene.nodes.len() {
            return;
        }
        match &scene.nodes[idx] {
            SceneNode::Node(nd) => {
                if let Some(ref name) = nd.name {
                    if name.contains("EditorMarker") {
                        return;
                    }
                }
                if nd.flags & 1 != 0 {
                    // hidden
                    return;
                }
                if std::env::var("FNV_NODES").is_ok() { eprintln!("NODE {idx} {:?} t={:?} r={:?} s={}", nd.name, nd.transform.translation, nd.transform.rotation, nd.transform.scale); }
                // c-027: the engine REPLACES the root node transform with the REFR placement (it does not compose them):
                // Havok collision is stored in root-local space and only matches the render mesh without the root
                // rotation (craftsman room-end pieces carry a 90° root rotation; applying it turned walls on the device).
                let is_root = scene.roots.contains(&idx) && std::env::var("FNV_ROOT_KEEP").is_err();
                let world = if is_root { *parent } else { parent.mul(&nd.transform) };
                let mut props = inherited_props.to_vec();
                props.extend_from_slice(&nd.properties);
                for &ch in &nd.children {
                    if ch >= 0 {
                        walk(scene, ch as usize, &world, &props, include_skinned, out);
                    }
                }
            }
            SceneNode::Shape(sd) => {
                if sd.skin != -1 && !include_skinned {
                    return;
                }
                if sd.flags & 1 != 0 {
                    return;
                }
                if let Some(ref name) = sd.name {
                    if name.contains("EditorMarker") {
                        return;
                    }
                }
                if std::env::var("FNV_NODES").is_ok() { eprintln!("SHAPE {idx} {:?} t={:?} r={:?} s={}", sd.name, sd.transform.translation, sd.transform.rotation, sd.transform.scale); }
                let world = parent.mul(&sd.transform);
                let mut props = inherited_props.to_vec();
                props.extend_from_slice(&sd.properties);
                out.push((idx, world, props));
            }
            SceneNode::Other => {}
        }
    }

    let identity = Transform::default();
    for &r in &scene.roots {
        walk(scene, r, &identity, &[], include_skinned, &mut out);
    }
    // also walk any unreferenced shapes? skip — roots cover the tree
    let _ = (nif, bytes);
    out
}

/// Legacy transform-only traversal. Its behavior is intentionally unchanged:
/// skinned shapes are omitted for all existing callers.
pub fn world_shapes(
    nif: &Nif,
    bytes: &[u8],
    scene: &Scene,
) -> Vec<(usize, Transform, Vec<i32>)> {
    world_shapes_inner(nif, bytes, scene, false)
}


/// Full-layout size check for the property blocks `material()` reads (check C-07).
/// Returns `None` for types it does not know, `Some(true)` if the documented layout
/// consumes exactly the block, `Some(false)` otherwise.
pub fn property_layout_ok(nif: &Nif, bytes: &[u8], bi: usize) -> Option<bool> {
    let tn = nif.blocks.get(bi)?.type_name.as_str();
    let blk = block_bytes(nif, bytes, bi);
    let mut c = Cur::new(blk);
    let ok = (|| -> Result<(), NifError> {
        parse_object_net(&mut c, nif)?;
        match tn {
            "BSShaderPPLightingProperty" => {
                c.u16()?; for _ in 0..3 { c.u32()?; } c.f32()?; c.u32()?; c.i32()?;
                c.f32()?; c.i32()?; c.f32()?; c.f32()?;
            }
            "BSShaderNoLightingProperty" => {
                c.u16()?; for _ in 0..3 { c.u32()?; } c.f32()?; c.u32()?; c.sized_string()?;
                for _ in 0..4 { c.f32()?; }
            }
            "NiAlphaProperty" => { c.u16()?; c.u8()?; }
            "NiStencilProperty" => { c.u16()?; c.u32()?; c.u32()?; }
            "NiMaterialProperty" => { c.vec3()?; c.vec3()?; c.f32()?; c.f32()?; c.f32()?; }
            _ => return Err(NifError::Other("unknown".into())),
        }
        Ok(())
    })();
    match ok {
        Err(NifError::Other(s)) if s == "unknown" => None,
        Err(_) => Some(false),
        Ok(()) => Some(c.p == blk.len()),
    }
}

#[cfg(test)]
mod skin_bind_tests {
    use super::*;

    #[test]
    fn synthetic_skinned_shape_blends_bind_pose_bone_matrices() {
        let scene = Scene {
            roots: vec![0],
            nodes: vec![SceneNode::Shape(ShapeData {
                name: Some("SyntheticSkin".to_owned()), flags: 0,
                transform: Transform::default(), properties: Vec::new(), data: 1, skin: 2,
            })],
            errors: Vec::new(),
        };
        assert!(matches!(scene.nodes.first(), Some(SceneNode::Shape(shape)) if shape.skin == 2));
        let mesh = Mesh {
            positions: vec![[1.0, 2.0, 3.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            triangles: vec![[0, 1, 2]],
            ..Mesh::default()
        };
        let bones = [
            Transform { translation: [0.0, 2.0, 0.0], ..Transform::default() },
            Transform { translation: [0.0, 0.0, 4.0], ..Transform::default() },
        ];
        let weights = vec![vec![(0, 0.25), (1, 0.75)]; 3];
        let posed = apply_skin_matrices(&mesh, &bones, &weights).unwrap();
        assert_eq!(posed.triangles, vec![[0, 1, 2]]);
        assert!((posed.positions[0][0] - 1.0).abs() < 1.0e-5);
        assert!((posed.positions[0][1] - 2.5).abs() < 1.0e-5);
        assert!((posed.positions[0][2] - 6.0).abs() < 1.0e-5);
        assert!((posed.normals[0][2] - 1.0).abs() < 1.0e-5);
    }

    #[test]
    fn partition_face_indices_are_remapped_to_shape_vertices() {
        let mut triangles = Vec::new();
        append_partition_triangle(&mut triangles, &[2, 0, 1], 3, [0, 1, 2]);
        assert_eq!(triangles, vec![[2, 0, 1]]);
        append_partition_triangle(&mut triangles, &[2, 9, 1], 3, [0, 1, 2]);
        assert_eq!(triangles.len(), 1);
    }

    #[test]
    fn inverse_of_uniform_scale_rotation_round_trips() {
        let value = Transform {
            translation: [3.0, -4.0, 2.0],
            rotation: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
            scale: 2.0,
        };
        let inverse = inverse_transform(&value).unwrap();
        let point = [1.5, 2.0, -3.0];
        let actual = inverse.transform_point(value.transform_point(point));
        for axis in 0..3 { assert!((actual[axis] - point[axis]).abs() < 1.0e-5); }
    }

    #[test]
    fn singular_transform_has_no_inverse() {
        let value = Transform { scale: 0.0, ..Transform::default() };
        assert!(inverse_transform(&value).is_none());
    }

    #[test]
    fn geom_morpher_uses_morph_zero_as_frame_zero_base() {
        fn put_u32(out: &mut Vec<u8>, value: u32) {
            out.extend_from_slice(&value.to_le_bytes());
        }
        fn put_f32(out: &mut Vec<u8>, value: f32) {
            out.extend_from_slice(&value.to_le_bytes());
        }
        fn put_vec3(out: &mut Vec<u8>, value: [f32; 3]) {
            for component in value {
                put_f32(out, component);
            }
        }

        // NiGeomMorpherController: Next, Flags, four time floats, Target, Data, Always Update.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&(-1i32).to_le_bytes());
        bytes.extend_from_slice(&0u16.to_le_bytes());
        put_f32(&mut bytes, 1.0); // Frequency
        put_f32(&mut bytes, 0.0); // Phase
        put_f32(&mut bytes, 0.0); // Start Time
        put_f32(&mut bytes, 1.0); // Stop Time
        bytes.extend_from_slice(&2i32.to_le_bytes()); // Target shape block
        bytes.extend_from_slice(&1i32.to_le_bytes()); // NiMorphData block
        bytes.push(1); // Always Update
        let controller_len = bytes.len();

        // NiMorphData with an animated base target and a second target with no keys.
        put_u32(&mut bytes, 2); // Num Morphs
        put_u32(&mut bytes, 2); // Num Vertices
        bytes.push(1); // Relative Targets
        put_u32(&mut bytes, 1); // Morph 0 Num Keys
        put_u32(&mut bytes, 1); // Morph 0 Interpolation: linear
        put_f32(&mut bytes, 0.0); // Morph 0 key time
        put_f32(&mut bytes, 1.0); // Morph 0 key value
        let base_positions = [[1.0, 2.0, 3.0], [-4.0, 5.0, 6.0]];
        for position in base_positions {
            put_vec3(&mut bytes, position);
        }
        put_u32(&mut bytes, 0); // Morph 1 Num Keys
        put_u32(&mut bytes, 4); // Morph 1 Interpolation is still serialized (Euler: time + value)
        put_vec3(&mut bytes, [0.0, 0.0, 1.0]); // Morph 1 relative target vertex 0
        put_vec3(&mut bytes, [0.0, 0.0, 2.0]); // Morph 1 relative target vertex 1
        let morph_len = bytes.len() - controller_len;

        let nif = Nif {
            version: 0x1402_0007,
            user_version: 11,
            bs_version: 34,
            block_types: vec!["NiGeomMorpherController".to_owned(), "NiMorphData".to_owned(), "NiTriShape".to_owned()],
            blocks: vec![
                crate::BlockInfo {
                    type_name: "NiGeomMorpherController".to_owned(),
                    offset: 0,
                    size: controller_len as u32,
                },
                crate::BlockInfo {
                    type_name: "NiMorphData".to_owned(),
                    offset: controller_len,
                    size: morph_len as u32,
                },
                crate::BlockInfo {
                    type_name: "NiTriShape".to_owned(),
                    offset: bytes.len(),
                    size: 0,
                },
            ],
            strings: Vec::new(),
            roots: vec![2],
            file_len: bytes.len(),
        };
        assert_eq!(geom_morph_data_for_shape(&nif, &bytes, 2), Some(1));
        let actual = parse_morph_base_positions(&nif, &bytes, 1, 2).unwrap();
        assert_eq!(actual, base_positions);
    }
}
