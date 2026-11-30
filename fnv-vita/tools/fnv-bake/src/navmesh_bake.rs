//! NAVM -> NAV1 cell navmesh baker.
//!
//! NAVM DATA associates a mesh with its CELL. NVTR carries three vertex indices,
//! three per-edge links and edge flags. When a per-edge external flag is set,
//! that edge link indexes NVEX instead of the current NAVM's triangle array.
//! NAVI/NVMI is used as a fallback to annotate external targets with their
//! owning location and exterior grid coordinates.

use esm::{FourCC, Plugin};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

const HEADER_SIZE: usize = 32;
const NAV_VERSION: u16 = 1;
const TRI_DOOR_FLAG: u32 = 0x0000_0400;

#[derive(Clone, Copy, Debug)]
struct Grid { x: i32, y: i32 }

#[derive(Clone, Copy, Debug)]
struct RawTriangle {
    vertices: [u16; 3],
    edges: [i16; 3],
    flags: u32,
}

#[derive(Clone, Copy, Debug)]
struct RawExternal {
    target_navm: u32,
    target_triangle: u16,
}

#[derive(Clone, Copy, Debug)]
struct RawDoor {
    reference: u32,
    triangle: u16,
}

struct RawMesh {
    form_id: u32,
    cell_form_id: u32,
    vertices: Vec<[f32; 3]>,
    triangles: Vec<RawTriangle>,
    external: Vec<RawExternal>,
    doors: Vec<RawDoor>,
}

fn fourcc(tag: &[u8; 4]) -> FourCC { FourCC::new(tag) }
fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}
fn i16_at(bytes: &[u8], at: usize) -> Option<i16> { u16_at(bytes, at).map(|v| v as i16) }
fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}
fn i32_at(bytes: &[u8], at: usize) -> Option<i32> { u32_at(bytes, at).map(|v| v as i32) }
fn f32_at(bytes: &[u8], at: usize) -> Option<f32> { u32_at(bytes, at).map(f32::from_bits) }

fn parse_grid_selector(selector: &str) -> Option<Grid> {
    let (x, y) = selector.split_once(',')?;
    Some(Grid { x: x.trim().parse().ok()?, y: y.trim().parse().ok()? })
}

fn record_grid(plugin: &Plugin, entry: &esm::RecordEntry) -> Option<Grid> {
    let record = plugin.record(entry).ok()?;
    let data = record.get(fourcc(b"XCLC"))?;
    if data.data.len() < 8 { return None; }
    Some(Grid { x: i32_at(&data.data, 0)?, y: i32_at(&data.data, 4)? })
}

struct SelectedCell {
    form_id: u32,
    label: String,
}

fn select_cell(plugin: &Plugin, selector: &str) -> Result<SelectedCell, String> {
    if let Some(grid) = parse_grid_selector(selector) {
        let world_edid = std::env::var("FNV_NAV_WORLD").unwrap_or_else(|_| "WastelandNV".to_owned());
        let world = plugin.find_by_editor_id(&world_edid, Some(esm::sig::WRLD))
            .map_err(|e| format!("find WRLD {world_edid}: {e}"))?
            .ok_or_else(|| format!("worldspace {world_edid} not found"))?;
        let world_id = world.header.form_id;
        let cell = plugin.records().iter().find(|entry| {
            entry.header.kind == esm::sig::CELL && entry.world == Some(world_id)
                && record_grid(plugin, entry).is_some_and(|g| g.x == grid.x && g.y == grid.y)
        }).ok_or_else(|| format!("no CELL at grid {},{} in {world_edid}", grid.x, grid.y))?;
        return Ok(SelectedCell {
            form_id: cell.header.form_id.0,
            label: format!("{world_edid}_{}_{}", grid.x, grid.y),
        });
    }

    let entry = plugin.find_by_editor_id(selector, Some(esm::sig::CELL))
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("CELL {selector} not found"))?;
    let record = plugin.record(entry).map_err(|e| e.to_string())?;
    let label = record.editor_id().unwrap_or_default();
    Ok(SelectedCell {
        form_id: entry.header.form_id.0,
        label: if label.is_empty() { format!("CELL_{:08X}", entry.header.form_id.0) } else { label },
    })
}

