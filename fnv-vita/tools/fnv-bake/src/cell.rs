//! CELL / REFR collection helpers.

use esm::{flags, sig, FormId, FourCC, Plugin};

#[derive(Clone)]
pub struct RefInstance {
    pub form_id: FormId,
    pub base_fid: FormId,
    pub base_kind: String,
    pub base_eid: String,
    pub modl: String,
    pub pos: [f32; 3],
    pub rot: [f32; 3], // radians
    pub scale: f32,
    /// XLRM: placed room-marker REFR FormID; None means the source has no link.
    pub room_id: Option<u32>,
}

#[derive(Clone)]
pub struct LightInstance {
    pub pos: [f32; 3],
    pub radius: f32,
    pub color: [u8; 4],
    pub falloff: f32,
    pub flags: u32,
}
#[derive(Clone, Copy)]
pub struct IdleMarkerInstance {
    pub form_id: FormId,
    pub base_fid: FormId,
    pub pos: [f32; 3],
    pub yaw: f32,
}
#[derive(Clone, Debug)]
pub struct RoomInstance {
    pub form_id: u32,
    pub linked_rooms_count: u16,
    pub pos: [f32; 3],
    pub rot: [f32; 3],
    /// XPRM X/Y/Z Bound values are stored verbatim (the schema does not say
    /// whether a particular consumer treats them as half-extents).
    pub bounds: [f32; 3],
}
#[derive(Clone, Debug)]
pub struct PortalInstance {
    pub form_id: u32,
    pub room_ids: Vec<u32>,
    pub width: f32,
    pub height: f32,
    pub ref_pos: [f32; 3],
    pub ref_rot: [f32; 3],
    pub local_pos: [f32; 3],
    /// XPTL quaternion components retained in record order (interpretation provisional).
    pub local_rot: [f32; 4],
}
impl PortalInstance {
    /// Calculate the four corners using XPTL as a REFR-local frame.
    /// Width/height span local X/Y; the portal plane is local XY.
    pub fn quad(&self, euler_mode: &str) -> [[f32; 3]; 4] {
        let parent = euler_matrix(self.ref_rot, euler_mode);
        let local = quat_matrix(self.local_rot);
        let world_rot = mul_mat3(parent, local);
        let offset = mul_vec3(parent, self.local_pos);
        let center = [
            self.ref_pos[0] + offset[0],
            self.ref_pos[1] + offset[1],
            self.ref_pos[2] + offset[2],
        ];
        let half_w = self.width * 0.5;
        let half_h = self.height * 0.5;
        let local_corners = [
            [-half_w, -half_h, 0.0],
            [ half_w, -half_h, 0.0],
            [ half_w,  half_h, 0.0],
            [-half_w,  half_h, 0.0],
        ];
        let mut out = [[0.0; 3]; 4];
        for i in 0..4 {
            let p = mul_vec3(world_rot, local_corners[i]);
            out[i] = [center[0] + p[0], center[1] + p[1], center[2] + p[2]];
        }
        out
    }
}
pub const UNASSIGNED_ROOM: u32 = u32::MAX;
pub struct CellData {
    pub editor_id: String,
    pub form_id: FormId,
    pub ambient: [u8; 4],
    pub directional: [u8; 4],
    pub refs: Vec<RefInstance>,
    pub lights: Vec<LightInstance>,
    pub idle_markers: Vec<IdleMarkerInstance>,
    pub rooms: Vec<RoomInstance>,
    pub portals: Vec<PortalInstance>,
    pub skipped: Vec<(String, String)>, // form_id / reason
}
pub fn load_cell(plugin: &Plugin, editor_id: &str) -> Result<CellData, String> {
    let entry = plugin
        .find_by_editor_id(editor_id, Some(sig::CELL))
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("CELL {editor_id} not found"))?;
    let rec = plugin.record(entry).map_err(|e| e.to_string())?;
    let fid = entry.header.form_id;

    let mut ambient = [0u8; 4];
    let mut directional = [0u8; 4];
    if let Some(xcll) = rec.get(FourCC::new(b"XCLL")) {
        if xcll.data.len() >= 8 {
            ambient.copy_from_slice(&xcll.data[0..4]);
            directional.copy_from_slice(&xcll.data[4..8]);
        }
    }

    let mut refs = Vec::new();
    let mut lights = Vec::new();
    let mut idle_markers = Vec::new();
    let mut rooms = Vec::new();
    let mut portals = Vec::new();
    let mut skipped = Vec::new();
    for ent in plugin.records() {
        if ent.cell != Some(fid) {
            continue;
        }
        let kind = format!("{}", ent.header.kind);
        if kind != "REFR" {
            continue;
        }
        if ent.header.flags & flags::DELETED != 0 {
            skipped.push((format!("{:08X}", ent.header.form_id.0), "deleted".into()));
            continue;
        }
        if ent.header.flags & flags::INITIALLY_DISABLED != 0 {
            skipped.push((format!("{:08X}", ent.header.form_id.0), "disabled".into()));
            continue;
        }
        let rrec = match plugin.record(ent) {
            Ok(r) => r,
            Err(_) => continue,
        };
        let base_fid = rrec
            .get(sig::NAME)
            .and_then(|s| {
                if s.data.len() >= 4 {
                    Some(FormId(u32::from_le_bytes([
                        s.data[0], s.data[1], s.data[2], s.data[3],
                    ])))
                } else {
                    None
                }
            })
            .unwrap_or(FormId(0));

        let (base_kind, base_eid, modl, is_light, light_data) =
            resolve_base(plugin, base_fid);
        let (pos, rot) = parse_data(&rrec);
        // FNV REFR room/portal data is independent of the referenced base's
        // render model. Collect these marker records before the generic
        // marker/no-MODL filters below.
        if let Some(xrmr) = rrec.get(FourCC::new(b"XRMR")) {
            let xprm = rrec.get(FourCC::new(b"XPRM")).map(|s| s.data.as_slice()).unwrap_or(&[]);
            let data = rrec.get(FourCC::new(b"DATA")).map(|s| s.data.as_slice()).unwrap_or(&[]);
            match parse_room_marker(ent.header.form_id.0, &xrmr.data, xprm, data) {
                Ok(room) => rooms.push(room),
                Err(reason) => skipped.push((format!("{:08X}", ent.header.form_id.0), reason)),
            }
            continue;
        }
        if let Some(xpod) = rrec.get(FourCC::new(b"XPOD")) {
            let xptl = rrec.get(FourCC::new(b"XPTL")).map(|s| s.data.as_slice()).unwrap_or(&[]);
            let xprm = rrec.get(FourCC::new(b"XPRM")).map(|s| s.data.as_slice()).unwrap_or(&[]);
            let data = rrec.get(FourCC::new(b"DATA")).map(|s| s.data.as_slice()).unwrap_or(&[]);
            match parse_portal_marker(ent.header.form_id.0, &xpod.data, xptl, xprm, data) {
                Ok(portal) => portals.push(portal),
                Err(reason) => skipped.push((format!("{:08X}", ent.header.form_id.0), reason)),
            }
            continue;
        }
        let room_id = rrec.get(FourCC::new(b"XLRM"))
            .and_then(|s| parse_linked_room(&s.data));
        if base_kind == "IDLM" {
            let valid_data = rrec.get(FourCC::new(b"DATA"))
                .map(|s| s.data.len() >= 24)
                .unwrap_or(false);
            if valid_data && pos.iter().chain(rot.iter()).all(|v| v.is_finite()) {
                idle_markers.push(IdleMarkerInstance {
                    form_id: ent.header.form_id,
                    base_fid,
                    pos,
                    yaw: rot[2],
                });
            } else {
                skipped.push((
                    format!("{:08X}", ent.header.form_id.0),
                    "invalid IDLM REFR DATA".into(),
                ));
            }
            continue;
        }
        if base_eid.to_lowercase().contains("marker") {
            skipped.push((
                format!("{:08X}", ent.header.form_id.0),
                format!("marker base {base_eid}"),
            ));
            continue;
        }
        let scale = rrec
            .get(FourCC::new(b"XSCL"))
            .and_then(|s| {
                if s.data.len() >= 4 {
                    Some(f32::from_bits(u32::from_le_bytes([
                        s.data[0], s.data[1], s.data[2], s.data[3],
                    ])))
                } else {
                    None
                }
            })
            .unwrap_or(1.0);

        // radius override
        let mut radius_override: Option<f32> = None;
        if let Some(xrds) = rrec.get(FourCC::new(b"XRDS")) {
            if xrds.data.len() >= 4 {
                radius_override = Some(f32::from_bits(u32::from_le_bytes([
                    xrds.data[0],
                    xrds.data[1],
                    xrds.data[2],
                    xrds.data[3],
                ])));
            }
        }

        if is_light {
            if let Some((radius, color, flags, falloff)) = light_data {
                // XRDS on FNV light refs is not a radius (values like -111, 27): ignored until verified (round 7)
                let _ = radius_override;
                let r = radius;
                lights.push(LightInstance {
                    pos,
                    radius: r,
                    color,
                    falloff,
                    flags,
                });
            }
        }

        let allowed = [
            "STAT", "MSTT", "FURN", "DOOR", "CONT", "ACTI", "MISC", "BOOK", "ALCH", "AMMO",
            "ARMO", "WEAP", "KEYM", "NOTE", "TACT", "IDLM", "LIGH",
        ];
        if !allowed.iter().any(|&a| a == base_kind) {
            skipped.push((
                format!("{:08X}", ent.header.form_id.0),
                format!("base kind {base_kind}"),
            ));
            continue;
        }
        if modl.is_empty() {
            skipped.push((
                format!("{:08X}", ent.header.form_id.0),
                format!("no MODL (base {})", base_kind),
            ));
            continue;
        }

        refs.push(RefInstance {
            form_id: ent.header.form_id,
            base_fid,
            base_kind,
            base_eid,
            modl,
            pos,
            rot,
            scale,
            room_id,
        });
    }

    Ok(CellData {
        editor_id: editor_id.into(),
        form_id: fid,
        ambient,
        directional,
        refs,
        lights,
        idle_markers,
        rooms,
        portals,
        skipped,
    })
}
fn read_u32_at(data: &[u8], at: usize) -> Option<u32> {
    let b = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}
