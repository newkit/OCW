//! Warning signs at the ends of a road closed for bikes (spec 14 Phase 16,
//! 16H Q6: "put warning signs, but let it be ridable"): a world patch's
//! `road` operation with `bike = "closed"` keeps the road drawn and in
//! the rideable network; the package gets a "no bicycles" sign
//! ([`ObstacleKind::NoBikeSign`], section `OBST`) at each end of the
//! closed edges – where they meet a road that is not closed, or end.
//!
//! Each sign stands a few metres into the closed road, on the right of a
//! rider who comes onto it, beside the carriageway (its half width plus
//! [`SIDE_M`]), facing that rider – never in a road: a spot inside any
//! road's carriageway (at a junction) moves further along or to the other
//! side. Pure; the same in the world builder and the tests.
//!
//! The same signs stand at the ends of the roads OSM closes for bikes
//! (spec 2.2.1, decision 2026-12-17: "Include all the roads into the map.
//! the ones with bicycle=no get a sign post indicating that but are still
//! rideable", widened the same day to every road: `bicycle=no`, motorways
//! and `motorroad=yes` roads, `access=no|private` and `vehicle=no` without
//! bicycle access), and a "dismount" sign ([`ObstacleKind::DismountSign`])
//! at the ends of `bicycle=dismount` roads: a stretch of such edges gets a
//! sign where a road that is not in it meets it (its ends and any side
//! road joining it) – not where two of its edges meet, not at a dead end
//! (nobody comes onto it there) and not where it leaves the region (a
//! boundary vertex: it goes on in the next one). At a tunnel's mouth the
//! sign stands before the portal, outside.

use std::collections::{BTreeSet, HashMap};

use crate::graph::{RoadGraph, VertexId};
use crate::obstacles::{ObstacleKind, PointObstacle};

/// The sign's height (pole and plate, m).
pub const HEIGHT_M: f32 = 2.3;
/// How far into the closed road the sign stands (m).
pub const IN_M: f64 = 4.0;
/// How far beyond the carriageway's edge (m).
pub const SIDE_M: f64 = 0.9;
/// The least room between two signs (m).
pub const APART_M: f64 = 1.0;
/// The least room between a sign and any road's carriageway (m).
pub const CLEAR_M: f64 = 0.4;

fn seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dz * dz;
    let t = if l2 > 0.0 {
        (((p[0] - a[0]) * dx + (p[1] - a[1]) * dz) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (p[0] - a[0] - t * dx).hypot(p[1] - a[1] - t * dz)
}

/// How far `p` is outside the carriageway of the nearest road (negative:
/// inside one).
pub fn clearance(graph: &RoadGraph, p: [f64; 2]) -> f64 {
    graph
        .edges
        .iter()
        .map(|e| {
            let d = e
                .points
                .windows(2)
                .map(|w| seg_dist(p, w[0], w[1]))
                .fold(f64::INFINITY, f64::min);
            d - e.width_m / 2.0
        })
        .fold(f64::INFINITY, f64::min)
}

/// The point `d` metres along `pts` and the direction there.
fn along(pts: &[[f64; 2]], d: f64) -> ([f64; 2], [f64; 2]) {
    let mut left = d;
    for w in pts.windows(2) {
        let (dx, dz) = (w[1][0] - w[0][0], w[1][1] - w[0][1]);
        let l = dx.hypot(dz);
        if l < 1e-9 {
            continue;
        }
        let t = [dx / l, dz / l];
        if left <= l {
            return ([w[0][0] + t[0] * left, w[0][1] + t[1] * left], t);
        }
        left -= l;
    }
    let n = pts.len();
    let (a, b) = (pts[n.saturating_sub(2)], pts[n - 1]);
    let l = (b[0] - a[0]).hypot(b[1] - a[1]).max(1e-9);
    (b, [(b[0] - a[0]) / l, (b[1] - a[1]) / l])
}

/// The "no bicycles" signs for the closed edges `closed` (indices into
/// `graph.edges`).
pub fn place(graph: &RoadGraph, closed: &[usize]) -> Vec<PointObstacle> {
    place_kind(graph, closed, ObstacleKind::NoBikeSign)
}

/// Signs of `kind` ([`ObstacleKind::NoBikeSign`] or
/// [`ObstacleKind::DismountSign`]) at each end of the stretches of the
/// edges `closed` (indices into `graph.edges`).
pub fn place_kind(graph: &RoadGraph, closed: &[usize], kind: ObstacleKind) -> Vec<PointObstacle> {
    let set: BTreeSet<usize> = closed
        .iter()
        .copied()
        .filter(|&i| i < graph.edges.len())
        .collect();
    if set.is_empty() {
        return Vec::new();
    }
    // Edges at each vertex: (all, closed).
    let mut degree: HashMap<VertexId, (usize, usize)> = HashMap::new();
    for (i, e) in graph.edges.iter().enumerate() {
        for v in [e.from, e.to] {
            let d = degree.entry(v).or_default();
            d.0 += 1;
            if set.contains(&i) {
                d.1 += 1;
            }
        }
    }
    let index = Clear::new(graph);
    let mut out = Vec::new();
    for &i in &set {
        let e = &graph.edges[i];
        if e.points.len() < 2 {
            continue;
        }
        for (v, forward) in [(e.from, true), (e.to, false)] {
            let (all, closed_here) = degree.get(&v).copied().unwrap_or((1, 1));
            // An end: another road meets the closed one here (not a dead
            // end, not the region's border).
            if all == closed_here {
                continue;
            }
            let pts: Vec<[f64; 2]> = if forward {
                e.points.clone()
            } else {
                e.points.iter().rev().copied().collect()
            };
            if let Some(p) = spot(&index, &out, &pts, e.width_m, e.tunnel) {
                out.push(PointObstacle { kind, ..p });
            }
        }
    }
    out
}

/// The road segments by grid cell, for [`clearance`]'s test near a spot
/// without going through the whole graph (a region's graph has hundreds of
/// thousands of edges, OSM's `bicycle=no` roads thousands of ends).
struct Clear<'a> {
    graph: &'a RoadGraph,
    cells: HashMap<(i64, i64), Vec<(u32, u32)>>,
}

