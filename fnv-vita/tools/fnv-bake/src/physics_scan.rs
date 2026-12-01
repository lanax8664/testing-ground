//! Report-only Havok physics inventory for placed REFRs.
//!
//! Reads the FalloutNV.esm placement/base-model links and the NIF Havok
//! blocks from Update.bsa / Fallout - Meshes.bsa / Fallout - Misc.bsa.
//! No game assets are written or modified.
//!
//! NIF layouts are taken from NifTools nif.xml (Bethesda streams):
//! - bhkCollisionObject: NiCollisionObject target (4), flags (u16), Body ref (4).
//! - bhkRigidBody: bhkWorldObject (28) + bhkEntity info (4), then
//!   bhkRigidBodyCInfo550_660. For FNV/BS 34 this places Mass at byte 180,
//!   Motion System at 212, and Quality Type at 215 in the body block.
//! - bhkBoxShape: Material + Radius (8), 8 unused bytes, then half-extents
//!   (Vector3) at byte 16.
//!
//! The existing crates/nif header reader is used for block offsets and sizes;
//! these readers only decode the Havok objects needed for this scan.

use crate::bake::{norm_mesh, ArchiveSet};
use esm::{FourCC, FormId, Plugin, RecordEntry};
use nif::{block_bytes, parse_header, Nif};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

const FLAG_DELETED: u32 = 0x0000_0020;
const FLAG_PERSISTENT: u32 = 0x0000_0400;
const FLAG_INITIALLY_DISABLED: u32 = 0x0000_0800;
// Candidate REFR header bit: Base Object Swapper assigns 0x20000000 to
// "Don't Havok Settle"; fopdoc does not independently confirm this REFR-specific use.
const FLAG_DONT_HAVOK_SETTLE: u32 = 0x2000_0000;
const CELL_SIZE: f32 = 4096.0;
const BODY_SHAPE_REF: usize = 0;
const BODY_MASS: usize = 180;
const BODY_MOTION_SYSTEM: usize = 212;
const BODY_QUALITY_TYPE: usize = 215;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Grid {
    x: i32,
    y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BodyClass {
    Static,
    Keyframed,
    Dynamic,
    Unknown,
}
impl BodyClass {
    fn label(self) -> &'static str {
        match self {
            Self::Static => "static",
            Self::Keyframed => "keyframed",
            Self::Dynamic => "dynamic",
            Self::Unknown => "unknown",
        }
    }
}

/// Supported runtime proxy data extracted from a Havok shape tree.
/// Wrapper transforms and compound-child offsets are not yet represented.
#[derive(Clone, Debug)]
pub enum PhysicsShape {
    Sphere { radius: f32 },
    Box { half_extents: [f32; 3] },
    Hull { vertices: Vec<[f32; 3]> },
}

#[derive(Clone, Debug)]
pub struct DynamicBodyInfo {
    pub mass: f32,
    pub shape: Option<PhysicsShape>,
}

#[derive(Clone, Debug, Default)]
struct ShapeSummary {
    /// Number of unique shape blocks of each type in this body's shape tree.
    types: BTreeMap<String, u32>,
    is_mesh: bool,
    is_primitive: bool,
    has_unknown: bool,
    convex_hull_vertices: Vec<u32>,
    box_half_extents: Option<[f32; 3]>,
    runtime_shape: Option<PhysicsShape>,
}

#[derive(Clone, Debug)]
struct BodySummary {
    class: BodyClass,
    mass: f32,
    motion_system: u8,
    quality_type: u8,
    shape: ShapeSummary,
}

#[derive(Clone, Debug, Default)]
struct NifSummary {
    bodies: Vec<BodySummary>,
}

#[derive(Clone, Debug, Default)]
struct Stats {
    references: u64,
    refs_with_havok: u64,
    refs_without_havok: u64,
    refs_deleted: u64,
    refs_disabled: u64,
    refs_persistent: u64,
    refs_no_settle: u64,
    refs_with_data: u64,
    refs_bad_data: u64,
    refs_missing_data: u64,
    refs_xprm: u64,
    refs_xtri: u64,
    refs_xibs: u64,
    refs_xesp: u64,
    refs_scaled: u64,
    base_errors: u64,
    no_model: u64,
    missing_mesh: u64,
    nif_errors: u64,
    bodies: u64,
    static_bodies: u64,
    keyframed_bodies: u64,
    dynamic_bodies: u64,
    unknown_bodies: u64,
    dynamic_mesh_needed: u64,
    dynamic_primitive: u64,
    dynamic_mixed: u64,
    dynamic_no_known_shape: u64,
    dynamic_unknown_shape: u64,
    convex_hull_count: u64,
    convex_hull_vertices: u64,
    mass_histogram: [u64; 8],
    dynamic_shape_types: BTreeMap<String, u64>,
    motion_systems: BTreeMap<String, u64>,
    quality_types: BTreeMap<String, u64>,
    nif_error_kinds: BTreeMap<String, u64>,
    dynamic_models: BTreeMap<String, u64>,
    base_kinds: BTreeMap<String, u64>,
}
impl Stats {
    fn merge(&mut self, other: &Stats) {
        macro_rules! add_field {
            ($($field:ident),* $(,)?) => { $(self.$field += other.$field;)* };
        }
        add_field!(
            references, refs_with_havok, refs_without_havok,
            refs_deleted, refs_disabled, refs_persistent, refs_no_settle,
            refs_with_data, refs_bad_data, refs_missing_data, refs_xprm, refs_xtri, refs_xibs, refs_xesp, refs_scaled,
            base_errors, no_model, missing_mesh, nif_errors, bodies,
            static_bodies, keyframed_bodies, dynamic_bodies, unknown_bodies,
            dynamic_mesh_needed, dynamic_primitive, dynamic_mixed,
            dynamic_no_known_shape, dynamic_unknown_shape, convex_hull_count, convex_hull_vertices,
        );
        for (i, value) in other.mass_histogram.iter().enumerate() {
            self.mass_histogram[i] += value;
        }
        merge_counts(&mut self.dynamic_shape_types, &other.dynamic_shape_types);
        merge_counts(&mut self.motion_systems, &other.motion_systems);
        merge_counts(&mut self.quality_types, &other.quality_types);
        merge_counts(&mut self.nif_error_kinds, &other.nif_error_kinds);
        merge_counts(&mut self.dynamic_models, &other.dynamic_models);
        merge_counts(&mut self.base_kinds, &other.base_kinds);
    }
}