fn read_f32_at(data: &[u8], at: usize) -> Option<f32> {
    read_u32_at(data, at).map(f32::from_bits)
}
fn parse_linked_room(data: &[u8]) -> Option<u32> {
    read_u32_at(data, 0).filter(|id| *id != 0)
}
fn read_ref_transform(data: &[u8]) -> Result<([f32; 3], [f32; 3]), String> {
    if data.len() < 24 { return Err("REFR DATA shorter than 24 bytes".into()); }
    let pos = [read_f32_at(data, 0).unwrap(), read_f32_at(data, 4).unwrap(), read_f32_at(data, 8).unwrap()];
    let rot = [read_f32_at(data, 12).unwrap(), read_f32_at(data, 16).unwrap(), read_f32_at(data, 20).unwrap()];
    if pos.iter().chain(rot.iter()).any(|v| !v.is_finite()) {
        return Err("non-finite REFR DATA".into());
    }
    Ok((pos, rot))
}
fn parse_room_marker(form_id: u32, xrmr: &[u8], xprm: &[u8], data: &[u8]) -> Result<RoomInstance, String> {
    if form_id == 0 { return Err("room marker has zero FormID".into()); }
    if xrmr.len() < 4 { return Err("XRMR shorter than 4 bytes".into()); }
    if xprm.len() < 32 { return Err("room XPRM shorter than 32 bytes".into()); }
    if read_u32_at(xprm, 28) != Some(1) { return Err("room XPRM primitive type is not Box (1)".into()); }
    let bounds = [read_f32_at(xprm, 0).unwrap(), read_f32_at(xprm, 4).unwrap(), read_f32_at(xprm, 8).unwrap()];
    if bounds.iter().any(|v| !v.is_finite() || *v <= 0.0) { return Err("room XPRM has invalid bounds".into()); }
    let (pos, rot) = read_ref_transform(data)?;
    Ok(RoomInstance {
        form_id,
        linked_rooms_count: u16::from_le_bytes([xrmr[0], xrmr[1]]),
        pos,
        rot,
        bounds,
    })
}
fn parse_portal_marker(form_id: u32, xpod: &[u8], xptl: &[u8], xprm: &[u8], data: &[u8]) -> Result<PortalInstance, String> {
    if form_id == 0 { return Err("portal marker has zero FormID".into()); }
    if xpod.len() < 8 || xpod.len() % 4 != 0 { return Err("XPOD must contain at least two FormIDs".into()); }
    if xpod.len() / 4 > u16::MAX as usize { return Err("XPOD room list exceeds u16 count".into()); }
    if xptl.len() < 36 { return Err("XPTL shorter than 36 bytes".into()); }
    if xprm.len() < 32 || read_u32_at(xprm, 28) != Some(3) {
        return Err("portal XPRM primitive type is not Portal Box (3)".into());
    }
    let mut room_ids = Vec::with_capacity(xpod.len() / 4);
    for at in (0..xpod.len()).step_by(4) {
        let id = read_u32_at(xpod, at).unwrap();
        if id != 0 { room_ids.push(id); }
    }
    if room_ids.len() < 2 { return Err("XPOD does not link two non-null rooms".into()); }
    let width = read_f32_at(xptl, 0).unwrap();
    let height = read_f32_at(xptl, 4).unwrap();
    let local_pos = [read_f32_at(xptl, 8).unwrap(), read_f32_at(xptl, 12).unwrap(), read_f32_at(xptl, 16).unwrap()];
    let local_rot = [read_f32_at(xptl, 20).unwrap(), read_f32_at(xptl, 24).unwrap(), read_f32_at(xptl, 28).unwrap(), read_f32_at(xptl, 32).unwrap()];
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0
        || local_pos.iter().chain(local_rot.iter()).any(|v| !v.is_finite()) {
        return Err("XPTL contains invalid dimensions or transform".into());
    }
    let qlen = local_rot.iter().map(|v| v * v).sum::<f32>().sqrt();
    if qlen < 1.0e-6 { return Err("XPTL quaternion is zero".into()); }
    let (ref_pos, ref_rot) = read_ref_transform(data)?;
    Ok(PortalInstance { form_id, room_ids, width, height, ref_pos, ref_rot, local_pos, local_rot })
}
fn mul_mat3(a: [[f32; 3]; 3], b: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for i in 0..3 { for j in 0..3 { for k in 0..3 { out[i][j] += a[i][k] * b[k][j]; } } }
    out
}
fn mul_vec3(m: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [m[0][0]*v[0] + m[0][1]*v[1] + m[0][2]*v[2],
     m[1][0]*v[0] + m[1][1]*v[1] + m[1][2]*v[2],
     m[2][0]*v[0] + m[2][1]*v[1] + m[2][2]*v[2]]
}
fn quat_matrix(q: [f32; 4]) -> [[f32; 3]; 3] {
    let len = q.iter().map(|v| v * v).sum::<f32>().sqrt().max(1.0e-8);
    let (x, y, z, w) = (q[0]/len, q[1]/len, q[2]/len, q[3]/len);
    [[1.0-2.0*(y*y+z*z), 2.0*(x*y-z*w), 2.0*(x*z+y*w)],
     [2.0*(x*y+z*w), 1.0-2.0*(x*x+z*z), 2.0*(y*z-x*w)],
     [2.0*(x*z-y*w), 2.0*(y*z+x*w), 1.0-2.0*(x*x+y*y)]]
}
const RPT1_HEADER_SIZE: usize = 20;
const RPT1_ROOM_ROW_SIZE: usize = 44;
const MAX_RPT1_ROWS: usize = 262_144;
/// RPT1 v1: room rows, variable-length portal rows (quad + linked room IDs),
/// then one u32 room FormID per VPAK chunk in `Pak.chunks` order.
pub fn encode_room_portal_table(rooms: &[RoomInstance], portals: &[PortalInstance], chunk_rooms: &[u32], euler_mode: &str) -> Result<Vec<u8>, String> {
    if rooms.len() > MAX_RPT1_ROWS || portals.len() > MAX_RPT1_ROWS || chunk_rooms.len() > u32::MAX as usize {
        return Err("RPT1 row count exceeds limit".into());
    }
    let mut rooms: Vec<&RoomInstance> = rooms.iter().collect();
    let mut portals: Vec<&PortalInstance> = portals.iter().collect();
    rooms.sort_by_key(|r| r.form_id);
    portals.sort_by_key(|p| p.form_id);
    let mut out = Vec::new();
    out.extend_from_slice(b"RPT1");
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(RPT1_HEADER_SIZE as u16).to_le_bytes());
    out.extend_from_slice(&(rooms.len() as u32).to_le_bytes());
    out.extend_from_slice(&(portals.len() as u32).to_le_bytes());
    out.extend_from_slice(&(chunk_rooms.len() as u32).to_le_bytes());
    let mut previous = 0u32;
    for room in rooms {
        if room.form_id == 0 || room.form_id <= previous { return Err("RPT1 duplicate/zero room FormID".into()); }
        if room.pos.iter().chain(room.rot.iter()).chain(room.bounds.iter()).any(|v| !v.is_finite()) {
            return Err("RPT1 room contains non-finite data".into());
        }
        previous = room.form_id;
        out.extend_from_slice(&room.form_id.to_le_bytes());
        out.extend_from_slice(&room.linked_rooms_count.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        for v in room.pos.iter().chain(room.rot.iter()).chain(room.bounds.iter()) { out.extend_from_slice(&v.to_bits().to_le_bytes()); }
    }
    previous = 0;
    for portal in portals {
        if portal.form_id == 0 || portal.form_id <= previous { return Err("RPT1 duplicate/zero portal FormID".into()); }
        if portal.room_ids.len() < 2 || portal.room_ids.len() > u16::MAX as usize { return Err("RPT1 portal room count outside 2..=65535".into()); }
        previous = portal.form_id;
        out.extend_from_slice(&portal.form_id.to_le_bytes());
        out.extend_from_slice(&(portal.room_ids.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&portal.width.to_bits().to_le_bytes());
        out.extend_from_slice(&portal.height.to_bits().to_le_bytes());
        for corner in portal.quad(euler_mode) { for v in corner { out.extend_from_slice(&v.to_bits().to_le_bytes()); } }
        for room_id in &portal.room_ids { out.extend_from_slice(&room_id.to_le_bytes()); }
    }
    for room_id in chunk_rooms { out.extend_from_slice(&room_id.to_le_bytes()); }
    Ok(out)
}

const IDM1_HEADER_SIZE: usize = 12;
const IDM1_ROW_SIZE: usize = 24;
const MAX_IDLE_MARKERS: usize = 262_144;

/// Encode placed IDLM references separately from renderable REFR geometry.
/// Rows are sorted by placed-reference FormID for stable, allocation-free lookup.
pub fn encode_idle_markers(markers: &[IdleMarkerInstance]) -> Result<Vec<u8>, String> {
    if markers.len() > MAX_IDLE_MARKERS {
        return Err("IDM1 marker count exceeds limit".into());
    }
    let mut ordered: Vec<&IdleMarkerInstance> = markers.iter().collect();
    ordered.sort_by_key(|marker| marker.form_id.0);
    let row_bytes = ordered.len().checked_mul(IDM1_ROW_SIZE)
        .ok_or_else(|| "IDM1 size overflow".to_string())?;
    let total = IDM1_HEADER_SIZE.checked_add(row_bytes)
        .ok_or_else(|| "IDM1 size overflow".to_string())?;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"IDM1");
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(IDM1_HEADER_SIZE as u16).to_le_bytes());
    out.extend_from_slice(&(ordered.len() as u32).to_le_bytes());
    let mut previous = 0u32;
    for marker in ordered {
        let reference_id = marker.form_id.0;
        let base_id = marker.base_fid.0;
        if reference_id == 0 || base_id == 0 || reference_id <= previous {
            return Err("IDM1 has a zero or duplicate reference/base FormID".into());
        }
        if marker.pos.iter().any(|v| !v.is_finite()) || !marker.yaw.is_finite() {
            return Err("IDM1 contains a non-finite transform".into());
        }
        previous = reference_id;
        out.extend_from_slice(&reference_id.to_le_bytes());
        out.extend_from_slice(&base_id.to_le_bytes());
        for value in marker.pos {
            out.extend_from_slice(&value.to_bits().to_le_bytes());
        }
        out.extend_from_slice(&marker.yaw.to_bits().to_le_bytes());
    }
    Ok(out)
}

