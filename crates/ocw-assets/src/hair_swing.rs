//! The ponytails and braids swing as the rider rides (spec 14 Phase 4,
//! 4S F4): each lock that hangs free is a short chain of
//! [`crate::hair::SWING_SEGMENTS`] joints (`crate::rider::swing_chains`);
//! every joint is a damped spring that follows a target – the sway of the
//! pedal stroke (once per crank turn sideways, a small bounce twice), the
//! airflow of the speed streaming it back, the side wind with its gusts,
//! and gravity as the head tilts – the lower joints whipped by the ones
//! above. Pure and deterministic, stepped by the renderer for near riders
//! only ([`NEAR_M`]); far riders keep the still pose (their far model has
//! no joints).
//!
//! Angles per joint (rad, relative to the joint above): `x` back (the
//! tip away from the neck, +z), `y` to the side (the rider's left, +x).
//! Every joint is clamped to its share of [`MAX_BACK`], [`MAX_FORWARD`]
//! and [`MAX_SIDE`], so the whole lock never turns further – whatever the
//! speed, the wind or the frame time (`crate::hair`'s tests check the
//! clamped corners against the helmets and the head).

use crate::stable::Stable;
use glam::{Quat, Vec2, Vec3};

use crate::hair::SWING_SEGMENTS as N;

/// The whole lock's furthest turn back (rad): the tip away from the neck.
pub const MAX_BACK: f32 = 0.55;
/// … forward, towards the neck (rad).
pub const MAX_FORWARD: f32 = 0.1;
/// … to either side (rad).
pub const MAX_SIDE: f32 = 0.32;
/// Riders within this distance of the camera swing (m); beyond it they
/// keep the still pose.
pub const NEAR_M: f32 = 25.0;

/// Each joint's share of the lock's turn (root first; they add up to 1).
const SHARE: [f32; N] = [0.45, 0.33, 0.22];
/// Each joint's natural frequency (Hz) and the damping ratio.
const HZ: [f32; N] = [1.4, 1.9, 2.6];
const DAMPING: f32 = 0.32;
/// How much a joint is whipped by the acceleration of the one above.
const WHIP: f32 = 0.45;
/// The longest step integrated at once (s); a longer frame is split.
const SUBSTEP: f32 = 1.0 / 240.0;
/// A frame longer than this (s) counts as this long (a stall).
const MAX_DT: f32 = 0.1;

/// What drives the swing in one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Input {
    /// The frame's time (s).
    pub dt: f32,
    pub cadence_rpm: f32,
    pub speed_mps: f32,
    /// The wind across the rider (m/s, + from the rider's right: it
    /// blows the hair to the left).
    pub wind_side_mps: f32,
    /// The gust's envelope (0 … 1).
    pub gust: f32,
    /// Gravity in the head's frame (unit; (0, −1, 0) upright).
    pub gravity: Vec3,
    /// The game time (s), for the gusts' flutter.
    pub time_s: f32,
}

impl Default for Input {
    fn default() -> Self {
        Self {
            dt: 0.0,
            cadence_rpm: 0.0,
            speed_mps: 0.0,
            wind_side_mps: 0.0,
            gust: 0.0,
            gravity: Vec3::NEG_Y,
            time_s: 0.0,
        }
    }
}

/// One lock's swing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Swing {
    angle: [Vec2; N],
    vel: [Vec2; N],
    /// The crank's phase (rad).
    phase: f32,
    /// The rider's and the lock's own offset (rad), so two riders – and
    /// the two braids of one – do not swing in step.
    seed: f32,
}

impl Swing {
    /// At rest, with an offset from `seed` (rider id, lock).
    pub fn new(seed: u32) -> Self {
        Self {
            angle: [Vec2::ZERO; N],
            vel: [Vec2::ZERO; N],
            phase: 0.0,
            seed: (seed.wrapping_mul(2_654_435_761) >> 8) as f32 / (1u32 << 24) as f32
                * std::f32::consts::TAU,
        }
    }

    /// The whole lock's target turn (back, side) for `i`.
    pub fn target(&self, i: &Input) -> Vec2 {
        let pedalling = (i.cadence_rpm / 40.0).clamp(0.0, 1.0);
        let ph = self.phase + self.seed;
        // The pedal stroke: the shoulders and the head rock once per
        // turn, the body bobs twice.
        let side = 0.07 * pedalling * ph.sin();
        let bob = 0.03 * pedalling * (2.0 * ph).sin();
        // The airflow streams the lock back.
        let v = i.speed_mps.max(0.0);
        let air = 0.42 * (1.0 - (-v * v / 160.0).exp());
        // The side wind and its gusts' flutter.
        let wind = 0.018 * i.wind_side_mps.clamp(-25.0, 25.0);
        let flutter =
            i.gust.clamp(0.0, 1.0) * 0.08 * (i.time_s * 7.3 + self.seed).sin() * (1.0 + 0.3 * air);
        // Gravity as the head tilts (upright: none).
        let g = i.gravity.normalize_or(Vec3::NEG_Y);
        let back_g = g.z.atan2_st(-g.y);
        let side_g = g.x.atan2_st(-g.y);
        Vec2::new(
            bob + air + 0.6 * back_g,
            side - wind + flutter + 0.6 * side_g,
        )
    }

