use std::fs;
use std::path::Path;

pub const PICK_KIND_ITEM: u8 = 1;
pub const PICK_KIND_CONTAINER: u8 = 2;
pub const PICK_KIND_ACTOR: u8 = 3;
pub const PICK_KIND_DOOR: u8 = 4;
/// c-298: scripted activator (row N of the cell's `.acti` sidecar).
pub const PICK_KIND_ACTIVATOR: u8 = 5;
/// c-320 (M2): placed terminals (REFR of a TERM); rows in the cell's `.term` sidecar.
pub const PICK_KIND_TERMINAL: u8 = 6;
/// c-361: furniture (FURN refs), row N of the cell's `.furn` sidecar.
pub const PICK_KIND_FURNITURE: u8 = 7;

/// c-298: one `.acti` row: the REFR, its base's SCPT and display name (FULL; empty = no prompt).
#[derive(Clone, Debug, PartialEq)]
pub struct Activator {
    pub reference: u32,
    pub script_id: u32,
    pub base_id: u32,
    pub name: String,
    /// c-320: a terminal row (`.term`); X opens the ComputersMenu instead of running OnActivate.
    pub terminal: bool,
    /// c-361: a furniture row (`.furn`): X sits/lies the player at a marker.
    pub seat: Option<Box<Seat>>,
}

/// c-361: one `.furn` row: placement + the base's enabled-marker bits (MNAM) + the model's BSFurnitureMarker
/// positions ([ox, oy, oz, orientation, position ref 1] in model space).
#[derive(Clone, Debug, PartialEq)]
pub struct Seat {
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: f32,
    pub marker_flags: u32,
    /// [ox, oy, oz, orientation, id, seat_x, seat_y, seat_dz] (`#furn2`; older rows: seat 0).
    pub markers: Vec<[f32; 8]>,
}

impl Seat {
    /// c-361: the enabled marker (MNAM bit i = marker i) nearest to `from`: (world root position, Bethesda heading,
    /// marker id = position ref 1). Model → world with the bake's REFR convention (euler "xyz", angles negated,
    /// cell.rs euler_matrix); heading = REFR rot z + orientation/1000 (NVForever furniture.md: thousandths of a radian).
    pub fn nearest_marker(&self, from: [f32; 3]) -> Option<([f32; 3], f32, u8, [f32; 3], f32)> {
        let [x, y, z] = [-self.rotation[0], -self.rotation[1], -self.rotation[2]];
        let (cx, sx, cy, sy, cz, sz) = (x.cos(), x.sin(), y.cos(), y.sin(), z.cos(), z.sin());
        let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
        let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
        let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0f32]];
        let mul = |a: [[f32; 3]; 3], b: [[f32; 3]; 3]| { let mut r = [[0.0f32; 3]; 3]; for i in 0..3 { for j in 0..3 { r[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j]; } } r };
        let m = mul(mul(rx, ry), rz);
        self.markers.iter().enumerate()
            .filter(|(i, _)| *i >= 24 || self.marker_flags & (1 << i) != 0)
            .map(|(_, mk)| {
                let o = [mk[0] * self.scale, mk[1] * self.scale, mk[2] * self.scale];
                let w = [0, 1, 2].map(|r| self.position[r] + m[r][0] * o[0] + m[r][1] * o[1] + m[r][2] * o[2]);
                let heading = self.rotation[2] + mk[3] / 1000.0;
                // seat = entry point + the getting-on clip's root travel in the actor's frame (forward = heading, Bethesda: +Y at 0, clockwise)
                let (fx, fy, rx, ry) = (heading.sin(), heading.cos(), heading.cos(), -heading.sin());
                let seat = [w[0] + rx * mk[5] + fx * mk[6], w[1] + ry * mk[5] + fy * mk[6], w[2]];
                (w, heading, mk[4] as u8, seat, mk[7])
            })
            .min_by(|a, b| { let d = |p: [f32; 3]| (p[0] - from[0]).powi(2) + (p[1] - from[1]).powi(2); d(a.0).total_cmp(&d(b.0)) })
    }
}