fn merge_counts(target: &mut BTreeMap<String, u64>, source: &BTreeMap<String, u64>) {
    for (key, value) in source {
        *target.entry(key.clone()).or_default() += value;
    }
}

fn read_u16(data: &[u8], at: usize) -> Option<u16> {
    let b = data.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}
fn read_u32(data: &[u8], at: usize) -> Option<u32> {
    let b = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}
fn read_i32(data: &[u8], at: usize) -> Option<i32> {
    read_u32(data, at).map(|v| v as i32)
}
fn read_f32(data: &[u8], at: usize) -> Option<f32> {
    read_u32(data, at).map(f32::from_bits)
}
fn zstring(data: &[u8]) -> String {
    let end = data.iter().position(|v| *v == 0).unwrap_or(data.len());
    String::from_utf8_lossy(&data[..end]).trim().replace('/', "\\")
}
fn sub<'a>(record: &'a esm::Record, tag: &[u8; 4]) -> Option<&'a esm::Subrecord> {
    record.get(FourCC::new(tag))
}
fn parse_grid(record: &esm::Record) -> Option<Grid> {
    let xclc = sub(record, b"XCLC")?;
    if xclc.data.len() < 8 {
        return None;
    }
    Some(Grid {
        x: read_i32(&xclc.data, 0)?,
        y: read_i32(&xclc.data, 4)?,
    })
}
fn grid_from_position(data: &[u8]) -> Option<Grid> {
    let x = read_f32(data, 0)?;
    let y = read_f32(data, 4)?;
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let gx = (x / CELL_SIZE).floor();
    let gy = (y / CELL_SIZE).floor();
    if gx < i32::MIN as f32 || gx > i32::MAX as f32 ||
       gy < i32::MIN as f32 || gy > i32::MAX as f32 {
        return None;
    }
    Some(Grid { x: gx as i32, y: gy as i32 })
}

fn valid_refr_data(data: &[u8]) -> bool {
    data.len() >= 24
        && (0..6).all(|i| read_f32(data, i * 4).map_or(false, |value| value.is_finite()))
}

fn motion_name(value: u8) -> String {
    let name = match value {
        0 => "MO_SYS_INVALID",
        1 => "MO_SYS_DYNAMIC",
        2 => "MO_SYS_SPHERE_INERTIA",
        3 => "MO_SYS_SPHERE_STABILIZED",
        4 => "MO_SYS_BOX_INERTIA",
        5 => "MO_SYS_BOX_STABILIZED",
        6 => "MO_SYS_KEYFRAMED",
        7 => "MO_SYS_FIXED",
        8 => "MO_SYS_THIN_BOX",
        9 => "MO_SYS_CHARACTER",
        _ => return format!("motion_{value}"),
    };
    name.to_string()
}
fn quality_name(value: u8) -> String {
    let name = match value {
        0 => "MO_QUAL_INVALID",
        1 => "MO_QUAL_FIXED",
        2 => "MO_QUAL_KEYFRAMED",
        3 => "MO_QUAL_DEBRIS",
        4 => "MO_QUAL_MOVING",
        5 => "MO_QUAL_CRITICAL",
        6 => "MO_QUAL_BULLET",
        7 => "MO_QUAL_USER",
        8 => "MO_QUAL_CHARACTER",
        9 => "MO_QUAL_KEYFRAMED_REPORT",
        _ => return format!("quality_{value}"),
    };
    name.to_string()
}
fn classify_body(mass: f32, motion: u8, quality: u8) -> BodyClass {
    // Mass zero and fixed bodies are immovable. Keyframed quality/motion takes
    // precedence over dynamic quality because those bodies have infinite mass
    // from the solver's point of view but may be moved by animation.
    if mass.is_finite() && mass <= 0.0 {
        BodyClass::Static
    } else if motion == 7 {
        BodyClass::Static
    } else if motion == 6 || quality == 2 || quality == 9 {
        // NifXML notes that Motion System overrides Quality for keyframed bodies.
        BodyClass::Keyframed
    } else if quality == 1 {
        BodyClass::Static
    } else if (1..=5).contains(&motion) || motion == 8 || motion == 9 ||
              (3..=8).contains(&quality) {
        BodyClass::Dynamic
    } else {
        BodyClass::Unknown
    }
}