    /// One frame.
    pub fn step(&mut self, i: &Input) {
        let dt = if i.dt.is_finite() {
            i.dt.clamp(0.0, MAX_DT)
        } else {
            0.0
        };
        if dt == 0.0 {
            return;
        }
        let rate = (i.cadence_rpm.max(0.0) / 60.0) * std::f32::consts::TAU;
        let n = (dt / SUBSTEP).ceil().max(1.0) as usize;
        let h = dt / n as f32;
        for _ in 0..n {
            self.phase = (self.phase + rate * h) % std::f32::consts::TAU;
            let target = self.target(i);
            let mut above = Vec2::ZERO;
            for j in 0..N {
                let w = HZ[j] * std::f32::consts::TAU;
                let want = target * SHARE[j];
                let acc =
                    (want - self.angle[j]) * w * w - self.vel[j] * 2.0 * DAMPING * w - above * WHIP;
                self.vel[j] += acc * h;
                self.angle[j] += self.vel[j] * h;
                above = acc;
                // Clamped to the joint's share of the limits.
                let lo = Vec2::new(-MAX_FORWARD, -MAX_SIDE) * SHARE[j];
                let hi = Vec2::new(MAX_BACK, MAX_SIDE) * SHARE[j];
                let c = self.angle[j].clamp(lo, hi);
                if c.x != self.angle[j].x {
                    self.vel[j].x = 0.0;
                }
                if c.y != self.angle[j].y {
                    self.vel[j].y = 0.0;
                }
                self.angle[j] = c;
            }
        }
    }

    /// Back to the still pose (a far rider).
    pub fn rest(&mut self) {
        self.angle = [Vec2::ZERO; N];
        self.vel = [Vec2::ZERO; N];
    }

    /// The joints' angles (back, side; rad, each relative to the joint
    /// above).
    pub fn angles(&self) -> [Vec2; N] {
        self.angle
    }

    /// The whole lock's turn (back, side): the joints' angles added.
    pub fn total(&self) -> Vec2 {
        self.angle.iter().copied().sum()
    }

    /// Each joint's rotation relative to the joint above.
    pub fn rotations(&self) -> [Quat; N] {
        self.angle.map(rotation)
    }

    /// [`Self::rotations`] for a lock that uses `reach` of the range
    /// (`crate::hair::swing_reach`: the braids at the sides half).
    pub fn rotations_at(&self, reach: f32) -> [Quat; N] {
        let r = reach.clamp(0.0, 1.0);
        self.angle.map(|a| rotation(a * r))
    }
}

/// The rotation of a joint turned `a` (back, side): the tip of a lock
/// hanging down (−y) moves back (+z) and to the left (+x).
pub fn rotation(a: Vec2) -> Quat {
    Quat::from_rotation_z(a.y) * Quat::from_rotation_x(-a.x)
}

/// The still pose: every joint unturned.
pub fn still() -> [Quat; N] {
    [Quat::IDENTITY; N]
}

/// Whether a rider `distance` m from the camera swings.
pub fn active(distance: f32) -> bool {
    distance <= NEAR_M
}

