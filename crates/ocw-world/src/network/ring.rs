//! Roundabouts and the default exit (spec 2.2.1 rule 0, *Off the
//! roundabout*): a rider who presses nothing leaves the ring.
//!
//! The road graph does not say which roads are a roundabout (OSM
//! `junction=roundabout` is only in the traffic rules, `TRFC`, which the
//! browser app skips), so a ring is found in the graph itself – the same
//! on the server, in every client and in every world as built: a closed
//! walk along one-way roads that keeps to its OSM way or else always to the
//! same side (the innermost one-way road at each vertex), at most
//! [`RING_MAX_M`] round,
//! that is about round ([`RING_ROUNDNESS`]) or that a rider with no input
//! would ride for ever by the other rules.

use super::{ARRIVAL_HEADING_M, Exit, RoadNetwork, signed_angle, unit};
use crate::graph::{Edge, Oneway, RoadClass, VertexId};

/// The longest way round a ring (m). Less than the path a rider keeps
/// behind them ([`crate::path::KEEP_BEHIND_M`]), so the server and the
/// prediction both still know the road a rider entered by after a lap.
pub const RING_MAX_M: f64 = 500.0;
/// A ring is rounder than a square: it encloses more than this share of
/// the circle of its length (4πA / L²: 1 a circle, 0.785 a square, 0.84 an
/// oval twice as long as wide). Of the roundabouts of Liechtenstein and
/// Andorra 0.80 is the least; one-way streets round a block and the
/// triangles of split junctions lie below.
pub const RING_ROUNDNESS: f64 = 0.795;
/// Most roads of a ring.
const RING_MAX_EDGES: usize = 64;
/// Directions along a ring are measured over this much of a road (m).
const RING_DIR_M: f64 = 8.0;
/// Where a road leaves to (or comes from), seen from the ring's centre, is
/// measured this far out (m): past the splitter island between its two
/// one-way legs.
const ARM_DIR_M: f64 = 40.0;
/// Two legs that meet within this distance of the ring are one road (m).
const ARM_JOIN_M: f64 = 80.0;
/// An exit of the entry's own road (way or name) further round than this
/// from straight across leads back (degrees).
const BACK_DEG: f64 = 135.0;
/// A road that goes on within this angle past a loop beside it is ridden on
/// (degrees).
const PAST_DEG: f64 = 30.0;

/// A roundabout's ring.
#[derive(Debug, Clone, PartialEq)]
pub struct Ring {
    /// Its roads in riding order from the one asked for: (edge, forward).
    pub edges: Vec<(usize, bool)>,
    pub length_m: f64,
    /// The middle of the island (x, z).
    pub centre: [f64; 2],
    /// 4πA / L²: 1 a circle ([`RING_ROUNDNESS`]).
    pub roundness: f64,
}

impl Ring {
    pub fn has(&self, edge: usize, forward: bool) -> bool {
        self.edges.contains(&(edge, forward))
    }
}

/// A road at a ring, followed away from it.
struct Arm {
    /// The point [`ARM_DIR_M`] out (or where the road ends before).
    far: [f64; 2],
    /// The vertices it passes within [`ARM_JOIN_M`].
    reaches: Vec<VertexId>,
    /// It only leads to the ring again (a way across the island).
    returns: bool,
}

/// A path beside or across a road: no junction for the road's course.
fn minor(c: RoadClass) -> bool {
    matches!(c, RoadClass::Path | RoadClass::Cycleway)
}

fn same_road(a: &Edge, b: &Edge) -> bool {
    a.osm_way == b.osm_way || (a.name.is_some() && a.name == b.name)
}

impl RoadNetwork {
    /// The roundabout ring that riding `edge` this way goes round, if it
    /// is part of one.
    pub fn ring_of(&self, edge: usize, forward: bool) -> Option<Ring> {
        let e = &self.graph.edges[edge];
        if e.is_tombstone() || e.oneway == Oneway::No || !e.oneway.allows(forward) {
            return None;
        }
        // Along the ring's own OSM way first, then by the side alone (a way
        // can run off the ring into an exit; only a loop a rider would
        // circle on, else one-way blocks became rings). Counter-clockwise first
        // (right-hand traffic), then clockwise: found by the ring itself,
        // not by the world's driving side.
        [(true, -1.0), (true, 1.0), (false, -1.0), (false, 1.0)]
            .into_iter()
            .find_map(|(by_way, side)| self.ring_walk(edge, forward, by_way, side))
    }

