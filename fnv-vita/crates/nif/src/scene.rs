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

/// Source skin data before a pose is applied. Bone indices in `vertex_weights`
/// index `bone_names` / `skin_to_bone`, exactly as stored by NiSkinInstance.
#[derive(Debug, Clone)]
pub struct SkinningData {
    pub root_parent_to_skin: Transform,
    pub root_parent_world: Transform,
    pub root_parent_name: Option<String>,
    /// NIF shape-to-model transform applied after the skin matrices.
    pub shape_transform: Transform,
    pub bone_names: Vec<String>,
    pub skin_to_bone: Vec<Transform>,
    pub vertex_weights: Vec<Vec<(usize, f32)>>,
}

#[derive(Debug, Clone)]
pub struct Material {
    pub textures: Vec<String>,
    pub shader_flags: u32,
    pub shader_flags2: u32,
    pub no_lighting: bool,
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
            no_lighting: false,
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
pub fn inverse_transform(value: &Transform) -> Option<Transform> {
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
) -> Result<(Vec<Vec<(usize, f32)>>, Vec<[u16; 3]>, Vec<usize>), NifError> {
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
    let mut assigned_vertices = vec![false; vertex_count];
    let mut partition_copies = vec![0usize; vertex_count];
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
                partition_copies[mesh_vertex] = partition_copies[mesh_vertex].saturating_add(1);
                // Vertex Map is partition-local -> geometry-global. A geometry
                // vertex can be repeated in later partitions when its triangles
                // are split across bone palettes. It is still one mesh vertex:
                // do not append another copy of its complete influence list.
                if assigned_vertices[mesh_vertex] { continue; }
                let mut vertex_influences = Vec::with_capacity(weights_per_vertex);
                for slot in 0..weights_per_vertex {
                    let at = local_vertex * weights_per_vertex + slot;
                    let weight = weights[at];
                    if !weight.is_finite() || weight <= 0.0 { continue; }
                    if let Some(&global_bone) = bone_map.get(bone_indices[at]) {
                        vertex_influences.push((global_bone, weight));
                    }
                }
                if !vertex_influences.is_empty() {
                    influences[mesh_vertex] = vertex_influences;
                    assigned_vertices[mesh_vertex] = true;
                }
            }
        }
    }

    if c.p != block.len() {
        return Err(skin_error(format!("NiSkinPartition block has {} trailing bytes", block.len() - c.p)));
    }
    Ok((influences, triangles, partition_copies))
}
fn skin_vertex_influences(
    nif: &Nif,
    bytes: &[u8],
    instance: &SkinInstanceData,
    skin_bones: &[SkinBoneData],
    vertex_count: usize,
) -> Result<(Vec<Vec<(usize, f32)>>, Vec<[u16; 3]>, Vec<usize>), NifError> {
    if instance.partition_ref >= 0 {
        // A present partition is authoritative, just as in NifSkope. The
        // returned copy counts are diagnostic only; one global vertex receives
        // one influence set even when it is referenced by multiple partitions.
        parse_partition_data(nif, bytes, instance.partition_ref as usize, vertex_count)
    } else {
        let mut weights = vec![Vec::new(); vertex_count];
        for (bone_index, bone) in skin_bones.iter().enumerate() {
            for &(vertex, weight) in &bone.weights {
                if vertex < weights.len() && weight.is_finite() && weight > 0.0 {
                    weights[vertex].push((bone_index, weight));
                }
            }
        }
        Ok((weights, Vec::new(), vec![0; vertex_count]))
    }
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
/// Return the node indices above `target`, ordered root-to-parent. The path
/// walk is cycle-safe because malformed NIF child references can form cycles.
fn node_ancestor_indices(scene: &Scene, target: usize) -> Vec<usize> {
    fn find(
        scene: &Scene,
        index: usize,
        target: usize,
        path: &mut Vec<usize>,
    ) -> bool {
        if index >= scene.nodes.len() || path.contains(&index) { return false; }
        if index == target { return true; }
        let SceneNode::Node(node) = &scene.nodes[index] else { return false };
        path.push(index);
        for &child in &node.children {
            if child >= 0 && find(scene, child as usize, target, path) {
                return true;
            }
        }
        path.pop();
        false
    }
    let mut path = Vec::new();
    for &root in &scene.roots {
        if find(scene, root, target, &mut path) { return path; }
        path.clear();
    }
    Vec::new()
}

/// Resolve a node against an external actor skeleton. Exact name matches use
/// the actor's current world transform. If the skin contains an extra node
/// absent from that skeleton, preserve its bind offset under the nearest
/// ancestor whose name is present in both hierarchies:
/// posed_child = posed_parent * inverse(bind_parent) * bind_child.
/// This avoids mixing the part NIF's bind-world transform directly into the
/// actor skeleton's world coordinate system.
fn resolve_external_node_world(
    scene: &Scene,
    node_index: usize,
    external_bones: Option<&HashMap<String, Transform>>,
    local_nodes: &HashMap<String, Transform>,
) -> Option<Transform> {
    let name = match scene.nodes.get(node_index)? {
        SceneNode::Node(node) => node.name.as_deref()?,
        _ => return None,
    };
    if let Some(world) = external_bones.and_then(|bones| bones.get(name)) {
        return Some(*world);
    }
    let bind_world = *local_nodes.get(name)?;
    if let Some(external_bones) = external_bones {
        for ancestor_index in node_ancestor_indices(scene, node_index).iter().rev() {
            let Some(SceneNode::Node(ancestor)) = scene.nodes.get(*ancestor_index) else { continue };
            let Some(ancestor_name) = ancestor.name.as_deref() else { continue };
            let Some(bind_parent) = local_nodes.get(ancestor_name) else { continue };
            let Some(posed_parent) = external_bones.get(ancestor_name) else { continue };
            let Some(bind_parent_inverse) = inverse_transform(bind_parent) else { continue };
            if std::env::var_os("FNV_POSE_DEBUG").is_some() {
                eprintln!("POSE-SKIN-INHERIT bone={name:?} ancestor={ancestor_name:?}");
            }
            return Some(posed_parent.mul(&bind_parent_inverse).mul(&bind_world));
        }
    }
    // Self-contained skins, or extra nodes with no actor-skeleton ancestor,
    // retain their own bind-world transform as before.
    Some(bind_world)
}
fn resolve_skin_bone_matrices(
    scene: &Scene,
    instance: &SkinInstanceData,
    root_parent_to_skin: &Transform,
    skin_bones: &[SkinBoneData],
    external_bones: Option<&HashMap<String, Transform>>,
    local_nodes: &HashMap<String, Transform>,
) -> Result<Vec<Transform>, NifError> {
    if instance.bone_refs.len() != skin_bones.len() {
        return Err(skin_error(format!(
            "NiSkinInstance has {} bones but NiSkinData has {}",
            instance.bone_refs.len(), skin_bones.len()
        )));
    }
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
        let bone_world = resolve_external_node_world(scene, bone_ref as usize, external_bones, local_nodes)
            .ok_or_else(|| skin_error(format!("bone node {name:?} is absent from both skeletons")))?;
        let bone_to_root_parent = root_parent_inverse.mul(&bone_world);
        bone_matrices.push(
            root_parent_to_skin.mul(&bone_to_root_parent).mul(&skin_bones[bone_index].skin_to_bone)
        );
    }
    Ok(bone_matrices)
}
fn shape_world_transform_with_root_transform(
    scene: &Scene,
    target: usize,
    preserve_root_transform: bool,
) -> Option<Transform> {
    fn visit(
        scene: &Scene,
        index: usize,
        parent: &Transform,
        target: usize,
        path: &mut Vec<usize>,
        preserve_root_transform: bool,
    ) -> Option<Transform> {
        if index >= scene.nodes.len() || path.contains(&index) { return None; }
        match &scene.nodes[index] {
            SceneNode::Node(node) => {
                if node.name.as_deref().map_or(false, |name| name.contains("EditorMarker"))
                    || node.flags & 1 != 0 { return None; }
                let is_root = scene.roots.contains(&index)
                    && !preserve_root_transform
                    && std::env::var("FNV_ROOT_KEEP").is_err();
                let world = if is_root { *parent } else { parent.mul(&node.transform) };
                path.push(index);
                for &child in &node.children {
                    if child >= 0 {
                        if let Some(found) = visit(
                            scene, child as usize, &world, target, path, preserve_root_transform,
                        ) {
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
        if let Some(found) = visit(scene, root, &identity, target, &mut path, preserve_root_transform) {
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
/// Read the names referenced by one skinned shape's NiSkinInstance bone array.
/// This is exposed for actor-pose diagnostics; it does not decode vertex weights.
pub fn skin_bone_names(
    nif: &Nif,
    bytes: &[u8],
    scene: &Scene,
    shape_index: usize,
) -> Result<Vec<String>, NifError> {
    let shape = match scene.nodes.get(shape_index) {
        Some(SceneNode::Shape(shape)) if shape.skin >= 0 => shape,
        _ => return Err(skin_error("shape index is not skinned")),
    };
    let instance = parse_skin_instance(nif, bytes, shape.skin as usize)?;
    let mut names = Vec::with_capacity(instance.bone_refs.len());
    for (bone_index, &bone_ref) in instance.bone_refs.iter().enumerate() {
        if bone_ref < 0 { return Err(skin_error(format!("negative bone reference at index {bone_index}"))); }
        let name = match scene.nodes.get(bone_ref as usize) {
            Some(SceneNode::Node(node)) => node.name.as_ref(),
            _ => None,
        }.ok_or_else(|| skin_error(format!("bone {bone_index} is not a named NiNode")))?;
        names.push(name.clone());
    }
    Ok(names)
}

/// Export the source skin weights and bind transforms without changing the
/// posed mesh returned by `bind_pose_mesh`.
pub fn skinning_data(
    nif: &Nif,
    bytes: &[u8],
    scene: &Scene,
    shape_index: usize,
) -> Result<SkinningData, NifError> {
    skinning_data_with_root_transform(nif, bytes, scene, shape_index, false)
}
/// Export skinning data using the same root-transform convention as mesh extraction.
/// Attached NPC parts keep their standalone NIF root; world REFR meshes replace it.
pub fn skinning_data_with_root_transform(
    nif: &Nif,
    bytes: &[u8],
    scene: &Scene,
    shape_index: usize,
    preserve_root_transform: bool,
) -> Result<SkinningData, NifError> {
    let shape = match scene.nodes.get(shape_index) {
        Some(SceneNode::Shape(shape)) if shape.skin >= 0 => shape,
        _ => return Err(skin_error("shape index is not skinned")),
    };
    let instance = parse_skin_instance(nif, bytes, shape.skin as usize)?;
    if instance.data_ref < 0 {
        return Err(skin_error("NiSkinInstance has no NiSkinData"));
    }
    let root_parent_name = if instance.skeleton_root >= 0 {
        match scene.nodes.get(instance.skeleton_root as usize) {
            Some(SceneNode::Node(node)) if node.name.is_some() => {
                parent_node_name(scene, instance.skeleton_root as usize)
            }
            _ => None,
        }
    } else { None };
    let shape_transform = shape_world_transform_with_root_transform(
        scene, shape_index, preserve_root_transform,
    ).ok_or_else(|| skin_error("skinned shape is not reachable from a visible scene root"))?;
    let local_nodes = node_world_transforms(scene);
    let root_parent_world = root_parent_name.as_ref()
        .and_then(|name| local_nodes.get(name))
        .copied()
        .unwrap_or_default();
    let (root_parent_to_skin, bones) =
        parse_skin_data(nif, bytes, instance.data_ref as usize)?;
    if instance.bone_refs.len() != bones.len() {
        return Err(skin_error("NiSkinInstance and NiSkinData bone counts differ"));
    }
    let mut bone_names = Vec::with_capacity(instance.bone_refs.len());
    for (bone_index, &bone_ref) in instance.bone_refs.iter().enumerate() {
        if bone_ref < 0 {
            return Err(skin_error(format!("negative bone reference at index {bone_index}")));
        }
        let name = match scene.nodes.get(bone_ref as usize) {
            Some(SceneNode::Node(node)) => node.name.as_ref(),
            _ => None,
        }
        .ok_or_else(|| skin_error(format!("bone {bone_index} is not a named NiNode")))?;
        bone_names.push(name.clone());
    }
    let (vertex_weights, _partition_triangles, _) = skin_vertex_influences(
        nif,
        bytes,
        &instance,
        &bones,
        parse_mesh(nif, bytes, shape.data as usize)?.positions.len(),
    )?;
    Ok(SkinningData {
        root_parent_to_skin,
        root_parent_world,
        root_parent_name,
        shape_transform,
        bone_names,
        skin_to_bone: bones.into_iter().map(|bone| bone.skin_to_bone).collect(),
        vertex_weights,
    })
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
    bind_pose_mesh_with_root_transform(nif, bytes, scene, shape_index, external_bones, false)
}
thread_local! {
    /// c-364 (S3): per-part source-vertex morph (FaceGen EGM × the NPC's FGGS/FGGA), applied to a shape's
    /// source positions before skinning or node transforms. Set by the actor bake around one part only.
    static SOURCE_MORPH: std::cell::RefCell<Option<Box<dyn Fn(&mut [[f32; 3]])>>> = std::cell::RefCell::new(None);
}
/// c-364: install (Some) or clear (None) the source-vertex morph for the current thread.
pub fn set_source_morph(morph: Option<Box<dyn Fn(&mut [[f32; 3]])>>) { SOURCE_MORPH.with(|m| *m.borrow_mut() = morph); }
/// c-364: apply the installed source-vertex morph (no-op when none is set).
pub fn apply_source_morph(positions: &mut [[f32; 3]]) { SOURCE_MORPH.with(|m| if let Some(f) = m.borrow().as_ref() { f(positions) }); }
/// As `bind_pose_mesh`, but optionally retain the standalone root transform.
/// Head/hand NIFs attached to actor bones have no world REFR to replace that root.
pub fn bind_pose_mesh_with_root_transform(
    nif: &Nif,
    bytes: &[u8],
    scene: &Scene,
    shape_index: usize,
    external_bones: Option<&HashMap<String, Transform>>,
    preserve_root_transform: bool,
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
    apply_source_morph(&mut mesh.positions); // c-364 FaceGen
    let instance = parse_skin_instance(nif, bytes, shape.skin as usize)?;
    if instance.data_ref < 0 {
        return Err(skin_error("NiSkinInstance has no NiSkinData"));
    }
    let (root_parent_to_skin, skin_bones) = parse_skin_data(nif, bytes, instance.data_ref as usize)?;
    let local_nodes = node_world_transforms(scene);
    let bone_matrices = resolve_skin_bone_matrices(
        scene, &instance, &root_parent_to_skin, &skin_bones, external_bones, &local_nodes,
    )?;
    let (influences, partition_triangles, _partition_copies) = skin_vertex_influences(
        nif, bytes, &instance, &skin_bones, mesh.positions.len(),
    )?;

    let mut posed = apply_skin_matrices(&mesh, &bone_matrices, &influences)?;
    if instance.partition_ref >= 0 {
        posed.triangles = partition_triangles;
    }
    let shape_world = shape_world_transform_with_root_transform(scene, shape_index, preserve_root_transform)
        .ok_or_else(|| skin_error("skinned shape is not reachable from a visible scene root"))?;
    for position in &mut posed.positions { *position = shape_world.transform_point(*position); }
    for normal in &mut posed.normals { *normal = shape_world.transform_normal(*normal); }
    Ok(posed)
}
/// Print above-threshold posed vertices for one skinned shape, including the
/// actual per-influence movement from the actor bind skeleton to the pose.
/// `bind_bones` and `posed_bones` are world transforms from the same actor rig.
/// This is opt-in diagnostics; normal baking does not allocate these strings.
pub fn trace_skin_spikes(
    nif: &Nif,
    bytes: &[u8],
    scene: &Scene,
    shape_index: usize,
    bind_bones: &HashMap<String, Transform>,
    posed_bones: &HashMap<String, Transform>,
    mesh_path: &str,
    threshold_z: f32,
) -> Result<(), NifError> {
    trace_skin_spikes_with_root_transform(
        nif, bytes, scene, shape_index, bind_bones, posed_bones, mesh_path, threshold_z, false,
    )
}
/// Diagnostic variant using the same attached-part root convention as baking.
pub fn trace_skin_spikes_with_root_transform(
    nif: &Nif,
    bytes: &[u8],
    scene: &Scene,
    shape_index: usize,
    bind_bones: &HashMap<String, Transform>,
    posed_bones: &HashMap<String, Transform>,
    mesh_path: &str,
    threshold_z: f32,
    preserve_root_transform: bool,
) -> Result<(), NifError> {
    let shape = match scene.nodes.get(shape_index) {
        Some(SceneNode::Shape(shape)) if shape.skin >= 0 => shape,
        _ => return Err(skin_error("shape index is not skinned")),
    };
    let mut source_mesh = parse_mesh(nif, bytes, shape.data as usize)?;
    if let Some(morph_data) = geom_morph_data_for_shape(nif, bytes, shape_index) {
        if let Ok(positions) = parse_morph_base_positions(
            nif, bytes, morph_data, source_mesh.positions.len(),
        ) {
            source_mesh.positions = positions;
        }
    }
    let instance = parse_skin_instance(nif, bytes, shape.skin as usize)?;
    if instance.data_ref < 0 {
        return Err(skin_error("NiSkinInstance has no NiSkinData"));
    }
    let (root_parent_to_skin, skin_bones) = parse_skin_data(nif, bytes, instance.data_ref as usize)?;
    let local_nodes = node_world_transforms(scene);
    let bind_matrices = resolve_skin_bone_matrices(
        scene, &instance, &root_parent_to_skin, &skin_bones, Some(bind_bones), &local_nodes,
    )?;
    let posed_matrices = resolve_skin_bone_matrices(
        scene, &instance, &root_parent_to_skin, &skin_bones, Some(posed_bones), &local_nodes,
    )?;
    let (influences, _partition_triangles, partition_copies) = skin_vertex_influences(
        nif, bytes, &instance, &skin_bones, source_mesh.positions.len(),
    )?;
    let bind_mesh = apply_skin_matrices(&source_mesh, &bind_matrices, &influences)?;
    let posed_mesh = apply_skin_matrices(&source_mesh, &posed_matrices, &influences)?;
    let shape_world = shape_world_transform_with_root_transform(scene, shape_index, preserve_root_transform)
        .ok_or_else(|| skin_error("skinned shape is not reachable from a visible scene root"))?;
    let shape_name = shape.name.as_deref().unwrap_or("<unnamed>");
    let mut printed = 0usize;
    for vertex in 0..source_mesh.positions.len() {
        if printed >= 20 { break; }
        let bind_position = shape_world.transform_point(bind_mesh.positions[vertex]);
        let posed_position = shape_world.transform_point(posed_mesh.positions[vertex]);
        if !posed_position[2].is_finite() || posed_position[2] <= threshold_z { continue; }
        let weight_sum = influences[vertex].iter().map(|(_, weight)| *weight).sum::<f32>();
        let source_position = source_mesh.positions[vertex];
        let mut bone_details = Vec::with_capacity(influences[vertex].len());
        for &(bone_index, weight) in &influences[vertex] {
            let (Some(bind_matrix), Some(posed_matrix)) = (
                bind_matrices.get(bone_index), posed_matrices.get(bone_index),
            ) else { continue };
            let name = instance.bone_refs.get(bone_index)
                .and_then(|&reference| usize::try_from(reference).ok())
                .and_then(|index| scene.nodes.get(index))
                .and_then(|node| match node {
                    SceneNode::Node(node) => node.name.as_deref(),
                    _ => None,
                })
                .unwrap_or("<invalid-bone>");
            let bind_point = shape_world.transform_point(bind_matrix.transform_point(source_position));
            let posed_point = shape_world.transform_point(posed_matrix.transform_point(source_position));
            let delta = [
                posed_point[0] - bind_point[0],
                posed_point[1] - bind_point[1],
                posed_point[2] - bind_point[2],
            ];
            bone_details.push(format!(
                "{name}#{bone_index} w={weight:.4} delta=[{:.2},{:.2},{:.2}] weighted=[{:.2},{:.2},{:.2}]",
                delta[0], delta[1], delta[2],
                delta[0] * weight, delta[1] * weight, delta[2] * weight,
            ));
        }
        eprintln!(
            "POSE-SPIKE mesh={mesh_path} shape={shape_index}:{shape_name} vertex={vertex} bind=[{:.2},{:.2},{:.2}] posed=[{:.2},{:.2},{:.2}] weight_sum={weight_sum:.4} influences={} partition_copies={} bones=[{}]",
            bind_position[0], bind_position[1], bind_position[2],
            posed_position[0], posed_position[1], posed_position[2],
            influences[vertex].len(), partition_copies[vertex], bone_details.join("; "),
        );
        printed += 1;
    }
    Ok(())
}
/// Return the NiMorphData block attached to a shape by a NiGeomMorpherController.
///
/// FNV's 20.2.0.7 layout is NiTimeController fields, then NiGeomMorpherController's
/// Morpher Flags (u16), Data, Always Update, and interpolator table. In particular,
/// Morpher Flags sits between Target and Data; omitting it reads the wrong block ref.
/// The shape's ObjectNET Controller ref starts the chain; each controller's first
/// field is its Next Controller ref. Target is kept as a fallback for older/unlinked
/// files, but is not assumed to equal the shape index (it may name an ancestor).
fn parse_geom_morph_controller(
    nif: &Nif,
    bytes: &[u8],
    block_index: usize,
) -> Option<(i32, i32, i32)> {
    if nif.blocks.get(block_index)?.type_name != "NiGeomMorpherController" {
        return None;
    }
    let mut c = Cur::new(block_bytes(nif, bytes, block_index));
    let parsed = (|| -> Result<(i32, i32, i32), NifError> {
        let next = c.i32()?;
        let _flags = c.u16()?;
        for _ in 0..4 {
            let _ = c.f32()?;
        }
        let target = c.i32()?;
        let _morpher_flags = c.u16()?;
        let data = c.i32()?;
        let _always_update = c.u8()?;
        Ok((next, target, data))
    })();
    parsed.ok()
}
fn morph_data_block(nif: &Nif, data: i32) -> Option<usize> {
    let data_index = usize::try_from(data).ok()?;
    if nif.blocks.get(data_index).map(|b| b.type_name.as_str()) == Some("NiMorphData") {
        Some(data_index)
    } else {
        None
    }
}
fn geom_morph_data_for_shape(nif: &Nif, bytes: &[u8], shape_index: usize) -> Option<usize> {
    let target_shape = i32::try_from(shape_index).ok()?;
    // parse_scene stores one SceneNode per NIF block, in block-table order, so
    // shape_index is also the NiTriShape/NiTriStrips block index.
    nif.blocks.get(shape_index)?;
    let first_controller = {
        let mut c = Cur::new(block_bytes(nif, bytes, shape_index));
        parse_object_net(&mut c, nif)
            .map(|(_, _, controller)| controller)
            .unwrap_or(-1)
    };

    // Follow NiObjectNET.Controller -> Next Controller. All NiTimeController
    // subclasses begin with the Next Controller ref, so unrelated controllers
    // in front of the morpher can be skipped without parsing their payloads.
    if first_controller >= 0 {
        let mut controller = first_controller;
        for _ in 0..nif.blocks.len() {
            let Ok(controller_index) = usize::try_from(controller) else {
                break;
            };
            let Some(info) = nif.blocks.get(controller_index) else {
                break;
            };
            let next = if info.type_name == "NiGeomMorpherController" {
                let Some((next, _target, data)) =
                    parse_geom_morph_controller(nif, bytes, controller_index)
                else {
                    break;
                };
                if let Some(data_index) = morph_data_block(nif, data) {
                    return Some(data_index);
                }
                next
            } else {
                let mut c = Cur::new(block_bytes(nif, bytes, controller_index));
                match c.i32() {
                    Ok(next) => next,
                    Err(_) => break,
                }
            };
            if next < 0 {
                break;
            }
            controller = next;
        }
    }

    // Compatibility fallback: some files have a valid Target pointer but no
    // usable ObjectNET.Controller chain on the shape.
    for (bi, info) in nif.blocks.iter().enumerate() {
        if info.type_name != "NiGeomMorpherController" {
            continue;
        }
        if let Some((_, target, data)) = parse_geom_morph_controller(nif, bytes, bi) {
            if target == target_shape {
                if let Some(data_index) = morph_data_block(nif, data) {
                    return Some(data_index);
                }
            }
        }
    }
    None
}

/// Read the first Morph target from NiMorphData using the version-gated NifXML
/// fields. The 20.2.0.7 layout has a Frame Name index followed directly by vectors.
/// Legacy versions retain the historical key header where NifXML specifies it.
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
    // NifXML Morph field gates: Frame Name since 10.1.0.106; Num Keys,
    // Interpolation and Keys only until 10.1.0.0; Legacy Weight from
    // 10.1.0.104 through 20.1.0.2 only when BS version is below 10.
    // The string field is a SizedString through 20.0.0.5, then a string-table
    // index from 20.1.0.3 onward.
    if nif.version >= 0x0A01_0000 {
        let has_frame_name = nif.version >= 0x0A01_006A;
        let frame_name_is_index = nif.version >= 0x1401_0003;
        let has_legacy_weight = nif.version >= 0x0A01_0068
            && nif.version <= 0x1401_0002
            && nif.bs_version < 10;
        if num_morphs > 4096 {
            return Err(NifError::Other(format!(
                "NiMorphData morph count {num_morphs} exceeds 4096"
            )));
        }
        let frame_name_bytes = if has_frame_name { 4usize } else { 0 };
        let legacy_weight_bytes = if has_legacy_weight { 4usize } else { 0 };
        let min_morph_bytes = frame_name_bytes
            .checked_add(legacy_weight_bytes)
            .and_then(|size| size.checked_add(vector_bytes))
            .ok_or_else(|| NifError::Other("NiMorphData morph size overflow".into()))?;
        let min_total = num_morphs
            .checked_mul(min_morph_bytes)
            .ok_or_else(|| NifError::Other("NiMorphData total size overflow".into()))?;
        if min_total > c.d.len().saturating_sub(c.p) {
            return Err(NifError::Other("NiMorphData counts exceed block length".into()));
        }
        let mut base = Vec::with_capacity(num_vertices);
        for morph_index in 0..num_morphs {
            if has_frame_name {
                if frame_name_is_index {
                    let _frame_name = c.string_idx(nif)?;
                } else {
                    let _frame_name = c.sized_string()?;
                }
            }
            if has_legacy_weight {
                let _legacy_weight = c.f32()?;
            }
            if morph_index == 0 {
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
        return Ok(base);
    }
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
    let properties = world_shapes_inner(nif, bytes, scene, true, false)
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
    let after_skin = if shape.skin >= 0 {
        match bind_pose_mesh(nif, bytes, scene, shape_index, None) {
            Ok(mesh) => morph_bounds_text(&mesh.positions),
            Err(error) => format!("ERROR({error})"),
        }
    } else {
        "n/a".to_owned()
    };
    let texture = mat.textures.first().map(String::as_str).unwrap_or("<none>");
    Some(format!(
        "data={morph_data} vertices={vertices} before={before} after={after} after skin={after_skin} colors={color_count} black_rgb={black_rgb} zero_alpha={zero_alpha} shader_vertex_colors={} texture={:?} alpha={:?}",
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
    for (shape_index, world, properties) in world_shapes_inner(nif, bytes, scene, include_skinned, false) {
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
            mat.no_lighting = true;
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
/// lets world_meshes opt in to skinned shapes and attachment callers preserve
/// a standalone NIF's root transform without changing world-reference callers.
fn world_shapes_inner(
    nif: &Nif,
    bytes: &[u8],
    scene: &Scene,
    include_skinned: bool,
    preserve_root_transform: bool,
) -> Vec<(usize, Transform, Vec<i32>)> {
    let mut out = Vec::new();
    fn walk(
        scene: &Scene,
        idx: usize,
        parent: &Transform,
        inherited_props: &[i32],
        include_skinned: bool,
        preserve_root_transform: bool,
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
                let is_root = scene.roots.contains(&idx)
                    && !preserve_root_transform
                    && std::env::var("FNV_ROOT_KEEP").is_err();
                let world = if is_root { *parent } else { parent.mul(&nd.transform) };
                let mut props = inherited_props.to_vec();
                props.extend_from_slice(&nd.properties);
                for &ch in &nd.children {
                    if ch >= 0 {
                        walk(scene, ch as usize, &world, &props, include_skinned, preserve_root_transform, out);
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
        walk(scene, r, &identity, &[], include_skinned, preserve_root_transform, &mut out);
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
    world_shapes_inner(nif, bytes, scene, false, false)
}

/// Walk standalone/attached part meshes without replacing the root NiNode
/// transform. A world REFR replaces that transform; a head-part NIF attached
/// to a skeleton bone has no REFR placement to replace it.
pub fn world_shapes_with_root_transform(
    nif: &Nif,
    bytes: &[u8],
    scene: &Scene,
) -> Vec<(usize, Transform, Vec<i32>)> {
    world_shapes_inner(nif, bytes, scene, false, true)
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
    fn missing_skin_bone_inherits_nearest_actor_ancestor_pose_delta() {
        let scene = Scene {
            roots: vec![0],
            nodes: vec![
                SceneNode::Node(NodeData {
                    name: Some("Scene Root".to_owned()), flags: 0,
                    transform: Transform::default(), children: vec![1],
                    properties: Vec::new(), extra_data: Vec::new(),
                }),
                SceneNode::Node(NodeData {
                    name: Some("Bip01 Spine".to_owned()), flags: 0,
                    transform: Transform { translation: [0.0, 0.0, 10.0], ..Transform::default() },
                    children: vec![2], properties: Vec::new(), extra_data: Vec::new(),
                }),
                SceneNode::Node(NodeData {
                    name: Some("Outfit Twist".to_owned()), flags: 0,
                    transform: Transform { translation: [5.0, 0.0, 0.0], ..Transform::default() },
                    children: vec![3], properties: Vec::new(), extra_data: Vec::new(),
                }),
                SceneNode::Node(NodeData {
                    name: Some("Outfit Twist End".to_owned()), flags: 0,
                    transform: Transform { translation: [2.0, 0.0, 0.0], ..Transform::default() },
                    children: Vec::new(), properties: Vec::new(), extra_data: Vec::new(),
                }),
            ],
            errors: Vec::new(),
        };
        let local = node_world_transforms(&scene);
        let external = HashMap::from([
            ("Scene Root".to_owned(), Transform { translation: [100.0, 0.0, 0.0], ..Transform::default() }),
            ("Bip01 Spine".to_owned(), Transform {
                translation: [0.0, 0.0, 20.0],
                rotation: [[0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]],
                ..Transform::default()
            }),
        ]);
        let resolved = resolve_external_node_world(&scene, 3, Some(&external), &local).unwrap();
        // The nearest matching ancestor is Spine: bind z=10 -> posed z=20.
        // Its 90-degree Z rotation also carries both outfit-only x offsets.
        assert!(resolved.translation[0].abs() < 1.0e-5);
        assert!((resolved.translation[1] - 7.0).abs() < 1.0e-5);
        assert!((resolved.translation[2] - 20.0).abs() < 1.0e-5);
    }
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
        // Shape Controller points to a non-morph controller first; its Next
        // Controller link leads to the NiGeomMorpherController.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&1i32.to_le_bytes()); // Next Controller -> block 1
        bytes.extend_from_slice(&0u16.to_le_bytes());
        put_f32(&mut bytes, 1.0); // Frequency
        put_f32(&mut bytes, 0.0); // Phase
        put_f32(&mut bytes, 0.0); // Start Time
        put_f32(&mut bytes, 1.0); // Stop Time
        bytes.extend_from_slice(&4i32.to_le_bytes()); // Target ancestor NiNode block
        bytes.extend_from_slice(&(-1i32).to_le_bytes()); // NiTransformController Interpolator
        let transform_controller_len = bytes.len();
        // FNV 20.2.0.7 NiGeomMorpherController: Next, Flags, four time floats,
        // Target, Morpher Flags, Data, Always Update, Num Interpolators.
        bytes.extend_from_slice(&(-1i32).to_le_bytes()); // Next Controller
        bytes.extend_from_slice(&0u16.to_le_bytes()); // Flags
        put_f32(&mut bytes, 1.0); // Frequency
        put_f32(&mut bytes, 0.0); // Phase
        put_f32(&mut bytes, 0.0); // Start Time
        put_f32(&mut bytes, 1.0); // Stop Time
        bytes.extend_from_slice(&4i32.to_le_bytes()); // Target ancestor NiNode block
        bytes.extend_from_slice(&0u16.to_le_bytes()); // Morpher Flags
        bytes.extend_from_slice(&2i32.to_le_bytes()); // NiMorphData block
        bytes.push(1); // Always Update
        put_u32(&mut bytes, 0); // Num Interpolators (empty table)
        let morpher_controller_len = bytes.len() - transform_controller_len;
        // NiMorphData 20.2.0.7: Frame Name index, then Num Vertices vectors.
        let morph_offset = bytes.len();
        put_u32(&mut bytes, 2); // Num Morphs
        put_u32(&mut bytes, 2); // Num Vertices
        bytes.push(1); // Relative Targets
        bytes.extend_from_slice(&2i32.to_le_bytes()); // Morph 0 Frame Name -> Base
        let base_positions = [[1.0, 2.0, 3.0], [-4.0, 5.0, 6.0]];
        for position in base_positions {
            put_vec3(&mut bytes, position);
        }
        bytes.extend_from_slice(&3i32.to_le_bytes()); // Morph 1 Frame Name -> Wave
        put_vec3(&mut bytes, [0.0, 0.0, 1.0]); // Morph 1 relative target vertex 0
        put_vec3(&mut bytes, [0.0, 0.0, 2.0]); // Morph 1 relative target vertex 1
        let morph_len = bytes.len() - morph_offset;
        // Complete NiTriShape block, including its ObjectNET Controller ref.
        let shape_offset = bytes.len();
        bytes.extend_from_slice(&0i32.to_le_bytes()); // Name string index
        put_u32(&mut bytes, 0); // Num Extra Data List
        bytes.extend_from_slice(&0i32.to_le_bytes()); // Controller -> block 0
        put_u32(&mut bytes, 0); // AVObject Flags
        put_vec3(&mut bytes, [0.0, 0.0, 0.0]); // Translation
        for value in [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] {
            put_f32(&mut bytes, value); // Rotation matrix
        }
        put_f32(&mut bytes, 1.0); // Scale
        put_u32(&mut bytes, 0); // Num Properties
        bytes.extend_from_slice(&(-1i32).to_le_bytes()); // Collision Object
        bytes.extend_from_slice(&(-1i32).to_le_bytes()); // NiTriShape Data
        bytes.extend_from_slice(&(-1i32).to_le_bytes()); // Skin Instance
        put_u32(&mut bytes, 0); // Num Materials
        bytes.extend_from_slice(&(-1i32).to_le_bytes()); // Active Material
        bytes.push(0); // Needs Update
        let shape_len = bytes.len() - shape_offset;
        // Parent NiNode is the controller's Target, distinct from the shape index.
        let node_offset = bytes.len();
        bytes.extend_from_slice(&1i32.to_le_bytes()); // Name string index
        put_u32(&mut bytes, 0); // Num Extra Data List
        bytes.extend_from_slice(&(-1i32).to_le_bytes()); // Controller
        put_u32(&mut bytes, 0); // AVObject Flags
        put_vec3(&mut bytes, [0.0, 0.0, 0.0]); // Translation
        for value in [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] {
            put_f32(&mut bytes, value); // Rotation matrix
        }
        put_f32(&mut bytes, 1.0); // Scale
        put_u32(&mut bytes, 0); // Num Properties
        bytes.extend_from_slice(&(-1i32).to_le_bytes()); // Collision Object
        put_u32(&mut bytes, 1); // Num Children
        bytes.extend_from_slice(&3i32.to_le_bytes()); // Child: shape block
        put_u32(&mut bytes, 0); // Num Effects
        let node_len = bytes.len() - node_offset;
        let nif = Nif {
            version: 0x1402_0007,
            user_version: 11,
            bs_version: 34,
            block_types: vec!["NiTransformController".to_owned(), "NiGeomMorpherController".to_owned(), "NiMorphData".to_owned(), "NiTriShape".to_owned(), "NiNode".to_owned()],
            blocks: vec![
                crate::BlockInfo {
                    type_name: "NiTransformController".to_owned(),
                    offset: 0,
                    size: transform_controller_len as u32,
                },
                crate::BlockInfo {
                    type_name: "NiGeomMorpherController".to_owned(),
                    offset: transform_controller_len,
                    size: morpher_controller_len as u32,
                },
                crate::BlockInfo {
                    type_name: "NiMorphData".to_owned(),
                    offset: morph_offset,
                    size: morph_len as u32,
                },
                crate::BlockInfo {
                    type_name: "NiTriShape".to_owned(),
                    offset: shape_offset,
                    size: shape_len as u32,
                },
                crate::BlockInfo {
                    type_name: "NiNode".to_owned(),
                    offset: node_offset,
                    size: node_len as u32,
                },
            ],
            strings: vec!["FlagShape".to_owned(), "FlagRoot".to_owned(), "Base".to_owned(), "Wave".to_owned()],
            roots: vec![4],
            file_len: bytes.len(),
        };
        assert_eq!(geom_morph_data_for_shape(&nif, &bytes, 3), Some(2));
        let actual = parse_morph_base_positions(&nif, &bytes, 2, 2).unwrap();
        assert_eq!(actual, base_positions);
    }

    #[test]
    fn attachment_shape_walk_preserves_root_rotation_and_translation() {
        let nif = Nif {
            version: 0x1402_0007,
            user_version: 11,
            bs_version: 34,
            block_types: Vec::new(),
            blocks: Vec::new(),
            strings: Vec::new(),
            roots: vec![0],
            file_len: 0,
        };
        let scene = Scene {
            roots: vec![0],
            nodes: vec![
                SceneNode::Node(NodeData {
                    name: Some("Part Root".to_owned()),
                    flags: 0,
                    transform: Transform {
                        translation: [0.0, 0.0, 9.0],
                        rotation: [
                            [-1.0, 0.0, 0.0],
                            [0.0, -1.0, 0.0],
                            [0.0, 0.0, 1.0],
                        ],
                        scale: 1.0,
                    },
                    children: vec![1],
                    properties: Vec::new(),
                    extra_data: Vec::new(),
                }),
                SceneNode::Shape(ShapeData {
                    name: Some("Hair".to_owned()),
                    flags: 0,
                    transform: Transform::default(),
                    properties: Vec::new(),
                    data: -1,
                    skin: -1,
                }),
            ],
            errors: Vec::new(),
        };

        let shapes = world_shapes_with_root_transform(&nif, &[], &scene);
        assert_eq!(shapes.len(), 1);
        let position = shapes[0].1.transform_point([0.0, 5.0, 0.0]);
        assert!((position[1] + 5.0).abs() < 1.0e-5);
        assert!((position[2] - 9.0).abs() < 1.0e-5);
    }
    #[test]
    fn skinned_attachment_shape_transform_preserves_part_root() {
        let scene = Scene {
            roots: vec![0],
            nodes: vec![
                SceneNode::Node(NodeData {
                    name: Some("Part Root".to_owned()),
                    flags: 0,
                    transform: Transform { translation: [40.0, -10.0, 3.0], ..Transform::default() },
                    children: vec![1],
                    properties: Vec::new(),
                    extra_data: Vec::new(),
                }),
                SceneNode::Shape(ShapeData {
                    name: Some("Hand".to_owned()),
                    flags: 0,
                    transform: Transform { translation: [0.0, 2.0, 0.0], ..Transform::default() },
                    properties: Vec::new(),
                    data: -1,
                    skin: 2,
                }),
            ],
            errors: Vec::new(),
        };
        let world_replaced = shape_world_transform_with_root_transform(&scene, 1, false).unwrap();
        assert_eq!(world_replaced.transform_point([0.0; 3]), [0.0, 2.0, 0.0]);
        let transform = shape_world_transform_with_root_transform(&scene, 1, true).unwrap();
        assert_eq!(transform.transform_point([0.0; 3]), [40.0, -8.0, 3.0]);
    }
}