/// The grid's cell size (m): wider than the widest half carriageway plus
/// [`CLEAR_M`], so the 3 x 3 cells around a spot hold every segment that
/// can come that near.
const CELL_M: f64 = 32.0;

impl<'a> Clear<'a> {
    fn new(graph: &'a RoadGraph) -> Self {
        let mut cells: HashMap<(i64, i64), Vec<(u32, u32)>> = HashMap::new();
        let cell = |p: [f64; 2]| {
            (
                (p[0] / CELL_M).floor() as i64,
                (p[1] / CELL_M).floor() as i64,
            )
        };
        for (i, e) in graph.edges.iter().enumerate() {
            for (k, w) in e.points.windows(2).enumerate() {
                let (a, b) = (cell(w[0]), cell(w[1]));
                for x in a.0.min(b.0)..=a.0.max(b.0) {
                    for z in a.1.min(b.1)..=a.1.max(b.1) {
                        cells.entry((x, z)).or_default().push((i as u32, k as u32));
                    }
                }
            }
        }
        Self { graph, cells }
    }

    /// Whether `p` is at least [`CLEAR_M`] outside every carriageway.
    fn clear(&self, p: [f64; 2]) -> bool {
        let (cx, cz) = (
            (p[0] / CELL_M).floor() as i64,
            (p[1] / CELL_M).floor() as i64,
        );
        for x in cx - 1..=cx + 1 {
            for z in cz - 1..=cz + 1 {
                for &(i, k) in self.cells.get(&(x, z)).into_iter().flatten() {
                    let e = &self.graph.edges[i as usize];
                    let (a, b) = (e.points[k as usize], e.points[k as usize + 1]);
                    if seg_dist(p, a, b) - e.width_m / 2.0 < CLEAR_M {
                        return false;
                    }
                }
            }
        }
        true
    }
}

