//! Touch input for the Vita lock. NVForever runs the lock's rules.
use glam::Vec2;

pub const CENTRE: Vec2 = Vec2::new(445.0, 281.0);
pub const TORQUE_PAD: [f32; 4] = [712.0, 322.0, 191.0, 91.0];

#[derive(Clone, Copy, Debug, Default)]
pub struct Touch {
    gesture: Gesture,
}

#[derive(Clone, Copy, Debug, Default)]
enum Gesture {
    #[default]
    Idle,
    Ignore,
    Pin(Vec2),
    Torque,
}

impl Touch {
    /// A finger already on the screen when the lock opens must lift before it can act.
    pub fn begin(&mut self, held: bool) {
        self.gesture = if held { Gesture::Ignore } else { Gesture::Idle };
    }

    /// The initial touch chooses the action for the whole gesture. On the upper arc a
    /// drag follows the angle around the cylinder; elsewhere it is a horizontal drag.
    pub fn step(&mut self, point: Option<Vec2>) -> (f32, bool) {
        let Some(point) = point else {
            self.gesture = Gesture::Idle;
            return (0.0, false);
        };
        match self.gesture {
            Gesture::Idle => {
                let [x, y, w, h] = TORQUE_PAD;
                let torque = point.x >= x && point.x < x + w && point.y >= y && point.y < y + h;
                self.gesture = if torque { Gesture::Torque } else { Gesture::Pin(point) };
                (0.0, torque)
            }
            Gesture::Pin(before) => {
                self.gesture = Gesture::Pin(point);
                let a = before - CENTRE;
                let b = point - CENTRE;
                let degrees = if a.y <= 0.0 && b.y <= 0.0 && a.length_squared().min(b.length_squared()) > 35.0 * 35.0 {
                    (a.perp_dot(b).atan2(a.dot(b))).to_degrees()
                } else {
                    (point.x - before.x) * 0.4
                };
                (degrees.clamp(-45.0, 45.0), false)
            }
            Gesture::Ignore => (0.0, false),
            Gesture::Torque => (0.0, true),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_follows_the_upper_arc_clockwise_without_turning_the_lock() {
        let mut touch = Touch::default();
        assert_eq!(touch.step(Some(CENTRE - Vec2::Y * 100.0)), (0.0, false));
        let (delta, torque) = touch.step(Some(CENTRE + Vec2::new(50.0, -86.6)));
        assert!((delta - 30.0).abs() < 0.01 && !torque);
        assert!(!touch.step(Some(Vec2::new(750.0, 350.0))).1);
    }

    #[test]
    fn torque_requires_a_new_contact_and_releases_at_lift() {
        let mut touch = Touch::default();
        let pad = Vec2::new(750.0, 350.0);
        touch.begin(true);
        assert!(!touch.step(Some(pad)).1);
        touch.step(None);
        assert!(touch.step(Some(pad)).1);
        assert!(touch.step(Some(CENTRE)).1);
        assert_eq!(touch.step(None), (0.0, false));
    }
}
