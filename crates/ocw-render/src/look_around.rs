//! The *look around* view (spec 3.2.9, *Look around with the
//! phone*): the camera stands on the ground at the device's real place, at
//! eye height, and looks where the back of the phone points. The app
//! writes [`crate::RideView::look_around`]; `camera::follow` puts the
//! camera there. The other cameras keep their settings meanwhile.
//! Nothing here is logged, and the view prints no value.

use crate::Ground;
use crate::camera::CameraObstacles;

/// Eye height above the ground (m).
pub const EYE_HEIGHT_M: f64 = 1.6;
/// The picture's longer side shows this much (degrees), upright and
/// sideways alike: as a phone's own camera does.
pub const LONG_SIDE_DEG: f64 = 65.0;
/// How far a place inside a building is moved to stand beside it (m).
const OUT_OF_HOUSE_M: f64 = 80.0;
/// Staying where one stands is worth this detour (m): no hopping from one
/// side of a house to the other while the place trembles.
const STAY_M: f64 = 8.0;
/// The walk to a new spot (time constant, s); farther than [`JUMP_M`]: at
/// once.
const WALK_S: f64 = 0.5;
const JUMP_M: f64 = 60.0;

/// The camera of the look-around view.
#[derive(Clone, Copy, PartialEq)]
pub struct LookView {
    /// The eye (drawn metres, y up).
    pub eye: [f64; 3],
    /// Where it looks and where the picture's upper edge lies (unit
    /// vectors at right angles).
    pub look: [f64; 3],
    pub up: [f64; 3],
}

impl std::fmt::Debug for LookView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LookView(kept to this device)")
    }
}

/// The view's (horizontal, vertical) angle (degrees) in a picture of this
/// aspect (width / height).
pub fn fov_deg(aspect: f64) -> (f64, f64) {
    let aspect = if aspect.is_finite() && aspect > 0.0 {
        aspect
    } else {
        1.0
    };
    let long = (LONG_SIDE_DEG / 2.0).to_radians().tan();
    let deg = |t: f64| 2.0 * t.atan().to_degrees();
    if aspect >= 1.0 {
        (LONG_SIDE_DEG, deg(long / aspect))
    } else {
        (deg(long * aspect), LONG_SIDE_DEG)
    }
}

/// Where the eye stands: outdoors, even if the device is in a house or
/// its reading a few metres off, and without hopping.
#[derive(Clone, Copy, Default)]
pub struct Standing {
    /// The spot walked to, and the eye now.
    spot: Option<[f64; 2]>,
    eye: Option<[f64; 3]>,
}