/// c-361: parses `.furn` rows (`REF BASE x y z rx ry rz scale MNAM n [ox oy oz orient ref1]*n name`).
pub fn parse_furniture(text: &str) -> Vec<Activator> {
    let stride = if text.starts_with("#furn2") { 8 } else { 5 };
    text.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()).filter_map(|line| {
        let f: Vec<&str> = line.split(' ').collect();
        let num = |i: usize| f.get(i).and_then(|s| s.parse::<f32>().ok());
        let reference = u32::from_str_radix(f.first()?, 16).ok()?;
        let base_id = u32::from_str_radix(f.get(1)?, 16).ok()?;
        let n = f.get(10)?.parse::<usize>().ok()?;
        let mut markers = Vec::with_capacity(n);
        for k in 0..n { let at = 11 + k * stride; let mut m = [0.0f32; 8]; for j in 0..stride { m[j] = num(at + j)?; } markers.push(m); }
        let name = f[(11 + n * stride).min(f.len())..].join(" ");
        let seat = Seat { position: [num(2)?, num(3)?, num(4)?], rotation: [num(5)?, num(6)?, num(7)?], scale: num(8)?, marker_flags: f.get(9)?.parse().ok()?, markers };
        Some(Activator { reference, script_id: 0, base_id, name, terminal: false, seat: Some(Box::new(seat)) })
    }).collect()
}

/// Parses `ref script base name` rows; `#` lines are comments.
pub fn parse_activators(text: &str) -> Vec<Activator> {
    text.lines().filter(|line| !line.starts_with('#')).filter_map(|line| {
        let mut parts = line.splitn(4, ' ');
        let reference = u32::from_str_radix(parts.next()?, 16).ok()?;
        let script_id = u32::from_str_radix(parts.next()?, 16).ok()?;
        let base_id = u32::from_str_radix(parts.next()?, 16).ok()?;
        let name = parts.next().unwrap_or("").trim().to_owned();
        Some(Activator { reference, script_id, base_id, name, terminal: false, seat: None })
    }).collect()
}
/// c-320: `.term` rows are `ref base name` (no script column).
pub fn parse_terminals(text: &str) -> Vec<Activator> {
    text.lines().filter(|line| !line.starts_with('#')).filter_map(|line| {
        let mut parts = line.splitn(3, ' ');
        let reference = u32::from_str_radix(parts.next()?, 16).ok()?;
        let base_id = u32::from_str_radix(parts.next()?, 16).ok()?;
        let name = parts.next().unwrap_or("").trim().to_owned();
        Some(Activator { reference, script_id: 0, base_id, name, terminal: true, seat: None })
    }).collect()
}

/// c-320: a cell's activators followed by its terminals; returns the rows and the `.acti` row count
/// (terminal pick index N maps to row acti_count + N).
fn read_cell_activators(dir: &str, cell: &str) -> (Vec<Activator>, usize, usize) {
    let base = cells::cell_dir(dir, cell);
    let mut rows = cells::read_file(&base.join(format!("{cell}.acti")))
        .map(|bytes| parse_activators(&String::from_utf8_lossy(&bytes))).unwrap_or_default();
    let acti_count = rows.len();
    if let Ok(bytes) = cells::read_file(&base.join(format!("{cell}.term"))) {
        rows.extend(parse_terminals(&String::from_utf8_lossy(&bytes)));
    }
    // c-361: furniture rows after the terminals: pick kind 7 index N → row furn_start + N.
    let furn_start = rows.len();
    if let Ok(bytes) = cells::read_file(&base.join(format!("{cell}.furn"))) {
        rows.extend(parse_furniture(&String::from_utf8_lossy(&bytes)));
    }
    (rows, acti_count, furn_start)
}