fn walk_shape(
    nif: &Nif,
    bytes: &[u8],
    shape_index: usize,
    depth: usize,
    visited: &mut HashSet<usize>,
    summary: &mut ShapeSummary,
) {
    if depth > 32 {
        summary.has_unknown = true;
        return;
    }
    if !visited.insert(shape_index) {
        return;
    }
    let Some(info) = nif.blocks.get(shape_index) else {
        summary.has_unknown = true;
        return;
    };
    let kind = info.type_name.clone();
    let block = block_bytes(nif, bytes, shape_index);
    if block.is_empty() {
        summary.has_unknown = true;
        return;
    }
    *summary.types.entry(kind.clone()).or_default() += 1;

    match kind.as_str() {
        "bhkBoxShape" => {
            summary.is_primitive = true;
            if let (Some(x), Some(y), Some(z)) =
                (read_f32(block, 16), read_f32(block, 20), read_f32(block, 24))
            {
                summary.box_half_extents = Some([x, y, z]);
                if summary.runtime_shape.is_none() && x.is_finite() && y.is_finite() && z.is_finite() {
                    summary.runtime_shape = Some(PhysicsShape::Box { half_extents: [x, y, z] });
                }
            } else {
                summary.has_unknown = true;
            }
        }
        "bhkSphereShape" => {
            summary.is_primitive = true;
            match read_f32(block, 4) {
                Some(radius) if radius.is_finite() && radius > 0.0 => {
                    if summary.runtime_shape.is_none() {
                        summary.runtime_shape = Some(PhysicsShape::Sphere { radius });
                    }
                }
                _ => summary.has_unknown = true,
            }
        }
        "bhkCylinderShape" => {
            summary.is_primitive = true;
            if block.len() < 64 || read_f32(block, 48).is_none() {
                summary.has_unknown = true;
            }
        }
        "bhkCapsuleShape" => {
            summary.is_primitive = true;
            if read_f32(block, 28).is_none() || read_f32(block, 44).is_none() {
                summary.has_unknown = true;
            }
        }
        "bhkConvexVerticesShape" => {
            summary.is_primitive = true;
            match read_u32(block, 32) {
                Some(count) if count <= 16_384 && 36usize.saturating_add(count as usize * 16) <= block.len() => {
                    summary.convex_hull_vertices.push(count);
                    if summary.runtime_shape.is_none() && (4..=64).contains(&(count as usize)) {
                        let mut vertices = Vec::with_capacity(count as usize);
                        let mut valid = true;
                        for i in 0..count as usize {
                            let at = 36 + i * 16;
                            match (read_f32(block, at), read_f32(block, at + 4), read_f32(block, at + 8)) {
                                (Some(x), Some(y), Some(z)) if x.is_finite() && y.is_finite() && z.is_finite() => vertices.push([x, y, z]),
                                _ => { valid = false; break; }
                            }
                        }
                        if valid { summary.runtime_shape = Some(PhysicsShape::Hull { vertices }); }
                    }
                }
                _ => summary.has_unknown = true,
            }
        }
        "bhkMultiSphereShape" => {
            summary.is_primitive = true;
            match read_u32(block, 16) {
                Some(count) if count <= 8 && 20usize.saturating_add(count as usize * 16) <= block.len() => {}
                _ => summary.has_unknown = true,
            }
        }
        "bhkListShape" => {
            let Some(count) = read_u32(block, 0) else {
                summary.has_unknown = true;
                return;
            };
            if count > 256 || 4usize.saturating_add(count as usize * 4) > block.len() {
                summary.has_unknown = true;
                return;
            }
            for i in 0..count as usize {
                if let Some(child) = read_i32(block, 4 + i * 4) {
                    if child >= 0 {
                        walk_shape(nif, bytes, child as usize, depth + 1, visited, summary);
                    }
                }
            }
        }
        "bhkTransformShape" | "bhkConvexTransformShape" | "bhkMoppBvTreeShape" => {
            match read_i32(block, 0) {
                Some(child) if child >= 0 => {
                    walk_shape(nif, bytes, child as usize, depth + 1, visited, summary);
                }
                _ => summary.has_unknown = true,
            }
        }
        "bhkPackedNiTriStripsShape" | "bhkNiTriStripsShape" | "bhkCompressedMeshShape" => {
            summary.is_mesh = true;
        }
        // A BvTree base shape still has its child Shape reference first.
        "bhkBvTreeShape" => match read_i32(block, 0) {
            Some(child) if child >= 0 => {
                walk_shape(nif, bytes, child as usize, depth + 1, visited, summary);
            }
            _ => summary.has_unknown = true,
        },
        _ => summary.has_unknown = true,
    }
}

