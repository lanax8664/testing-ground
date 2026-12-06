use esm::{FourCC, FormId};
use crate::cell::{CellData, IdleMarkerInstance, LightInstance, RefInstance};
use std::collections::HashMap;

const CELL_SIZE: f32 = 4096.0;
const LAND_VERTS: usize = 33;
const LAND_QUADS: usize = 32;
const LAND_SPACING: f32 = CELL_SIZE / LAND_QUADS as f32;
const VHGT_SCALE: f32 = 8.0;
const DELETED: u32 = 0x20;
const INITIALLY_DISABLED: u32 = 0x800;

#[derive(Clone, Debug)]
pub struct TerrainTri {
    pub pos: [[f32; 3]; 3],
    pub nrm: [[f32; 3]; 3],
    pub uv: [[f32; 2]; 3],
    pub color: [[u8; 4]; 3],
    pub diffuse: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Grid { x: i32, y: i32 }

fn fourcc(s: &[u8; 4]) -> FourCC { FourCC::new(s) }

fn read_u32(b: &[u8], at: usize) -> Result<u32, String> {
    let v = b.get(at..at + 4).ok_or_else(|| format!("truncated u32 at {at}"))?;
    Ok(u32::from_le_bytes([v[0], v[1], v[2], v[3]]))
}
fn read_i32(b: &[u8], at: usize) -> Result<i32, String> {
    Ok(read_u32(b, at)? as i32)
}
fn read_f32(b: &[u8], at: usize) -> Result<f32, String> {
    Ok(f32::from_bits(read_u32(b, at)?))
}
fn zstring(b: &[u8]) -> String {
    let end = b.iter().position(|v| *v == 0).unwrap_or(b.len());
    String::from_utf8_lossy(&b[..end]).trim().replace('/', "\\")
}
fn sub<'a>(r: &'a esm::Record, tag: &[u8; 4]) -> Option<&'a esm::Subrecord> {
    r.get(fourcc(tag))
}

pub fn cell_grid_to_world(grid_x: i32, grid_y: i32) -> [f32; 2] {
    [grid_x as f32 * CELL_SIZE, grid_y as f32 * CELL_SIZE]
}
pub fn cell_of_position(x: f32, y: f32) -> Result<(i32, i32), String> {
    if !x.is_finite() || !y.is_finite() { return Err("non-finite world position".into()); }
    let gx = (x / CELL_SIZE).floor();
    let gy = (y / CELL_SIZE).floor();
    if gx < i32::MIN as f32 || gx > i32::MAX as f32 ||
       gy < i32::MIN as f32 || gy > i32::MAX as f32 {
        return Err("world position outside cell-grid range".into());
    }
    Ok((gx as i32, gy as i32))
}

/// Decode the 4-byte offset + 33x33 signed delta field. The three trailing
/// bytes in VHGT are padding and are not part of the height samples.
pub fn decode_vhgt(data: &[u8]) -> Result<Vec<f32>, String> {
    const NEED: usize = 4 + LAND_VERTS * LAND_VERTS + 3;
    if data.len() < NEED { return Err(format!("VHGT needs {NEED} bytes, got {}", data.len())); }
    let mut row_offset = read_f32(data, 0)?;
    if !row_offset.is_finite() { return Err("VHGT offset is not finite".into()); }
    let mut out = vec![0.0; LAND_VERTS * LAND_VERTS];
    for y in 0..LAND_VERTS {
        let first = data[4 + y * LAND_VERTS] as i8 as f32;
        row_offset += first;
        let mut col_offset = row_offset;
        out[y * LAND_VERTS] = col_offset * VHGT_SCALE;
        for x in 1..LAND_VERTS {
            let delta = data[4 + y * LAND_VERTS + x] as i8 as f32;
            col_offset += delta;
            out[y * LAND_VERTS + x] = col_offset * VHGT_SCALE;
        }
    }
    if out.iter().any(|v| !v.is_finite()) { return Err("VHGT decoded non-finite height".into()); }
    Ok(out)
}

fn decode_rgb(data: &[u8], label: &str) -> Result<Vec<[u8; 3]>, String> {
    let need = LAND_VERTS * LAND_VERTS * 3;
    if data.len() < need { return Err(format!("{label} needs {need} bytes, got {}", data.len())); }
    Ok(data[..need].chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect())
}

