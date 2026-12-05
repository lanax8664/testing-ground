//! c-M4: renderer-free Pip-Boy world-map coordinate helpers.
//!
//! The MNAM rectangle and its direction are taken from MapMenu::UpdateWorldMap
//! (0079cdb0). `world_to_map` and `map_to_world` implement the rectangle
//! fraction and inverse used by MapMenu (0079c380 / 0079c450).
//!
//! Important boundary: MapMenu calls TESWorldSpace::AdjustMapMarkerCoord
//! (00588e40) before/after these calculations when it has a worldspace. Its
//! implementation is not present in the accessible nv-rs MapMenu translation.
//! `WorldMapOffset` is therefore parsed and preserved, but this module does
//! not invent the helper's offset/scale operation. The coordinate functions
//! take/return coordinates already expressed in the MNAM root-map space.
//!
//! The native MapMenu also applies executable globals 01075010/01075008 after
//! the fraction (and 01075020/01075018 in the inverse). Those are not WRLD
//! subrecords and are deliberately not silently substituted with ONAM values.

const MNAM_SIZE: usize = 16;
const ONAM_SIZE: usize = 12;
const CELL_SIZE: f64 = 4096.0;

/// The three-float Fallout 3 / New Vegas WRLD ONAM payload.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldMapOffset {
    pub map_scale: f32,
    pub cell_x_offset: f32,
    pub cell_y_offset: f32,
}

/// The WRLD map-data rectangle (MNAM), plus optional per-worldspace ONAM data.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldMapInfo {
    /// Usable map texture width, in pixels (MNAM offset 0).
    pub usable_w: u32,
    /// Usable map texture height, in pixels (MNAM offset 4).
    pub usable_h: u32,
    /// North-west cell coordinate, in (x, y) order (MNAM offsets 8 and 10).
    pub nw_cell: (i16, i16),
    /// South-east cell coordinate, in (x, y) order (MNAM offsets 12 and 14).
    pub se_cell: (i16, i16),
    /// Original ONAM map-scale and cell-offset values, if the record has ONAM.
    /// The native adjustment helper that consumes these values is not yet
    /// translated here; see the module-level note.
    pub offset: Option<WorldMapOffset>,
}

/// The four executable globals used by MapMenu's world-map affine stage.
///
/// These are `double` globals in FalloutNV.exe 1.4.0.525:
/// - `world_to_map_scale`: `01075010`
/// - `world_to_map_offset`: `01075008`
/// - `map_to_world_scale`: `01075020`
/// - `map_to_world_offset`: `01075018` (subtracted, not added)
///
/// Their numeric initial values are executable data, not WRLD subrecords;
/// the caller must supply values read from the matching executable/runtime.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapMenuGlobals {
    pub world_to_map_scale: f64,
    pub world_to_map_offset: f64,
    pub map_to_world_scale: f64,
    pub map_to_world_offset: f64,
}

/// Parse a WRLD MNAM payload (16 bytes: u32, u32, then four i16 values).
///
/// The executable treats zero usable width or height as an unusable world map
/// (`world_map_ready`, `mapmenu.rs`). Cell bounds are kept as-is: the native
/// code does not clamp or reorder them before constructing the rectangle.
pub fn parse_mnam(bytes: &[u8]) -> Option<WorldMapInfo> {
    if bytes.len() != MNAM_SIZE {
        return None;
    }

    let usable_w = read_u32(bytes, 0)?;
    let usable_h = read_u32(bytes, 4)?;
    if usable_w == 0 || usable_h == 0 {
        return None;
    }

    Some(WorldMapInfo {
        usable_w,
        usable_h,
        nw_cell: (read_i16(bytes, 8)?, read_i16(bytes, 10)?),
        se_cell: (read_i16(bytes, 12)?, read_i16(bytes, 14)?),
        offset: None,
    })
}

/// Parse a WRLD ONAM payload (12 bytes: map scale, cell X offset, cell Y offset).
///
/// Values are preserved verbatim, including zero and non-finite floats. This
/// parser does not impose editor-side validation that the executable may not do.
pub fn parse_onam(bytes: &[u8]) -> Option<WorldMapOffset> {
    if bytes.len() != ONAM_SIZE {
        return None;
    }

    Some(WorldMapOffset {
        map_scale: read_f32(bytes, 0)?,
        cell_x_offset: read_f32(bytes, 4)?,
        cell_y_offset: read_f32(bytes, 8)?,
    })
}