const HEADER_BYTES: usize = 12;
const RECORD_BYTES: usize = 53;
const MAX_RECORDS: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickBox {
    pub kind: u8,
    pub index: u32,
    pub center: [f32; 3],
    /// Three mutually perpendicular half-extent vectors in world space.
    pub half_axes: [[f32; 3]; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickHit {
    pub kind: u8,
    pub index: u32,
    pub distance: f32,
    pub point: [f32; 3],
}

#[derive(Clone, Debug, Default)]
pub struct PickTable {
    boxes: Vec<PickBox>,
}

impl PickTable {
    pub fn parse(bytes: &[u8]) -> Result<Self, &'static str> {
        if bytes.len() < HEADER_BYTES || bytes.get(0..4) != Some(&b"PCK1"[..]) {
            return Err("bad or truncated PCK1 header");
        }
        let version = u16_at(bytes, 4).ok_or("PCK1 version missing")?;
        let record_bytes = u16_at(bytes, 6).ok_or("PCK1 record size missing")? as usize;
        let count = u32_at(bytes, 8).ok_or("PCK1 count missing")? as usize;
        if version != 1 || record_bytes != RECORD_BYTES {
            return Err("unsupported PCK1 version or record size");
        }
        if count > MAX_RECORDS {
            return Err("PCK1 record count exceeds limit");
        }
        let expected = count.checked_mul(RECORD_BYTES)
            .and_then(|size| HEADER_BYTES.checked_add(size))
            .ok_or("PCK1 size overflow")?;
        if expected != bytes.len() {
            return Err("PCK1 length does not match record count");
        }
        let mut boxes = Vec::with_capacity(count);
        for row in 0..count {
            let at = HEADER_BYTES + row * RECORD_BYTES;
            let kind = bytes[at];
            if !(PICK_KIND_ITEM..=PICK_KIND_FURNITURE).contains(&kind) {
                return Err("PCK1 contains an unknown object kind");
            }
            let index = u32_at(bytes, at + 1).ok_or("PCK1 index truncated")?;
            let center = [
                f32_at(bytes, at + 5)?,
                f32_at(bytes, at + 9)?,
                f32_at(bytes, at + 13)?,
            ];
            let mut half_axes = [[0.0; 3]; 3];
            for axis in 0..3 {
                for component in 0..3 {
                    half_axes[axis][component] = f32_at(bytes, at + 17 + (axis * 3 + component) * 4)?;
                }
            }
            if center.iter().chain(half_axes.iter().flatten()).any(|v| !v.is_finite())
                || half_axes.iter().any(|axis| length(*axis) <= 1.0e-5)
            {
                return Err("PCK1 contains non-finite or degenerate bounds");
            }
            boxes.push(PickBox { kind, index, center, half_axes });
        }
        Ok(Self { boxes })
    }

    pub fn len(&self) -> usize { self.boxes.len() }
    pub fn is_empty(&self) -> bool { self.boxes.is_empty() }

    /// Return the nearest ray/OBB hit. `direction` need not already be unit length;
    /// the returned distance and max_distance are world units.
    pub fn raycast(&self, origin: [f32; 3], direction: [f32; 3], max_distance: f32) -> Option<PickHit> {
        self.raycast_where(origin, direction, max_distance, |_, _| true)
    }

    /// As `raycast`, but skip boxes whose references are no longer pickable.
    /// The predicate is evaluated without allocating and lets nearer disabled
    /// references leave the ray available to a farther active object.
    pub fn raycast_where<F>(
        &self,
        origin: [f32; 3],
        direction: [f32; 3],
        max_distance: f32,
        mut accept: F,
    ) -> Option<PickHit>
    where
        F: FnMut(u8, u32) -> bool,
    {
        if !max_distance.is_finite() || max_distance < 0.0
            || origin.iter().any(|v| !v.is_finite())
            || direction.iter().any(|v| !v.is_finite())
        {
            return None;
        }
        let dir_len = length(direction);
        if dir_len <= 1.0e-8 { return None; }
        let dir = scale(direction, 1.0 / dir_len);
        let mut best: Option<PickHit> = None;
        for bounds in &self.boxes {
            if !accept(bounds.kind, bounds.index) { continue; }
            let delta = sub(origin, bounds.center);
            let mut near = 0.0f32;
            let mut far = max_distance;
            let mut hit = true;
            for half_axis in bounds.half_axes {
                let extent = length(half_axis);
                let axis = scale(half_axis, 1.0 / extent);
                let o = dot(delta, axis);
                let d = dot(dir, axis);
                if d.abs() <= 1.0e-7 {
                    if o < -extent || o > extent { hit = false; break; }
                    continue;
                }
                let mut t0 = (-extent - o) / d;
                let mut t1 = (extent - o) / d;
                if t0 > t1 { std::mem::swap(&mut t0, &mut t1); }
                near = near.max(t0);
                far = far.min(t1);
                if near > far { hit = false; break; }
            }
            if hit && far >= 0.0 && near <= max_distance {
                let distance = near.max(0.0);
                if best.map_or(true, |current| distance < current.distance) {
                    best = Some(PickHit {
                        kind: bounds.kind,
                        index: bounds.index,
                        distance,
                        point: add(origin, scale(dir, distance)),
                    });
                }
            }
        }
        best
    }
    /// Like `raycast_where`, but lets the caller supply a world-space copy of a
    /// box (used for ACT1 actors whose position and facing change at runtime).
    /// Returning `None` skips that record. No candidate vector is allocated.
    pub fn raycast_map_where<F>(
        &self,
        origin: [f32; 3],
        direction: [f32; 3],
        max_distance: f32,
        mut map: F,
    ) -> Option<PickHit>
    where
        F: FnMut(&PickBox) -> Option<PickBox>,
    {
        if !max_distance.is_finite() || max_distance < 0.0
            || origin.iter().any(|v| !v.is_finite())
            || direction.iter().any(|v| !v.is_finite())
        {
            return None;
        }
        let dir_len = length(direction);
        if dir_len <= 1.0e-8 { return None; }
        let dir = scale(direction, 1.0 / dir_len);
        let mut best: Option<PickHit> = None;
        for source_bounds in &self.boxes {
            let Some(bounds) = map(source_bounds) else { continue };
            let delta = sub(origin, bounds.center);
            let mut near = 0.0f32;
            let mut far = max_distance;
            let mut hit = true;
            for half_axis in bounds.half_axes {
                let extent = length(half_axis);
                let axis = scale(half_axis, 1.0 / extent);
                let o = dot(delta, axis);
                let d = dot(dir, axis);
                if d.abs() <= 1.0e-7 {
                    if o < -extent || o > extent { hit = false; break; }
                    continue;
                }
                let mut t0 = (-extent - o) / d;
                let mut t1 = (extent - o) / d;
                if t0 > t1 { std::mem::swap(&mut t0, &mut t1); }
                near = near.max(t0);
                far = far.min(t1);
                if near > far { hit = false; break; }
            }
            if hit && far >= 0.0 && near <= max_distance {
                let distance = near.max(0.0);
                if best.map_or(true, |current| distance < current.distance) {
                    best = Some(PickHit {
                        kind: bounds.kind,
                        index: bounds.index,
                        distance,
                        point: add(origin, scale(dir, distance)),
                    });
                }
            }
        }
        best
    }
}

/// Loads a cell's sidecar once per cell transition. A present but malformed file
/// deliberately suppresses the legacy cone picker: fallback is only for absence.
#[derive(Default)]
pub struct PickCache {
    cell_name: String,
    actor_cells: Vec<(String, usize)>,
    present: bool,
    table: Option<PickTable>,
    activators: Vec<Activator>,
    ref_positions: std::collections::HashMap<u32, [f32; 4]>,
    /// c-309: outdoors, the doors of the 3x3 ring around the feet (in ring order); door pick rows
    /// are rebased into this list. Empty indoors (the cell's own doors are used).
    ring_doors: Vec<cells::Door>,
    ring: bool,
    /// c-314: (cell, item offset, container offset) of the ring loot; empty = the cell's own rows.
    loot: Vec<(String, usize, usize)>,
}

impl PickCache {
    /// Load static picks for the current cell, then merge ACTOR rows from the
    /// exact ordered list used to build `cell_npcs`. Each offset rebases a
    /// cell-local NPC index into the concatenated runtime target vector.
    /// c-309: outdoors (a ring of cells) door rows also come from every ring cell, and an unreadable
    /// neighbour no longer drops every target.
    pub fn load_for_cells(
        &mut self,
        directory: &Path,
        cell_name: &str,
        actor_cells: &[(String, usize)],
        loot: &[(String, usize, usize)],
    ) -> Option<String> {
        if self.cell_name == cell_name && self.actor_cells.as_slice() == actor_cells && self.loot.as_slice() == loot { return None; }
        self.loot.clear();
        self.loot.extend_from_slice(loot);
        self.cell_name.clear();
        self.cell_name.push_str(cell_name);
        self.actor_cells.clear();
        self.actor_cells.extend_from_slice(actor_cells);
        self.table = None;
        self.present = false;
        self.ring_doors.clear();
        self.ring = actor_cells.len() > 1 || actor_cells.first().map_or(false, |(name, _)| name != cell_name);
        let dir = directory.to_string_lossy();
        // c-314: outdoors the activators of the ring (rebased like doors), indoors the cell's own.
        let (primary_rows, primary_acti, primary_furn) = if self.ring { (Vec::new(), 0, 0) } else { read_cell_activators(&dir, cell_name) };
        self.activators = primary_rows;
        // c-367: reference positions of the primary cell and every ring cell.
        self.ref_positions.clear();
        for name in std::iter::once(cell_name).chain(actor_cells.iter().map(|(n, _)| n.as_str())) {
            if let Ok(text) = cells::read_string(&cells::cell_dir(&dir, name).join(format!("{name}.refs"))) {
                for line in text.lines().filter(|l| !l.starts_with('#')) {
                    let f: Vec<&str> = line.split(' ').collect();
                    let num = |i: usize| f.get(i).and_then(|s| s.parse::<f32>().ok());
                    if let (Some(id), Some(x), Some(y), Some(z), Some(r)) = (f.first().and_then(|s| u32::from_str_radix(s, 16).ok()), num(1), num(2), num(3), num(4)) { self.ref_positions.insert(id, [x, y, z, r]); }
                }
            }
        }

        let mut merged = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let primary_path = cells::cell_dir(&dir, cell_name).join(format!("{cell_name}.pick"));
        match read_pick_file(&primary_path) {
            Ok(Some(table)) => {
                self.present = true;
                let ring = self.ring;
                let ring_loot = !loot.is_empty();
                merged.extend(table.boxes.into_iter().filter(|bounds| bounds.kind != PICK_KIND_ACTOR
                    && !(ring && (bounds.kind == PICK_KIND_DOOR || bounds.kind == PICK_KIND_ACTIVATOR || bounds.kind == PICK_KIND_TERMINAL || bounds.kind == PICK_KIND_FURNITURE))
                    && !(ring_loot && (bounds.kind == PICK_KIND_ITEM || bounds.kind == PICK_KIND_CONTAINER)))
                    .map(|mut bounds| { if bounds.kind == PICK_KIND_TERMINAL { bounds.kind = PICK_KIND_ACTIVATOR; bounds.index += primary_acti as u32; } else if bounds.kind == PICK_KIND_FURNITURE { bounds.kind = PICK_KIND_ACTIVATOR; bounds.index += primary_furn as u32; } bounds }));
            }
            Ok(None) => {}
            Err(error) => { self.present = true; errors.push(error); }
        }

        for (actor_cell, offset) in actor_cells {
            let path = cells::cell_dir(&dir, actor_cell).join(format!("{actor_cell}.pick"));
            let door_offset = self.ring_doors.len();
            let activator_offset = self.activators.len();
            let mut acti_count = 0;
            let mut furn_start = 0;
            if self.ring {
                let (rows, count, furn) = read_cell_activators(&dir, actor_cell);
                self.activators.extend(rows);
                acti_count = count;
                furn_start = furn;
            }
            if self.ring {
                if let Ok(text) = cells::read_string(&cells::cell_dir(&dir, actor_cell).join(format!("{actor_cell}.doors"))) {
                    self.ring_doors.extend(cells::parse_doors(&text, &mut |_| {}));
                }
            }
            match read_pick_file(&path) {
                Ok(Some(table)) => {
                    self.present = true;
                    if let Err(error) = append_rebased_actors(&mut merged, &table, *offset) {
                        errors.push(format!("pick sidecar {}: {error}", path.display()));
                    }
                    if let Some((_, item_offset, container_offset)) = loot.iter().find(|(name, _, _)| name == actor_cell) {
                        for bounds in table.boxes.iter().filter(|bounds| bounds.kind == PICK_KIND_ITEM || bounds.kind == PICK_KIND_CONTAINER) {
                            let mut rebased = *bounds;
                            rebased.index += if bounds.kind == PICK_KIND_ITEM { *item_offset } else { *container_offset } as u32;
                            merged.push(rebased);
                        }
                    }
                    if self.ring {
                        for bounds in table.boxes.iter().filter(|bounds| bounds.kind == PICK_KIND_DOOR) {
                            let mut rebased = *bounds;
                            rebased.index += door_offset as u32;
                            if (rebased.index as usize) < self.ring_doors.len() { merged.push(rebased); }
                        }
                        for bounds in table.boxes.iter().filter(|bounds| bounds.kind == PICK_KIND_ACTIVATOR || bounds.kind == PICK_KIND_TERMINAL || bounds.kind == PICK_KIND_FURNITURE) {
                            let mut rebased = *bounds;
                            rebased.index += activator_offset as u32;
                            if bounds.kind == PICK_KIND_TERMINAL { rebased.kind = PICK_KIND_ACTIVATOR; rebased.index += acti_count as u32; }
                            if bounds.kind == PICK_KIND_FURNITURE { rebased.kind = PICK_KIND_ACTIVATOR; rebased.index += furn_start as u32; }
                            if (rebased.index as usize) < self.activators.len() { merged.push(rebased); }
                        }
                    }
                }
                Ok(None) => {}
                Err(error) => { self.present = true; errors.push(error); }
            }
        }

        self.table = Some(PickTable { boxes: merged });
        if errors.is_empty() { None } else { Some(errors.join("; ")) }
    }

    /// c-309: Some(doors of the ring) outdoors, None indoors.
    pub fn ring_doors(&self) -> Option<&[cells::Door]> { self.ring.then_some(self.ring_doors.as_slice()) }

    pub fn table(&self) -> Option<&PickTable> { self.table.as_ref() }
    pub fn activators(&self) -> &[Activator] { &self.activators }
    /// c-367: placed reference positions (`.refs`) of the loaded cell(s): form id → [x, y, z, rot_z].
    pub fn ref_positions(&self) -> &std::collections::HashMap<u32, [f32; 4]> { &self.ref_positions }
    pub fn is_present(&self) -> bool { self.present }
}

fn read_pick_file(path: &Path) -> Result<Option<PickTable>, String> {
    match cells::read_file(path) {
        Ok(bytes) => PickTable::parse(&bytes)
            .map(Some)
            .map_err(|error| format!("pick sidecar {}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("reading pick sidecar {}: {error}", path.display())),
    }
}

fn append_rebased_actors(
    output: &mut Vec<PickBox>,
    table: &PickTable,
    offset: usize,
) -> Result<(), &'static str> {
    let offset = u32::try_from(offset).map_err(|_| "actor target offset exceeds u32")?;
    for bounds in &table.boxes {
        if bounds.kind != PICK_KIND_ACTOR { continue; }
        let mut rebased = *bounds;
        rebased.index = rebased.index.checked_add(offset).ok_or("actor target index overflow")?;
        output.push(rebased);
    }
    Ok(())
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at.checked_add(2)?)?.try_into().ok()?))
}
fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}
fn f32_at(bytes: &[u8], at: usize) -> Result<f32, &'static str> {
    let value = f32::from_bits(u32_at(bytes, at).ok_or("PCK1 float truncated")?);
    if value.is_finite() { Ok(value) } else { Err("PCK1 float is not finite") }
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 { a[0] * b[0] + a[1] * b[1] + a[2] * b[2] }
fn length(v: [f32; 3]) -> f32 { dot(v, v).sqrt() }
fn scale(v: [f32; 3], s: f32) -> [f32; 3] { [v[0] * s, v[1] * s, v[2] * s] }
fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] { [a[0] + b[0], a[1] + b[1], a[2] + b[2]] }
fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] { [a[0] - b[0], a[1] - b[1], a[2] - b[2]] }