fn parse_navm(plugin: &Plugin, entry: &esm::RecordEntry) -> Result<RawMesh, String> {
    let record = plugin.record(entry).map_err(|e| format!("NAVM {:08X}: {e}", entry.header.form_id.0))?;
    let data = record.get(fourcc(b"DATA")).ok_or_else(|| format!("NAVM {:08X} missing DATA", entry.header.form_id.0))?;
    if data.data.len() < 24 { return Err(format!("NAVM {:08X} DATA is {} bytes, expected at least 24", entry.header.form_id.0, data.data.len())); }
    let cell_form_id = u32_at(&data.data, 0).ok_or("NAVM DATA missing CELL FormID")?;
    let vertex_count = u32_at(&data.data, 4).ok_or("NAVM DATA missing vertex count")? as usize;
    let triangle_count = u32_at(&data.data, 8).ok_or("NAVM DATA missing triangle count")? as usize;
    let external_count = u32_at(&data.data, 12).ok_or("NAVM DATA missing external count")? as usize;
    let door_count = u32_at(&data.data, 20).ok_or("NAVM DATA missing door count")? as usize;
    if vertex_count > 131_072 || triangle_count > 65_536 || external_count > 65_536 || door_count > 65_536 {
        return Err(format!("NAVM {:08X} exceeds baker safety limits", entry.header.form_id.0));
    }

    let vertices_data = record.get(fourcc(b"NVVX")).ok_or_else(|| format!("NAVM {:08X} missing NVVX", entry.header.form_id.0))?;
    if vertices_data.data.len() < vertex_count.checked_mul(12).ok_or("NVVX size overflow")? {
        return Err(format!("NAVM {:08X} NVVX truncated: {} bytes for {vertex_count} vertices", entry.header.form_id.0, vertices_data.data.len()));
    }
    let mut vertices = Vec::with_capacity(vertex_count);
    for i in 0..vertex_count {
        let at = i * 12;
        let p = [f32_at(&vertices_data.data, at).ok_or("NVVX x missing")?,
                 f32_at(&vertices_data.data, at + 4).ok_or("NVVX y missing")?,
                 f32_at(&vertices_data.data, at + 8).ok_or("NVVX z missing")?];
        if p.iter().any(|v| !v.is_finite()) { return Err(format!("NAVM {:08X} has non-finite vertex {i}", entry.header.form_id.0)); }
        vertices.push(p);
    }

    let triangles_data = record.get(fourcc(b"NVTR")).ok_or_else(|| format!("NAVM {:08X} missing NVTR", entry.header.form_id.0))?;
    if triangles_data.data.len() < triangle_count.checked_mul(16).ok_or("NVTR size overflow")? {
        return Err(format!("NAVM {:08X} NVTR truncated: {} bytes for {triangle_count} triangles", entry.header.form_id.0, triangles_data.data.len()));
    }
    let mut triangles = Vec::with_capacity(triangle_count);
    for i in 0..triangle_count {
        let at = i * 16;
        let vertices_raw = [i16_at(&triangles_data.data, at).ok_or("NVTR vertex 0 missing")?,
                             i16_at(&triangles_data.data, at + 2).ok_or("NVTR vertex 1 missing")?,
                             i16_at(&triangles_data.data, at + 4).ok_or("NVTR vertex 2 missing")?];
        if vertices_raw.iter().any(|&v| v < 0 || v as usize >= vertex_count) {
            return Err(format!("NAVM {:08X} triangle {i} has vertex outside NVVX", entry.header.form_id.0));
        }
        let vertices_i = [vertices_raw[0] as u16, vertices_raw[1] as u16, vertices_raw[2] as u16];
        let edges = [i16_at(&triangles_data.data, at + 6).ok_or("NVTR edge 0 missing")?,
                     i16_at(&triangles_data.data, at + 8).ok_or("NVTR edge 1 missing")?,
                     i16_at(&triangles_data.data, at + 10).ok_or("NVTR edge 2 missing")?];
        let flags = u32_at(&triangles_data.data, at + 12).ok_or("NVTR flags missing")?;
        triangles.push(RawTriangle { vertices: vertices_i, edges, flags });
    }

    let mut external = Vec::with_capacity(external_count);
    if external_count > 0 {
        let ext_data = record.get(fourcc(b"NVEX")).ok_or_else(|| format!("NAVM {:08X} DATA has {external_count} externals but NVEX is missing", entry.header.form_id.0))?;
        // fopdoc specifies NVEX entries as 4 unknown bytes + NAVM FormID + u16 triangle.
        const NVEX_ENTRY_SIZE: usize = 10;
        if ext_data.data.len() < external_count.checked_mul(NVEX_ENTRY_SIZE).ok_or("NVEX size overflow")? {
            return Err(format!("NAVM {:08X} NVEX truncated", entry.header.form_id.0));
        }
        for i in 0..external_count {
            let at = i * NVEX_ENTRY_SIZE;
            external.push(RawExternal {
                target_navm: u32_at(&ext_data.data, at + 4).ok_or("NVEX target NAVM missing")?,
                target_triangle: u16_at(&ext_data.data, at + 8).ok_or("NVEX target triangle missing")?,
            });
        }
    }

    let mut doors = Vec::with_capacity(door_count);
    if door_count > 0 {
        let door_data = record.get(fourcc(b"NVDP")).ok_or_else(|| format!("NAVM {:08X} DATA has {door_count} doors but NVDP is missing", entry.header.form_id.0))?;
        if door_data.data.len() < door_count.checked_mul(8).ok_or("NVDP size overflow")? {
            return Err(format!("NAVM {:08X} NVDP truncated", entry.header.form_id.0));
        }
        for i in 0..door_count {
            let at = i * 8;
            let triangle = u16_at(&door_data.data, at + 4).ok_or("NVDP triangle missing")?;
            if triangle as usize >= triangle_count { continue; }
            doors.push(RawDoor { reference: u32_at(&door_data.data, at).ok_or("NVDP REFR missing")?, triangle });
        }
    }

    Ok(RawMesh {
        form_id: entry.header.form_id.0, cell_form_id, vertices, triangles, external, doors,
    })
}

