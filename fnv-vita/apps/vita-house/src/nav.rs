//! Runtime walking over the baked NAV1 triangle mesh.
//!
//! The game crate owns A* and portal string-pulling. This module adds only
//! actor motion and target throttling; it allocates nothing while stepping.

use game::nav::NavMesh;

pub(crate) const MAX_PATH: usize = 128;
const REPATH_DISTANCE_SQUARED: f32 = 24.0 * 24.0;
const WAYPOINT_EPSILON: f32 = 1.0e-3;

/// Plan (when needed) and advance an actor toward a world-space target.
///
/// `NavMesh::find_path` writes portal/funnel waypoints into the actor's fixed
/// buffer. A moving target is replanned only after it has moved 24 world units
/// from the end of the currently cached route.
pub(crate) fn step_to(
    position: &mut [f32; 3],
    rotation: &mut [f32; 3],
    path: &mut [[f32; 3]; MAX_PATH],
    path_len: &mut usize,
    path_at: &mut usize,
    target: [f32; 3],
    dt: f32,
    navmesh: &NavMesh,
    walk_speed: f32,
    turn_rate_degrees: f32,
) -> usize {
    if !target.iter().all(|v| v.is_finite())
        || !position.iter().all(|v| v.is_finite())
    {
        *path_len = 0;
        *path_at = 0;
        return 0;
    }

    let route_end_changed = if *path_len == 0 || *path_len > MAX_PATH {
        true
    } else {
        distance_squared(path[*path_len - 1], target) > REPATH_DISTANCE_SQUARED
    };
    if route_end_changed || *path_at >= *path_len {
        *path_len = 0;
        *path_at = 0;
        let Some(count) = navmesh.find_path(*position, target, path) else {
            return 0;
        };
        if count == 0 || count > MAX_PATH {
            return 0;
        }
        *path_len = count;
    }

    advance_path(
        position,
        rotation,
        path,
        *path_len,
        path_at,
        dt,
        walk_speed,
        turn_rate_degrees,
    );
    (*path_len).saturating_sub(*path_at)
}

/// Advance over an already planned route with a bounded yaw rate.
pub(crate) fn advance_path(
    position: &mut [f32; 3],
    rotation: &mut [f32; 3],
    path: &[[f32; 3]; MAX_PATH],
    path_len: usize,
    path_at: &mut usize,
    dt: f32,
    walk_speed: f32,
    turn_rate_degrees: f32,
) {
    let path_len = path_len.min(MAX_PATH);
    *path_at = (*path_at).min(path_len);
    let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };

    if *path_at < path_len {
        let goal = path[*path_at];
        let dx = goal[0] - position[0];
        let dy = goal[1] - position[1];
        if dx * dx + dy * dy > 1.0e-5 {
            // Gamebryo character meshes face local +Y. The baker's xyz
            // transform negates stored Z, so this maps local +Y to the path.
            let heading = dy.atan2(dx);
            let desired_yaw = core::f32::consts::FRAC_PI_2 - heading;
            let turn_rate = if turn_rate_degrees.is_finite() {
                turn_rate_degrees.max(0.0)
            } else {
                0.0
            };
            let max_turn = turn_rate.to_radians() * dt;
            rotation[2] = turn_towards(rotation[2], desired_yaw, max_turn);
        }
    }

    let speed = if walk_speed.is_finite() {
        walk_speed.max(0.0)
    } else {
        0.0
    };
    let mut budget = speed * dt;
    if !budget.is_finite() {
        budget = f32::MAX;
    }

    while *path_at < path_len {
        let goal = path[*path_at];
        let dx = goal[0] - position[0];
        let dy = goal[1] - position[1];
        let dz = goal[2] - position[2];
        let distance = (dx * dx + dy * dy + dz * dz).sqrt();
        if distance <= WAYPOINT_EPSILON {
            *position = goal;
            *path_at += 1;
            continue;
        }
        if budget <= 0.0 {
            break;
        }
        let step = budget.min(distance);
        let scale = step / distance;
        position[0] += dx * scale;
        position[1] += dy * scale;
        position[2] += dz * scale;
        budget -= step;
        if step >= distance {
            *path_at += 1;
        } else {
            break;
        }
    }
}

fn distance_squared(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    dx * dx + dy * dy + dz * dz
}

