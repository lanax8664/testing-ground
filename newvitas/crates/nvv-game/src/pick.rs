//! The activation pick: what the crosshair can use, as the original's.

use glam::Vec3;

/// The activation pick, as the original's crosshair: a sphere of `fActivatePickSphereRadius`
/// 16 swept from the eye along the view, `iActivatePickLength` 150 long [observed: NVForever
/// physics.md, read from the running original].
pub const PICK_REACH: f32 = 150.0;
pub const PICK_RADIUS: f32 = 16.0;

/// Whether the activation pick (from `eye` along `dir`, `reach` long, [`PICK_RADIUS`] wide)
/// comes within `radius` of the segment `a`-`b` (a standing capsule; a point when `a` is
/// `b`), and if so how far along the view it passes closest to it (the nearer of two
/// things picked is the one in front).
pub fn capsule(eye: Vec3, dir: Vec3, a: Vec3, b: Vec3, radius: f32, reach: f32) -> Option<f32> {
    // The closest points of the two segments [the standard segment-segment closest point].
    let d1 = dir * reach;
    let d2 = b - a;
    let r = eye - a;
    let (aa, e, f) = (d1.dot(d1), d2.dot(d2), d2.dot(r));
    let (s, t) = if e <= 1e-6 {
        ((-d1.dot(r) / aa).clamp(0.0, 1.0), 0.0)
    } else {
        let c = d1.dot(r);
        let bb = d1.dot(d2);
        let denom = aa * e - bb * bb;
        let mut s = if denom > 1e-6 { ((bb * f - c * e) / denom).clamp(0.0, 1.0) } else { 0.0 };
        let mut t = (bb * s + f) / e;
        if t < 0.0 {
            t = 0.0;
            s = (-c / aa).clamp(0.0, 1.0);
        } else if t > 1.0 {
            t = 1.0;
            s = ((bb - c) / aa).clamp(0.0, 1.0);
        }
        (s, t)
    };
    let gap = (eye + d1 * s - (a + d2 * t)).length();
    (gap <= radius + PICK_RADIUS).then_some(s * reach)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_person_ahead_is_picked_and_one_aside_or_far_is_not() {
        let eye = Vec3::new(0.0, 0.0, 112.0);
        let dir = Vec3::X;
        let (a, b) = (Vec3::new(100.0, 0.0, 10.0), Vec3::new(100.0, 0.0, 118.0));
        let t = capsule(eye, dir, a, b, 20.0, PICK_REACH).expect("ahead");
        assert!((t - 100.0).abs() < 1.0, "closest at its axis, {t}");
        // Two metres to the side: not picked.
        assert!(capsule(eye, dir, a + Vec3::Y * 200.0, b + Vec3::Y * 200.0, 20.0, PICK_REACH).is_none());
        // Behind the player: not picked.
        assert!(capsule(eye, dir, a - Vec3::X * 200.0, b - Vec3::X * 200.0, 20.0, PICK_REACH).is_none());
        // Ahead but beyond the reach (its front 250 away): not picked.
        assert!(capsule(eye, dir, a + Vec3::X * 170.0, b + Vec3::X * 170.0, 20.0, PICK_REACH).is_none());
    }

    #[test]
    fn looking_down_at_a_point_on_the_floor() {
        let eye = Vec3::new(0.0, 0.0, 112.0);
        let to = Vec3::new(80.0, 0.0, 0.0) - eye;
        let p = Vec3::new(80.0, 0.0, 0.0);
        assert!(capsule(eye, to.normalize(), p, p, 30.0, PICK_REACH).is_some());
        assert!(capsule(eye, Vec3::X, p, p, 30.0, PICK_REACH).is_none(), "looking level over it");
    }
}