/// Parse MNAM and attach ONAM when it is present in the WRLD record.
/// A malformed supplied ONAM fails the combined parse instead of being ignored.
pub fn parse_mnam_with_onam(
    mnam: &[u8],
    onam: Option<&[u8]>,
) -> Option<WorldMapInfo> {
    let mut info = parse_mnam(mnam)?;
    if let Some(bytes) = onam {
        info.offset = Some(parse_onam(bytes)?);
    }
    Some(info)
}

/// The exact MNAM-derived world-space rectangle installed by UpdateWorldMap.
///
/// X runs from `NW.x * 4096` through `(SE.x + 1) * 4096`. Y runs from
/// `(NW.y + 1) * 4096` down through `SE.y * 4096`; the inverted Y direction is
/// intentional and matches the native `map_cell` / `map_corner` calls.
fn world_rect(info: &WorldMapInfo) -> (f64, f64, f64, f64) {
    let nw_x = i32::from(info.nw_cell.0);
    let nw_y = i32::from(info.nw_cell.1);
    let se_x = i32::from(info.se_cell.0);
    let se_y = i32::from(info.se_cell.1);

    let left = f64::from(nw_x) * CELL_SIZE;
    let top = f64::from(nw_y + 1) * CELL_SIZE;
    let right = f64::from(se_x + 1) * CELL_SIZE;
    let bottom = f64::from(se_y) * CELL_SIZE;
    (left, top, right, bottom)
}

/// Convert a root-map-space world XY position to normalized map fractions.
///
/// Result is `(x_fraction, y_fraction)`, not texture pixels. This implements
/// the MNAM rectangle portion of `MapMenu::WorldToMapCoord`; it intentionally
/// does not clamp out-of-rectangle positions. The native executable's extra
/// global scale/offset and `AdjustMapMarkerCoord` step remain external.
pub fn world_to_map(info: &WorldMapInfo, world_xy: [f32; 2]) -> [f32; 2] {
    let (left, top, right, bottom) = world_rect(info);
    let x = (f64::from(world_xy[0]) - left) / (right - left);
    let y = (f64::from(world_xy[1]) - top) / (bottom - top);
    [x as f32, y as f32]
}

/// Convert normalized map fractions back to root-map-space world XY.
///
/// This is the inverse MNAM rectangle portion of `MapMenu::MapToWorldCoord`.
/// Fractions outside 0..=1 are not clamped, matching the native calculation.
pub fn map_to_world(info: &WorldMapInfo, map_xy: [f32; 2]) -> [f32; 2] {
    let (left, top, right, bottom) = world_rect(info);
    let x = left + (right - left) * f64::from(map_xy[0]);
    let y = top + (bottom - top) * f64::from(map_xy[1]);
    [x as f32, y as f32]
}

/// Convert root-map-space world XY to MapMenu's world-map coordinates.
///
/// This is the complete `WorldToMapCoord` arithmetic after any optional
/// `TESWorldSpace::AdjustMapMarkerCoord(space, point, 0)` operation. The
/// rectangle fraction is first stored as `f32`; the executable then performs
/// `fraction * world_to_map_scale + world_to_map_offset` in double/x87
/// precision and stores the result as `f32`. The same scale and offset apply
/// independently to X and Y. Results are not clamped.
///
/// `world_xy` must already be in the root-map-space coordinate system. This
/// function does not implement the still-untranslated child-worldspace
/// adjustment helper.
pub fn world_to_map_with_globals(
    info: &WorldMapInfo,
    world_xy: [f32; 2],
    globals: MapMenuGlobals,
) -> [f32; 2] {
    let fraction = world_to_map(info, world_xy);
    [
        (f64::from(fraction[0]) * globals.world_to_map_scale
            + globals.world_to_map_offset) as f32,
        (f64::from(fraction[1]) * globals.world_to_map_scale
            + globals.world_to_map_offset) as f32,
    ]
}