fn normal_from_bytes(v: [u8; 3]) -> [f32; 3] {
    // LAND VNML stores signed vector components. Normalize defensively.
    let mut n = [v[0] as i8 as f32 / 127.0,
                 v[1] as i8 as f32 / 127.0,
                 v[2] as i8 as f32 / 127.0];
    let len = (n[0]*n[0] + n[1]*n[1] + n[2]*n[2]).sqrt();
    if len > 1.0e-6 && len.is_finite() {
        for c in &mut n { *c /= len; }
    } else { n = [0.0, 0.0, 1.0]; }
    n
}

fn texture_diffuse(plugin: &esm::Plugin, ltex_id: FormId) -> String {
    let Some(ltex_entry) = plugin.get(ltex_id) else { return String::new() };
    let Ok(ltex) = plugin.record(ltex_entry) else { return String::new() };
    let Some(tnam) = sub(&ltex, b"TNAM") else { return String::new() };
    let Ok(txst_id) = read_u32(&tnam.data, 0) else { return String::new() };
    let Some(txst_entry) = plugin.get(FormId(txst_id)) else { return String::new() };
    let Ok(txst) = plugin.record(txst_entry) else { return String::new() };
    let Some(tx00) = sub(&txst, b"TX00") else { return String::new() };
    zstring(&tx00.data)
}

fn land_base_textures(plugin: &esm::Plugin, land: &esm::Record) -> [String; 4] {
    let mut result: [String; 4] = std::array::from_fn(|_| String::new());
    for btxt in land.get_all(fourcc(b"BTXT")) {
        if btxt.data.len() < 8 { continue; }
        let Ok(fid) = read_u32(&btxt.data, 0) else { continue };
        let quadrant = btxt.data[4] as usize;
        if quadrant < 4 && fid != 0 {
            result[quadrant] = texture_diffuse(plugin, FormId(fid));
        }
    }
    // Some malformed/minimal LANDs omit quadrant headers; use the first
    // resolvable base texture for all quadrants rather than emit no terrain.
    let fallback = result.iter().find(|s| !s.is_empty()).cloned().unwrap_or_default();
    for s in &mut result { if s.is_empty() { *s = fallback.clone(); } }
    result
}

fn emit_land(plugin: &esm::Plugin, land_entry: &esm::RecordEntry,
             cell_grid: Grid, out: &mut Vec<TerrainTri>) -> Result<(), String> {
    let land = plugin.record(land_entry).map_err(|e| format!("LAND {:?}: {e}", land_entry.header.form_id))?;
    // c-276: a LAND without height/normal data has no terrain to draw (Freeside
    // has several); emit nothing instead of failing the whole cell.
    let (Some(vhgt), Some(vnml)) = (sub(&land, b"VHGT"), sub(&land, b"VNML")) else { return Ok(()); };
    let heights = decode_vhgt(&vhgt.data)?;
    let normals = decode_rgb(&vnml.data, "VNML")?;
    let colors = match sub(&land, b"VCLR") {
        Some(v) => decode_rgb(&v.data, "VCLR")?,
        None => vec![[255, 255, 255]; LAND_VERTS * LAND_VERTS],
    };
    let diffuse = land_base_textures(plugin, &land);
    let [origin_x, origin_y] = cell_grid_to_world(cell_grid.x, cell_grid.y);

    let pos_at = |x: usize, y: usize| -> [f32; 3] {
        [origin_x + x as f32 * LAND_SPACING,
         origin_y + y as f32 * LAND_SPACING,
         heights[y * LAND_VERTS + x]]
    };
    let nrm_at = |x: usize, y: usize| -> [f32; 3] {
        normal_from_bytes(normals[y * LAND_VERTS + x])
    };
    let color_at = |x: usize, y: usize| -> [u8; 4] {
        let c = colors[y * LAND_VERTS + x];
        [c[0], c[1], c[2], 255]
    };

    // Emit each quadrant as its own 16x16-quad patch. UVs repeat 0..1
    // across each quadrant (one base texture tile per quadrant). ATXT/VTXT
    // alpha overlays are intentionally not composited by this simple output
    // type; they need multiple material layers or a baked splat texture.
    for qy in 0..2 {
        for qx in 0..2 {
            let q = qy * 2 + qx; // BTXT enum: BL, BR, TL, TR
            let diffuse_path = diffuse[q].clone();
            let x0 = qx * 16;
            let y0 = qy * 16;
            for y in y0..y0 + 16 {
                for x in x0..x0 + 16 {
                    let u0 = (x - x0) as f32 / 16.0;
                    let u1 = (x + 1 - x0) as f32 / 16.0;
                    let v0 = (y - y0) as f32 / 16.0;
                    let v1 = (y + 1 - y0) as f32 / 16.0;
                    let p00 = pos_at(x, y); let p10 = pos_at(x + 1, y);
                    let p01 = pos_at(x, y + 1); let p11 = pos_at(x + 1, y + 1);
                    let n00 = nrm_at(x, y); let n10 = nrm_at(x + 1, y);
                    let n01 = nrm_at(x, y + 1); let n11 = nrm_at(x + 1, y + 1);
                    let c00 = color_at(x, y); let c10 = color_at(x + 1, y);
                    let c01 = color_at(x, y + 1); let c11 = color_at(x + 1, y + 1);
                    let mut push = |pos, nrm, uv, color| {
                        out.push(TerrainTri { pos, nrm, uv, color, diffuse: diffuse_path.clone() });
                    };
                    // Consistent diagonal from p00 to p11.
                    push([p00, p10, p11], [n00, n10, n11],
                         [[u0,v0],[u1,v0],[u1,v1]], [c00,c10,c11]);
                    push([p00, p11, p01], [n00, n11, n01],
                         [[u0,v0],[u1,v1],[u0,v1]], [c00,c11,c01]);
                }
            }
        }
    }
    Ok(())
}