/// Move an actor's baked world-space OBB from its ACT1 initial transform to
/// its current transform. ACT1's renderer uses Rx(-x) * Ry(-y) * Rz(-z),
/// matching fnv-bake's default `--euler xyz` convention.
pub fn transform_actor_box(
    bounds: PickBox,
    initial_position: [f32; 3],
    current_position: [f32; 3],
    initial_rotation: [f32; 3],
    current_rotation: [f32; 3],
) -> Option<PickBox> {
    if initial_position.iter().chain(current_position.iter())
        .chain(initial_rotation.iter()).chain(current_rotation.iter())
        .any(|value| !value.is_finite())
    {
        return None;
    }
    let initial = actor_rotation_matrix(initial_rotation);
    let current = actor_rotation_matrix(current_rotation);
    let relative = matrix_mul(current, matrix_transpose(initial));
    let local_center = sub(bounds.center, initial_position);
    let offset = matrix_vector(relative, local_center);
    let center = add(current_position, offset);
    let half_axes = [
        matrix_vector(relative, bounds.half_axes[0]),
        matrix_vector(relative, bounds.half_axes[1]),
        matrix_vector(relative, bounds.half_axes[2]),
    ];
    if center.iter().chain(half_axes.iter().flatten()).any(|value| !value.is_finite()) {
        return None;
    }
    Some(PickBox { center, half_axes, ..bounds })
}