    /// Follows the one-way roads from `edge`, at each vertex the one
    /// furthest to `side` (−1 left, 1 right; `by_way`: the same OSM way
    /// first), back to `edge`. A cycleway or path only where no road goes
    /// on, or along one: a cycle roundabout is a ring too.
    fn ring_walk(&self, edge: usize, forward: bool, by_way: bool, side: f64) -> Option<Ring> {
        let mut edges = vec![(edge, forward)];
        let mut length_m = self.geometry(edge).length();
        let (mut e, mut f) = (edge, forward);
        loop {
            if length_m > RING_MAX_M || edges.len() > RING_MAX_EDGES {
                return None;
            }
            let v = self.end_vertex(e, f);
            let heading = self.arriving_direction(e, f, RING_DIR_M);
            let way = self.graph.edges[e].osm_way;
            let on_minor = minor(self.graph.edges[e].class);
            let next = self
                .edges_at(v)
                .iter()
                .filter_map(|&o| {
                    let x = &self.graph.edges[o];
                    let fwd = x.oneway == Oneway::Forward;
                    let on = x.oneway != Oneway::No
                        && self.start_vertex(o, fwd) == v
                        && (o != e || self.end_vertex(o, fwd) == v);
                    on.then(|| {
                        let dir = self.leaving_direction(o, fwd, RING_DIR_M);
                        let later = (!on_minor && minor(x.class), by_way && x.osm_way != way);
                        (o, fwd, later, signed_angle(heading, dir) * side)
                    })
                })
                .min_by(|a, b| {
                    a.2.cmp(&b.2)
                        .then(b.3.total_cmp(&a.3))
                        .then(self.graph.edges[a.0].id.cmp(&self.graph.edges[b.0].id))
                })?;
            if (next.0, next.1) == (edge, forward) {
                break;
            }
            // Into itself further on: the walk is no ring through `edge`.
            if edges.contains(&(next.0, next.1)) {
                return None;
            }
            (e, f) = (next.0, next.1);
            edges.push((e, f));
            length_m += self.geometry(e).length();
        }
        let mut line: Vec<[f64; 2]> = Vec::new();
        for &(e, f) in &edges {
            let p = &self.graph.edges[e].points;
            // Without its last point: the next road's first.
            if f {
                line.extend(&p[..p.len() - 1]);
            } else {
                line.extend(p[1..].iter().rev());
            }
        }
        let (area, centre) = area_centre(&line)?;
        let roundness = 4.0 * std::f64::consts::PI * area / (length_m * length_m);
        let round = by_way && roundness >= RING_ROUNDNESS;
        (round || self.circled(&edges)).then_some(Ring {
            edges,
            length_m,
            centre,
            roundness,
        })
    }

    /// Whether a rider with no input would ride round `edges` for ever by
    /// the other rules (a roundabout drawn as a long oval, a one-way loop
    /// under one name): a ring whatever its form.
    fn circled(&self, edges: &[(usize, bool)]) -> bool {
        (0..edges.len()).all(|k| {
            let (e, f) = edges[k];
            let next = edges[(k + 1) % edges.len()];
            let heading = self.arriving_direction(e, f, ARRIVAL_HEADING_M);
            let exits = self.exits(self.end_vertex(e, f), Some((e, f)), heading);
            self.default_exit(&exits, Some(e))
                .is_some_and(|i| (exits[i].edge, exits[i].forward) == next)
        })
    }