fn apart(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl Standing {
    /// One frame at the place `at`; `None` where the ground is not loaded.
    pub fn step(
        &mut self,
        ground: &Ground,
        obstacles: Option<&CameraObstacles>,
        at: [f64; 2],
        dt_s: f64,
    ) -> Option<[f64; 3]> {
        let spot = self.spot(&*ground.0, obstacles, at)?;
        self.spot = Some(spot);
        let now = match self.eye {
            Some([x, _, z]) if apart([x, z], spot) < JUMP_M => {
                let k = 1.0 - (-dt_s.max(0.0) / WALK_S).exp();
                [x + (spot[0] - x) * k, z + (spot[1] - z) * k]
            }
            _ => spot,
        };
        let y = (ground.0)(now[0], now[1])? + EYE_HEIGHT_M;
        let y = match self.eye {
            // (A kerb or a terrace is a step, not a jolt.)
            Some([x, was, z]) if apart([x, z], now) < 1.0 && (y - was).abs() < 5.0 => {
                was + (y - was) * (1.0 - (-dt_s.max(0.0) / 0.1).exp())
            }
            _ => y,
        };
        let eye = [now[0], y, now[1]];
        self.eye = Some(eye);
        Some(eye)
    }

    /// The nearest free spot; the one of before while it is about as near.
    fn spot(
        &self,
        ground: &dyn Fn(f64, f64) -> Option<f64>,
        obstacles: Option<&CameraObstacles>,
        at: [f64; 2],
    ) -> Option<[f64; 2]> {
        ground(at[0], at[1])?;
        let Some(obstacles) = obstacles.filter(|o| !o.is_empty()) else {
            return Some(at);
        };
        let free = |p: [f64; 2]| {
            ground(p[0], p[1])
                .is_some_and(|g| obstacles.top_at(p[0], p[1]).is_none_or(|top| top < g + 0.5))
        };
        if free(at) {
            return Some(at);
        }
        let mut best = None;
        let mut r = 1.0;
        'rings: while r <= OUT_OF_HOUSE_M {
            let n = ((r * 2.0) as usize).clamp(8, 48);
            for i in 0..n {
                let a = i as f64 / n as f64 * std::f64::consts::TAU;
                let p = [at[0] + a.cos() * r, at[1] + a.sin() * r];
                // One more metre from the wall: not the nose at it.
                let q = [at[0] + a.cos() * (r + 1.0), at[1] + a.sin() * (r + 1.0)];
                if free(p) && free(q) {
                    best = Some((q, r + 1.0));
                    break 'rings;
                }
            }
            r += 1.0;
        }
        if let Some(s) = self.spot
            && best.is_none_or(|(_, r)| apart(s, at) <= r + STAY_M)
            && free(s)
        {
            return Some(s);
        }
        // (A house without an outside: over its middle there is none.)
        Some(best.map_or(at, |(p, _)| p))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::camera::{ObstacleLayer, SolidFootprints};
    use std::sync::Arc;

    fn flat(h: f64) -> Ground {
        Ground(Arc::new(move |x, _| (x.abs() < 1000.0).then_some(h)))
    }

    fn house() -> CameraObstacles {
        let mut o = CameraObstacles::default();
        let ring = vec![[-10.0, -6.0], [10.0, -6.0], [10.0, 6.0], [-10.0, 6.0]];
        let solid = SolidFootprints::new([(ring, 110.0f32)]);
        o.insert(
            ObstacleLayer {
                kind: "buildings",
                package: 0,
                tile: (0, 0),
            },
            move |x, z| solid.top_at(x, z),
        );
        o
    }

    #[test]
    fn it_stands_at_eye_height_and_waits_for_the_ground() {
        let mut s = Standing::default();
        assert_eq!(s.step(&flat(100.0), None, [2000.0, 0.0], 0.016), None);
        let eye = s.step(&flat(100.0), None, [5.0, 7.0], 0.016).unwrap();
        assert_eq!(eye, [5.0, 101.6, 7.0]);
        // It walks after the place.
        let eye = s.step(&flat(100.0), None, [15.0, 7.0], 0.016).unwrap();
        assert!(eye[0] > 5.0 && eye[0] < 6.0, "{}", eye[0]);
    }

    #[test]
    fn a_place_in_a_house_stands_beside_it_and_stays_there() {
        let (g, o) = (flat(100.0), house());
        let mut s = Standing::default();
        let eye = s.step(&g, Some(&o), [0.0, 1.0], 0.016).unwrap();
        assert!((eye[1] - 101.6).abs() < 1e-9, "not on the roof: {}", eye[1]);
        assert!(o.top_at(eye[0], eye[2]).is_none());
        assert!(eye[2] > 6.5 && eye[2] < 9.0, "the near side: {}", eye[2]);
        // The place trembles over the middle: the eye keeps its side.
        for i in 0..200 {
            let z = if i % 2 == 0 { -1.0 } else { 1.0 };
            let e = s.step(&g, Some(&o), [0.0, z], 0.016).unwrap();
            assert!(e[2] > 6.0, "{}", e[2]);
        }
    }

    #[test]
    fn the_angle_of_view_is_the_same_upright_and_sideways() {
        let (h, v) = fov_deg(390.0 / 844.0);
        assert!(
            (v - LONG_SIDE_DEG).abs() < 1e-9 && (h - 32.8).abs() < 0.1,
            "{h}"
        );
        let (h2, v2) = fov_deg(844.0 / 390.0);
        assert!((h2 - v).abs() < 1e-9 && (v2 - h).abs() < 1e-9);
    }
}