/// Convert MapMenu's world-map coordinates back to root-map-space world XY.
///
/// This follows `MapToWorldCoord`: first compute
/// `fraction = map_xy * map_to_world_scale - map_to_world_offset`, storing
/// each fraction as `f32`, then interpolate the MNAM rectangle. The inverse
/// globals are deliberately independent fields; the executable reads four
/// separate globals, so this code does not derive them from the forward pair.
/// Results are not clamped.
///
/// The native function subsequently calls
/// `TESWorldSpace::AdjustMapMarkerCoord(space, point, 1)` when a worldspace is
/// supplied on the world-map page. This Rust helper returns the root-map-space
/// point before that still-untranslated operation.
pub fn map_to_world_with_globals(
    info: &WorldMapInfo,
    map_xy: [f32; 2],
    globals: MapMenuGlobals,
) -> [f32; 2] {
    let fraction = [
        (f64::from(map_xy[0]) * globals.map_to_world_scale
            - globals.map_to_world_offset) as f32,
        (f64::from(map_xy[1]) * globals.map_to_world_scale
            - globals.map_to_world_offset) as f32,
    ];
    map_to_world(info, fraction)
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let value: [u8; 4] = bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(u32::from_le_bytes(value))
}

fn read_i16(bytes: &[u8], offset: usize) -> Option<i16> {
    let value: [u8; 2] = bytes.get(offset..offset.checked_add(2)?)?.try_into().ok()?;
    Some(i16::from_le_bytes(value))
}

fn read_f32(bytes: &[u8], offset: usize) -> Option<f32> {
    Some(f32::from_bits(read_u32(bytes, offset)?))
}

#[cfg(test)]
mod tests {
    use super::{
        map_to_world, map_to_world_with_globals, parse_mnam, parse_mnam_with_onam,
        parse_onam, world_to_map, world_to_map_with_globals, MapMenuGlobals,
    };

    fn mnam_bytes(
        usable_w: u32,
        usable_h: u32,
        nw: (i16, i16),
        se: (i16, i16),
    ) -> [u8; 16] {
        let mut bytes = [0u8; 16];
        bytes[0..4].copy_from_slice(&usable_w.to_le_bytes());
        bytes[4..8].copy_from_slice(&usable_h.to_le_bytes());
        bytes[8..10].copy_from_slice(&nw.0.to_le_bytes());
        bytes[10..12].copy_from_slice(&nw.1.to_le_bytes());
        bytes[12..14].copy_from_slice(&se.0.to_le_bytes());
        bytes[14..16].copy_from_slice(&se.1.to_le_bytes());
        bytes
    }

    fn onam_bytes(scale: f32, x: f32, y: f32) -> [u8; 12] {
        let mut bytes = [0u8; 12];
        bytes[0..4].copy_from_slice(&scale.to_le_bytes());
        bytes[4..8].copy_from_slice(&x.to_le_bytes());
        bytes[8..12].copy_from_slice(&y.to_le_bytes());
        bytes
    }

    #[test]
    fn mnam_reads_realistic_dimensions_and_signed_cell_corners() {
        // Synthetic Wasteland-sized map: non-square usable image and negative
        // western/southern cell coordinates, as found in exterior worldspaces.
        let bytes = mnam_bytes(3072, 2048, (-40, 30), (38, -28));
        let info = parse_mnam(&bytes).unwrap();
        assert_eq!(info.usable_w, 3072);
        assert_eq!(info.usable_h, 2048);
        assert_eq!(info.nw_cell, (-40, 30));
        assert_eq!(info.se_cell, (38, -28));
        assert_eq!(info.offset, None);
    }

    #[test]
    fn mnam_rejects_truncation_trailing_bytes_and_zero_usable_size() {
        let bytes = mnam_bytes(3072, 2048, (-40, 30), (38, -28));
        assert!(parse_mnam(&bytes[..15]).is_none());
        let mut trailing = bytes.to_vec();
        trailing.push(0);
        assert!(parse_mnam(&trailing).is_none());
        assert!(parse_mnam(&mnam_bytes(0, 2048, (-40, 30), (38, -28))).is_none());
        assert!(parse_mnam(&mnam_bytes(3072, 0, (-40, 30), (38, -28))).is_none());
    }