fn collect_cell_grids(plugin: &Plugin) -> BTreeMap<u32, Grid> {
    let mut out = BTreeMap::new();
    for entry in plugin.records().iter().filter(|e| e.header.kind == esm::sig::CELL) {
        if let Some(grid) = record_grid(plugin, entry) { out.insert(entry.header.form_id.0, grid); }
    }
    out
}

fn collect_navm_cells(plugin: &Plugin) -> BTreeMap<u32, u32> {
    let mut out = BTreeMap::new();
    for entry in plugin.records_of_type(fourcc(b"NAVM")) {
        let Ok(record) = plugin.record(entry) else { continue };
        if let Some(data) = record.get(fourcc(b"DATA")) {
            if data.data.len() >= 4 {
                if let Some(cell) = u32_at(&data.data, 0) { out.insert(entry.header.form_id.0, cell); }
            }
        }
    }
    out
}

fn collect_navi_locations(plugin: &Plugin) -> BTreeMap<u32, (u32, i16, i16)> {
    let mut out = BTreeMap::new();
    for entry in plugin.records_of_type(fourcc(b"NAVI")) {
        let Ok(record) = plugin.record(entry) else { continue };
        for info in record.get_all(fourcc(b"NVMI")) {
            if info.data.len() < 16 { continue; }
            let Some(navm) = u32_at(&info.data, 4) else { continue };
            let Some(location) = u32_at(&info.data, 8) else { continue };
            let Some(gx) = i16_at(&info.data, 12) else { continue };
            let Some(gy) = i16_at(&info.data, 14) else { continue };
            out.insert(navm, (location, gx, gy));
        }
    }
    out
}