fn parse_havok_bodies(nif: &Nif, bytes: &[u8]) -> Result<Vec<BodySummary>, String> {
    let mut bodies = Vec::new();
    let mut seen_body_blocks = HashSet::new();
    for (collision_index, block_info) in nif.blocks.iter().enumerate() {
        if block_info.type_name != "bhkCollisionObject" &&
           block_info.type_name != "bhkBlendCollisionObject" {
            continue;
        }
        let collision = block_bytes(nif, bytes, collision_index);
        // NiCollisionObject Target (Ptr, 4 bytes), bhkCOFlags (u16), Body (Ref).
        let Some(body_ref) = read_i32(collision, 6) else { continue };
        if body_ref < 0 {
            continue;
        }
        let body_index = body_ref as usize;
        let Some(body_info) = nif.blocks.get(body_index) else {
            return Err(format!("collision block {collision_index} has bad body index {body_index}"));
        };
        if body_info.type_name != "bhkRigidBody" && body_info.type_name != "bhkRigidBodyT" {
            continue;
        }
        if !seen_body_blocks.insert(body_index) {
            continue;
        }
        let body = block_bytes(nif, bytes, body_index);
        let shape_ref = read_i32(body, BODY_SHAPE_REF)
            .ok_or_else(|| format!("rigid body block {body_index} lacks Shape ref"))?;
        let mass = read_f32(body, BODY_MASS)
            .ok_or_else(|| format!("rigid body block {body_index} lacks Mass"))?;
        let motion = *body.get(BODY_MOTION_SYSTEM)
            .ok_or_else(|| format!("rigid body block {body_index} lacks Motion System"))?;
        let quality = *body.get(BODY_QUALITY_TYPE)
            .ok_or_else(|| format!("rigid body block {body_index} lacks Quality Type"))?;
        let mut shape = ShapeSummary::default();
        if shape_ref >= 0 {
            walk_shape(nif, bytes, shape_ref as usize, 0, &mut HashSet::new(), &mut shape);
        } else {
            shape.has_unknown = true;
        }
        bodies.push(BodySummary {
            class: classify_body(mass, motion, quality),
            mass,
            motion_system: motion,
            quality_type: quality,
            shape,
        });
    }
    Ok(bodies)
}

/// Find the first dynamic Havok body for a placed model. The scan path and the
/// bake path share the exact same NIF/Havok readers and body classifier.
pub fn dynamic_body_for_model(
    archives: &ArchiveSet,
    model_path: &str,
) -> Result<Option<DynamicBodyInfo>, String> {
    let path = norm_mesh(model_path);
    let Some((bytes, _)) = archives.read(&path) else { return Ok(None) };
    let nif = parse_header(&bytes).map_err(|e| format!("parsing physics NIF {path}: {e:?}"))?;
    let bodies = parse_havok_bodies(&nif, &bytes)?;
    Ok(bodies.into_iter()
        .find(|body| body.class == BodyClass::Dynamic)
        .map(|body| DynamicBodyInfo {
            mass: body.mass,
            shape: body.shape.runtime_shape,
        }))
}

fn mass_bucket(mass: f32) -> usize {
    if !mass.is_finite() { 7 }
    else if mass <= 0.0 { 0 }
    else if mass <= 1.0 { 1 }
    else if mass <= 5.0 { 2 }
    else if mass <= 20.0 { 3 }
    else if mass <= 100.0 { 4 }
    else if mass <= 500.0 { 5 }
    else { 6 }
}

fn scan_reference(
    plugin: &Plugin,
    archives: &ArchiveSet,
    entry: &RecordEntry,
    cache: &mut HashMap<String, Result<NifSummary, String>>,
    stats: &mut Stats,
) {
    stats.references += 1;
    let flags = entry.header.flags;
    if flags & FLAG_DELETED != 0 { stats.refs_deleted += 1; }
    if flags & FLAG_INITIALLY_DISABLED != 0 { stats.refs_disabled += 1; }
    if flags & FLAG_PERSISTENT != 0 { stats.refs_persistent += 1; }
    if flags & FLAG_DONT_HAVOK_SETTLE != 0 { stats.refs_no_settle += 1; }
    if flags & FLAG_DELETED != 0 { return; }

    let record = match plugin.record(entry) {
        Ok(record) => record,
        Err(_) => { stats.base_errors += 1; return; }
    };
    match sub(&record, b"DATA") {
        None => stats.refs_missing_data += 1,
        Some(data) => {
            let valid = valid_refr_data(&data.data);
            if valid { stats.refs_with_data += 1; } else { stats.refs_bad_data += 1; }
        }
    }
    if sub(&record, b"XPRM").is_some() { stats.refs_xprm += 1; }
    if sub(&record, b"XTRI").is_some() { stats.refs_xtri += 1; }
    if sub(&record, b"XIBS").is_some() { stats.refs_xibs += 1; }
    if sub(&record, b"XESP").is_some() { stats.refs_xesp += 1; }
    if sub(&record, b"XSCL").and_then(|s| read_f32(&s.data, 0)).map_or(false, |s| (s - 1.0).abs() > 0.0001) {
        stats.refs_scaled += 1;
    }

    let Some(name) = sub(&record, b"NAME") else {
        stats.base_errors += 1;
        return;
    };
    let Some(base_raw) = read_u32(&name.data, 0) else {
        stats.base_errors += 1;
        return;
    };
    let Some(base_entry) = plugin.get(FormId(base_raw)) else {
        stats.base_errors += 1;
        return;
    };
    let base_kind = format!("{}", base_entry.header.kind);
    *stats.base_kinds.entry(base_kind.clone()).or_default() += 1;
    let base_edid = plugin.editor_id_of(base_entry).ok().flatten().unwrap_or_default();
    let base_record = match plugin.record(base_entry) {
        Ok(record) => record,
        Err(_) => { stats.base_errors += 1; return; }
    };
    let Some(modl_sub) = sub(&base_record, b"MODL") else {
        stats.no_model += 1;
        return;
    };
    let model_path = zstring(&modl_sub.data);
    if model_path.is_empty() {
        stats.no_model += 1;
        return;
    }
    let model_key = norm_mesh(&model_path);
    let parsed = cache.entry(model_key.clone()).or_insert_with(|| {
        let Some((nif_bytes, _source)) = archives.read(&model_key) else {
            return Err("mesh not found in archives/overlay".to_string());
        };
        let nif = nif::parse_header(&nif_bytes).map_err(|e| format!("NIF header: {e}"))?;
        let bodies = parse_havok_bodies(&nif, &nif_bytes)?;
        Ok(NifSummary { bodies })
    }).clone();

    let nif_summary = match parsed {
        Ok(summary) => summary,
        Err(error) => {
            if error == "mesh not found in archives/overlay" {
                stats.missing_mesh += 1;
            } else {
                stats.nif_errors += 1;
                *stats.nif_error_kinds.entry(error).or_default() += 1;
            }
            return;
        }
    };
    if nif_summary.bodies.is_empty() {
        stats.refs_without_havok += 1;
        return;
    }
    stats.refs_with_havok += 1;
    let mut reference_has_dynamic_body = false;
    for body in &nif_summary.bodies {
        stats.bodies += 1;
        *stats.mass_histogram.get_mut(mass_bucket(body.mass)).unwrap() += 1;
        *stats.motion_systems.entry(motion_name(body.motion_system)).or_default() += 1;
        *stats.quality_types.entry(quality_name(body.quality_type)).or_default() += 1;
        match body.class {
            BodyClass::Static => stats.static_bodies += 1,
            BodyClass::Keyframed => stats.keyframed_bodies += 1,
            BodyClass::Dynamic => {
                stats.dynamic_bodies += 1;
                reference_has_dynamic_body = true;
                if body.shape.is_mesh { stats.dynamic_mesh_needed += 1; }
                if body.shape.is_primitive { stats.dynamic_primitive += 1; }
                if body.shape.is_mesh && body.shape.is_primitive { stats.dynamic_mixed += 1; }
                if !body.shape.is_mesh && !body.shape.is_primitive { stats.dynamic_no_known_shape += 1; }
                if body.shape.has_unknown { stats.dynamic_unknown_shape += 1; }
                for kind in body.shape.types.keys() {
                    *stats.dynamic_shape_types.entry(kind.clone()).or_default() += 1;
                }
                for count in &body.shape.convex_hull_vertices {
                    stats.convex_hull_count += 1;
                    stats.convex_hull_vertices += *count as u64;
                }
            }
            BodyClass::Unknown => stats.unknown_bodies += 1,
        }
    }
    if reference_has_dynamic_body {
        let model_label = if base_edid.is_empty() {
            format!("{base_kind} {}", model_key)
        } else {
            format!("{base_edid} ({model_key})")
        };
        *stats.dynamic_models.entry(model_label).or_default() += 1;
    }
}

