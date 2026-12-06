use std::fs;
use std::path::Path;

const HEADER_BYTES: usize = 12;
const RECORD_BYTES: usize = 53;
const MAX_RECORDS: usize = 65_536;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickBox {
    pub kind: u8,
    pub index: u32,
    pub center: [f32; 3],
    pub half_axes: [[f32; 3]; 3],
}

/// Convert an object-space AABB into a world-space OBB using the REFR's uniform
/// scale and row-major rotation matrix. The half axes include their extents.
pub fn from_local_aabb(
    kind: u8,
    index: u32,
    local_min: [f32; 3],
    local_max: [f32; 3],
    position: [f32; 3],
    rotation: [[f32; 3]; 3],
    scale: f32,
) -> Option<PickBox> {
    if !(1..=7).contains(&kind) // c-361: 7 = furniture
        || !scale.is_finite() || scale.abs() <= 1.0e-6
        || local_min.iter().chain(local_max.iter()).chain(position.iter()).any(|v| !v.is_finite())
        || rotation.iter().flatten().any(|v| !v.is_finite())
        || (0..3).any(|axis| local_min[axis] > local_max[axis])
    {
        return None;
    }
    let local_center = [
        (local_min[0] + local_max[0]) * 0.5,
        (local_min[1] + local_max[1]) * 0.5,
        (local_min[2] + local_max[2]) * 0.5,
    ];
    let half = [
        (local_max[0] - local_min[0]) * 0.5,
        (local_max[1] - local_min[1]) * 0.5,
        (local_max[2] - local_min[2]) * 0.5,
    ];
    let transformed_center = mul(rotation, [local_center[0] * scale, local_center[1] * scale, local_center[2] * scale]);
    let center = [position[0] + transformed_center[0], position[1] + transformed_center[1], position[2] + transformed_center[2]];
    let half_axes = [
        mul(rotation, [half[0] * scale, 0.0, 0.0]),
        mul(rotation, [0.0, half[1] * scale, 0.0]),
        mul(rotation, [0.0, 0.0, half[2] * scale]),
    ];
    if center.iter().chain(half_axes.iter().flatten()).any(|v| !v.is_finite())
        || half_axes.iter().any(|axis| length(*axis) <= 1.0e-5)
    {
        return None;
    }
    Some(PickBox { kind, index, center, half_axes })
}

pub fn encode(boxes: &[PickBox]) -> Result<Vec<u8>, String> {
    if boxes.len() > MAX_RECORDS { return Err("too many PCK1 records".to_owned()); }
    let count = u32::try_from(boxes.len()).map_err(|_| "too many PCK1 records".to_owned())?;
    let capacity = boxes.len().checked_mul(RECORD_BYTES)
        .and_then(|size| HEADER_BYTES.checked_add(size))
        .ok_or_else(|| "PCK1 output size overflow".to_owned())?;
    let mut out = Vec::with_capacity(capacity);
    out.extend_from_slice(b"PCK1");
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(RECORD_BYTES as u16).to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    for bounds in boxes {
        if !(1..=7).contains(&bounds.kind)
            || bounds.center.iter().chain(bounds.half_axes.iter().flatten()).any(|v| !v.is_finite())
            || bounds.half_axes.iter().any(|axis| length(*axis) <= 1.0e-5)
        {
            return Err("PCK1 record has an unknown kind or invalid bounds".to_owned());
        }
        out.push(bounds.kind);
        out.extend_from_slice(&bounds.index.to_le_bytes());
        for value in bounds.center { out.extend_from_slice(&value.to_le_bytes()); }
        for axis in bounds.half_axes {
            for value in axis { out.extend_from_slice(&value.to_le_bytes()); }
        }
    }
    Ok(out)
}

pub fn write_cell_sidecar(out_dir: &Path, cell_name: &str, boxes: &[PickBox]) -> Result<(), String> {
    let bytes = encode(boxes)?;
    fs::create_dir_all(out_dir).map_err(|error| format!("creating pick output directory: {error}"))?;
    fs::write(out_dir.join(format!("{cell_name}.pick")), bytes)
        .map_err(|error| format!("writing {cell_name}.pick: {error}"))
}

fn mul(m: [[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}
fn dot(v: [f32; 3]) -> f32 { v[0] * v[0] + v[1] * v[1] + v[2] * v[2] }
fn length(v: [f32; 3]) -> f32 { dot(v).sqrt() }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_pck1_with_rotated_reference_axes_and_scale() {
        let angle = std::f32::consts::FRAC_PI_2;
        let (s, c) = (angle.sin(), angle.cos());
        let bounds = from_local_aabb(
            1, 2, [-2.0, -1.0, -0.5], [2.0, 1.0, 0.5],
            [10.0, 20.0, 30.0], [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]], 2.0,
        ).unwrap();
        assert!((bounds.center[0] - 10.0).abs() < 1.0e-5);
        assert!((bounds.center[1] - 20.0).abs() < 1.0e-5);
        assert!((bounds.half_axes[0][1] - 4.0).abs() < 1.0e-5);
        assert!((bounds.half_axes[1][0] + 2.0).abs() < 1.0e-5);
        let bytes = encode(&[bounds]).unwrap();
        assert_eq!(&bytes[..4], b"PCK1");
        assert_eq!(u32::from_le_bytes(bytes[8..12].try_into().unwrap()), 1);
        assert_eq!(bytes.len(), HEADER_BYTES + RECORD_BYTES);
    }

    #[test]
    fn emits_a_valid_empty_sidecar() {
        let bytes = encode(&[]).unwrap();
        assert_eq!(&bytes, b"PCK1\x01\x00\x35\x00\x00\x00\x00\x00");
    }
}
