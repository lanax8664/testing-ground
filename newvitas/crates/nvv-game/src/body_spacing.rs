//! Horizontal clearance for combat movement, independent of the skeleton's shot targets.

use glam::{Vec2, Vec3};

#[derive(Clone, Copy)]
pub struct Body {
    pub id: u32,
    pub feet: Vec3,
    pub radius: f32,
    pub height: f32,
    pub movable: bool,
}

impl Body {
    fn neighbour(self, other: Body, extra: f32) -> Option<(Vec2, f32)> {
        if self.id == other.id || (self.feet.z - other.feet.z).abs() >= (self.height.min(other.height) * 0.75).clamp(30.0, 90.0) {
            return None;
        }
        let offset = (self.feet - other.feet).truncate();
        let reach = self.radius + other.radius;
        if offset.length_squared() > (reach + extra).powi(2) {
            return None;
        }
        let distance = offset.length();
        let normal = if distance > 1e-3 {
            offset / distance
        } else {
            // A spawn or old save can put two actors on exactly the same point.
            let angle = ((self.id ^ other.id) % 360) as f32 * std::f32::consts::TAU / 360.0;
            let direction = Vec2::from_angle(angle);
            if self.id < other.id { direction } else { -direction }
        };
        Some((normal, distance - reach))
    }
}

/// Limit a step towards an occupied spot, retaining the component along its edge.
pub fn clip(body: Body, mut step: Vec2, bodies: &[Option<Body>]) -> Vec2 {
    let extra = step.length();
    for _ in 0..2 {
        let mut changed = false;
        for &other in bodies.iter().flatten() {
            let Some((normal, gap)) = body.neighbour(other, extra) else { continue };
            let into = -step.dot(normal) - gap.max(0.0);
            if into > 0.0 {
                step += normal * into;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    step
}

/// Recover overlaps smoothly, with the whole correction on the moving actor if its
/// neighbour is the player or an actor outside this fight.
pub fn correction(body: Body, bodies: &[Option<Body>], dt: f32) -> Vec2 {
    let mut step = Vec2::ZERO;
    for &other in bodies.iter().flatten() {
        if let Some((normal, gap)) = body.neighbour(other, 0.0) {
            let share = if other.movable { 0.5 } else { 1.0 };
            step -= normal * gap * share;
        }
    }
    step.clamp_length_max(80.0 * dt)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(id: u32, feet: Vec3, radius: f32) -> Body {
        Body { id, feet, radius, height: 128.0, movable: true }
    }

    #[test]
    fn pursuit_slides_along_a_body_and_respects_both_radii() {
        let pursuer = body(1, Vec3::ZERO, 20.0);
        let creature = body(2, Vec3::X * 53.0, 30.0);
        let step = clip(pursuer, Vec2::new(12.0, 7.0), &[Some(creature)]);
        assert!((step - Vec2::new(3.0, 7.0)).length() < 0.001);
    }

    #[test]
    fn actors_on_another_floor_do_not_interfere() {
        let ground = body(1, Vec3::ZERO, 24.0);
        let upstairs = body(2, Vec3::Z * 110.0, 24.0);
        assert_eq!(clip(ground, Vec2::X * 12.0, &[Some(upstairs)]), Vec2::X * 12.0);
        assert_eq!(correction(ground, &[Some(upstairs)], 0.033), Vec2::ZERO);
    }

    #[test]
    fn overlapping_actors_separate_at_a_bounded_speed() {
        let a = body(1, Vec3::ZERO, 22.0);
        let b = body(2, Vec3::ZERO, 22.0);
        let bodies = [Some(a), Some(b)];
        let ma = correction(a, &bodies, 0.05);
        let mb = correction(b, &bodies, 0.05);
        assert!((ma.length() - 4.0).abs() < 0.001);
        assert!((ma + mb).length() < 0.001);
    }
}