/// A sign beside `pts` (the closed road from its end), facing back to the
/// end: the first spot of a few along it and on either side that is clear
/// of every carriageway. A tunnel's sign stands before its mouth, on the
/// line of the road outside, so it is not in the tube.
fn spot(
    index: &Clear,
    taken: &[PointObstacle],
    pts: &[[f64; 2]],
    width_m: f64,
    tunnel: bool,
) -> Option<PointObstacle> {
    let len: f64 = pts
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum();
    let side = width_m / 2.0 + SIDE_M;
    for k in [1.0, 2.0, 3.0, 0.5] {
        let (c, t) = if tunnel {
            let (_, t) = along(pts, 0.0);
            let d = IN_M * k;
            ([pts[0][0] - t[0] * d, pts[0][1] - t[1] * d], t)
        } else {
            along(pts, (IN_M * k).min(len * 0.5))
        };
        // The rider's right going onto the road (x, z with y up), then
        // the left.
        for s in [1.0, -1.0] {
            let p = [c[0] - t[1] * side * s, c[1] + t[0] * side * s];
            // Not on another sign's spot (a short closed edge between two
            // junctions: its two signs would share one pole).
            let free = taken
                .iter()
                .all(|q| (f64::from(q.pos[0]) - p[0]).hypot(f64::from(q.pos[1]) - p[1]) >= APART_M);
            if free && index.clear(p) {
                return Some(PointObstacle {
                    kind: ObstacleKind::NoBikeSign,
                    flags: 0,
                    pos: [p[0] as f32, p[1] as f32],
                    // The face looks back along the road, at the rider.
                    angle: (-t[1]).atan2(-t[0]) as f32,
                    width_m: 0.0,
                    height_m: HEIGHT_M,
                });
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{Edge, EdgeId, Oneway, RoadClass};

    fn edge(id: u64, way: i64, from: u32, to: u32, pts: Vec<[f64; 2]>) -> Edge {
        Edge {
            id: EdgeId(id),
            from: VertexId(from),
            to: VertexId(to),
            points: pts,
            class: RoadClass::Residential,
            name: None,
            width_m: 5.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: way,
            profile: Vec::new(),
        }
    }

    /// A main road v0 – v1 – v2 and a side road (way 7, two edges)
    /// v1 – v3 – v4 that meets it at v1 and the road v4 – v5 at v4.
    fn graph() -> RoadGraph {
        RoadGraph {
            vertices: vec![
                [-100.0, 0.0],
                [0.0, 0.0],
                [100.0, 0.0],
                [0.0, 60.0],
                [0.0, 120.0],
                [80.0, 120.0],
            ],
            edges: vec![
                edge(1, 1, 0, 1, vec![[-100.0, 0.0], [0.0, 0.0]]),
                edge(2, 1, 1, 2, vec![[0.0, 0.0], [100.0, 0.0]]),
                edge(3, 7, 1, 3, vec![[0.0, 0.0], [0.0, 60.0]]),
                edge(4, 7, 3, 4, vec![[0.0, 60.0], [0.0, 120.0]]),
                edge(5, 9, 4, 5, vec![[0.0, 120.0], [80.0, 120.0]]),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn a_closed_road_gets_a_sign_at_each_end_beside_the_carriageway() {
        let g = graph();
        let signs = place(&g, &[2, 3]);
        assert_eq!(signs.len(), 2, "both ends, none in the middle: {signs:?}");
        for s in &signs {
            assert_eq!(s.kind, ObstacleKind::NoBikeSign);
            let p = [f64::from(s.pos[0]), f64::from(s.pos[1])];
            assert!(clearance(&g, p) >= CLEAR_M, "not in a road: {p:?}");
            // Beside the closed road (x = 0), a few metres in.
            assert!((p[0].abs() - (2.5 + SIDE_M)).abs() < 1e-3, "{p:?}");
            assert!(!s.kind.solid());
        }
        let mut z: Vec<f64> = signs.iter().map(|s| f64::from(s.pos[1])).collect();
        z.sort_by(f64::total_cmp);
        assert!(
            z[0] > 0.0 && z[0] < 20.0 && z[1] > 100.0 && z[1] < 120.0,
            "{z:?}"
        );
        // Each faces the end it stands at: the one near v1 looks to -z.
        let near = signs.iter().find(|s| s.pos[1] < 60.0).unwrap();
        assert!(
            (near.angle - (-std::f32::consts::FRAC_PI_2)).abs() < 1e-4,
            "{}",
            near.angle
        );
        let far = signs.iter().find(|s| s.pos[1] > 60.0).unwrap();
        assert!(
            (far.angle - std::f32::consts::FRAC_PI_2).abs() < 1e-4,
            "{}",
            far.angle
        );
        // A closed road between two others: a sign at each end.
        assert_eq!(place(&g, &[3]).len(), 2);
        // A closed dead end (v4 – v5): a sign where it is entered only.
        assert_eq!(place(&g, &[4]).len(), 1);
        // The whole closed side road to the dead end: one sign, at v1.
        let dead = place(&g, &[2, 3, 4]);
        assert_eq!(dead.len(), 1, "{dead:?}");
        // A second sign never takes a spot already taken (two closed
        // edges' ends at one place would share one pole).
        let index = Clear::new(&g);
        let pts = g.edges[2].points.clone();
        let first = spot(&index, &[], &pts, 5.0, false).unwrap();
        let second = spot(&index, &[first], &pts, 5.0, false).unwrap();
        let d = (first.pos[0] - second.pos[0]).hypot(first.pos[1] - second.pos[1]);
        assert!(f64::from(d) >= APART_M, "{first:?} {second:?}");
        // Nothing closed: no signs.
        assert!(place(&g, &[]).is_empty());
    }

    #[test]
    fn a_sign_in_another_road_moves_along() {
        // A road parallel to the closed one, 5.5 m off: the right side is in
        // it, so the sign goes to the left.
        let mut g = graph();
        g.vertices.push([-5.5, 0.0]);
        g.vertices.push([-5.5, 60.0]);
        g.edges
            .push(edge(6, 11, 6, 7, vec![[-5.5, 0.0], [-5.5, 60.0]]));
        for s in place(&g, &[2]) {
            let p = [f64::from(s.pos[0]), f64::from(s.pos[1])];
            assert!(clearance(&g, p) >= CLEAR_M, "{p:?}");
        }
    }
}