fn resolve_base(
    plugin: &Plugin,
    fid: FormId,
) -> (String, String, String, bool, Option<(f32, [u8; 4], u32, f32)>) {
    let Some(ent) = plugin.get(fid) else {
        return ("?".into(), String::new(), String::new(), false, None);
    };
    let kind = format!("{}", ent.header.kind);
    let eid = plugin
        .editor_id_of(ent)
        .ok()
        .flatten()
        .unwrap_or_default();
    let rec = match plugin.record(ent) {
        Ok(r) => r,
        Err(_) => return (kind, eid, String::new(), false, None),
    };
    let modl = rec
        .get(sig::MODL)
        .map(|s| s.zstring())
        .filter(|s| !s.is_empty())
        .unwrap_or_default();

    let is_light = kind == "LIGH";
    let light_data = if is_light {
        rec.get(FourCC::new(b"DATA")).and_then(|s| {
            // time i32 · radius u32 · color RGBA · flags u32 · falloff f32  (≥20 bytes)
            if s.data.len() < 20 {
                return None;
            }
            let radius = u32::from_le_bytes([s.data[4], s.data[5], s.data[6], s.data[7]]) as f32;
            let color = [s.data[8], s.data[9], s.data[10], s.data[11]];
            let flags = u32::from_le_bytes([s.data[12], s.data[13], s.data[14], s.data[15]]);
            let falloff =
                f32::from_bits(u32::from_le_bytes([s.data[16], s.data[17], s.data[18], s.data[19]]));
            Some((radius, color, flags, falloff))
        })
    } else {
        None
    };
    (kind, eid, modl, is_light, light_data)
}

