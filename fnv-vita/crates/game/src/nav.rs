//! NAV1 navigation mesh data and allocation-free query pathfinding.
//!
//! The baker resolves NAVM-local triangle links to global triangle indices.
//! Links to another cell remain in `external` so a future streaming layer can
//! join adjacent cell files without changing this format.
//!
//! NAV1 v1 layout (little-endian): 32-byte header, 12-byte vertices,
//! 32-byte triangles, 24-byte mesh descriptors, 20-byte external links,
//! and 8-byte door links. `find_path` allocates no memory: query scratch is
//! sized once when the file is loaded. A NavMesh is intended to be queried by
//! one navigation worker at a time (`RefCell` protects its reusable scratch).

use std::cell::RefCell;

pub const NAV_MAGIC: &[u8; 4] = b"NAV1";
pub const NAV_VERSION: u16 = 1;
const HEADER_SIZE: usize = 32;
const VERTEX_SIZE: usize = 12;
const TRIANGLE_SIZE: usize = 32;
const MESH_SIZE: usize = 24;
const EXTERNAL_SIZE: usize = 20;
const DOOR_SIZE: usize = 8;
const MAX_VERTICES: usize = 131_072;
const MAX_TRIANGLES: usize = 65_536;
const MAX_MESHES: usize = 4_096;
const MAX_EXTERNAL: usize = 65_536;
const MAX_DOORS: usize = 65_536;
const EPS: f32 = 1.0e-5;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NavVertex {
    pub position: [f32; 3],
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavTriangle {
    /// Global vertex indices into `NavMesh::vertices`.
    pub vertices: [u32; 3],
    /// Global triangle indices; -1 means no in-file neighbour on this edge.
    pub neighbors: [i32; 3],
    /// Original NVTR flags (including water, preferred pathing, and door bits).
    pub flags: u32,
    /// Index into `NavMesh::meshes`.
    pub mesh_index: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavMeshInfo {
    pub form_id: u32,
    pub cell_form_id: u32,
    pub vertex_start: u32,
    pub vertex_count: u32,
    pub triangle_start: u32,
    pub triangle_count: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavExternalLink {
    pub source_triangle: u32,
    pub source_edge: u8,
    pub target_triangle: u16,
    pub target_navm: u32,
    /// NAVI location FormID (a CELL or WRLD), or zero if it is unknown.
    pub target_location: u32,
    /// Exterior grid coordinates; i16::MIN means unknown or interior.
    pub grid_x: i16,
    pub grid_y: i16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavDoorLink {
    pub reference_form_id: u32,
    pub triangle: u32,
}

#[derive(Clone, Copy)]
struct HeapEntry {
    triangle: usize,
    g: f32,
    f: f32,
}

#[derive(Clone, Copy, Default)]
struct Portal {
    left: [f32; 3],
    right: [f32; 3],
}

struct SearchScratch {
    costs: Vec<f32>,
    parents: Vec<usize>,
    closed: Vec<bool>,
    heap: Vec<HeapEntry>,
    corridor: Vec<usize>,
    portals: Vec<Portal>,
    waypoints: Vec<[f32; 3]>,
}

impl SearchScratch {
    fn new(triangle_count: usize) -> Self {
        Self {
            costs: vec![f32::INFINITY; triangle_count],
            parents: vec![usize::MAX; triangle_count],
            closed: vec![false; triangle_count],
            heap: Vec::with_capacity(triangle_count.saturating_mul(3).saturating_add(1)),
            corridor: Vec::with_capacity(triangle_count),
            portals: Vec::with_capacity(triangle_count.saturating_add(2)),
            waypoints: Vec::with_capacity(triangle_count.saturating_add(1)),
        }
    }
}

/// Validated baked navigation mesh. All vectors are fully sized during parse;
/// `find_path` reuses preallocated scratch and only writes into the caller's
/// waypoint buffer.
pub struct NavMesh {
    pub vertices: Vec<NavVertex>,
    pub triangles: Vec<NavTriangle>,
    pub meshes: Vec<NavMeshInfo>,
    pub external: Vec<NavExternalLink>,
    pub doors: Vec<NavDoorLink>,
    scratch: RefCell<SearchScratch>,
}

impl NavMesh {
    /// Parse one baker-produced NAV1 v1 cell file.
    pub fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() < HEADER_SIZE { return Err("NAV1 header truncated"); }
        if bytes.get(0..4) != Some(NAV_MAGIC.as_slice()) { return Err("bad NAV1 magic"); }
        if u16_at(bytes, 4) != Some(NAV_VERSION) { return Err("unsupported NAV1 version"); }
        if u16_at(bytes, 6).map(usize::from) != Some(HEADER_SIZE) { return Err("bad NAV1 header size"); }
        let vertex_count = count_at(bytes, 8, MAX_VERTICES, "vertex")?;
        let triangle_count = count_at(bytes, 12, MAX_TRIANGLES, "triangle")?;
        let mesh_count = count_at(bytes, 16, MAX_MESHES, "mesh")?;
        let external_count = count_at(bytes, 20, MAX_EXTERNAL, "external link")?;
        let door_count = count_at(bytes, 24, MAX_DOORS, "door link")?;
        let mut at = HEADER_SIZE;
        let vertices_end = section_end(at, vertex_count, VERTEX_SIZE)?;
        let triangles_end = section_end(vertices_end, triangle_count, TRIANGLE_SIZE)?;
        let meshes_end = section_end(triangles_end, mesh_count, MESH_SIZE)?;
        let external_end = section_end(meshes_end, external_count, EXTERNAL_SIZE)?;
        let doors_end = section_end(external_end, door_count, DOOR_SIZE)?;
        if doors_end > bytes.len() { return Err("NAV1 payload truncated"); }

        let mut vertices = Vec::with_capacity(vertex_count);
        while at < vertices_end {
            let p = [f32_at(bytes, at)?, f32_at(bytes, at + 4)?, f32_at(bytes, at + 8)?];
            if p.iter().any(|v| !v.is_finite()) { return Err("NAV1 contains non-finite vertex"); }
            vertices.push(NavVertex { position: p });
            at += VERTEX_SIZE;
        }

        let mut triangles = Vec::with_capacity(triangle_count);
        while at < triangles_end {
            let vertices_i = [u32_at(bytes, at).ok_or("NAV1 triangle vertex index truncated")?, u32_at(bytes, at + 4).ok_or("NAV1 triangle vertex index truncated")?, u32_at(bytes, at + 8).ok_or("NAV1 triangle vertex index truncated")?];
            let neighbors = [i32_at(bytes, at + 12).ok_or("NAV1 triangle neighbour index truncated")?, i32_at(bytes, at + 16).ok_or("NAV1 triangle neighbour index truncated")?, i32_at(bytes, at + 20).ok_or("NAV1 triangle neighbour index truncated")?];
            let flags = u32_at(bytes, at + 24).ok_or("NAV1 triangle flags truncated")?;
            let mesh_index = u32_at(bytes, at + 28).ok_or("NAV1 triangle mesh index truncated")?;
            if vertices_i.iter().any(|&v| v as usize >= vertex_count) { return Err("NAV1 triangle vertex index out of range"); }
            if neighbors.iter().any(|&n| n < -1 || (n >= 0 && n as usize >= triangle_count)) { return Err("NAV1 triangle neighbour index out of range"); }
            if mesh_index as usize >= mesh_count { return Err("NAV1 triangle mesh index out of range"); }
            triangles.push(NavTriangle { vertices: vertices_i, neighbors, flags, mesh_index });
            at += TRIANGLE_SIZE;
        }

        let mut meshes = Vec::with_capacity(mesh_count);
        while at < meshes_end {
            let m = NavMeshInfo {
                form_id: u32_at(bytes, at).ok_or("NAV1 mesh FormID truncated")?,
                cell_form_id: u32_at(bytes, at + 4).ok_or("NAV1 mesh CELL FormID truncated")?,
                vertex_start: u32_at(bytes, at + 8).ok_or("NAV1 mesh vertex start truncated")?,
                vertex_count: u32_at(bytes, at + 12).ok_or("NAV1 mesh vertex count truncated")?,
                triangle_start: u32_at(bytes, at + 16).ok_or("NAV1 mesh triangle start truncated")?,
                triangle_count: u32_at(bytes, at + 20).ok_or("NAV1 mesh triangle count truncated")?,
            };
            let vend = (m.vertex_start as usize).checked_add(m.vertex_count as usize).ok_or("NAV1 mesh vertex range overflow")?;
            let tend = (m.triangle_start as usize).checked_add(m.triangle_count as usize).ok_or("NAV1 mesh triangle range overflow")?;
            if vend > vertex_count || tend > triangle_count { return Err("NAV1 mesh range out of bounds"); }
            meshes.push(m);
            at += MESH_SIZE;
        }

        let mut external = Vec::with_capacity(external_count);
        while at < external_end {
            let link = NavExternalLink {
                source_triangle: u32_at(bytes, at).ok_or("NAV1 external source triangle truncated")?,
                source_edge: *bytes.get(at + 4).ok_or("NAV1 external edge missing")?,
                target_triangle: u16_at(bytes, at + 6).ok_or("NAV1 external target triangle truncated")?,
                target_navm: u32_at(bytes, at + 8).ok_or("NAV1 external NAVM FormID truncated")?,
                target_location: u32_at(bytes, at + 12).ok_or("NAV1 external location FormID truncated")?,
                grid_x: i16_at(bytes, at + 16).ok_or("NAV1 external grid X truncated")?,
                grid_y: i16_at(bytes, at + 18).ok_or("NAV1 external grid Y truncated")?,
            };
            if link.source_triangle as usize >= triangle_count || link.source_edge >= 3 { return Err("NAV1 external source out of range"); }
            external.push(link);
            at += EXTERNAL_SIZE;
        }

        let mut doors = Vec::with_capacity(door_count);
        while at < doors_end {
            let door = NavDoorLink { reference_form_id: u32_at(bytes, at).ok_or("NAV1 door FormID truncated")?, triangle: u32_at(bytes, at + 4).ok_or("NAV1 door triangle truncated")? };
            if door.triangle as usize >= triangle_count { return Err("NAV1 door triangle out of range"); }
            doors.push(door);
            at += DOOR_SIZE;
        }

        Ok(Self {
            vertices, triangles, meshes, external, doors,
            scratch: RefCell::new(SearchScratch::new(triangle_count)),
        })
    }

    pub fn vertex_count(&self) -> usize { self.vertices.len() }
    pub fn triangle_count(&self) -> usize { self.triangles.len() }

    /// Find a path through this loaded cell's navmeshes. `from` and `to` are
    /// world-space points. Returns the number of waypoints written to `out`,
    /// or `None` when either point is outside the navmesh, no corridor exists,
    /// or the caller's output slice is too small. The start point is omitted;
    /// the destination is always the last waypoint.
    pub fn find_path(&self, from: [f32; 3], to: [f32; 3], out: &mut [[f32; 3]]) -> Option<usize> {
        if from.iter().chain(to.iter()).any(|v| !v.is_finite()) { return None; }
        let start = self.find_triangle(from)?;
        let goal = self.find_triangle(to)?;
        let mut guard = self.scratch.borrow_mut();
        let scratch = &mut *guard; // c-192: plain &mut so the fields can be borrowed separately
        if !self.find_corridor(start, goal, from, scratch) { return None; }
        self.build_portals(from, to, &scratch.corridor, &mut scratch.portals)?;
        if !funnel(&scratch.portals, &mut scratch.waypoints) { return None; }
        if scratch.waypoints.len() > out.len() { return None; }
        let count = scratch.waypoints.len();
        out[..count].copy_from_slice(&scratch.waypoints);
        Some(count)
    }

    /// Test-only visibility is intentionally not exposed; the corridor is kept
    /// in reusable scratch so debug builds can inspect it without allocating.
    fn find_corridor(&self, start: usize, goal: usize, from: [f32; 3], scratch: &mut SearchScratch) -> bool {
        let n = self.triangles.len();
        scratch.costs.fill(f32::INFINITY);
        scratch.parents.fill(usize::MAX);
        scratch.closed.fill(false);
        scratch.heap.clear();
        scratch.corridor.clear();
        let start_g = distance(from, self.centroid(start));
        scratch.costs[start] = start_g;
        if !heap_push(&mut scratch.heap, HeapEntry { triangle: start, g: start_g, f: start_g + distance(self.centroid(start), self.centroid(goal)) }) { return false; }

        while let Some(current) = heap_pop(&mut scratch.heap) {
            let at = current.triangle;
            if scratch.closed[at] || current.g > scratch.costs[at] + EPS { continue; }
            if at == goal {
                let mut cursor = goal;
                loop {
                    scratch.corridor.push(cursor);
                    if cursor == start { break; }
                    cursor = scratch.parents[cursor];
                    if cursor == usize::MAX || scratch.corridor.len() > n { return false; }
                }
                scratch.corridor.reverse();
                return true;
            }
            scratch.closed[at] = true;
            for edge in 0..3 {
                let next_i = self.triangles[at].neighbors[edge];
                if next_i < 0 { continue; }
                let next = next_i as usize;
                if scratch.closed[next] { continue; }
                let cost = self.portal_midpoint(at, edge).map(|mid| {
                    distance(self.centroid(at), mid) + distance(mid, self.centroid(next))
                }).unwrap_or_else(|| distance(self.centroid(at), self.centroid(next)));
                let tentative = scratch.costs[at] + cost;
                if tentative + EPS < scratch.costs[next] {
                    scratch.costs[next] = tentative;
                    scratch.parents[next] = at;
                    let f = tentative + distance(self.centroid(next), self.centroid(goal));
                    if !heap_push(&mut scratch.heap, HeapEntry { triangle: next, g: tentative, f }) { return false; }
                }
            }
        }
        false
    }

    /// c-367: the closest point on the navmesh to `point` (3D, any triangle), for goals that lie off the mesh
    /// (furniture entry points against walls, markers): the actor goes as near as the mesh allows.
    pub fn nearest_point(&self, point: [f32; 3]) -> Option<[f32; 3]> {
        let mut best: Option<([f32; 3], f32)> = None;
        for tri in &self.triangles {
            let [a, b, c] = tri.vertices.map(|v| self.vertices[v as usize].position);
            let q = closest_point_on_triangle(point, a, b, c);
            let d = distance(point, q);
            if best.map_or(true, |(_, bd)| d < bd) { best = Some((q, d)); }
        }
        best.map(|(q, _)| q)
    }
    fn find_triangle(&self, point: [f32; 3]) -> Option<usize> {
        let mut best: Option<(usize, f32)> = None;
        for (index, tri) in self.triangles.iter().enumerate() {
            let a = self.vertices[tri.vertices[0] as usize].position;
            let b = self.vertices[tri.vertices[1] as usize].position;
            let c = self.vertices[tri.vertices[2] as usize].position;
            if let Some(z) = barycentric_z(point, a, b, c) {
                let dz = (z - point[2]).abs();
                if best.map_or(true, |(_, old)| dz < old) { best = Some((index, dz)); }
            }
        }
        best.map(|(i, _)| i)
    }

    fn centroid(&self, triangle: usize) -> [f32; 3] {
        let t = self.triangles[triangle];
        let a = self.vertices[t.vertices[0] as usize].position;
        let b = self.vertices[t.vertices[1] as usize].position;
        let c = self.vertices[t.vertices[2] as usize].position;
        [(a[0] + b[0] + c[0]) / 3.0, (a[1] + b[1] + c[1]) / 3.0, (a[2] + b[2] + c[2]) / 3.0]
    }

    fn edge_endpoints(&self, triangle: usize, edge: usize) -> Option<([f32; 3], [f32; 3])> {
        let tri = *self.triangles.get(triangle)?;
        let a = self.vertices.get(tri.vertices[edge] as usize)?.position;
        let b = self.vertices.get(tri.vertices[(edge + 1) % 3] as usize)?.position;
        Some((a, b))
    }

    fn portal_midpoint(&self, triangle: usize, edge: usize) -> Option<[f32; 3]> {
        let (a, b) = self.edge_endpoints(triangle, edge)?;
        Some([(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5, (a[2] + b[2]) * 0.5])
    }

    fn build_portals(&self, from: [f32; 3], to: [f32; 3], corridor: &[usize], out: &mut Vec<Portal>) -> Option<()> {
        out.clear();
        out.push(Portal { left: from, right: from });
        for pair in corridor.windows(2) {
            let (a, b) = (pair[0], pair[1]);
            let edge = self.triangles[a].neighbors.iter().position(|&n| n == b as i32)?;
            let (p0, p1) = self.edge_endpoints(a, edge)?;
            let ca = self.centroid(a);
            let cb = self.centroid(b);
            let dx = cb[0] - ca[0];
            let dy = cb[1] - ca[1];
            let side0 = dx * (p0[1] - ca[1]) - dy * (p0[0] - ca[0]);
            let side1 = dx * (p1[1] - ca[1]) - dy * (p1[0] - ca[0]);
            let (left, right) = if side0 >= side1 { (p0, p1) } else { (p1, p0) };
            out.push(Portal { left, right });
        }
        out.push(Portal { left: to, right: to });
        Some(())
    }
}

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
fn f32_at(bytes: &[u8], at: usize) -> Result<f32, &'static str> {
    Ok(f32::from_bits(u32_at(bytes, at).ok_or("NAV1 float truncated")?))
}
fn count_at(bytes: &[u8], at: usize, max: usize, label: &'static str) -> Result<usize, &'static str> {
    let count = u32_at(bytes, at).ok_or("NAV1 count truncated")? as usize;
    if count > max { return Err(match label { "vertex" => "NAV1 vertex count exceeds capacity", "triangle" => "NAV1 triangle count exceeds capacity", "mesh" => "NAV1 mesh count exceeds capacity", "external link" => "NAV1 external-link count exceeds capacity", _ => "NAV1 door count exceeds capacity" }); }
    Ok(count)
}
fn section_end(at: usize, count: usize, stride: usize) -> Result<usize, &'static str> {
    at.checked_add(count.checked_mul(stride).ok_or("NAV1 section size overflow")?).ok_or("NAV1 section offset overflow")
}
fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    let x = a[0] - b[0]; let y = a[1] - b[1]; let z = a[2] - b[2]; (x*x + y*y + z*z).sqrt()
}
fn cross2(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}
fn barycentric_z(p: [f32; 3], a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> Option<f32> {
    let den = cross2(a, b, c);
    if den.abs() < EPS { return None; }
    let u = cross2(a, p, c) / den;
    let v = cross2(a, b, p) / den;
    let w = 1.0 - u - v;
    if u < -EPS || v < -EPS || w < -EPS { return None; }
    Some(w * a[2] + u * b[2] + v * c[2])
}
fn heap_push(heap: &mut Vec<HeapEntry>, entry: HeapEntry) -> bool {
    if heap.len() == heap.capacity() { return false; }
    let mut at = heap.len();
    heap.push(entry);
    while at > 0 {
        let parent = (at - 1) / 2;
        if heap[parent].f <= heap[at].f { break; }
        heap.swap(parent, at);
        at = parent;
    }
    true
}
fn heap_pop(heap: &mut Vec<HeapEntry>) -> Option<HeapEntry> {
    let first = *heap.first()?;
    let last = heap.pop()?;
    if !heap.is_empty() {
        heap[0] = last;
        let mut at = 0;
        loop {
            let left = at * 2 + 1;
            let right = left + 1;
            if left >= heap.len() { break; }
            let child = if right < heap.len() && heap[right].f < heap[left].f { right } else { left };
            if heap[at].f <= heap[child].f { break; }
            heap.swap(at, child);
            at = child;
        }
    }
    Some(first)
}
fn same_point(a: [f32; 3], b: [f32; 3]) -> bool {
    let x = a[0] - b[0];
    let y = a[1] - b[1];
    x * x + y * y <= 1.0e-8
}
fn push_waypoint(points: &mut Vec<[f32; 3]>, point: [f32; 3]) {
    if points.last().map_or(true, |last| !same_point(*last, point)) { points.push(point); }
}
fn funnel(portals: &[Portal], waypoints: &mut Vec<[f32; 3]>) -> bool {
    waypoints.clear();
    if portals.len() < 2 { return false; }
    let mut apex = portals[0].left;
    let mut left = portals[0].left;
    let mut right = portals[0].right;
    #[allow(unused_assignments)] // c-192: funnel bookkeeping from 54-C; apex index kept for clarity
    let (mut apex_i, mut left_i, mut right_i) = (0usize, 0usize, 0usize);
    let mut i = 1usize;
    while i < portals.len() {
        let new_left = portals[i].left;
        let new_right = portals[i].right;
        if cross2(apex, right, new_right) <= 0.0 {
            if same_point(apex, right) || cross2(apex, left, new_right) > 0.0 {
                right = new_right;
                right_i = i;
            } else {
                push_waypoint(waypoints, left);
                apex = left;
                apex_i = left_i;
                left = apex;
                right = apex;
                left_i = apex_i;
                right_i = apex_i;
                i = apex_i + 1;
                continue;
            }
        }
        if cross2(apex, left, new_left) >= 0.0 {
            if same_point(apex, left) || cross2(apex, right, new_left) < 0.0 {
                left = new_left;
                left_i = i;
            } else {
                push_waypoint(waypoints, right);
                apex = right;
                apex_i = right_i;
                left = apex;
                right = apex;
                left_i = apex_i;
                right_i = apex_i;
                i = apex_i + 1;
                continue;
            }
        }
        i += 1;
    }
    push_waypoint(waypoints, portals[portals.len() - 1].left);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u16(out: &mut Vec<u8>, v: u16) { out.extend_from_slice(&v.to_le_bytes()); }
    fn put_i32(out: &mut Vec<u8>, v: i32) { out.extend_from_slice(&v.to_le_bytes()); }
    fn put_u32(out: &mut Vec<u8>, v: u32) { out.extend_from_slice(&v.to_le_bytes()); }
    fn put_f32(out: &mut Vec<u8>, v: f32) { out.extend_from_slice(&v.to_le_bytes()); }

    fn strip_nav() -> Vec<u8> {
        let vertices = [
            [0.0,0.0,0.0], [1.0,0.0,0.0], [0.0,1.0,0.0],
            [1.0,1.0,0.0], [0.0,2.0,0.0], [1.0,2.0,0.0],
        ];
        let tris = [
            ([0,1,2], [-1,1,-1]),
            ([1,3,2], [-1,2,0]),
            ([2,3,4], [1,3,-1]),
            ([3,5,4], [-1,-1,2]),
        ];
        let mut b = Vec::new();
        b.extend_from_slice(NAV_MAGIC);
        put_u16(&mut b, NAV_VERSION); put_u16(&mut b, HEADER_SIZE as u16);
        put_u32(&mut b, vertices.len() as u32); put_u32(&mut b, tris.len() as u32);
        put_u32(&mut b, 1); put_u32(&mut b, 0); put_u32(&mut b, 0); put_u32(&mut b, 0);
        for p in vertices { for v in p { put_f32(&mut b, v); } }
        for (verts, neighbors) in tris {
            for v in verts { put_u32(&mut b, v); }
            for n in neighbors { put_i32(&mut b, n); }
            put_u32(&mut b, 0x40); // preferred pathing bit preserved
            put_u32(&mut b, 0);
        }
        // Mesh descriptor: one NAVM owns all vertices and triangles.
        put_u32(&mut b, 0x01000001); put_u32(&mut b, 0x00000010);
        put_u32(&mut b, 0); put_u32(&mut b, vertices.len() as u32);
        put_u32(&mut b, 0); put_u32(&mut b, tris.len() as u32);
        b
    }

    #[test]
    fn four_triangle_strip_path_uses_each_connected_triangle() {
        let bytes = strip_nav();
        let nav = NavMesh::parse(&bytes).unwrap();
        let mut out = [[0.0; 3]; 16];
        let count = nav.find_path([0.2,0.2,0.0], [0.3,1.8,0.0], &mut out).unwrap();
        assert!(count > 0);
        assert_eq!(out[count - 1], [0.3,1.8,0.0]);
        assert_eq!(nav.scratch.borrow().corridor.as_slice(), &[0usize,1,2,3]);
    }

    #[test]
    fn target_outside_navmesh_is_unreachable() {
        let nav = NavMesh::parse(&strip_nav()).unwrap();
        let mut out = [[0.0; 3]; 16];
        assert_eq!(nav.find_path([0.2,0.2,0.0], [20.0,20.0,0.0], &mut out), None);
    }

    #[test]
    fn rejects_truncated_and_bad_triangle_indices() {
        let mut bytes = strip_nav();
        assert!(NavMesh::parse(&bytes[..bytes.len()-1]).is_err());
        // First triangle's first vertex index is just past the vertex array.
        let first_triangle = HEADER_SIZE + 6 * VERTEX_SIZE;
        bytes[first_triangle..first_triangle+4].copy_from_slice(&99u32.to_le_bytes());
        assert!(NavMesh::parse(&bytes).is_err());
    }
}

/// c-367: closest point on triangle abc to p (Ericson, Real-Time Collision Detection 5.1.5).
fn closest_point_on_triangle(p: [f32; 3], a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f32; 3] {
    let sub = |x: [f32; 3], y: [f32; 3]| [x[0] - y[0], x[1] - y[1], x[2] - y[2]];
    let dot = |x: [f32; 3], y: [f32; 3]| x[0] * y[0] + x[1] * y[1] + x[2] * y[2];
    let add_scaled = |x: [f32; 3], y: [f32; 3], s: f32| [x[0] + y[0] * s, x[1] + y[1] * s, x[2] + y[2] * s];
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 { return a; }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 { return b; }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 { return add_scaled(a, ab, d1 / (d1 - d3)); }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 { return c; }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 { return add_scaled(a, ac, d2 / (d2 - d6)); }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 { return add_scaled(b, sub(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6))); }
    let denom = 1.0 / (va + vb + vc);
    let (v, w) = (vb * denom, vc * denom);
    [a[0] + ab[0] * v + ac[0] * w, a[1] + ab[1] * v + ac[1] * w, a[2] + ab[2] * v + ac[2] * w]
}