fn print_map(title: &str, values: &BTreeMap<String, u64>) {
    if values.is_empty() {
        println!("  {title}: none");
    } else {
        let text = values.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", ");
        println!("  {title}: {text}");
    }
}
fn top_dynamic_models(stats: &Stats) -> Vec<(String, u64)> {
    let mut top: Vec<(String, u64)> = stats.dynamic_models.iter()
        .map(|(name, count)| (name.clone(), *count))
        .collect();
    top.sort_by(|(name_a, count_a), (name_b, count_b)| {
        count_b.cmp(count_a).then_with(|| name_a.cmp(name_b))
    });
    top.truncate(10);
    top
}
fn print_stats(label: &str, stats: &Stats) {
    println!("\n[{label}]");
    println!("  REFR: {} (Havok model refs {}, no Havok {}, deleted {}, disabled {}, persistent {}, settle-bit 0x20000000 {})",
        stats.references, stats.refs_with_havok, stats.refs_without_havok,
        stats.refs_deleted, stats.refs_disabled, stats.refs_persistent, stats.refs_no_settle);
    println!("  REFR data: valid {}, malformed {}, missing {}; overrides: XPRM {}, XTRI {}, XIBS {}, XESP {}, non-unit XSCL {}",
        stats.refs_with_data, stats.refs_bad_data, stats.refs_missing_data,
        stats.refs_xprm, stats.refs_xtri, stats.refs_xibs, stats.refs_xesp, stats.refs_scaled);
    println!("  resolution: base errors {}, no MODL {}, missing NIF {}, NIF/body parse errors {}",
        stats.base_errors, stats.no_model, stats.missing_mesh, stats.nif_errors);
    println!("  rigid bodies: {} total; static {}, keyframed {}, dynamic {}, unknown {}",
        stats.bodies, stats.static_bodies, stats.keyframed_bodies, stats.dynamic_bodies, stats.unknown_bodies);
    let mesh_only = stats.dynamic_mesh_needed.saturating_sub(stats.dynamic_mixed);
    let primitive_only = stats.dynamic_primitive.saturating_sub(stats.dynamic_mixed);
    println!("  dynamic shape needs: mesh-present {}, primitive-present {}, mesh-only {}, primitive-only {}, both {}, neither {}, contains-unknown {}",
        stats.dynamic_mesh_needed, stats.dynamic_primitive, mesh_only, primitive_only, stats.dynamic_mixed,
        stats.dynamic_no_known_shape, stats.dynamic_unknown_shape);
    print_map("base record types", &stats.base_kinds);
    if stats.convex_hull_count == 0 {
        println!("  dynamic convex hulls: 0");
    } else {
        println!("  dynamic convex hulls: {}; average vertices {:.2}",
            stats.convex_hull_count,
            stats.convex_hull_vertices as f64 / stats.convex_hull_count as f64);
    }
    println!("  mass histogram (kg): zero {}, (0,1] {}, (1,5] {}, (5,20] {}, (20,100] {}, (100,500] {}, >500 {}, non-finite {}",
        stats.mass_histogram[0], stats.mass_histogram[1], stats.mass_histogram[2],
        stats.mass_histogram[3], stats.mass_histogram[4], stats.mass_histogram[5],
        stats.mass_histogram[6], stats.mass_histogram[7]);
    print_map("dynamic shape types (bodies containing type)", &stats.dynamic_shape_types);
    print_map("motion systems", &stats.motion_systems);
    print_map("quality types", &stats.quality_types);
    if !stats.nif_error_kinds.is_empty() { print_map("NIF errors", &stats.nif_error_kinds); }
    let top = top_dynamic_models(stats);
    let model_refs: u64 = stats.dynamic_models.values().copied().sum();
    println!("  top dynamic base models ({} unique, {} placed references):",
        stats.dynamic_models.len(), model_refs);
    if top.is_empty() {
        if stats.dynamic_bodies == 0 {
            println!("    none (no classified dynamic bodies in this selection)");
        } else {
            println!("    ERROR: {} dynamic bodies but no dynamic-model tally",
                stats.dynamic_bodies);
        }
    } else {
        for (name, count) in top {
            println!("    {count:>6}  {name}");
        }
    }
}

