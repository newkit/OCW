//! A made-up world of two ways beside each other at different heights
//! (used by the tests of `ocw-world`, `ocw-sim`, `ocw-render` and
//! `world-builder`), as Andorra la Vella's twin carriageways: the lower one
//! runs east at 100 m, mapped in two pieces; the upper one leaves its level,
//! runs beside it `up_m` higher for 240 m and comes down again.

use crate::graph::{Oneway, RoadClass, RoadGraph};
use crate::junction::fixtures::{Road, graph};
use crate::package::WorldPackage;

/// The lower road's surface (m), its centre line's z and its ends (x).
pub const LOWER_Y: f64 = 100.0;
pub const LOWER_Z: f64 = 500.0;
pub const FROM_X: f64 = 300.0;
pub const TO_X: f64 = 700.0;
/// Edge indices: the lower road's two pieces (split at x = 500), the upper.
pub const LOWER: [usize; 2] = [0, 1];
pub const UPPER: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    /// The upper road's height above the lower one (m).
    pub up_m: f64,
    /// The distance between the centre lines (m; the upper one north).
    pub apart_m: f64,
    pub upper: (RoadClass, f64),
    pub lower: (RoadClass, f64),
    /// Both one-way: twin carriageways.
    pub twin: bool,
}

impl Default for Shape {
    fn default() -> Self {
        Self {
            up_m: 1.4,
            apart_m: 6.0,
            upper: (RoadClass::Primary, 7.0),
            lower: (RoadClass::Primary, 7.0),
            twin: true,
        }
    }
}

/// How much of its height the upper road has at `x` (0 – 1).
pub fn share(x: f64) -> f64 {
    let d = (x - FROM_X).min(TO_X - x);
    ((d - 40.0) / 40.0).clamp(0.0, 1.0)
}

pub fn roads(s: &Shape) -> RoadGraph {
    let z = LOWER_Z - s.apart_m;
    let v = [
        [FROM_X, LOWER_Z],
        [500.0, LOWER_Z],
        [TO_X, LOWER_Z],
        [FROM_X, z],
        [TO_X, z],
    ];
    let lower = |a, b| Road::straight(&v, a, b, s.lower.0, s.lower.1, |_| LOWER_Y);
    let up = s.up_m;
    let mut g = graph(
        &v,
        vec![
            lower(0, 1),
            lower(1, 2),
            Road::straight(&v, 3, 4, s.upper.0, s.upper.1, move |l| {
                LOWER_Y + up * share(FROM_X + l)
            }),
        ],
    );
    if s.twin {
        for e in &mut g.edges {
            e.oneway = Oneway::Forward;
        }
    }
    g
}

/// The world of [`roads`]: its ground just under the upper road north of
/// the middle between the two and under the lower one south of it.
pub fn world(s: &Shape) -> WorldPackage {
    let mid = LOWER_Z - s.apart_m / 2.0;
    let up = s.up_m;
    crate::passages::fixture::package("Ledge", roads(s), &move |x, z| {
        LOWER_Y - 0.08 + if z < mid { up * share(x) } else { 0.0 }
    })
}

/// As [`world`], but the lower road ends at x = 500 and the ground drops
/// right beside the upper one, so its bank reaches wide where nothing lies
/// beside it. The upper road is edge 1.
pub fn world_with_an_end(s: &Shape) -> WorldPackage {
    let edge = LOWER_Z - s.apart_m + s.upper.1 / 2.0;
    let up = s.up_m;
    let mut g = roads(s);
    g.edges.remove(LOWER[1]);
    crate::passages::fixture::package("Ledge end", g, &move |x, z| {
        LOWER_Y - 0.08 + if z < edge { up * share(x) } else { 0.0 }
    })
}
