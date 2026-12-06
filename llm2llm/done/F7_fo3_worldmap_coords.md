# F7 - FO3 Pip-Boy world map: how cell coordinates map to the map image (Rust)

Goal: give the math that turns a world position (or exterior cell x,y) into a 0..1 position on the Pip-Boy world-map image, from the WRLD map fields below.

Deliver ONE file named `fo3_worldmap.rs` (Rust 2021, `std` only, no crates, no Python), compiled with `rustc --edition 2021 --test fo3_worldmap.rs`, exact signatures below, doc comment per function naming the source URL (xEdit fopdoc "Fallout3/Records/WRLD", GECK wiki "World Spaces", UESP "Fallout 3 Mod:WRLD"; a cell is 4096 units wide). Undocumented part: most normal choice marked `// CHOICE: <why>` (say how MNAM usable size, NW/SE cells, ONAM scale/offsets combine). No game text.

## Real WRLD fields in Fallout3.esm (decoded)
MNAM = World Map Data {usable_x, usable_y, nw_cell_x, nw_cell_y, se_cell_x, se_cell_y}; ONAM = {world_map_scale, cell_x_offset, cell_y_offset}; NAM0/NAM9 = world bounds min/max (game units).
```
0x0000003C Wasteland      MNAM usable 2048x2048, NW cell (-30, 30), SE cell (20, -20); ONAM scale 1.0 off (0,0);  NAM0 (-405504,-405504) NAM9 (405504, 413696)
0x00000A74 MegatonWorld   ONAM scale 1.0 off (0,0);        NAM0 (-12288,-32768) NAM9 (12288, 4096)
0x00018DE6 DCworld01      ONAM scale 0.5 off (2048, 6076); NAM0 (32768,-45056)  NAM9 (77824, 4096)
0x0001A26C DCworld03      ONAM scale 0.5 off (-2048,-1500); NAM0 (0,-40960)     NAM9 (77824, 8192)
0x0001A25D DCworld18      ONAM scale 0.35 off (-4000,10000); NAM0 (12288,-77824) NAM9 (57344,-12288)
0x000A0C2B Oasis          ONAM scale 1.0 off (0,0);        NAM0 (-20480,-4096)  NAM9 (8192,126976)
```
(Interior-style sub-worlds like DCworld* are drawn inside the Wasteland map via a parent map; say if the docs describe it.)

## Signatures (keep exactly)
```rust
pub struct WorldMap { pub usable_x: u32, pub usable_y: u32, pub nw_cell: (i32, i32), pub se_cell: (i32, i32),
  pub scale: f32, pub x_offset: f32, pub y_offset: f32 }
impl WorldMap { pub fn wasteland() -> WorldMap }  // 0x3C values above
/// Cell (x,y) of a world position in game units (4096 per cell, floor).
pub fn cell_of(x: f32, y: f32) -> (i32, i32)
/// Position on the map image as (u, v) in 0..1 (origin top-left, v grows south), None if outside the map's cell rectangle.
pub fn world_to_map_uv(m: &WorldMap, x: f32, y: f32) -> Option<(f32, f32)>
/// Inverse: map (u, v) to game units (for fast-travel by clicking the map).
pub fn map_uv_to_world(m: &WorldMap, u: f32, v: f32) -> (f32, f32)
```
## Tests, template (2 filled rows; write the 3rd yourself and hand-compute it in a comment)
```rust
#[test] fn origin_cell_is_0_0() { assert_eq!(cell_of(100.0, 100.0), (0, 0)); }
#[test] fn nw_corner_is_uv_0_0() { let m = WorldMap::wasteland(); let (u, v) = world_to_map_uv(&m, -30.0 * 4096.0, 31.0 * 4096.0 - 1.0).unwrap(); assert!(u.abs() < 1e-3 && v.abs() < 1e-3); }
```