    #[test]
    fn onam_preserves_scale_and_cell_offsets() {
        let bytes = onam_bytes(1.25, 2.0, -3.0);
        let offset = parse_onam(&bytes).unwrap();
        assert_eq!(offset.map_scale, 1.25);
        assert_eq!(offset.cell_x_offset, 2.0);
        assert_eq!(offset.cell_y_offset, -3.0);
        assert!(parse_onam(&bytes[..11]).is_none());
    }

    #[test]
    fn combined_parse_attaches_optional_onam() {
        let mnam = mnam_bytes(3072, 2048, (-40, 30), (38, -28));
        let onam = onam_bytes(0.75, 4.0, -2.0);
        let info = parse_mnam_with_onam(&mnam, Some(&onam)).unwrap();
        let offset = info.offset.unwrap();
        assert_eq!(offset.map_scale, 0.75);
        assert_eq!(offset.cell_x_offset, 4.0);
        assert_eq!(offset.cell_y_offset, -2.0);
        assert!(parse_mnam_with_onam(&mnam, Some(&onam[..8])).is_none());
        assert!(parse_mnam_with_onam(&mnam, None).unwrap().offset.is_none());
    }

    #[test]
    fn normalized_coordinates_follow_native_inclusive_cell_rectangle() {
        let bytes = mnam_bytes(3072, 2048, (-40, 30), (38, -28));
        let info = parse_mnam(&bytes).unwrap();

        // Native corners: left = -40*4096, top = (30+1)*4096;
        // right = (38+1)*4096, bottom = -28*4096.
        let top_left = [-40.0 * 4096.0, 31.0 * 4096.0];
        let bottom_right = [39.0 * 4096.0, -28.0 * 4096.0];
        assert_eq!(world_to_map(&info, top_left), [0.0, 0.0]);
        assert_eq!(world_to_map(&info, bottom_right), [1.0, 1.0]);

        let center = [
            (top_left[0] + bottom_right[0]) * 0.5,
            (top_left[1] + bottom_right[1]) * 0.5,
        ];
        assert_eq!(world_to_map(&info, center), [0.5, 0.5]);
        assert_eq!(map_to_world(&info, [0.5, 0.5]), center);
    }

    #[test]
    fn map_math_does_not_clamp_and_round_trips_outside_bounds() {
        let info = parse_mnam(&mnam_bytes(3072, 2048, (-40, 30), (38, -28))).unwrap();
        let outside = [-0.25, 1.5];
        let world = map_to_world(&info, outside);
        assert_eq!(world_to_map(&info, world), outside);
    }

    #[test]
    fn menu_globals_apply_after_the_mnam_fraction_and_inverse_before_interpolation() {
        let info = parse_mnam(&mnam_bytes(3072, 2048, (-40, 30), (38, -28))).unwrap();
        let top_left = [-40.0 * 4096.0, 31.0 * 4096.0];
        let bottom_right = [39.0 * 4096.0, -28.0 * 4096.0];
        let center = [
            (top_left[0] + bottom_right[0]) * 0.5,
            (top_left[1] + bottom_right[1]) * 0.5,
        ];
        let globals = MapMenuGlobals {
            world_to_map_scale: 2.0,
            world_to_map_offset: -0.25,
            map_to_world_scale: 0.5,
            map_to_world_offset: -0.125,
        };

        // Raw MNAM fraction is [0.5, 0.5]. The forward global stage is
        // (0.5 * 2.0) + (-0.25) = 0.75 on both axes.
        let menu_xy = world_to_map_with_globals(&info, center, globals);
        assert_eq!(menu_xy, [0.75, 0.75]);

        // The inverse global stage is (0.75 * 0.5) - (-0.125) = 0.5;
        // interpolation therefore returns the original world-space center.
        assert_eq!(map_to_world_with_globals(&info, menu_xy, globals), center);
    }

    #[test]
    fn menu_global_stage_does_not_clamp_out_of_range_coordinates() {
        let info = parse_mnam(&mnam_bytes(3072, 2048, (-40, 30), (38, -28))).unwrap();
        let globals = MapMenuGlobals {
            world_to_map_scale: 2.0,
            world_to_map_offset: -0.25,
            map_to_world_scale: 0.5,
            map_to_world_offset: -0.125,
        };
        let outside = map_to_world(&info, [-0.25, 1.5]);
        assert_eq!(
            world_to_map_with_globals(&info, outside, globals),
            [-0.75, 2.75]
        );
    }
}