/// The corners of the swing's range: every joint at its share of the
/// limits, all one way (the furthest the whole lock turns).
pub fn corners() -> Vec<[Vec2; N]> {
    let mut out = Vec::new();
    for back in [-MAX_FORWARD, 0.0, MAX_BACK] {
        for side in [-MAX_SIDE, 0.0, MAX_SIDE] {
            out.push(SHARE.map(|s| Vec2::new(back, side) * s));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ride(cadence: f32, speed: f32, wind: f32, gust: f32) -> Input {
        Input {
            dt: 1.0 / 60.0,
            cadence_rpm: cadence,
            speed_mps: speed,
            wind_side_mps: wind,
            gust,
            ..Default::default()
        }
    }

    /// At rest (no pedalling, no speed, no wind, upright) nothing moves.
    #[test]
    fn a_still_rider_keeps_the_rest_pose() {
        let mut s = Swing::new(7);
        for _ in 0..600 {
            s.step(&ride(0.0, 0.0, 0.0, 0.0));
        }
        assert!(s.total().length() < 1e-6, "{:?}", s.total());
        assert_eq!(rotation(Vec2::ZERO), Quat::IDENTITY);
    }

    /// Pedalling sways the lock from side to side once per crank turn, a
    /// little (a few degrees); the speed streams it back.
    #[test]
    fn pedalling_and_speed_swing_it_a_little() {
        let mut s = Swing::new(3);
        let (mut lo, mut hi) = (f32::MAX, f32::MIN);
        let mut back = 0.0f32;
        for k in 0..1200 {
            s.step(&ride(90.0, 9.0, 0.0, 0.0));
            if k > 600 {
                lo = lo.min(s.total().y);
                hi = hi.max(s.total().y);
                back += s.total().x / 600.0;
            }
        }
        let sway = (hi - lo).to_degrees();
        assert!((2.0..=12.0).contains(&sway), "sway {sway}°");
        assert!(back > 0.1 && back < MAX_BACK, "back {back}");
        // Faster: further back.
        let mut fast = Swing::new(3);
        for _ in 0..1200 {
            fast.step(&ride(90.0, 16.0, 0.0, 0.0));
        }
        assert!(fast.total().x > back);
    }

    /// The wind from the right blows it to the left.
    #[test]
    fn the_side_wind_blows_it_over() {
        let mut s = Swing::new(1);
        for _ in 0..900 {
            s.step(&ride(0.0, 0.0, 8.0, 0.0));
        }
        assert!(s.total().y < -0.05, "{:?}", s.total());
    }

    /// Never past the limits and never unstable: at 30 m/s in a storm,
    /// with gusts, any cadence and frame times from a millisecond to a
    /// stall (and nonsense), the angles stay finite and within the
    /// limits, and the lock settles again afterwards.
    #[test]
    fn the_swing_is_bounded_and_stable() {
        let mut s = Swing::new(11);
        let dts = [0.001, 1.0 / 144.0, 1.0 / 30.0, 0.25, 2.0, f32::NAN, -1.0];
        for k in 0..20_000 {
            let i = Input {
                dt: dts[k % dts.len()],
                cadence_rpm: (k % 200) as f32,
                speed_mps: 30.0,
                wind_side_mps: if k % 3000 < 1500 { 40.0 } else { -40.0 },
                gust: 1.0,
                gravity: Vec3::new(0.3, -0.6, 0.8),
                time_s: k as f32 * 0.01,
            };
            s.step(&i);
            for (j, a) in s.angles().iter().enumerate() {
                assert!(a.is_finite(), "{k}: {a}");
                assert!(a.x <= MAX_BACK * SHARE[j] + 1e-6 && a.x >= -MAX_FORWARD * SHARE[j] - 1e-6);
                assert!(a.y.abs() <= MAX_SIDE * SHARE[j] + 1e-6);
            }
            let t = s.total();
            assert!(
                t.x <= MAX_BACK + 1e-5
                    && t.x >= -MAX_FORWARD - 1e-5
                    && t.y.abs() <= MAX_SIDE + 1e-5
            );
        }
        for _ in 0..3000 {
            s.step(&ride(0.0, 0.0, 0.0, 0.0));
        }
        assert!(s.total().length() < 1e-3, "{:?}", s.total());
    }

    /// Near riders swing, far riders keep the still pose (the renderer
    /// sets [`still`] and stops stepping them).
    #[test]
    fn far_riders_keep_the_still_pose() {
        assert!(active(3.0) && active(NEAR_M) && !active(NEAR_M + 0.1));
        let mut s = Swing::new(5);
        for _ in 0..300 {
            s.step(&ride(90.0, 12.0, 5.0, 0.5));
        }
        assert!(s.total().length() > 0.01);
        s.rest();
        assert_eq!(s.rotations(), still());
    }

    /// The rotation's directions: back moves a hanging tip to +z, side
    /// to +x; the corners reach the limits.
    #[test]
    fn rotations_and_corners() {
        let tip = Vec3::NEG_Y;
        assert!((rotation(Vec2::new(0.3, 0.0)) * tip).z > 0.25);
        assert!((rotation(Vec2::new(0.0, 0.3)) * tip).x > 0.25);
        let c = corners();
        assert_eq!(c.len(), 9);
        let total = |a: &[Vec2; N]| a.iter().copied().sum::<Vec2>();
        assert!(c.iter().any(|a| (total(a).x - MAX_BACK).abs() < 1e-6));
        assert!(c.iter().any(|a| (total(a).y + MAX_SIDE).abs() < 1e-6));
    }
}
