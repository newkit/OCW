//! The solved roads against their terrain (spec 4.3 *Roads stay at their
//! terrain*): a way that is no bridge, no tunnel and on no detected deck
//! lies where the ground is. The height solve may smooth a road over a
//! cliff's edge, lift it to a deck or cut it into a slope by some metres;
//! a way tens of metres over or under every ground height around it was
//! dragged there by a wrong row (Teno, Tenerife, 2026-12: a path down a
//! 127 m cliff tagged `incline=up` was held level and pulled the footpaths
//! beside it up to 81 m off). Such a build stops.
//!
//! The measure is the distance outside the ground's range: how far the
//! road's height lies over the highest or under the lowest ground within
//! [`AROUND_M`]. On a cliff the ground under the centre line alone says
//! little (5 m to the side it is 40 m lower); the range does. On Tenerife's
//! 7,900 km the roads' own profiles stay within 11.9 m of it (paths on
//! cliffs) and the ramps of bridges within 13.1 m; the paths of Teno were
//! 24 – 46 m outside.

use std::collections::BTreeMap;

use ocw_world::graph::{PROFILE_STEP_M, RoadGraph};

use crate::par;
use crate::surface_solve::point_along;

/// The ground's range is taken this far around a sample (m) …
pub const AROUND_M: f64 = 30.0;
/// … at points this far apart (m, a grid).
const STEP_M: f64 = 5.0;
/// A road farther than this outside the range is far from its terrain (m):
/// above every ramp and every smoothed cliff path measured.
pub const FAR_M: f64 = 15.0;

/// A way far from its terrain: its worst sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Far {
    pub edge: usize,
    pub at_m: f64,
    /// The road's height there, and the ground's range around it (m).
    pub height_m: f64,
    pub ground_m: [f64; 2],
}

impl Far {
    /// Over the highest ground (positive) or under the lowest (m).
    pub fn off_m(&self) -> f64 {
        off(self.height_m, self.ground_m)
    }
}

fn off(h: f64, [lo, hi]: [f64; 2]) -> f64 {
    if h > hi {
        h - hi
    } else if h < lo {
        h - lo
    } else {
        0.0
    }
}

/// Every way of `g` farther than [`FAR_M`] from its terrain, the worst
/// first. `decks` are the detected decks (edge, from m, to m); `ground` the
/// elevation model (`None` where it has no data: nothing to compare).
pub fn check(
    g: &RoadGraph,
    decks: &[(usize, f64, f64)],
    ground: &(impl Fn([f64; 2]) -> Option<f64> + Sync),
) -> Vec<Far> {
    let mut decks_of: BTreeMap<usize, Vec<(f64, f64)>> = BTreeMap::new();
    for &(e, a, b) in decks {
        decks_of.entry(e).or_default().push((a, b));
    }
    let range = |c: [f64; 2]| {
        let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
        let k = (AROUND_M / STEP_M) as i32;
        for i in -k..=k {
            for j in -k..=k {
                let d = [STEP_M * f64::from(i), STEP_M * f64::from(j)];
                if d[0].hypot(d[1]) > AROUND_M + 1e-9 {
                    continue;
                }
                if let Some(h) = ground([c[0] + d[0], c[1] + d[1]]) {
                    lo = lo.min(h);
                    hi = hi.max(h);
                }
            }
        }
        [lo, hi]
    };
    let edges: Vec<usize> = (0..g.edges.len())
        .filter(|&e| {
            let e = &g.edges[e];
            !e.bridge && !e.tunnel && e.points.len() >= 2 && !e.profile.is_empty()
        })
        .collect();
    let mut out: Vec<Far> = par::map(&edges, par::threads(), |&ei| {
        let e = &g.edges[ei];
        let len = e.length_m();
        let n = e.profile.len();
        let mut worst: Option<Far> = None;
        for (i, &h) in e.profile.iter().enumerate() {
            let s = if i + 1 == n {
                len
            } else {
                (i as f64 * PROFILE_STEP_M).min(len)
            };
            if decks_of
                .get(&ei)
                .is_some_and(|d| d.iter().any(|&(a, b)| s >= a - 1.0 && s <= b + 1.0))
            {
                continue;
            }
            let c = point_along(&e.points, s);
            if ground(c).is_none_or(|y| (h - y).abs() <= FAR_M) {
                continue;
            }
            let f = Far {
                edge: ei,
                at_m: s,
                height_m: h,
                ground_m: range(c),
            };
            if f.off_m().abs() > worst.map_or(FAR_M, |w| w.off_m().abs()) {
                worst = Some(f);
            }
        }
        worst
    })
    .into_iter()
    .flatten()
    .collect();
    out.sort_by(|a, b| {
        b.off_m()
            .abs()
            .total_cmp(&a.off_m().abs())
            .then(a.edge.cmp(&b.edge))
    });
    out
}

/// Whether a way far from its terrain stops the build
/// (`OCW_TERRAIN_CHECK=list` only lists them, for looking at such a build).
pub fn stops() -> bool {
    std::env::var("OCW_TERRAIN_CHECK").map_or(true, |v| v != "list")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::graph::RoadClass;
    use ocw_world::junction::fixtures::{Road, graph};

    /// A cliff of 100 m along x = 0, the high ground west of it.
    fn cliff(p: [f64; 2]) -> Option<f64> {
        Some(if p[0] < 0.0 { 100.0 } else { 0.0 })
    }

    /// One path along the cliff's foot (`x` metres from it) at `h`.
    fn path(x: f64, h: f64) -> RoadGraph {
        let v = [[x, 0.0], [x, 200.0]];
        graph(
            &v,
            vec![Road::straight(&v, 0, 1, RoadClass::Path, 1.8, move |_| h)],
        )
    }

    /// The Teno paths: dragged 24 – 81 m off their terrain, up or down.
    #[test]
    fn a_path_dragged_off_its_terrain_is_found() {
        for (x, h, want) in [
            (60.0, 54.0, 54.0),
            (-60.0, 19.0, -81.0),
            (10.0, 124.0, 24.0),
        ] {
            let far = check(&path(x, h), &[], &cliff);
            assert_eq!(far.len(), 1, "{x} {h}");
            assert!((far[0].off_m() - want).abs() < 1e-9, "{:?}", far[0]);
        }
    }

    /// A path in the cliff's face, a road smoothed 10 m over a hollow and
    /// a place without elevation data are where they belong.
    #[test]
    fn a_path_in_a_cliff_and_a_ramp_are_not() {
        assert!(check(&path(10.0, 50.0), &[], &cliff).is_empty());
        assert!(check(&path(60.0, 13.0), &[], &cliff).is_empty());
        assert!(check(&path(60.0, 54.0), &[], &|_| None).is_empty());
    }

    /// Bridges, tunnels and detected decks leave the ground.
    #[test]
    fn structures_are_left_out() {
        for tunnel in [false, true] {
            let mut g = path(60.0, 54.0);
            g.edges[0].tunnel = tunnel;
            g.edges[0].bridge = !tunnel;
            assert!(check(&g, &[], &cliff).is_empty());
        }
        let g = path(60.0, 54.0);
        assert!(check(&g, &[(0, 0.0, 200.0)], &cliff).is_empty());
        let far = check(&g, &[(0, 0.0, 100.0)], &cliff);
        assert_eq!(far.len(), 1);
        assert!(far[0].at_m > 101.0);
    }
}