    /// The road that leaves `ring` along `edge`, followed over plain
    /// continuations (paths and cycleways crossing it do not end it;
    /// one-way or not: an entry is followed upstream).
    fn arm(&self, ring: &Ring, edge: usize, forward: bool) -> Arm {
        let own_minor = minor(self.graph.edges[edge].class);
        let on_ring = |v: VertexId| ring.edges.iter().any(|&(e, f)| self.end_vertex(e, f) == v);
        let (mut e, mut f) = (edge, forward);
        let mut far = None;
        let mut out_m = 0.0;
        let mut reaches = Vec::new();
        let mut returns = false;
        loop {
            let g = self.geometry(e);
            let len = g.length();
            if far.is_none() && out_m + len >= ARM_DIR_M {
                let s = ARM_DIR_M - out_m;
                let p = g.point_at(if f { s } else { len - s });
                far = Some([p[0], p[2]]);
            }
            out_m += len;
            if out_m > ARM_JOIN_M {
                break;
            }
            let v = self.end_vertex(e, f);
            returns = on_ring(v);
            if returns || reaches.contains(&v) {
                break;
            }
            reaches.push(v);
            let mut on = self
                .edges_at(v)
                .iter()
                .copied()
                .filter(|&o| o != e && (own_minor || !minor(self.graph.edges[o].class)));
            let (Some(next), None) = (on.next(), on.next()) else {
                break;
            };
            f = self.graph.edges[next].from == v;
            e = next;
        }
        let far = far.unwrap_or_else(|| {
            let v = self.end_vertex(e, f);
            self.graph.vertices[v.0 as usize]
        });
        Arm {
            far,
            reaches,
            returns,
        }
    }

    /// Whether a rider arriving by `edge`, no road of `ring`, rides on past
    /// it: the other rules take a road within [`PAST_DEG`] of straight on
    /// that does not lead onto or across the ring. Not a path or cycleway
    /// off a road: one that crosses at a roundabout is no way on.
    fn goes_past(&self, ring: &Ring, exits: &[Exit], edge: usize) -> bool {
        self.default_exit(exits, Some(edge)).is_some_and(|i| {
            let x = &exits[i];
            let is_minor = |e: usize| minor(self.graph.edges[e].class);
            x.angle_deg.abs() <= PAST_DEG
                && !ring.has(x.edge, x.forward)
                && (is_minor(edge) || !is_minor(x.edge))
                && !self.arm(ring, x.edge, x.forward).returns
        })
    }

