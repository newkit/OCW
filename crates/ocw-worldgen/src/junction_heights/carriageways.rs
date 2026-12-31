//! Connections between two one-way roads in a common tunnel.
//! Road indices change when the builder cuts blocks. The cut appends
//! vertices, leaving the original portals at their existing vertices.
use super::{PORTAL_OFFSET_M, Pair, RoadGraph, TOUCH_M, cross, pos_dir, sub};
use ocw_world::graph::VertexId;
use std::collections::BTreeSet;

/// Only pairs accepted in both directions by the height plan. The
/// entrance and exit of a tunnel are recorded separately. No additional
/// field is stored in the built world.
#[derive(Default)]
pub struct SharedPortals(BTreeSet<(VertexId, VertexId)>);
impl SharedPortals {
    pub fn from_pairs(g: &RoadGraph, pairs: &[Pair]) -> Self {
        let mut out = Self::default();
        for p in pairs.iter().filter(|p| p.real.is_none()) {
            let (a, b) = (&g.edges[p.minor], &g.edges[p.major]);
            if a.tunnel && b.tunnel {
                let mut ends = [b.from, b.to];
                if a.oneway == b.oneway {
                    ends.reverse();
                }
                for (u, v) in [a.from, a.to].into_iter().zip(ends) {
                    out.0.insert((u.min(v), u.max(v)));
                }
            }
        }
        out
    }

    pub(crate) fn contains(&self, u: VertexId, v: VertexId) -> bool {
        self.0.contains(&(u.min(v), u.max(v)))
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Each lane is (edge, start station, end station). Walking both in the
/// same direction lets us compare both axes at every bend, even if an
/// entire short segment falls between two ordinary height samples.
pub(crate) fn alongside(
    g: &RoadGraph,
    cum: &[Vec<f64>],
    lanes: [(usize, f64, f64); 2],
    reach: f64,
) -> bool {
    let mut breaks = vec![0.0, 1.0];
    for (i, start, end) in lanes {
        if (end - start).abs() < 1e-6 {
            return false;
        }
        breaks.extend(
            cum[i]
                .iter()
                .map(|s| (s - start) / (end - start))
                .filter(|&t| t > 0.0 && t < 1.0),
        );
    }
    breaks.sort_by(f64::total_cmp);
    breaks.dedup_by(|a, b| (*a - *b).abs() < 1e-10);
    let at = |t: f64| {
        lanes.map(|(i, start, end)| {
            pos_dir(&g.edges[i].points, &cum[i], start + t * (end - start)).0
        })
    };
    let dot = |[x, y]: [f64; 2], p: [f64; 2]| x * p[0] + y * p[1];
    let len = |p: [f64; 2]| p[0].hypot(p[1]);
    let mut left = at(0.0);
    let mut side = 0.0;
    for (i, &t) in breaks.iter().enumerate().skip(1) {
        let right = at(t);
        let da = sub(right[0], left[0]);
        let db = sub(right[1], left[1]);
        if dot(da, db) <= len(da) * len(db) * 15_f64.to_radians().cos() {
            return false;
        }
        // On this linear interval the signed separation is linear.
        // Test both ends on each tangent, independent of edge order.
        for (points, end) in [(left, i == 1), (right, t == 1.0)] {
            let gap = sub(points[1], points[0]);
            for dir in [da, db] {
                let across = cross(dir, gap);
                if across.abs() < TOUCH_M * len(dir)
                    || across.abs() > reach * len(dir)
                    || side * across < 0.0
                {
                    return false;
                }
                // One touch margin plus half a station, measured at
                // the actual endpoint instead of the nearest sample.
                if end && dot(dir, gap).abs() >= PORTAL_OFFSET_M * len(dir) {
                    return false;
                }
                side = across;
            }
        }
        left = right;
    }
    true
}