fn scan_entries(
    label: &str,
    plugin: &Plugin,
    archives: &ArchiveSet,
    entries: &[&RecordEntry],
    cache: &mut HashMap<String, Result<NifSummary, String>>,
) -> Stats {
    let mut stats = Stats::default();
    for entry in entries {
        scan_reference(plugin, archives, entry, cache, &mut stats);
    }
    print_stats(label, &stats);
    stats
}

fn parse_grid_arg(arg: &str) -> Option<Grid> {
    let (x, y) = arg.split_once(',')?;
    Some(Grid { x: x.trim().parse().ok()?, y: y.trim().parse().ok()? })
}

fn scan_interior(
    plugin: &Plugin,
    archives: &ArchiveSet,
    editor_id: &str,
    cache: &mut HashMap<String, Result<NifSummary, String>>,
) -> Result<Stats, String> {
    let cell = plugin.find_by_editor_id(editor_id, Some(esm::sig::CELL))
        .map_err(|e| format!("find CELL {editor_id}: {e}"))?
        .ok_or_else(|| format!("CELL {editor_id} not found"))?;
    let cell_id = cell.header.form_id;
    let refs: Vec<&RecordEntry> = plugin.records().iter()
        .filter(|entry| entry.header.kind == esm::sig::REFR && entry.cell == Some(cell_id))
        .collect();
    let stats = scan_entries(editor_id, plugin, archives, &refs, cache);
    Ok(stats)
}

fn scan_exterior(
    plugin: &Plugin,
    archives: &ArchiveSet,
    requested_grid: Option<Grid>,
    world_count: Option<usize>,
    cache: &mut HashMap<String, Result<NifSummary, String>>,
) -> Result<Stats, String> {
    let world_entry = plugin.find_by_editor_id("WastelandNV", Some(esm::sig::WRLD))
        .map_err(|e| format!("find WRLD WastelandNV: {e}"))?
        .ok_or_else(|| "worldspace WastelandNV not found".to_string())?;
    let world_id = world_entry.header.form_id;

    let mut grids: Vec<(Grid, u32)> = Vec::new();
    let mut persistent_cell: Option<u32> = None;
    for entry in plugin.records().iter().filter(|entry| entry.header.kind == esm::sig::CELL && entry.world == Some(world_id)) {
        let record = match plugin.record(entry) {
            Ok(record) => record,
            Err(_) => continue,
        };
        if let Some(grid) = parse_grid(&record) {
            grids.push((grid, entry.header.form_id.0));
        } else if persistent_cell.is_none() {
            // Exterior WRLD child CELL without XCLC is the persistent cell.
            persistent_cell = Some(entry.header.form_id.0);
        }
    }
    grids.sort_by_key(|(grid, _)| (grid.x, grid.y));

    let chosen: Vec<(Grid, u32)> = if let Some(count) = world_count {
        if count == 0 { return Err("FNV_SCAN_WORLD_N must be greater than zero".into()); }
        let mut nearest = grids.clone();
        nearest.sort_by_key(|(grid, _)| {
            let dx = grid.x as i64 + 18;
            let dy = grid.y as i64;
            (dx * dx + dy * dy, grid.y, grid.x)
        });
        nearest.truncate(count);
        nearest
    } else if let Some(wanted) = requested_grid {
        grids.iter().copied().filter(|(grid, _)| *grid == wanted).collect()
    } else {
        return Err("internal error: exterior scan has no grid selection".into());
    };
    if chosen.is_empty() {
        return Err(if let Some(grid) = requested_grid {
            format!("no exterior CELL at grid {},{} in WastelandNV", grid.x, grid.y)
        } else {
            "WastelandNV contains no exterior grid cells".into()
        });
    }
    if let Some(count) = world_count {
        println!("physics-scan: selected {} of {count} requested WastelandNV cells nearest -18,0", chosen.len());
    }
    let mut selected_by_cell: HashMap<u32, Grid> = HashMap::new();
    let mut selected_grids = BTreeSet::new();
    for (grid, cell_id) in &chosen {
        selected_by_cell.insert(*cell_id, *grid);
        selected_grids.insert(*grid);
    }
    let mut refs_by_grid: BTreeMap<Grid, Vec<&RecordEntry>> = BTreeMap::new();
    for entry in plugin.records().iter().filter(|entry| entry.header.kind == esm::sig::REFR && entry.world == Some(world_id)) {
        let Some(cell_id) = entry.cell else { continue };
        if let Some(grid) = selected_by_cell.get(&cell_id.0) {
            refs_by_grid.entry(*grid).or_default().push(entry);
        } else if Some(cell_id.0) == persistent_cell {
            // Persistent exterior references are not grid-owned; assign by DATA position.
            let Ok(record) = plugin.record(entry) else { continue };
            let Some(data) = sub(&record, b"DATA") else { continue };
            if let Some(grid) = grid_from_position(&data.data) {
                if selected_grids.contains(&grid) {
                    refs_by_grid.entry(grid).or_default().push(entry);
                }
            }
        }
    }

    let mut total = Stats::default();
    for (grid, _) in chosen {
        let refs = refs_by_grid.get(&grid).map(Vec::as_slice).unwrap_or(&[]);
        let label = format!("WastelandNV grid {},{}", grid.x, grid.y);
        let stats = scan_entries(&label, plugin, archives, refs, cache);
        total.merge(&stats);
    }
    Ok(total)
}