    /// The default exit at a vertex of a roundabout's ring (spec 2.2.1
    /// rule 0): the index into `exits` of the ring's exit to take if it is
    /// here, else of the ring's next road; `None` when no exit goes on
    /// round a ring, or nothing leaves it (the other rules decide).
    ///
    /// `arrival` is the road ridden to the vertex, `entry` the road the
    /// rider came onto the ring by (`None`: they started on it). The exit
    /// is chosen among all the ring's exits, so the same rider gets the
    /// same exit at each of its vertices:
    ///
    /// - The pool first (rules 5 – 8): open before closed, in the built
    ///   world before out of it, not back out the road they came from,
    ///   live before dead ends, roads before paths.
    /// - Entered by a road: the same road (way or name) going on, else the
    ///   exit most straight across, seen from the ring's centre.
    /// - Started on the ring: the first exit of the highest road class.
    ///
    /// A rider not on the ring yet whose road goes on past it (a turning
    /// loop, a crescent beside the road) rides on: `None`.
    pub(super) fn ring_exit(
        &self,
        exits: &[Exit],
        arrival: Option<(usize, bool)>,
        entry: Option<(usize, bool)>,
    ) -> Option<usize> {
        let (stay, ring) = exits
            .iter()
            .enumerate()
            .find_map(|(i, x)| Some((i, self.ring_of(x.edge, x.forward)?)))?;
        let entry = match arrival {
            Some((e, f)) if ring.has(e, f) => entry,
            Some((e, _)) if self.goes_past(&ring, exits, e) => return None,
            other => other,
        };
        let from = entry.map(|(e, f)| (e, self.arm(&ring, e, !f)));
        // On a path or a closed road already (rules 6 and 7): the entry, or
        // for a start on the ring the whole ring – not one piece of it, so
        // every vertex of the ring decides alike.
        let on = |is: fn(&Edge) -> bool| match entry {
            Some((e, _)) => is(&self.graph.edges[e]),
            None => ring.edges.iter().all(|&(e, _)| is(&self.graph.edges[e])),
        };
        let on_path = on(|e| e.class == RoadClass::Path);
        let on_closed = on(|e| e.bike.is_closed());
        let area = self.cached_area.get();
        let mut best: Option<(Rank, usize, bool)> = None;
        let mut at_best: Vec<(usize, bool)> = Vec::new();
        for &(r, rf) in &ring.edges {
            let v = self.end_vertex(r, rf);
            for &e in self.edges_at(v) {
                let edge = &self.graph.edges[e];
                if area.as_ref().is_some_and(|a| !a.has_polyline(&edge.points)) {
                    continue;
                }
                for forward in [true, false] {
                    if self.start_vertex(e, forward) != v
                        || !edge.oneway.allows(forward)
                        || ring.has(e, forward)
                    {
                        continue;
                    }
                    let arm = self.arm(&ring, e, forward);
                    let mut back = arm.returns;
                    let (mut other_road, mut angle, mut class) = (false, 0.0, edge.class);
                    if let Some((en, came)) = &from {
                        let c = ring.centre;
                        angle = signed_angle(
                            unit([c[0] - came.far[0], c[1] - came.far[1]]),
                            unit([arm.far[0] - c[0], arm.far[1] - c[1]]),
                        )
                        .to_degrees()
                        .abs();
                        let same = same_road(edge, &self.graph.edges[*en]);
                        // The road's other leg: only of a road that comes
                        // and leaves on two one-way legs; a two-way road
                        // just turns off sharply there.
                        let legs =
                            edge.oneway != Oneway::No && self.graph.edges[*en].oneway != Oneway::No;
                        back |= e == *en
                            || arm.reaches.iter().any(|v| came.reaches.contains(v))
                            || (same && legs && angle > BACK_DEG);
                        other_road = !same;
                        // The class decides only for a start on the ring.
                        class = RoadClass::Path;
                    }
                    let rank = Rank {
                        pool: (
                            edge.bike.is_closed() && !on_closed,
                            self.leads_out(e, forward),
                            back,
                            edge.dead_end_m.is_some() && forward,
                            edge.class == RoadClass::Path && !on_path,
                        ),
                        other_road,
                        angle,
                        class,
                    };
                    let order = best
                        .as_ref()
                        .map_or(std::cmp::Ordering::Less, |(b, _, _)| rank.cmp(b));
                    if order.is_lt() {
                        best = Some((rank, e, forward));
                        at_best.clear();
                    }
                    if order.is_le() {
                        at_best.push((e, forward));
                    }
                }
            }
        }
        best?;
        // Of equal exits (several of the highest class) the first one the
        // rider comes to: the one here, the most straight on.
        let here = exits
            .iter()
            .enumerate()
            .filter(|(_, x)| at_best.contains(&(x.edge, x.forward)))
            .min_by(|(_, a), (_, b)| a.angle_deg.abs().total_cmp(&b.angle_deg.abs()));
        Some(here.map_or(stay, |(i, _)| i))
    }
}

/// How an exit of a ring ranks as the default: the least is taken.
#[derive(Debug)]
struct Rank {
    /// Closed, out of the built world, back, dead end, path.
    pool: (bool, bool, bool, bool, bool),
    other_road: bool,
    angle: f64,
    class: RoadClass,
}

impl Rank {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.pool
            .cmp(&o.pool)
            .then(self.other_road.cmp(&o.other_road))
            .then(self.angle.total_cmp(&o.angle))
            .then(self.class.cmp(&o.class))
    }
}

/// The area and centroid of a closed polygon (`None`: no area).
fn area_centre(p: &[[f64; 2]]) -> Option<(f64, [f64; 2])> {
    let o = *p.first()?;
    let (mut a, mut c) = (0.0, [0.0; 2]);
    for i in 0..p.len() {
        // From the first point: exact far from the origin too.
        let (q, r) = (p[i], p[(i + 1) % p.len()]);
        let (q, r) = ([q[0] - o[0], q[1] - o[1]], [r[0] - o[0], r[1] - o[1]]);
        let w = q[0] * r[1] - r[0] * q[1];
        a += w;
        c[0] += (q[0] + r[0]) * w;
        c[1] += (q[1] + r[1]) * w;
    }
    (a.abs() > 1.0).then(|| {
        (
            0.5 * a.abs(),
            [o[0] + c[0] / (3.0 * a), o[1] + c[1] / (3.0 * a)],
        )
    })
}

#[cfg(test)]
mod tests;