fn parse_data(rec: &esm::Record) -> ([f32; 3], [f32; 3]) {
    rec.get(FourCC::new(b"DATA"))
        .and_then(|s| {
            if s.data.len() >= 24 {
                let p = |o: usize| {
                    f32::from_bits(u32::from_le_bytes([
                        s.data[o],
                        s.data[o + 1],
                        s.data[o + 2],
                        s.data[o + 3],
                    ]))
                };
                Some(([p(0), p(4), p(8)], [p(12), p(16), p(20)]))
            } else {
                None
            }
        })
        .unwrap_or(([0.0; 3], [0.0; 3]))
}

/// Build rotation matrix from Euler radians. xyz = Rx(−x)·Ry(−y)·Rz(−z) (c-026 default: wall signs at y=±90° sit 0.6u on the wall, zyx 27–40u off).
pub fn euler_matrix(rot: [f32; 3], mode: &str) -> [[f32; 3]; 3] {
    // mode = axis order (any permutation of "xyz", leftmost applied last) + optional "+" = angles not negated
    let sg = if mode.ends_with('+') { 1.0 } else { -1.0 };
    let (x, y, z) = (sg * rot[0], sg * rot[1], sg * rot[2]);
    let (cx, sx) = (x.cos(), x.sin());
    let (cy, sy) = (y.cos(), y.sin());
    let (cz, sz) = (z.cos(), z.sin());
    // Rx
    let rx = [[1.0, 0.0, 0.0], [0.0, cx, -sx], [0.0, sx, cx]];
    // Ry
    let ry = [[cy, 0.0, sy], [0.0, 1.0, 0.0], [-sy, 0.0, cy]];
    // Rz
    let rz = [[cz, -sz, 0.0], [sz, cz, 0.0], [0.0, 0.0, 1.0]];
    let mul = |a: [[f32; 3]; 3], b: [[f32; 3]; 3]| {
        let mut r = [[0.0f32; 3]; 3];
        for i in 0..3 {
            for j in 0..3 {
                r[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
            }
        }
        r
    };
    let pick = |c: char| match c { 'x' => rx, 'y' => ry, _ => rz };
    let ord: Vec<char> = mode.chars().filter(|c| "xyz".contains(*c)).collect();
    if ord.len() != 3 { return mul(mul(rz, ry), rx); } // default zyx
    mul(mul(pick(ord[0]), pick(ord[1])), pick(ord[2]))
}

#[cfg(test)]
mod idle_marker_encode_tests {
    use super::*;

    fn marker(reference: u32, base: u32, pos: [f32; 3], yaw: f32) -> IdleMarkerInstance {
        IdleMarkerInstance {
            form_id: FormId(reference),
            base_fid: FormId(base),
            pos,
            yaw,
        }
    }

    #[test]
    fn idm1_encodes_a_realistic_sorted_marker_table() {
        let bytes = encode_idle_markers(&[
            marker(0x200, 0x500, [20.0, 30.0, 40.0], 1.25),
            marker(0x100, 0x501, [-10.0, 5.0, 0.0], -0.5),
        ]).unwrap();
        assert_eq!(&bytes[0..4], b"IDM1");
        assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), 1);
        assert_eq!(u16::from_le_bytes([bytes[6], bytes[7]]), 12);
        assert_eq!(u32::from_le_bytes(bytes[8..12].try_into().unwrap()), 2);
        assert_eq!(u32::from_le_bytes(bytes[12..16].try_into().unwrap()), 0x100);
        assert_eq!(u32::from_le_bytes(bytes[16..20].try_into().unwrap()), 0x501);
        assert_eq!(f32::from_bits(u32::from_le_bytes(bytes[20..24].try_into().unwrap())), -10.0);
        assert_eq!(f32::from_bits(u32::from_le_bytes(bytes[56..60].try_into().unwrap())), 1.25);
    }

    #[test]
    fn idm1_writes_an_empty_table_and_rejects_bad_rows() {
        let empty = encode_idle_markers(&[]).unwrap();
        assert_eq!(empty.len(), IDM1_HEADER_SIZE);
        assert_eq!(u32::from_le_bytes(empty[8..12].try_into().unwrap()), 0);
        assert!(encode_idle_markers(&[marker(0, 0x500, [0.0; 3], 0.0)]).is_err());
        assert!(encode_idle_markers(&[marker(0x100, 0x500, [f32::NAN, 0.0, 0.0], 0.0)]).is_err());
    }
}