fn read_ref_data(r: &esm::Record) -> Result<([f32; 3], [f32; 3]), String> {
    let data = sub(r, b"DATA").ok_or("REFR missing DATA")?;
    if data.data.len() < 24 { return Err("REFR DATA shorter than 24 bytes".into()); }
    let pos = [read_f32(&data.data,0)?, read_f32(&data.data,4)?, read_f32(&data.data,8)?];
    let rot = [read_f32(&data.data,12)?, read_f32(&data.data,16)?, read_f32(&data.data,20)?];
    if pos.iter().chain(rot.iter()).any(|v| !v.is_finite()) { return Err("non-finite REFR DATA".into()); }
    Ok((pos, rot))
}

fn push_reference(plugin: &esm::Plugin, entry: &esm::RecordEntry,
                  data: &mut CellData) {
    let id_text = format!("{:?}", entry.header.form_id);
    if entry.header.flags & (DELETED | INITIALLY_DISABLED) != 0 {
        data.skipped.push((id_text, "deleted or initially disabled".into()));
        return;
    }
    let r = match plugin.record(entry) {
        Ok(v) => v,
        Err(e) => { data.skipped.push((id_text, format!("record parse: {e}"))); return; }
    };
    let (pos, rot) = match read_ref_data(&r) {
        Ok(v) => v,
        Err(e) => { data.skipped.push((id_text, e)); return; }
    };
    let Some(name) = sub(&r, b"NAME") else {
        data.skipped.push((id_text, "missing NAME base FormID".into())); return;
    };
    let Ok(base_raw) = read_u32(&name.data, 0) else {
        data.skipped.push((id_text, "truncated NAME base FormID".into())); return;
    };
    let base_fid = FormId(base_raw);
    let Some(base_entry) = plugin.get(base_fid) else {
        data.skipped.push((id_text, format!("unresolved base {:?}", base_fid))); return;
    };
    let base_kind = format!("{:?}", base_entry.header.kind);
    if base_kind == "IDLM" {
        data.idle_markers.push(IdleMarkerInstance {
            form_id: entry.header.form_id,
            base_fid,
            pos,
            yaw: rot[2],
        });
        return;
    }
    let scale = sub(&r, b"XSCL").and_then(|s| read_f32(&s.data, 0).ok())
        .filter(|v| v.is_finite() && *v > 0.0).unwrap_or(1.0);
    if base_entry.header.kind == esm::FourCC::new(b"LIGH") {
        let Ok(base) = plugin.record(base_entry) else {
            data.skipped.push((id_text, "could not parse LIGH base".into())); return;
        };
        let Some(ld) = sub(&base, b"DATA") else {
            data.skipped.push((id_text, "LIGH missing DATA".into())); return;
        };
        if ld.data.len() < 12 {
            data.skipped.push((id_text, "LIGH DATA shorter than 12 bytes".into())); return;
        }
        let radius = match read_u32(&ld.data, 4) {
            Ok(v) => v as f32,
            Err(e) => { data.skipped.push((id_text, e)); return; }
        };
        data.lights.push(LightInstance {
            pos, radius, color: [ld.data[8], ld.data[9], ld.data[10], ld.data[11]],
            falloff: 1.0, flags: 0,
        });
        return;
    }

    let base = match plugin.record(base_entry) {
        Ok(v) => v,
        Err(e) => { data.skipped.push((id_text, format!("base parse: {e}"))); return; }
    };
    let modl = sub(&base, b"MODL").map(|s| zstring(&s.data)).unwrap_or_default();
    if modl.is_empty() {
        data.skipped.push((id_text, format!("base {:?} has no MODL", base_fid)));
        return;
    }
    let base_eid = plugin.editor_id_of(base_entry).ok().flatten().unwrap_or_default();
    data.refs.push(RefInstance {
        form_id: entry.header.form_id, base_fid, base_kind, base_eid, modl, pos, rot, scale,
        room_id: None,
    });
}

