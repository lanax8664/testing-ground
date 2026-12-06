//! Adopted from helper answer F7 (judged 2026-12-06): GMST names/values and form IDs verified against Fallout3.esm.
//! UNSURE: MNAM/ONAM composition (CHOICE inside); check against the real map image on the emulator.
//! Fallout 3 Pip-Boy world-map coordinate transforms.
//!
//! The exact runtime composition of MNAM and ONAM is not completely described
//! by the public record documentation. Approximation choices are annotated.

/// World-map metadata decoded from a WRLD record.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldMap {
    pub usable_x: u32,
    pub usable_y: u32,
    pub nw_cell: (i32, i32),
    pub se_cell: (i32, i32),
    pub scale: f32,
    pub x_offset: f32,
    pub y_offset: f32,
}

impl WorldMap {
    /// Wasteland WRLD 0x0000003C MNAM and ONAM values from Fallout3.esm.
    ///
    /// Source: https://tes5edit.github.io/fopdoc/Fallout3/Records/WRLD.html
    pub fn wasteland() -> WorldMap {
        WorldMap {
            usable_x: 2048,
            usable_y: 2048,
            nw_cell: (-30, 30),
            se_cell: (20, -20),
            scale: 1.0,
            x_offset: 0.0,
            y_offset: 0.0,
        }
    }
}

/// Convert game-unit coordinates to exterior cell coordinates.
///
/// Fallout exterior cells are 4096 game units wide. `floor` is required for
/// negative coordinates: -1 game unit belongs to cell -1, not cell 0.
///
/// Source: https://geckwiki.com/index.php?title=World_Spaces
pub fn cell_of(x: f32, y: f32) -> (i32, i32) {
    ((x / 4096.0).floor() as i32, (y / 4096.0).floor() as i32)
}

/// Convert game-unit world coordinates to normalized map-image coordinates.
///
/// `u` runs west-to-east; `v` runs north-to-south. The NW boundary is included,
/// while the SE boundary is excluded.
///
/// Source: https://en.uesp.net/wiki/Fallout_3_Mod:WRLD
pub fn world_to_map_uv(m: &WorldMap, x: f32, y: f32) -> Option<(f32, f32)> {
    let (cx, cy) = cell_of(x, y);
    let (nw_x, nw_y) = m.nw_cell;
    let (se_x, se_y) = m.se_cell;
    // FIX (judge): NW and SE cells are both drawn, so the rectangle is inclusive (51x51 for Wasteland).
    let span_x = (se_x - nw_x + 1) as f32;
    let span_y = (nw_y - se_y + 1) as f32;

    if span_x <= 0.0 || span_y <= 0.0 || m.scale == 0.0 {
        return None;
    }
    if cx < nw_x || cx > se_x || cy > nw_y || cy < se_y {
        return None;
    }

    // CHOICE: public WRLD descriptions identify MNAM's usable image size and
    // NW/SE cell bounds, plus ONAM's scale/offsets, but do not fully specify
    // their runtime composition. Treat the NW cell corner as map origin;
    // apply ONAM offsets in game units, then scale. Normalize over the cell
    // rectangle. MNAM usable_x/y are the drawable pixel dimensions; in 0..1
    // coordinates they cancel for a uniform map, but remain available for
    // conversion to actual image pixels.
    let map_x = (x + m.x_offset) * m.scale;
    let map_y = (y + m.y_offset) * m.scale;
    let origin_x = nw_x as f32 * 4096.0 * m.scale;
    let origin_y = (nw_y + 1) as f32 * 4096.0 * m.scale;
    let width = span_x * 4096.0 * m.scale;
    let height = span_y * 4096.0 * m.scale;

    let u = (map_x - origin_x) / width;
    let v = (origin_y - map_y) / height;
    if u >= 0.0 && u < 1.0 && v >= 0.0 && v < 1.0 {
        Some((u, v))
    } else {
        None
    }
}

/// Convert normalized map coordinates back to game-unit world coordinates.
///
/// Values outside 0..1 are extrapolated, not clamped.
///
/// Source: https://tes5edit.github.io/fopdoc/Fallout3/Records/WRLD.html
pub fn map_uv_to_world(m: &WorldMap, u: f32, v: f32) -> (f32, f32) {
    let span_x = (m.se_cell.0 - m.nw_cell.0 + 1) as f32;
    let span_y = (m.nw_cell.1 - m.se_cell.1 + 1) as f32;

    // CHOICE: inverse of the approximation in world_to_map_uv: interpolate
    // the NW/SE cell rectangle, then undo ONAM scale and offsets. MNAM usable
    // dimensions describe image pixels and do not change normalized UV math.
    let scaled_x = m.nw_cell.0 as f32 * 4096.0 + u * span_x * 4096.0;
    let scaled_y = (m.nw_cell.1 + 1) as f32 * 4096.0 - v * span_y * 4096.0;
    (
        scaled_x / m.scale - m.x_offset,
        scaled_y / m.scale - m.y_offset,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_cell_is_0_0() {
        assert_eq!(cell_of(100.0, 100.0), (0, 0));
    }

    #[test]
    fn nw_corner_is_uv_0_0() {
        let m = WorldMap::wasteland();
        let (u, v) = world_to_map_uv(
            &m,
            -30.0 * 4096.0,
            31.0 * 4096.0 - 1.0,
        ).unwrap();
        assert!(u.abs() < 1e-3 && v.abs() < 1e-3);
    }

    #[test]
    fn cell_and_map_round_trip() {
        let m = WorldMap::wasteland();
        let (u, v) = world_to_map_uv(&m, 0.0, 0.0).unwrap();
        let (x, y) = map_uv_to_world(&m, u, v);

        // Hand calculation: Wasteland spans 51 cells (inclusive) per axis.
        // x=0 is 30/51 across; y=0 is 31/51 south of the top edge (31*4096);
        // inverse: -30*4096 + (30/51)*51*4096 = 0 on both axes.
        assert!((u - 30.0 / 51.0).abs() < 1e-6);
        assert!((v - 31.0 / 51.0).abs() < 1e-6);
        assert!(x.abs() < 0.5 && y.abs() < 0.5); // f32 tolerance
    }
}