fn actor_rotation_matrix(rotation: [f32; 3]) -> [[f32; 3]; 3] {
    let (x, y, z) = (-rotation[0], -rotation[1], -rotation[2]);
    let (cx, sx) = (x.cos(), x.sin());
    let (cy, sy) = (y.cos(), y.sin());
    let (cz, sz) = (z.cos(), z.sin());
    let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
    let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
    matrix_mul(matrix_mul(rx, ry), rz)
}

fn matrix_mul(a: [[f32; 3]; 3], b: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for row in 0..3 {
        for column in 0..3 {
            out[row][column] = a[row][0] * b[0][column]
                + a[row][1] * b[1][column]
                + a[row][2] * b[2][column];
        }
    }
    out
}

fn matrix_transpose(matrix: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    [
        [matrix[0][0], matrix[1][0], matrix[2][0]],
        [matrix[0][1], matrix[1][1], matrix[2][1]],
        [matrix[0][2], matrix[1][2], matrix[2][2]],
    ]
}

fn matrix_vector(matrix: [[f32; 3]; 3], vector: [f32; 3]) -> [f32; 3] {
    [dot(matrix[0], vector), dot(matrix[1], vector), dot(matrix[2], vector)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(records: &[PickBox]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"PCK1");
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&(RECORD_BYTES as u16).to_le_bytes());
        out.extend_from_slice(&(records.len() as u32).to_le_bytes());
        for record in records {
            out.push(record.kind);
            out.extend_from_slice(&record.index.to_le_bytes());
            for value in record.center { out.extend_from_slice(&value.to_le_bytes()); }
            for axis in record.half_axes {
                for value in axis { out.extend_from_slice(&value.to_le_bytes()); }
            }
        }
        out
    }

    #[test]
    fn ray_hits_a_rotated_box_off_centre() {
        let table = PickTable::parse(&fixture(&[PickBox {
            kind: PICK_KIND_ITEM,
            index: 7,
            center: [5.0, 0.0, 0.0],
            half_axes: [
                [1.4142135, 1.4142135, 0.0],
                [-1.0606601, 1.0606601, 0.0],
                [0.0, 0.0, 1.0],
            ],
        }])).unwrap();
        let hit = table.raycast([0.0, 1.2, 0.0], [1.0, 0.0, 0.0], 150.0).unwrap();
        assert_eq!(hit.index, 7);
        assert!(hit.distance > 0.0 && hit.distance < 10.0);
    }

    #[test]
    fn nearer_box_wins() {
        let table = PickTable::parse(&fixture(&[
            PickBox { kind: PICK_KIND_CONTAINER, index: 9, center: [8.0, 0.0, 0.0], half_axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] },
            PickBox { kind: PICK_KIND_DOOR, index: 3, center: [4.0, 0.0, 0.0], half_axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] },
        ])).unwrap();
        let hit = table.raycast([0.0; 3], [1.0, 0.0, 0.0], 150.0).unwrap();
        assert_eq!(hit.kind, PICK_KIND_DOOR);
        assert_eq!(hit.index, 3);
    }

    #[test]
    fn misses_a_box_beyond_the_pick_length() {
        let table = PickTable::parse(&fixture(&[PickBox {
            kind: PICK_KIND_ACTOR,
            index: 1,
            center: [200.0, 0.0, 0.0],
            half_axes: [[5.0, 0.0, 0.0], [0.0, 5.0, 0.0], [0.0, 0.0, 5.0]],
        }])).unwrap();
        assert!(table.raycast([0.0; 3], [1.0, 0.0, 0.0], 150.0).is_none());
    }

    #[test]
    fn empty_table_is_a_valid_sidecar() {
        let bytes = fixture(&[]);
        let table = PickTable::parse(&bytes).unwrap();
        assert!(table.is_empty());
        assert!(table.raycast([0.0; 3], [1.0, 0.0, 0.0], 150.0).is_none());
    }

    #[test]
    fn filtered_near_box_does_not_hide_a_farther_active_box() {
        let table = PickTable::parse(&fixture(&[
            PickBox { kind: PICK_KIND_ITEM, index: 1, center: [4.0, 0.0, 0.0], half_axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] },
            PickBox { kind: PICK_KIND_ITEM, index: 2, center: [8.0, 0.0, 0.0], half_axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] },
        ])).unwrap();
        let hit = table.raycast_where([0.0; 3], [1.0, 0.0, 0.0], 150.0, |_, index| index != 1).unwrap();
        assert_eq!(hit.index, 2);
    }

    #[test]
    fn actor_indices_from_neighbour_cells_are_rebased_in_ring_order() {
        let first = PickTable { boxes: vec![PickBox {
            kind: PICK_KIND_ACTOR, index: 0, center: [1.0, 0.0, 0.0],
            half_axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        }] };
        let next = PickTable { boxes: vec![PickBox {
            kind: PICK_KIND_ACTOR, index: 2, center: [2.0, 0.0, 0.0],
            half_axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        }] };
        let mut merged = Vec::new();
        append_rebased_actors(&mut merged, &first, 0).unwrap();
        append_rebased_actors(&mut merged, &next, 3).unwrap();
        assert_eq!(merged.iter().map(|bounds| bounds.index).collect::<Vec<_>>(), vec![0, 5]);
    }

    #[test]
    fn actor_box_tracks_translation_and_runtime_facing() {
        let original = PickBox {
            kind: PICK_KIND_ACTOR,
            index: 4,
            center: [3.0, 0.0, 0.0],
            half_axes: [[1.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 3.0]],
        };
        let moved = transform_actor_box(
            original,
            [0.0; 3],
            [10.0, 0.0, 0.0],
            [0.0; 3],
            [0.0, 0.0, core::f32::consts::FRAC_PI_2],
        ).unwrap();
        assert!((moved.center[0] - 10.0).abs() < 1.0e-5);
        assert!((moved.center[1] + 3.0).abs() < 1.0e-5);
        assert!(moved.half_axes[0][0].abs() < 1.0e-5);
        assert!((moved.half_axes[0][1] + 1.0).abs() < 1.0e-5);
    }
}