#[cfg(test)]
mod room_portal_record_tests {
    use super::*;

    fn push_f32(out: &mut Vec<u8>, value: f32) { out.extend_from_slice(&value.to_bits().to_le_bytes()); }
    fn xprm(kind: u32) -> Vec<u8> {
        let mut b = Vec::new();
        for v in [10.0, 20.0, 30.0, 0.0, 0.0, 0.0] { push_f32(&mut b, v); }
        b.extend_from_slice(&[0; 4]); // XPRM unknown bytes
        b.extend_from_slice(&kind.to_le_bytes());
        b
    }
    fn refr_data(pos: [f32; 3], rot: [f32; 3]) -> Vec<u8> {
        let mut b = Vec::new();
        for v in pos.into_iter().chain(rot) { push_f32(&mut b, v); }
        b
    }

    #[test]
    fn decodes_a_hand_built_room_marker_refr() {
        // These byte vectors are the XRMR, XPRM and DATA subrecords of a synthetic REFR.
        let room = parse_room_marker(0x0100_0001, &[2, 0, 0, 0], &xprm(1),
            &refr_data([100.0, 200.0, 300.0], [0.0, 0.0, 1.0])).unwrap();
        assert_eq!(room.form_id, 0x0100_0001);
        assert_eq!(room.linked_rooms_count, 2);
        assert_eq!(room.pos, [100.0, 200.0, 300.0]);
        assert_eq!(room.bounds, [10.0, 20.0, 30.0]);
        assert_eq!(parse_linked_room(&0x0100_0001u32.to_le_bytes()), Some(0x0100_0001));
        assert_eq!(parse_linked_room(&0u32.to_le_bytes()), None);
        assert_eq!(parse_linked_room(&[1, 2]), None);
        assert!(parse_room_marker(1, &[0; 4], &xprm(3), &refr_data([0.0; 3], [0.0; 3])).is_err());
    }

