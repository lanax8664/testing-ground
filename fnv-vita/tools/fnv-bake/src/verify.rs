use std::collections::HashMap;
use std::fmt::Write as _;

use esm::Plugin;
use nif::{block_bytes, parse_header, scene, Nif};
use nif::scene::SceneNode;

use crate::bake::ArchiveSet;
use crate::cell::{euler_matrix, load_cell, CellData, RefInstance};

const GRID_CELL_SIZE: f32 = 64.0;
const HAVOK_SCALE: f32 = 7.0;

#[derive(Clone, Copy, Debug)]
pub struct SweepConfig {
    pub euler_mode: &'static str,
    pub transpose_mat33: bool,
    pub compose_root: bool,
}

impl Default for SweepConfig {
    fn default() -> Self {
        Self {
            euler_mode: "xyz",
            transpose_mat33: false,
            compose_root: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Offender {
    pub form_id: u32,
    pub mesh_path: String,
    pub metric: f32,
    pub detail: String,
}

#[derive(Clone, Debug)]
pub struct CheckResult {
    pub name: &'static str,
    pub passed: bool,
    pub summary: String,
    pub offenders: Vec<Offender>,
}

#[derive(Clone, Copy, Debug)]
struct Tri {
    a: [f32; 3],
    b: [f32; 3],
    c: [f32; 3],
}

impl Tri {
    fn min_bound(&self) -> [f32; 3] {
        [
            self.a[0].min(self.b[0]).min(self.c[0]),
            self.a[1].min(self.b[1]).min(self.c[1]),
            self.a[2].min(self.b[2]).min(self.c[2]),
        ]
    }

    fn max_bound(&self) -> [f32; 3] {
        [
            self.a[0].max(self.b[0]).max(self.c[0]),
            self.a[1].max(self.b[1]).max(self.c[1]),
            self.a[2].max(self.b[2]).max(self.c[2]),
        ]
    }
}

struct SpatialGrid {
    cell_size: f32,
    tris: Vec<Tri>,
    buckets: HashMap<(i32, i32, i32), Vec<usize>>,
}

impl SpatialGrid {
    fn new(cell_size: f32) -> Self {
        Self {
            cell_size: cell_size.max(1.0),
            tris: Vec::new(),
            buckets: HashMap::new(),
        }
    }

    fn coord(&self, v: f32) -> i32 {
        (v / self.cell_size).floor() as i32
    }

    fn insert(&mut self, tri: Tri) {
        let idx = self.tris.len();
        let lo = tri.min_bound();
        let hi = tri.max_bound();
        let (x0, y0, z0) = (self.coord(lo[0]), self.coord(lo[1]), self.coord(lo[2]));
        let (x1, y1, z1) = (self.coord(hi[0]), self.coord(hi[1]), self.coord(hi[2]));
        self.tris.push(tri);
        for x in x0..=x1 {
            for y in y0..=y1 {
                for z in z0..=z1 {
                    self.buckets.entry((x, y, z)).or_default().push(idx);
                }
            }
        }
    }

    fn nearest_dist(&self, p: [f32; 3], max_radius_cells: i32) -> f32 {
        if self.tris.is_empty() {
            return f32::INFINITY;
        }
        let (cx, cy, cz) = (self.coord(p[0]), self.coord(p[1]), self.coord(p[2]));
        let mut best_sq = f32::INFINITY;
        let mut visited: Vec<usize> = Vec::new();

        for r in 0..=max_radius_cells {
            let found_in_shell = self.scan_shell(cx, cy, cz, r, p, &mut best_sq, &mut visited);
            if found_in_shell && best_sq.sqrt() <= (r as f32) * self.cell_size {
                break;
            }
        }
        if best_sq.is_finite() {
            best_sq.sqrt()
        } else {
            // Fallback across all triangles if outside initial shells
            for t in &self.tris {
                let d2 = point_tri_dist_sq(p, t.a, t.b, t.c);
                if d2 < best_sq {
                    best_sq = d2;
                }
            }
            best_sq.sqrt()
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_shell(
        &self,
        cx: i32,
        cy: i32,
        cz: i32,
        r: i32,
        p: [f32; 3],
        best_sq: &mut f32,
        visited: &mut Vec<usize>,
    ) -> bool {
        let mut any = false;
        for dx in -r..=r {
            for dy in -r..=r {
                for dz in -r..=r {
                    if dx.abs().max(dy.abs()).max(dz.abs()) != r {
                        continue;
                    }
                    if let Some(indices) = self.buckets.get(&(cx + dx, cy + dy, cz + dz)) {
                        for &ti in indices {
                            if visited.contains(&ti) {
                                continue;
                            }
                            visited.push(ti);
                            any = true;
                            let t = self.tris[ti];
                            let d2 = point_tri_dist_sq(p, t.a, t.b, t.c);
                            if d2 < *best_sq {
                                *best_sq = d2;
                            }
                        }
                    }
                }
            }
        }
        any
    }

    fn nearest_floor_z_delta(&self, xy_pos: [f32; 3]) -> Option<f32> {
        let (cx, cy, cz) = (
            self.coord(xy_pos[0]),
            self.coord(xy_pos[1]),
            self.coord(xy_pos[2]),
        );
        let mut best_abs: Option<f32> = None;
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -2..=2 {
                    if let Some(indices) = self.buckets.get(&(cx + dx, cy + dy, cz + dz)) {
                        for &ti in indices {
                            let t = self.tris[ti];
                            if point_in_tri_xy(xy_pos, t.a, t.b, t.c) {
                                let z_plane = tri_z_at_xy(xy_pos, t.a, t.b, t.c);
                                let diff = (xy_pos[2] - z_plane).abs();
                                if best_abs.map_or(true, |b| diff < b) {
                                    best_abs = Some(diff);
                                }
                            }
                        }
                    }
                }
            }
        }
        best_abs
    }
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn dist_sq3(a: [f32; 3], b: [f32; 3]) -> f32 {
    let d = sub3(a, b);
    dot3(d, d)
}

pub fn point_tri_dist_sq(p: [f32; 3], a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> f32 {
    let ab = sub3(b, a);
    let ac = sub3(c, a);
    let ap = sub3(p, a);

    let d1 = dot3(ab, ap);
    let d2 = dot3(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return dist_sq3(p, a);
    }

    let bp = sub3(p, b);
    let d3 = dot3(ab, bp);
    let d4 = dot3(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return dist_sq3(p, b);
    }

    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return dist_sq3(p, add3(a, scale3(ab, v)));
    }

    let cp = sub3(p, c);
    let d5 = dot3(ab, cp);
    let d6 = dot3(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return dist_sq3(p, c);
    }

    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return dist_sq3(p, add3(a, scale3(ac, w)));
    }

    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return dist_sq3(p, add3(b, scale3(sub3(c, b), w)));
    }

    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    let closest = add3(a, add3(scale3(ab, v), scale3(ac, w)));
    dist_sq3(p, closest)
}

fn point_in_tri_xy(p: [f32; 3], a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> bool {
    let sign = |p1: [f32; 3], p2: [f32; 3], p3: [f32; 3]| -> f32 {
        (p1[0] - p3[0]) * (p2[1] - p3[1]) - (p2[0] - p3[0]) * (p1[1] - p3[1])
    };
    let d1 = sign(p, a, b);
    let d2 = sign(p, b, c);
    let d3 = sign(p, c, a);
    let has_neg = (d1 < -1e-4) || (d2 < -1e-4) || (d3 < -1e-4);
    let has_pos = (d1 > 1e-4) || (d2 > 1e-4) || (d3 > 1e-4);
    !(has_neg && has_pos)
}

fn tri_z_at_xy(p: [f32; 3], a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> f32 {
    let det = (b[1] - c[1]) * (a[0] - c[0]) + (c[0] - b[0]) * (a[1] - c[1]);
    if det.abs() < 1e-6 {
        return a[2].min(b[2]).min(c[2]);
    }
    let l1 = ((b[1] - c[1]) * (p[0] - c[0]) + (c[0] - b[0]) * (p[1] - c[1])) / det;
    let l2 = ((c[1] - a[1]) * (p[0] - c[0]) + (a[0] - c[0]) * (p[1] - c[1])) / det;
    let l3 = 1.0 - l1 - l2;
    l1 * a[2] + l2 * b[2] + l3 * c[2]
}

pub fn quat_to_mat3(q: [f32; 4]) -> [[f32; 3]; 3] {
    let [x, y, z, w] = q;
    let len = (x * x + y * y + z * z + w * w).sqrt();
    let (x, y, z, w) = if len > 1e-6 {
        (x / len, y / len, z / len, w / len)
    } else {
        (0.0, 0.0, 0.0, 1.0)
    };
    let xx = x * x;
    let yy = y * y;
    let zz = z * z;
    let xy = x * y;
    let xz = x * z;
    let yz = y * z;
    let wx = w * x;
    let wy = w * y;
    let wz = w * z;

    [
        [1.0 - 2.0 * (yy + zz), 2.0 * (xy - wz), 2.0 * (xz + wy)],
        [2.0 * (xy + wz), 1.0 - 2.0 * (xx + zz), 2.0 * (yz - wx)],
        [2.0 * (xz - wy), 2.0 * (yz + wx), 1.0 - 2.0 * (xx + yy)],
    ]
}

fn mat3_mul_vec(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn apply_ref_transform(r: &RefInstance, cfg: SweepConfig, p: [f32; 3]) -> [f32; 3] {
    let rot = euler_matrix(r.rot, cfg.euler_mode);
    let scaled = [p[0] * r.scale, p[1] * r.scale, p[2] * r.scale];
    let rotated = mat3_mul_vec(&rot, scaled);
    add3(r.pos, rotated)
}

fn read_f32_le(bytes: &[u8], off: usize) -> Option<f32> {
    let slice = bytes.get(off..off + 4)?;
    Some(f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let s = bytes.get(off..off + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_u16_le(bytes: &[u8], off: usize) -> Option<u16> {
    let slice = bytes.get(off..off + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn half_to_f32(h: u16) -> f32 {
    let sign = ((h >> 15) & 1) as u32;
    let exp = ((h >> 10) & 0x1F) as i32;
    let frac = (h & 0x03FF) as u32;
    if exp == 0 {
        if frac == 0 {
            return if sign != 0 { -0.0 } else { 0.0 };
        }
        let val = (frac as f32) / 1024.0 * 2.0_f32.powi(-14);
        return if sign != 0 { -val } else { val };
    }
    if exp == 31 {
        return if frac == 0 {
            if sign != 0 { f32::NEG_INFINITY } else { f32::INFINITY }
        } else {
            f32::NAN
        };
    }
    let val = (1.0 + (frac as f32) / 1024.0) * 2.0_f32.powi(exp - 15);
    if sign != 0 { -val } else { val }
}

/// Claude (replaces Gemini's byte scan, which also read render NiTriStripsData as "collision"): real Havok vertices
/// from hkPackedNiTriStripsData (FNV 20.2.0.7: u32 nTris, nTris × 8 B [3 × u16 + welding u16], u32 nVerts,
/// u8 compressed, nVerts × Vector3), × 7 = game units, in ROOT-LOCAL space (attached to the root node in statics).
/// Compressed (half-float) data and other shape types are skipped (counted as no points).
fn extract_havok_points(nif: &Nif, bytes: &[u8]) -> Vec<[f32; 3]> {
    let mut pts = Vec::new();
    for (i, blk) in nif.blocks.iter().enumerate() {
        if blk.type_name != "hkPackedNiTriStripsData" { continue; }
        let b = block_bytes(nif, bytes, i);
        let Some(nt) = read_u32_le(b, 0) else { continue };
        let o = 4 + nt as usize * 8;
        let (Some(nv), Some(&comp)) = (read_u32_le(b, o), b.get(o + 4)) else { continue };
        if comp != 0 { continue; }
        let mut off = o + 5;
        for _ in 0..nv {
            let (Some(x), Some(y), Some(z)) = (read_f32_le(b, off), read_f32_le(b, off + 4), read_f32_le(b, off + 8)) else { break };
            pts.push([x * 7.0, y * 7.0, z * 7.0]);
            off += 12;
        }
    }
    pts
}

fn median_f32(values: &mut [f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let mid = values.len() / 2;
    if values.len() % 2 == 0 {
        0.5 * (values[mid - 1] + values[mid])
    } else {
        values[mid]
    }
}

fn build_world_grid(cell: &CellData, archives: &ArchiveSet, cfg: SweepConfig) -> SpatialGrid {
    let mut grid = SpatialGrid::new(GRID_CELL_SIZE);
    // Claude: the sweep flips the nif parser through its env switches (single-threaded tool; read per parse)
    set_parser_switches(cfg);

    for r in &cell.refs {
        let path = if r.modl.is_empty() {
            continue;
        } else {
            r.modl.clone()
        };
        let Some((bytes, _)) = archives.read(&crate::bake::norm_mesh(&path)) else {
            continue;
        };
        let Ok(nif) = parse_header(&bytes) else {
            continue;
        };
        let sc = scene::parse_scene(&nif, &bytes);
        for (shape_idx, shape_xf, _props) in scene::world_shapes(&nif, &bytes, &sc) {
            let Some(SceneNode::Shape(sdata)) = sc.nodes.get(shape_idx) else {
                continue;
            };
            if sdata.data < 0 {
                continue;
            }
            let Ok(mesh) = scene::parse_mesh(&nif, &bytes, sdata.data as usize) else {
                continue;
            };
            for tri in &mesh.triangles {
                let a_local = shape_xf.transform_point(mesh.positions[tri[0] as usize]);
                let b_local = shape_xf.transform_point(mesh.positions[tri[1] as usize]);
                let c_local = shape_xf.transform_point(mesh.positions[tri[2] as usize]);
                grid.insert(Tri {
                    a: apply_ref_transform(r, cfg, a_local),
                    b: apply_ref_transform(r, cfg, b_local),
                    c: apply_ref_transform(r, cfg, c_local),
                });
            }
        }
    }
    grid
}

fn check_collision_vs_render(
    cell: &CellData,
    archives: &ArchiveSet,
    grid: &SpatialGrid,
    cfg: SweepConfig,
) -> CheckResult {
    let mut offenders = Vec::new();
    let mut medians = Vec::new();

    for r in &cell.refs {
        if r.modl.is_empty() {
            continue;
        }
        let Some((bytes, _)) = archives.read(&crate::bake::norm_mesh(&r.modl)) else {
            continue;
        };
        let Ok(nif) = parse_header(&bytes) else {
            continue;
        };
        let mut h_pts = extract_havok_points(&nif, &bytes);
        if h_pts.is_empty() {
            continue;
        }
        let step = (h_pts.len() / 32).max(1);
        let mut dists: Vec<f32> = h_pts
            .iter_mut()
            .step_by(step)
            .map(|p| {
                let wp = apply_ref_transform(r, cfg, *p);
                grid.nearest_dist(wp, 3)
            })
            .collect();
        let med = median_f32(&mut dists);
        medians.push(med);
        if med > 8.0 {
            offenders.push(Offender {
                form_id: r.form_id.0,
                mesh_path: r.modl.clone(),
                metric: med,
                detail: format!("median_havok_to_render={med:.2}"),
            });
        }
    }

    offenders.sort_by(|a, b| b.metric.total_cmp(&a.metric));
    let worst = offenders.first().map(|o| o.metric).unwrap_or(0.0);
    let over_count = offenders.len();
    let passed = over_count == 0;
    CheckResult {
        name: "havok_vs_render",
        passed,
        summary: format!(
            "refs_with_median_gt_8={over_count} worst_median={worst:.2} sampled_refs={}",
            medians.len()
        ),
        offenders,
    }
}

fn check_navm_vs_floors(plugin: &Plugin, cell: &CellData, grid: &SpatialGrid) -> CheckResult {
    let mut navm_verts: Vec<[f32; 3]> = Vec::new();
    for entry in plugin.records() {
        if entry.header.kind.as_bytes() == b"NAVM" && entry.cell == Some(cell.form_id) {
            if let Ok(rec) = plugin.record(&entry) {
                if let Some(sub) = rec.get(esm::FourCC::new(b"NVVX")) {
                    let mut off = 0usize;
                    while off + 12 <= sub.data.len() {
                        if let (Some(x), Some(y), Some(z)) = (
                            read_f32_le(&sub.data, off),
                            read_f32_le(&sub.data, off + 4),
                            read_f32_le(&sub.data, off + 8),
                        ) {
                            navm_verts.push([x, y, z]);
                        }
                        off += 12;
                    }
                }
            }
        }
    }

    let mut offenders = Vec::new();
    let mut max_dz = 0.0f32;
    for (idx, v) in navm_verts.iter().enumerate() {
        if let Some(dz) = grid.nearest_floor_z_delta(*v) {
            if dz > max_dz {
                max_dz = dz;
            }
            if dz > 10.0 {
                offenders.push(Offender {
                    form_id: cell.form_id.0,
                    mesh_path: format!("NAVM:v{idx}"),
                    metric: dz,
                    detail: format!("dz_to_floor={dz:.2}"),
                });
            }
        }
    }
    offenders.sort_by(|a, b| b.metric.total_cmp(&a.metric));
    CheckResult {
        name: "navm_vs_floors",
        passed: offenders.is_empty(),
        summary: format!(
            "navm_verts={} outliers_gt_10={len_off} max_dz={max_dz:.2}",
            navm_verts.len(),
            len_off = offenders.len()
        ),
        offenders,
    }
}

fn check_wall_mounted_flat_refs(cell: &CellData, grid: &SpatialGrid, cfg: SweepConfig) -> CheckResult {
    let keywords = ["sign", "poster", "painting", "mirror"];
    let mut offenders = Vec::new();
    let mut checked = 0usize;

    for r in &cell.refs {
        let lower = r.modl.to_ascii_lowercase();
        if !keywords.iter().any(|k| lower.contains(k)) {
            continue;
        }
        checked += 1;
        let wp = apply_ref_transform(r, cfg, [0.0, 0.0, 0.0]);
        let d = grid.nearest_dist(wp, 2);
        if d > 3.0 {
            offenders.push(Offender {
                form_id: r.form_id.0,
                mesh_path: r.modl.clone(),
                metric: d,
                detail: format!("dist_to_solid={d:.2}"),
            });
        }
    }
    offenders.sort_by(|a, b| b.metric.total_cmp(&a.metric));
    CheckResult {
        name: "wall_mounted_refs",
        passed: offenders.is_empty(),
        summary: format!("checked={checked} offenders_gt_3={}", offenders.len()),
        offenders,
    }
}

fn check_doors(plugin: &Plugin, cell: &CellData, grid: &SpatialGrid, cfg: SweepConfig) -> CheckResult {
    let mut offenders = Vec::new();
    let mut door_count = 0usize;

    for r in &cell.refs {
        let Some(entry) = plugin.get(r.form_id) else {
            continue;
        };
        let Ok(rec) = plugin.record(entry) else {
            continue;
        };
        let Some(xtel) = rec.get(esm::FourCC::new(b"XTEL")) else {
            continue;
        };
        door_count += 1;
        let wp = apply_ref_transform(r, cfg, [0.0, 0.0, 0.0]);
        let d_wall = grid.nearest_dist(wp, 3);
        let mut bad = d_wall > 20.0;
        let mut dest_info = String::new();

        if xtel.data.len() >= 16 {
            if let (Some(dx), Some(dy), Some(dz)) = (
                read_f32_le(&xtel.data, 4),
                read_f32_le(&xtel.data, 8),
                read_f32_le(&xtel.data, 12),
            ) {
                if let Some(dz_floor) = grid.nearest_floor_z_delta([dx, dy, dz]) {
                    if dz_floor > 25.0 {
                        bad = true;
                    }
                    dest_info = format!(" dest_dz={dz_floor:.2}");
                }
            }
        }

        if bad {
            offenders.push(Offender {
                form_id: r.form_id.0,
                mesh_path: r.modl.clone(),
                metric: d_wall,
                detail: format!("wall_dist={d_wall:.2}{dest_info}"),
            });
        }
    }

    offenders.sort_by(|a, b| b.metric.total_cmp(&a.metric));
    CheckResult {
        name: "load_doors",
        passed: offenders.is_empty(),
        summary: format!("doors={door_count} offenders={}", offenders.len()),
        offenders,
    }
}

fn check_resting_clutter(cell: &CellData, grid: &SpatialGrid, cfg: SweepConfig) -> CheckResult {
    let clutter_kinds = ["MISC", "ALCH", "WEAP", "AMMO"];
    let mut offenders = Vec::new();
    let mut checked = 0usize;

    for r in &cell.refs {
        let is_clutter = clutter_kinds.contains(&r.base_kind.as_str())
            || (r.base_kind == "STAT" && r.modl.to_ascii_lowercase().contains("clutter"));
        if !is_clutter {
            continue;
        }
        checked += 1;
        let wp = apply_ref_transform(r, cfg, [0.0, 0.0, 0.0]);
        let d = grid.nearest_dist(wp, 2);
        if d > 5.0 {
            offenders.push(Offender {
                form_id: r.form_id.0,
                mesh_path: r.modl.clone(),
                metric: d,
                detail: format!("support_dist={d:.2}"),
            });
        }
    }

    offenders.sort_by(|a, b| b.metric.total_cmp(&a.metric));
    CheckResult {
        name: "resting_clutter",
        passed: offenders.is_empty(),
        summary: format!("checked={checked} offenders_gt_5={}", offenders.len()),
        offenders,
    }
}

pub fn run_verify(
    plugin: &Plugin,
    archives: &ArchiveSet,
    cell_editor_id: &str,
    sweep: bool,
) -> Result<(Vec<CheckResult>, String), String> {
    let cell = load_cell(plugin, cell_editor_id)?;
    let base_cfg = SweepConfig::default();
    let grid = build_world_grid(&cell, archives, base_cfg);

    let results = vec![
        check_collision_vs_render(&cell, archives, &grid, base_cfg),
        check_navm_vs_floors(plugin, &cell, &grid),
        check_wall_mounted_flat_refs(&cell, &grid, base_cfg),
        check_doors(plugin, &cell, &grid, base_cfg),
        check_resting_clutter(&cell, &grid, base_cfg),
    ];

    let mut out = String::new();
    for res in &results {
        let status = if res.passed { "PASS" } else { "FAIL" };
        let _ = writeln!(out, "[{status}] {}: {}", res.name, res.summary);
        for off in res.offenders.iter().take(5) {
            let _ = writeln!(
                out,
                "   offender form=0x{:08x} mesh={} val={:.2} ({})",
                off.form_id, off.mesh_path, off.metric, off.detail
            );
        }
    }

    if sweep {
        let orders: [(&str, &str); 12] = [("xyz", ""), ("xzy", ""), ("yxz", ""), ("yzx", ""), ("zxy", ""), ("zyx", ""), ("xyz+", "+"), ("xzy+", "+"), ("yxz+", "+"), ("yzx+", "+"), ("zxy+", "+"), ("zyx+", "+")];
        let mut rows: Vec<(f32, String)> = Vec::new();
        for (ord, sign) in orders {
            {
                for &tr in &[false, true] {
                    for &root in &[false, true] {
                        let cfg = SweepConfig {
                            euler_mode: ord,
                            transpose_mat33: tr,
                            compose_root: root,
                        };
                        let g = build_world_grid(&cell, archives, cfg);
                        let c1 = check_collision_vs_render(&cell, archives, &g, cfg);
                        let c3 = check_wall_mounted_flat_refs(&cell, &g, cfg);
                        // Claude: clamp per ref (one broken collision transform scored 48 500 and swamped the ranking)
                            let score = c1.offenders.iter().map(|o| o.metric.min(64.0)).sum::<f32>()
                            + c3.offenders.iter().map(|o| o.metric.min(64.0)).sum::<f32>();
                        rows.push((
                            score,
                            format!(
                                "euler={ord:<3} sign={:<1} mat33_tr={:<5} root_keep={:<5} -> score={score:.2} (col_bad={}, wall_bad={})",
                                if sign.is_empty() { "-" } else { "+" },
                                tr,
                                root,
                                c1.offenders.len(),
                                c3.offenders.len()
                            ),
                        ));
                    }
                }
            }
        }
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        let _ = writeln!(out, "\n--- SWEEP RANKING (lower score = better) ---");
        for (idx, (_, line)) in rows.iter().enumerate() {
            let _ = writeln!(out, "{:>2}. {line}", idx + 1);
        }
    }

    Ok((results, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_point_tri_dist_sq() {
        let a = [0.0, 0.0, 0.0];
        let b = [10.0, 0.0, 0.0];
        let c = [0.0, 10.0, 0.0];
        let d_above = point_tri_dist_sq([2.0, 2.0, 5.0], a, b, c);
        assert!((d_above - 25.0).abs() < 1e-4);
        let d_on = point_tri_dist_sq([2.0, 2.0, 0.0], a, b, c);
        assert!(d_on < 1e-5);
    }

    #[test]
    fn test_spatial_grid_query() {
        let mut grid = SpatialGrid::new(64.0);
        grid.insert(Tri {
            a: [0.0, 0.0, 0.0],
            b: [20.0, 0.0, 0.0],
            c: [0.0, 20.0, 0.0],
        });
        let d = grid.nearest_dist([5.0, 5.0, 3.0], 2);
        assert!((d - 3.0).abs() < 1e-4);
    }

    #[test]
    fn test_quat_to_mat3_identity_and_z90() {
        let id = quat_to_mat3([0.0, 0.0, 0.0, 1.0]);
        assert!((id[0][0] - 1.0).abs() < 1e-5);
        assert!((id[1][1] - 1.0).abs() < 1e-5);
        assert!((id[2][2] - 1.0).abs() < 1e-5);

        let half = std::f32::consts::FRAC_PI_4;
        let r_z90 = quat_to_mat3([0.0, 0.0, half.sin(), half.cos()]);
        let v = mat3_mul_vec(&r_z90, [1.0, 0.0, 0.0]);
        assert!(v[0].abs() < 1e-5);
        assert!((v[1] - 1.0).abs() < 1e-5);
    }
}


/// Claude: `transpose_mat33` = flip the parser's Matrix33 reading (FNV_NIF_NOT), `compose_root` = keep the root
/// node transform (FNV_ROOT_KEEP). Defaults (false, false) = the conventions the baker uses.
fn set_parser_switches(cfg: SweepConfig) {
    if cfg.transpose_mat33 { std::env::set_var("FNV_NIF_NOT", "1") } else { std::env::remove_var("FNV_NIF_NOT") }
    if cfg.compose_root { std::env::set_var("FNV_ROOT_KEEP", "1") } else { std::env::remove_var("FNV_ROOT_KEEP") }
}
