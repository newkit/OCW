//! The road under the riders, bikes and cars (spec 4.6.7 *The road below
//! them*): a small thing on a road gets most of its light from below from
//! the road, not from the meadow beside it.
//!
//! The ground's colour ([`super::Ground`]) is the land's mean over tens of
//! metres, right for a house or a crown. A rider's chin 1.5 m over a road
//! seven metres wide sees nine tenths road. [`RoadBelow`] is that road: a
//! straight strip through the rider's place with its own light, and
//! [`RoadBelow::share`] how much of the ground a surface sees is it, from
//! the exact irradiance of an endless strip on surfaces facing down, across
//! and along it (`pbr_ambient::road_share` in the shader). Beside the road,
//! high over it and far down it the land's light is left.

use std::f32::consts::PI;

use bevy::prelude::*;

/// The road counts to here along it (m), less from the first distance on:
/// it is a straight line only near the rider.
pub const ALONG_M: [f32; 2] = [30.0, 60.0];
/// Nothing is nearer to the road than this (m).
pub const LEAST_M: f32 = 0.05;

/// The road under the rider with the light it sends up, in shares of the
/// flat ambient light like [`super::Hemisphere`]'s ground.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RoadBelow {
    /// A point on its middle line (drawn metres).
    pub at: Vec3,
    /// Its direction (x, z).
    pub dir: Vec2,
    /// Half its width (m); 0: no road.
    pub half_m: f32,
    /// Its rise over run.
    pub grade: f32,
    /// What it sends up where the sun does not reach, …
    pub ground: Vec3,
    /// … and what the sun adds.
    pub sun: Vec3,
}

/// The vectors of a [`RoadBelow`] in the globals.
pub const VECTORS: usize = 4;

impl RoadBelow {
    /// As `pbr_ambient.wesl` reads it.
    pub fn vectors(&self) -> [Vec4; VECTORS] {
        [
            self.ground.extend(self.half_m),
            self.sun.extend(self.grade),
            self.at.extend(0.0),
            Vec4::new(self.dir.x, self.dir.y, 0.0, 0.0),
        ]
    }

    /// How much of the light from below is the road's (0 – 1) on a surface
    /// at `p` with the normal `n`.
    pub fn share(&self, p: Vec3, n: Vec3) -> f32 {
        if self.half_m <= 0.0 {
            return 0.0;
        }
        let right = Vec2::new(-self.dir.y, self.dir.x);
        let d = Vec2::new(p.x - self.at.x, p.z - self.at.z);
        let (along, side) = (d.dot(self.dir), d.dot(right));
        let h = (p.y - self.at.y - along * self.grade).max(LEAST_M);
        // The edges to the right and to the left, and the cosine and sine of
        // the angle to them from straight down.
        let edge = Vec2::new(self.half_m - side, self.half_m + side);
        let sin = edge / Vec2::new(edge.x.hypot(h), edge.y.hypot(h));
        let cos = |x: f32| h / x.hypot(h);
        let over = Vec2::new(n.x, n.z);
        let (across, ahead) = (over.dot(right), over.dot(self.dir));
        let down = 0.5 * (sin.x + sin.y);
        // Of the quarter of all directions it sees, what lies on its side.
        let facing = if across >= 0.0 {
            edge
        } else {
            Vec2::new(edge.y, edge.x)
        };
        let beside = cos((-facing.y).max(0.0)) - cos(facing.x.max(0.0));
        let ahead_of = ((edge.x / h).atan() + (edge.y / h).atan()) / PI;
        let share =
            down * (-n.y).max(0.0).powi(2) + beside * across * across + ahead_of * ahead * ahead;
        let [a, b] = ALONG_M;
        let t = ((along.abs() - a) / (b - a)).clamp(0.0, 1.0);
        (share * (1.0 - t * t * (3.0 - 2.0 * t))).clamp(0.0, 1.0)
    }
}