    #[test]
    fn decodes_portal_rooms_and_emits_quad_and_chunk_room_rows() {
        // XPOD, XPTL, XPRM and DATA below are synthetic REFR subrecords.
        let mut pod = Vec::new();
        pod.extend_from_slice(&0x0100_0001u32.to_le_bytes());
        pod.extend_from_slice(&0x0100_0002u32.to_le_bytes());
        let mut ptl = Vec::new();
        for v in [4.0, 6.0, 1.0, 2.0, 3.0, 0.0, 0.0, 0.0, 1.0] { push_f32(&mut ptl, v); }
        let portal = parse_portal_marker(0x0100_0010, &pod, &ptl, &xprm(3),
            &refr_data([100.0, 200.0, 300.0], [0.0; 3])).unwrap();
        assert_eq!(portal.room_ids.as_slice(), &[0x0100_0001, 0x0100_0002]);
        assert_eq!(portal.quad("xyz")[0], [99.0, 199.0, 303.0]);
        assert_eq!(portal.quad("xyz")[2], [103.0, 205.0, 303.0]);

        let room = RoomInstance { form_id: 0x0100_0001, linked_rooms_count: 2,
            pos: [100.0, 200.0, 300.0], rot: [0.0; 3], bounds: [10.0, 20.0, 30.0] };
        let bytes = encode_room_portal_table(&[room], &[portal], &[0x0100_0001, UNASSIGNED_ROOM], "xyz").unwrap();
        assert_eq!(&bytes[0..4], b"RPT1");
        assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), 1);
        assert_eq!(u32::from_le_bytes(bytes[8..12].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(bytes[12..16].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(bytes[16..20].try_into().unwrap()), 2);
        assert_eq!(bytes.len(), RPT1_HEADER_SIZE + RPT1_ROOM_ROW_SIZE + 72 + 8);
        assert_eq!(u32::from_le_bytes(bytes[bytes.len()-8..bytes.len()-4].try_into().unwrap()), 0x0100_0001);
        assert_eq!(u32::from_le_bytes(bytes[bytes.len()-4..].try_into().unwrap()), UNASSIGNED_ROOM);
    }
}