fn turn_towards(current: f32, target: f32, max_delta: f32) -> f32 {
    if !current.is_finite() || !target.is_finite() || !max_delta.is_finite() {
        return current;
    }
    let delta = (target - current + core::f32::consts::PI)
        .rem_euclid(core::f32::consts::TAU)
        - core::f32::consts::PI;
    current + delta.clamp(-max_delta.max(0.0), max_delta.max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER_SIZE: usize = 32;

    fn put_u16(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn put_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn put_i32(out: &mut Vec<u8>, value: i32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn put_f32(out: &mut Vec<u8>, value: f32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    // Same real NAV1 table shape as the game-crate four-triangle strip test:
    // six vertices, four triangles, one mesh descriptor and no external links.
    fn four_triangle_strip() -> Vec<u8> {
        let vertices = [
            [0.0,  0.0, 0.0],
            [1.0,  0.0, 0.0],
            [0.0,  1.0, 0.0],
            [1.0,  1.0, 0.0],
            [0.0,  2.0, 0.0],
            [1.0,  2.0, 0.0],
        ];
        let triangles = [
            ([0, 1, 2], [-1, 1, -1]),
            ([1, 3, 2], [-1, 2, 0]),
            ([2, 3, 4], [1, 3, -1]),
            ([3, 5, 4], [-1, -1, 2]),
        ];

        let mut bytes = Vec::new();
        bytes.extend_from_slice(game::nav::NAV_MAGIC);
        put_u16(&mut bytes, game::nav::NAV_VERSION);
        put_u16(&mut bytes, HEADER_SIZE as u16);
        put_u32(&mut bytes, vertices.len() as u32);
        put_u32(&mut bytes, triangles.len() as u32);
        put_u32(&mut bytes, 1); // mesh descriptors
        put_u32(&mut bytes, 0); // external links
        put_u32(&mut bytes, 0); // door links
        put_u32(&mut bytes, 0); // reserved
        for vertex in vertices {
            for component in vertex {
                put_f32(&mut bytes, component);
            }
        }
        for (indices, neighbors) in triangles {
            for index in indices {
                put_u32(&mut bytes, index);
            }
            for neighbor in neighbors {
                put_i32(&mut bytes, neighbor);
            }
            put_u32(&mut bytes, 0x40);
            put_u32(&mut bytes, 0);
        }
        put_u32(&mut bytes, 0x0100_0001); // NAVM form ID
        put_u32(&mut bytes, 0x0000_0010); // CELL form ID
        put_u32(&mut bytes, 0);
        put_u32(&mut bytes, vertices.len() as u32);
        put_u32(&mut bytes, 0);
        put_u32(&mut bytes, triangles.len() as u32);
        bytes
    }

    #[test]
    fn step_to_crosses_a_four_triangle_strip_and_stops_at_target() {
        let navmesh = NavMesh::parse(&four_triangle_strip()).unwrap();
        let mut position = [0.2, 0.2, 0.0];
        let mut rotation = [0.0; 3];
        let mut path = [[0.0; 3]; MAX_PATH];
        let mut path_len = 0usize;
        let mut path_at = 0usize;
        let target = [0.3, 1.8, 0.0];

        let planned = step_to(
            &mut position, &mut rotation, &mut path, &mut path_len, &mut path_at,
            target, 0.0, &navmesh, 1.0, 90.0,
        );
        assert!(planned > 0);
        assert_eq!(path[path_len - 1], target);

        let mut remaining = planned;
        for _ in 0..12 {
            remaining = step_to(
                &mut position, &mut rotation, &mut path, &mut path_len, &mut path_at,
                target, 0.25, &navmesh, 1.0, 90.0,
            );
            if remaining == 0 { break; }
        }
        assert_eq!(remaining, 0);
        assert_eq!(path_at, path_len);
        assert!((position[0] - target[0]).abs() < 1.0e-4);
        assert!((position[1] - target[1]).abs() < 1.0e-4);
        assert!((position[2] - target[2]).abs() < 1.0e-4);
        assert!(rotation[2].is_finite());
    }

    #[test]
    fn turn_rate_is_bounded_by_elapsed_time() {
        let navmesh = NavMesh::parse(&four_triangle_strip()).unwrap();
        let mut position = [0.2, 0.2, 0.0];
        let mut rotation = [0.0; 3];
        let mut path = [[0.0; 3]; MAX_PATH];
        let mut path_len = 0usize;
        let mut path_at = 0usize;

        let _ = step_to(
            &mut position, &mut rotation, &mut path, &mut path_len, &mut path_at,
            [0.8, 0.2, 0.0], 0.1, &navmesh, 0.0, 90.0,
        );
        assert!((rotation[2] - core::f32::consts::FRAC_PI_2 / 10.0).abs() < 1.0e-5);
    }
}