fn write_u16(out: &mut Vec<u8>, value: u16) { out.extend_from_slice(&value.to_le_bytes()); }
fn write_i16(out: &mut Vec<u8>, value: i16) { out.extend_from_slice(&value.to_le_bytes()); }
fn write_u32(out: &mut Vec<u8>, value: u32) { out.extend_from_slice(&value.to_le_bytes()); }
fn write_i32(out: &mut Vec<u8>, value: i32) { out.extend_from_slice(&value.to_le_bytes()); }
fn write_f32(out: &mut Vec<u8>, value: f32) { out.extend_from_slice(&value.to_le_bytes()); }

fn encode_nav1(meshes: &[RawMesh], navm_cells: &BTreeMap<u32, u32>, cell_grids: &BTreeMap<u32, Grid>, navi: &BTreeMap<u32, (u32, i16, i16)>) -> Result<Vec<u8>, String> {
    let mut vertex_count = 0usize;
    let mut triangle_count = 0usize;
    let mut external_count = 0usize;
    let mut door_count = 0usize;
    for mesh in meshes {
        vertex_count = vertex_count.checked_add(mesh.vertices.len()).ok_or("NAV1 vertex count overflow")?;
        triangle_count = triangle_count.checked_add(mesh.triangles.len()).ok_or("NAV1 triangle count overflow")?;
        external_count = external_count.checked_add(mesh.triangles.iter().map(|tri| {
            tri.edges.iter().enumerate().filter(|(edge, link)| tri.flags & (1u32 << *edge) != 0 && **link >= 0 && (**link as usize) < mesh.external.len()).count()
        }).sum::<usize>()).ok_or("NAV1 external count overflow")?;
        door_count = door_count.checked_add(mesh.doors.len()).ok_or("NAV1 door count overflow")?;
    }
    if vertex_count > u32::MAX as usize || triangle_count > u32::MAX as usize || meshes.len() > u32::MAX as usize {
        return Err("NAV1 exceeds u32 format limits".into());
    }

    let mut mesh_indices = BTreeMap::new();
    let mut vertex_starts = Vec::with_capacity(meshes.len());
    let mut triangle_starts = Vec::with_capacity(meshes.len());
    let mut v_at = 0usize;
    let mut t_at = 0usize;
    for (i, mesh) in meshes.iter().enumerate() {
        mesh_indices.insert(mesh.form_id, i);
        vertex_starts.push(v_at);
        triangle_starts.push(t_at);
        v_at += mesh.vertices.len();
        t_at += mesh.triangles.len();
    }

    let mut triangles_out = Vec::with_capacity(triangle_count);
    let mut externals_out = Vec::with_capacity(external_count);
    let mut doors_out = Vec::with_capacity(door_count);
    for (mesh_i, mesh) in meshes.iter().enumerate() {
        let v_start = vertex_starts[mesh_i] as u32;
        let t_start = triangle_starts[mesh_i] as u32;
        for (tri_i, tri) in mesh.triangles.iter().enumerate() {
            let global_tri = t_start + tri_i as u32;
            let mut neighbors = [-1i32; 3];
            for edge in 0..3 {
                let link = tri.edges[edge];
                if tri.flags & (1 << edge) != 0 {
                    if link >= 0 {
                        if let Some(ext) = mesh.external.get(link as usize) {
                            externals_out.push((global_tri, edge as u8, *ext));
                            if let Some(&target_mesh_i) = mesh_indices.get(&ext.target_navm) {
                                let target_mesh = &meshes[target_mesh_i];
                                if (ext.target_triangle as usize) < target_mesh.triangles.len() {
                                    neighbors[edge] = (triangle_starts[target_mesh_i] + ext.target_triangle as usize) as i32;
                                }
                            }
                        }
                    }
                } else if link >= 0 && (link as usize) < mesh.triangles.len() {
                    neighbors[edge] = (t_start as i64 + link as i64) as i32;
                }
            }
            triangles_out.push((
                [v_start + tri.vertices[0] as u32, v_start + tri.vertices[1] as u32, v_start + tri.vertices[2] as u32],
                neighbors,
                tri.flags,
                mesh_i as u32,
            ));
        }
        for door in &mesh.doors {
            doors_out.push((door.reference, t_start + door.triangle as u32));
        }
    }

    let mut out = Vec::with_capacity(HEADER_SIZE + vertex_count * 12 + triangle_count * 32 + meshes.len() * 24 + externals_out.len() * 20 + doors_out.len() * 8);
    out.extend_from_slice(b"NAV1");
    write_u16(&mut out, NAV_VERSION);
    write_u16(&mut out, HEADER_SIZE as u16);
    write_u32(&mut out, vertex_count as u32);
    write_u32(&mut out, triangle_count as u32);
    write_u32(&mut out, meshes.len() as u32);
    write_u32(&mut out, externals_out.len() as u32);
    write_u32(&mut out, doors_out.len() as u32);
    write_u32(&mut out, 0);

    for mesh in meshes {
        for p in &mesh.vertices { for c in p { write_f32(&mut out, *c); } }
    }
    for (vertices, neighbors, flags, mesh_index) in &triangles_out {
        for v in vertices { write_u32(&mut out, *v); }
        for n in neighbors { write_i32(&mut out, *n); }
        write_u32(&mut out, *flags);
        write_u32(&mut out, *mesh_index);
    }
    for (i, mesh) in meshes.iter().enumerate() {
        write_u32(&mut out, mesh.form_id);
        write_u32(&mut out, mesh.cell_form_id);
        write_u32(&mut out, vertex_starts[i] as u32);
        write_u32(&mut out, mesh.vertices.len() as u32);
        write_u32(&mut out, triangle_starts[i] as u32);
        write_u32(&mut out, mesh.triangles.len() as u32);
    }
    for (source_triangle, source_edge, ext) in &externals_out {
        let navi_location = navi.get(&ext.target_navm).copied();
        let target_location = navm_cells.get(&ext.target_navm).copied()
            .or_else(|| navi_location.map(|(location, _, _)| location)).unwrap_or(0);
        let grid = cell_grids.get(&target_location).copied()
            .or_else(|| navi_location.map(|(_, x, y)| Grid { x: x as i32, y: y as i32 }));
        write_u32(&mut out, *source_triangle);
        out.push(*source_edge);
        out.push(0);
        write_u16(&mut out, ext.target_triangle);
        write_u32(&mut out, ext.target_navm);
        write_u32(&mut out, target_location);
        write_i16(&mut out, grid.map(|g| g.x as i16).unwrap_or(i16::MIN));
        write_i16(&mut out, grid.map(|g| g.y as i16).unwrap_or(i16::MIN));
    }
    for (reference, triangle) in &doors_out {
        write_u32(&mut out, *reference);
        write_u32(&mut out, *triangle);
    }
    Ok(out)
}