/// Run `fnv-bake physics-scan [CELL_EDID | gx,gy]`.
/// `FNV_SCAN_WORLD_N=n` takes precedence and scans the n nearest exterior cells
/// to (-18,0). Without an argument/environment setting, the default is the
/// Doc Mitchell interior.
pub fn parse_world_count(raw: Option<&str>) -> Result<Option<usize>, String> {
    let Some(raw) = raw else { return Ok(None) };
    let value = raw.trim();
    let count = value.parse::<usize>()
        .map_err(|_| format!("invalid FNV_SCAN_WORLD_N={value:?}; expected a positive integer"))?;
    if count == 0 {
        return Err("FNV_SCAN_WORLD_N must be greater than zero".into());
    }
    Ok(Some(count))
}
pub fn run(data: &Path, arg: &str, world_count: Option<usize>) -> Result<(), String> {
    let plugin = Plugin::open(data.join("FalloutNV.esm")).map_err(|e| e.to_string())?;
    let archives = ArchiveSet::open(data, &["Update.bsa", "Fallout - Meshes.bsa", "Fallout - Misc.bsa"])?;
    let mut cache: HashMap<String, Result<NifSummary, String>> = HashMap::new();
    let total = if let Some(count) = world_count {
        scan_exterior(&plugin, &archives, None, Some(count), &mut cache)?
    } else if arg.contains(',') {
        let grid = parse_grid_arg(arg).ok_or_else(|| format!("bad exterior grid '{arg}', expected gx,gy"))?;
        scan_exterior(&plugin, &archives, Some(grid), None, &mut cache)?
    } else {
        let editor_id = if arg.trim().is_empty() { "GSDocMitchellHouse" } else { arg.trim() };
        scan_interior(&plugin, &archives, editor_id, &mut cache)?
    };
    print_stats("TOTAL", &total);
    println!("physics-scan: cached {} base NIFs", cache.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_u32(data: &mut [u8], at: usize, value: u32) {
        data[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn write_f32(data: &mut [u8], at: usize, value: f32) {
        write_u32(data, at, value.to_bits());
    }
    fn push_u16(data: &mut Vec<u8>, value: u16) {
        data.extend_from_slice(&value.to_le_bytes());
    }
    fn push_u32(data: &mut Vec<u8>, value: u32) {
        data.extend_from_slice(&value.to_le_bytes());
    }
    fn push_sized(data: &mut Vec<u8>, value: &str) {
        push_u32(data, value.len() as u32);
        data.extend_from_slice(value.as_bytes());
    }

    #[test]
    fn rigid_body_collision_object_and_box_shape_decode_from_hand_built_nif() {
        // Hand-built NIF header and blocks: bhkCollisionObject -> bhkRigidBody -> bhkBoxShape.
        // No game files or installed game data are read by this test.
        let mut collision = vec![0u8; 10];
        write_u32(&mut collision, 0, u32::MAX); // Target pointer = null
        collision[4..6].copy_from_slice(&1u16.to_le_bytes()); // ACTIVE flag
        write_u32(&mut collision, 6, 1); // Body block index

        let mut body = vec![0u8; 236];
        write_u32(&mut body, 0, 2); // Shape block index
        write_f32(&mut body, BODY_MASS, 2.5);
        body[BODY_MOTION_SYSTEM] = 1; // MO_SYS_DYNAMIC
        body[BODY_QUALITY_TYPE] = 3; // MO_QUAL_DEBRIS
        write_u32(&mut body, 228, 0); // no constraints
        write_u32(&mut body, 232, 1); // responds to wind

        let mut box_shape = vec![0u8; 32];
        write_u32(&mut box_shape, 0, 0); // material
        write_f32(&mut box_shape, 4, 0.05); // convex radius
        write_f32(&mut box_shape, 16, 2.0);
        write_f32(&mut box_shape, 20, 3.0);
        write_f32(&mut box_shape, 24, 4.0);

        let mut bytes = b"Gamebryo File Format, Version 20.2.0.7\n".to_vec();
        push_u32(&mut bytes, 0x1402_0007);
        bytes.push(1); // little endian
        push_u32(&mut bytes, 11); // user version
        push_u32(&mut bytes, 3); // block count
        push_u32(&mut bytes, 34); // Bethesda version
        bytes.extend_from_slice(&[0, 0, 0]); // three empty export-info strings
        push_u16(&mut bytes, 3); // block type count
        push_sized(&mut bytes, "bhkCollisionObject");
        push_sized(&mut bytes, "bhkRigidBody");
        push_sized(&mut bytes, "bhkBoxShape");
        push_u16(&mut bytes, 0);
        push_u16(&mut bytes, 1);
        push_u16(&mut bytes, 2);
        push_u32(&mut bytes, collision.len() as u32);
        push_u32(&mut bytes, body.len() as u32);
        push_u32(&mut bytes, box_shape.len() as u32);
        push_u32(&mut bytes, 0); // no header strings
        push_u32(&mut bytes, 0); // max string length
        push_u32(&mut bytes, 0); // no groups
        bytes.extend_from_slice(&collision);
        bytes.extend_from_slice(&body);
        bytes.extend_from_slice(&box_shape);
        push_u32(&mut bytes, 1); // one root
        push_u32(&mut bytes, 0); // collision object root

        let nif = nif::parse_header(&bytes).unwrap();
        let parsed = parse_havok_bodies(&nif, &bytes).unwrap();
        assert_eq!(parsed.len(), 1);
        let parsed = &parsed[0];
        assert_eq!(parsed.class, BodyClass::Dynamic);
        assert!((parsed.mass - 2.5).abs() < 1e-6);
        assert_eq!(parsed.motion_system, 1);
        assert_eq!(parsed.quality_type, 3);
        assert!(parsed.shape.is_primitive);
        assert!(!parsed.shape.is_mesh);
        assert_eq!(parsed.shape.types.get("bhkBoxShape"), Some(&1));
        assert_eq!(parsed.shape.box_half_extents, Some([2.0, 3.0, 4.0]));
    }

    #[test]
    fn classification_respects_fixed_and_keyframed_motion() {
        assert_eq!(classify_body(0.0, 1, 3), BodyClass::Static);
        assert_eq!(classify_body(2.0, 7, 3), BodyClass::Static);
        assert_eq!(classify_body(2.0, 6, 3), BodyClass::Keyframed);
        assert_eq!(classify_body(2.0, 6, 1), BodyClass::Keyframed);
        assert_eq!(classify_body(2.0, 1, 2), BodyClass::Keyframed);
        assert_eq!(classify_body(2.0, 1, 3), BodyClass::Dynamic);
    }

    #[test]
    fn cylinder_and_multi_sphere_shapes_are_reported_as_primitives() {
        let mut cylinder = vec![0u8; 64];
        write_f32(&mut cylinder, 48, 0.75);
        let mut multi_sphere = vec![0u8; 52];
        write_u32(&mut multi_sphere, 16, 2);
        let mut bytes = cylinder;
        bytes.extend_from_slice(&multi_sphere);
        let nif = Nif {
            version: 0x1402_0007,
            user_version: 11,
            bs_version: 34,
            block_types: vec!["bhkCylinderShape".into(), "bhkMultiSphereShape".into()],
            blocks: vec![
                nif::BlockInfo { type_name: "bhkCylinderShape".into(), offset: 0, size: 64 },
                nif::BlockInfo { type_name: "bhkMultiSphereShape".into(), offset: 64, size: 52 },
            ],
            strings: Vec::new(),
            roots: vec![0, 1],
            file_len: bytes.len(),
        };
        let mut cylinder_summary = ShapeSummary::default();
        walk_shape(&nif, &bytes, 0, 0, &mut HashSet::new(), &mut cylinder_summary);
        assert!(cylinder_summary.is_primitive);
        assert!(!cylinder_summary.has_unknown);
        let mut multi_summary = ShapeSummary::default();
        walk_shape(&nif, &bytes, 1, 0, &mut HashSet::new(), &mut multi_summary);
        assert!(multi_summary.is_primitive);
        assert!(!multi_summary.has_unknown);
    }

    #[test]
    fn refr_transform_data_requires_six_finite_floats() {
        let mut good = vec![0u8; 24];
        for i in 0..6 { write_f32(&mut good, i * 4, i as f32); }
        assert!(valid_refr_data(&good));
        assert!(!valid_refr_data(&good[..20]));
        write_f32(&mut good, 8, f32::NAN);
        assert!(!valid_refr_data(&good));
    }

    #[test]
    fn world_count_environment_value_is_forwardable_and_validated() {
        assert_eq!(parse_world_count(None).unwrap(), None);
        assert_eq!(parse_world_count(Some("25")).unwrap(), Some(25));
        assert_eq!(parse_world_count(Some(" 25 ")).unwrap(), Some(25));
        assert!(parse_world_count(Some("0")).is_err());
        assert!(parse_world_count(Some("many")).is_err());
    }

    #[test]
    fn dynamic_model_counts_merge_and_top_list_is_ranked() {
        let mut first = Stats::default();
        first.dynamic_bodies = 2;
        first.dynamic_models.insert("crate".to_string(), 1);
        first.dynamic_models.insert("barrel".to_string(), 1);

        let mut second = Stats::default();
        second.dynamic_bodies = 3;
        second.dynamic_models.insert("crate".to_string(), 2);
        second.dynamic_models.insert("chair".to_string(), 1);
        first.merge(&second);

        assert_eq!(first.dynamic_bodies, 5);
        assert_eq!(first.dynamic_models.get("crate"), Some(&3));
        let top = top_dynamic_models(&first);
        assert_eq!(top[0], ("crate".to_string(), 3));
        assert_eq!(top[1], ("barrel".to_string(), 1));
        assert_eq!(top[2], ("chair".to_string(), 1));
    }

    #[test]
    fn negative_grid_argument_parses_as_exterior_coordinates() {
        assert_eq!(parse_grid_arg("-17,0"), Some(Grid { x: -17, y: 0 }));
    }
}
