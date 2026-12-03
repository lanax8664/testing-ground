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

pub struct CellData {
    pub editor_id: String,
    pub form_id: FormId,
    pub ambient: [u8; 4],
    pub directional: [u8; 4],
    pub refs: Vec<RefInstance>,
    pub lights: Vec<LightInstance>,
    pub idle_markers: Vec<IdleMarkerInstance>,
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
        skipped,
    })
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