fn env_vec3(name: &str) -> Result<Option<[f32; 3]>, String> {
    let Ok(value) = std::env::var(name) else { return Ok(None) };
    let parts: Vec<f32> = value.split(',').map(|part| part.trim().parse::<f32>().map_err(|e| format!("{name} must be x,y,z: {e}"))).collect::<Result<_, _>>()?;
    if parts.len() != 3 || parts.iter().any(|v| !v.is_finite()) { return Err(format!("{name} must contain three finite comma-separated floats")); }
    Ok(Some([parts[0], parts[1], parts[2]]))
}
fn format_vec3(v: [f32; 3]) -> String { format!("{:.3},{:.3},{:.3}", v[0], v[1], v[2]) }

fn safe_stem(label: &str) -> String {
    let stem: String = label.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    if stem.is_empty() { "cell".to_owned() } else { stem }
}

pub fn run(data: &Path, out_dir: &Path, selector: &str) -> Result<(), String> {
    let plugin = Plugin::open(data.join("FalloutNV.esm")).map_err(|e| e.to_string())?;
    let selected = select_cell(&plugin, selector)?;
    let cell_grids = collect_cell_grids(&plugin);
    let navm_cells = collect_navm_cells(&plugin);
    let navi = collect_navi_locations(&plugin);
    let mut meshes = Vec::new();
    let mut errors = Vec::new();
    for entry in plugin.records_of_type(fourcc(b"NAVM")) {
        let record = match plugin.record(entry) { Ok(r) => r, Err(e) => { errors.push(format!("NAVM {:08X}: {e}", entry.header.form_id.0)); continue; } };
        let cell_id = record.get(fourcc(b"DATA")).and_then(|s| u32_at(&s.data, 0));
        if cell_id != Some(selected.form_id) { continue; }
        match parse_navm(&plugin, entry) {
            Ok(mesh) => meshes.push(mesh),
            Err(e) => errors.push(e),
        }
    }
    if meshes.is_empty() {
        let detail = if errors.is_empty() { String::new() } else { format!("; {} malformed candidate(s): {}", errors.len(), errors.join(" | ")) };
        return Err(format!("CELL {} ({:08X}) has no readable NAVM records{detail}", selected.label, selected.form_id));
    }
    let bytes = encode_nav1(&meshes, &navm_cells, &cell_grids, &navi)?;
    let parsed = game::nav::NavMesh::parse(&bytes).map_err(|e| format!("internal NAV1 validation failed: {e}"))?;
    fs::create_dir_all(out_dir).map_err(|e| e.to_string())?;
    let path = out_dir.join(format!("{}.nav", safe_stem(&selected.label)));
    fs::write(&path, &bytes).map_err(|e| format!("write {}: {e}", path.display()))?;
    let local_links = parsed.triangles.iter().flat_map(|t| t.neighbors.iter()).filter(|n| **n >= 0).count();
    let door_flag_tris = parsed.triangles.iter().filter(|t| t.flags & TRI_DOOR_FLAG != 0).count();
    println!("{}: {} NAVM, {} vertices, {} triangles, {} resolved edge links, {} external edge links, {} doors ({} triangle door flags)",
        selected.label, meshes.len(), parsed.vertex_count(), parsed.triangle_count(), local_links,
        parsed.external.len(), parsed.doors.len(), door_flag_tris);
    println!("wrote {} ({} bytes)", path.display(), bytes.len());
    match (env_vec3("FNV_NAV_FROM")?, env_vec3("FNV_NAV_TO")?) {
        (Some(from), Some(to)) => {
            let mut waypoints = vec![[0.0f32; 3]; 256];
            match parsed.find_path(from, to, &mut waypoints) {
                Some(count) => {
                    println!("NAV-PATH {} -> {}: {} waypoints", format_vec3(from), format_vec3(to), count);
                    for (i, point) in waypoints[..count].iter().enumerate() { println!("  {i}: {:.3}, {:.3}, {:.3}", point[0], point[1], point[2]); }
                }
                None => println!("NAV-PATH unreachable (outside navmesh, disconnected, or more than 256 waypoints)"),
            }
        }
        (None, None) => eprintln!("NAV-PATH probe: set FNV_NAV_FROM=x,y,z and FNV_NAV_TO=x,y,z to print a waypoint route"),
        _ => return Err("set both FNV_NAV_FROM and FNV_NAV_TO for a path probe".into()),
    }
    for error in errors { eprintln!("NAVM-SKIP {error}"); }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_selector_accepts_negative_coordinates() {
        assert_eq!(parse_grid_selector("-17,0").map(|g| (g.x, g.y)), Some((-17, 0)));
        assert_eq!(parse_grid_selector("-18,-2").map(|g| (g.x, g.y)), Some((-18, -2)));
        assert!(parse_grid_selector("not-a-grid").is_none());
    }
}