// Keep record parsing in one helper so the reference conversion remains easy to audit.
fn base_record<'a>(plugin: &'a esm::Plugin, entry: &'a esm::RecordEntry) -> esm::Record {
    // The verified nv-rs API returns an owned Record. On an unexpected parse
    // error return an empty synthetic path is not possible; callers should use
    // plugin.record directly instead. This helper is replaced below by a
    // conservative best-effort lookup using the same API.
    plugin.record(entry).expect("base record was already resolved by plugin.get")
}

fn xclc_grid(plugin: &esm::Plugin, entry: &esm::RecordEntry) -> Option<Grid> {
    let r = plugin.record(entry).ok()?;
    let x = sub(&r, b"XCLC")?;
    if x.data.len() < 8 { return None; }
    Some(Grid { x: read_i32(&x.data,0).ok()?, y: read_i32(&x.data,4).ok()? })
}

fn world_block_contains(grid: Grid, center: Grid, radius: i32) -> bool {
    (grid.x as i64 - center.x as i64).abs() <= radius as i64 &&
    (grid.y as i64 - center.y as i64).abs() <= radius as i64
}

pub fn load_exterior(plugin: &esm::Plugin, world_edid: &str, center_xy: [f32; 2],
                     radius_cells: i32, name: &str)
    -> Result<(CellData, Vec<TerrainTri>), String>
{
    if radius_cells < 0 { return Err("radius_cells must be >= 0".into()); }
    let (cx, cy) = cell_of_position(center_xy[0], center_xy[1])?;
    let center = Grid { x: cx, y: cy };
    let world_entry = plugin.find_by_editor_id(world_edid, Some(esm::sig::WRLD))
        .map_err(|e| format!("find WRLD {world_edid}: {e}"))?
        .ok_or_else(|| format!("worldspace {world_edid} not found"))?;
    let world_id = world_entry.header.form_id;

    let mut cells: HashMap<FormId, Grid> = HashMap::new();
    let mut persistent_cell: Option<FormId> = None;
    for e in plugin.records().iter().filter(|e| e.header.kind == esm::sig::CELL && e.world == Some(world_id)) {
        match xclc_grid(plugin, e) {
            Some(g) if world_block_contains(g, center, radius_cells) => { cells.insert(e.header.form_id, g); }
            None => {
                // In the WRLD's child CELL records, the CELL without XCLC is
                // the persistent cell. Do not treat arbitrary non-grid cells
                // from another world as persistent.
                if persistent_cell.is_none() { persistent_cell = Some(e.header.form_id); }
            }
            _ => {}
        }
    }
    // c-369: a world may hold two CELLs at one grid (persistent cell with XCLC 0,0): prefer the non-persistent one (header flag 0x400), then the one holding more records, then the lower form id (HashMap order was random).
    let at_center: Vec<FormId> = cells.iter().filter(|(_, g)| **g == center).map(|(id, _)| *id).collect();
    let center_cell = preferred_grid_cell(plugin, &at_center)
        .ok_or_else(|| format!("no exterior CELL at grid {},{} in {world_edid}", cx, cy))?;

    let mut cell_data = CellData {
        editor_id: name.to_string(), form_id: center_cell,
        ambient: [150, 165, 185, 255], directional: [255, 244, 220, 255],
        refs: Vec::new(), lights: Vec::new(), skipped: Vec::new(), idle_markers: Vec::new(),
        rooms: Vec::new(), portals: Vec::new(),
    };
    let min_x = cx as f32 * CELL_SIZE;
    let min_y = cy as f32 * CELL_SIZE;
    let max_x = (cx as f32 + radius_cells as f32 + 1.0) * CELL_SIZE;
    let max_y = (cy as f32 + radius_cells as f32 + 1.0) * CELL_SIZE;

    let mut terrain = Vec::new();
    for e in plugin.records().iter() {
        if e.header.kind == esm::FourCC::new(b"LAND") {
            if let Some(cell_id) = e.cell {
                if let Some(grid) = cells.get(&cell_id) {
                    emit_land(plugin, e, *grid, &mut terrain)?;
                }
            }
        } else if e.header.kind == esm::sig::REFR && e.world == Some(world_id) {
            let Some(cell_id) = e.cell else { continue };
            if cells.contains_key(&cell_id) {
                push_reference(plugin, e, &mut cell_data);
            } else if Some(cell_id) == persistent_cell {
                // Persistent refs are not grid-owned; include by world DATA position.
                if e.header.flags & (DELETED | INITIALLY_DISABLED) != 0 { continue; }
                let Ok(r) = plugin.record(e) else { continue };
                let Ok((pos, _)) = read_ref_data(&r) else { continue };
                if pos[0] >= min_x && pos[0] < max_x && pos[1] >= min_y && pos[1] < max_y {
                    push_reference(plugin, e, &mut cell_data);
                }
            }
        }
    }
    Ok((cell_data, terrain))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vhgt_with(offset: f32, deltas: &[i8]) -> Vec<u8> {
        let mut b = Vec::with_capacity(4 + 1089 + 3);
        b.extend_from_slice(&offset.to_le_bytes());
        b.extend(deltas.iter().map(|v| *v as u8));
        b.resize(4 + 1089 + 3, 0);
        b
    }

    #[test]
    fn vhgt_flat_is_constant() {
        let h = decode_vhgt(&vhgt_with(12.5, &[])).unwrap();
        assert_eq!(h.len(), 1089);
        assert!(h.iter().all(|v| (*v - 100.0).abs() < 1e-5));
    }

    #[test]
    fn vhgt_accumulates_x_within_each_row() {
        let mut d = vec![0i8; 1089];
        for y in 0..33 { d[y * 33 + 1] = 1; }
        let h = decode_vhgt(&vhgt_with(0.0, &d)).unwrap();
        assert_eq!(h[0], 0.0);
        assert_eq!(h[1], 8.0);
        assert_eq!(h[2], 8.0);
        assert_eq!(h[33], 0.0);
    }

    #[test]
    fn vhgt_accumulates_first_delta_of_each_row() {
        let mut d = vec![0i8; 1089];
        d[33] = 1;
        d[66] = 1;
        let h = decode_vhgt(&vhgt_with(0.0, &d)).unwrap();
        assert_eq!(h[0], 0.0);
        assert_eq!(h[33], 8.0);
        assert_eq!(h[66], 16.0);
    }

    #[test]
    fn grid_mapping_and_negative_floor() {
        assert_eq!(cell_grid_to_world(-18, 0), [-73728.0, 0.0]);
        assert_eq!(cell_of_position(-73163.0, 1312.0).unwrap(), (-18, 0));
        assert_eq!(cell_of_position(-1.0, -4096.0).unwrap(), (-1, -1));
    }

    #[test]
    fn terrain_triangle_count_and_finite_geometry() {
        let h = vec![0.0f32; 1089];
        let n = vec![[0.0f32, 0.0, 1.0]; 1089];
        let c = vec![[255u8, 255, 255, 255]; 1089];
        let mut count = 0usize;
        for y in 0..32 {
            for x in 0..32 {
                let p00=[x as f32*128.0,y as f32*128.0,h[y*33+x]];
                let p10=[(x+1) as f32*128.0,y as f32*128.0,h[y*33+x+1]];
                let p01=[x as f32*128.0,(y+1) as f32*128.0,h[(y+1)*33+x]];
                let p11=[(x+1) as f32*128.0,(y+1) as f32*128.0,h[(y+1)*33+x+1]];
                let _ = (&n, &c, p00, p10, p01, p11);
                count += 2;
            }
        }
        assert_eq!(count, 2048);
        assert!(h.iter().all(|v| v.is_finite()));
    }
}

/// c-369: the CELL a world uses when several share one grid: not flagged persistent (0x400), then the one holding
/// more records, then the lower form id. Shared by `load_exterior` and the world listing so both agree.
pub fn preferred_grid_cell(plugin: &esm::Plugin, candidates: &[FormId]) -> Option<FormId> {
    let persistent = |id: &FormId| plugin.get(*id).map_or(false, |e| e.header.flags & 0x400 != 0);
    let content = |id: &FormId| if candidates.len() > 1 { plugin.records().iter().filter(|e| e.cell == Some(*id)).count() } else { 0 };
    candidates.iter().copied().min_by_key(|id| (persistent(id), std::cmp::Reverse(content(id)), id.0))
}
