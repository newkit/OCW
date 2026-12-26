//! Riding where a smaller way runs on a bigger one's ground (spec 4.8.10
//! R3 *One road surface*, v-next): the drawing gives that ground to the
//! bigger way ([`crate::junction::rank`]), so a rider on the smaller one is
//! on the bigger one's surface there – server, prediction and what is drawn
//! alike.
//!
//! Per edge, once: the stretches of its carriageway on which a bigger way's
//! strip, junction surface or place lies within [`ONE_HEIGHT_M`] of its own
//! height. On its ground the height is that surface's; over [`TURN_M`]
//! beside it, along the way and across it, the edge's own height leads
//! there evenly, so where the smaller way joins the bigger one nothing
//! jumps.

use std::collections::HashMap;
use std::sync::Arc;

use super::RoadNetwork;
use crate::junction::cumulative_lengths;
use crate::junction::place::PlaceSurface;
use crate::junction::placed::station;
use crate::junction::rank::{ONE_HEIGHT_M, Rank};

/// The stretches are looked for every this many metres along an edge.
const STEP_M: f64 = 1.0;
/// The own height leads to the bigger way's over this along the way (m).
pub const TURN_M: f64 = 3.0;
/// … and over this across it: beside the bigger way a rider stands on the
/// smaller one as it is drawn there (m).
pub const SIDE_M: f64 = 0.75;
/// How far round a point other roads are looked for (m).
const REACH_M: f64 = 9.0;

/// What lies on an edge's ground.
#[derive(Debug, Clone)]
enum Over {
    Strip(usize),
    Place(Arc<PlaceSurface>, usize),
    Patch(usize),
}

impl Over {
    fn same(&self, o: &Self) -> bool {
        match (self, o) {
            (Self::Strip(a), Self::Strip(b))
            | (Self::Patch(a), Self::Patch(b))
            | (Self::Place(_, a), Self::Place(_, b)) => a == b,
            _ => false,
        }
    }
}

/// A stretch of an edge on a bigger way's ground.
#[derive(Debug, Clone)]
pub struct Stretch {
    s0: f64,
    s1: f64,
    rank: Rank,
    over: Over,
}

impl Stretch {
    /// From – to (m from the edge's `from` vertex).
    pub fn range(&self) -> [f64; 2] {
        [self.s0, self.s1]
    }
}

/// A road near the one looked at.
struct Other {
    rank: Rank,
    cum: Vec<f64>,
    /// Its places and its run in each.
    places: Vec<(usize, f64, f64)>,
    /// The junction surfaces at its ends.
    patches: Vec<(Rank, usize)>,
}

impl Other {
    fn new(net: &RoadNetwork, o: usize) -> Self {
        let (g, js) = (&net.graph, &net.junctions);
        let x = &g.edges[o];
        Self {
            rank: Rank::strip(g, o),
            cum: cumulative_lengths(&x.points),
            places: js
                .place_runs(g, o)
                .iter()
                .map(|r| (r.place, r.s0, r.s1))
                .collect(),
            patches: [x.from, x.to]
                .into_iter()
                .zip(js.mouths(g, o))
                .filter(|(_, m)| *m > 0.0)
                .filter_map(|(v, _)| {
                    let v = v.0 as usize;
                    js.patch(g, v).map(|p| (Rank::patch(g, p), v))
                })
                .collect(),
        }
    }
}

impl RoadNetwork {
    /// The stretches of edge `ei` on a bigger way's ground.
    pub fn over_stretches(&self, ei: usize) -> &[Stretch] {
        self.over[ei].get_or_init(|| self.find_over(ei))
    }

    /// The height at `p` beside `s` metres along edge `ei` where a bigger
    /// way holds the ground there or leads to it (`own`: the edge's own
    /// height at `p`); `None`: the edge's own.
    pub(crate) fn over_height(&self, ei: usize, s: f64, p: [f64; 2], own: f64) -> Option<f64> {
        let near: Vec<&Stretch> = self
            .over_stretches(ei)
            .iter()
            .filter(|o| s >= o.s0 - TURN_M - STEP_M && s <= o.s1 + TURN_M + STEP_M)
            .collect();
        if near.is_empty() {
            return None;
        }
        let me = self.holder(ei, s, p);
        let on = |o: &Stretch, p: [f64; 2]| {
            self.height_over(&o.over, p)
                .filter(|h| o.rank < me && (h - own).abs() <= ONE_HEIGHT_M)
        };
        if let Some(h) = near.iter().find_map(|o| on(o, p)) {
            return Some(h);
        }
        // Beside it: what lies between the two at the nearest point of its
        // ground, less with the distance.
        let a = self.geometry(ei).point_at((s - 0.5).max(0.0));
        let b = self.geometry(ei).point_at(s + 0.5);
        let dir = super::unit([b[0] - a[0], b[2] - a[2]]);
        let (mut sum, mut weights, mut top) = (0.0, 0.0, 0.0f64);
        for o in near {
            let Some(q) = self.edge_of(&o.over, p, dir) else {
                continue;
            };
            let Some(h) = self.height_over(&o.over, q) else {
                continue;
            };
            let (sq, _) = self.geometry(ei).nearest_s(q);
            let own_q = self
                .own_height(ei, sq, q)
                .unwrap_or_else(|| self.strip_height(ei, sq, q));
            if (h - own_q).abs() > ONE_HEIGHT_M {
                continue;
            }
            let v = [q[0] - p[0], q[1] - p[1]];
            let (along, aside) = (v[0] * dir[0] + v[1] * dir[1], v[1] * dir[0] - v[0] * dir[1]);
            let t = 1.0 - (along / TURN_M).hypot(aside / SIDE_M);
            if t <= 0.0 {
                continue;
            }
            let w = t * t * (3.0 - 2.0 * t);
            sum += w * (h - own_q);
            weights += w;
            top = top.max(w);
        }
        (weights > 0.0).then(|| own + top * sum / weights)
    }

    /// The nearest point of `over`'s ground to `p` beside it (within
    /// [`TURN_M`]; along `dir` or across it).
    fn edge_of(&self, over: &Over, p: [f64; 2], dir: [f64; 2]) -> Option<[f64; 2]> {
        if let Over::Strip(o) = over {
            let geo = self.geometry(*o);
            let (s, d) = geo.nearest_s(p);
            let half = 0.5 * self.graph.edges[*o].width_m;
            if d <= half || d - half > TURN_M {
                return None;
            }
            let c = geo.point_at(s);
            let t = (half - 1e-6) / d;
            let q = [c[0] + (p[0] - c[0]) * t, c[2] + (p[1] - c[2]) * t];
            return Some(q);
        }
        let mut best: Option<([f64; 2], f64)> = None;
        for u in [
            dir,
            [-dir[0], -dir[1]],
            [-dir[1], dir[0]],
            [dir[1], -dir[0]],
        ] {
            let at = |d: f64| [p[0] + u[0] * d, p[1] + u[1] * d];
            let on = |d: f64| self.height_over(over, at(d)).is_some();
            let far = best.map_or(TURN_M, |b| b.1);
            let Some(k) = (1..=(2.0 * far) as usize).find(|k| on(0.5 * *k as f64)) else {
                continue;
            };
            let (mut lo, mut hi) = (0.5 * (k - 1) as f64, 0.5 * k as f64);
            for _ in 0..12 {
                let mid = 0.5 * (lo + hi);
                if on(mid) { hi = mid } else { lo = mid }
            }
            if best.is_none_or(|b| hi < b.1) {
                best = Some((at(hi), hi));
            }
        }
        best.map(|b| b.0)
    }

    /// The height of `over` at `p`, if it reaches there.
    fn height_over(&self, over: &Over, p: [f64; 2]) -> Option<f64> {
        let (g, js) = (&self.graph, &self.junctions);
        match over {
            Over::Place(sf, _) => sf.height_at(p),
            Over::Patch(v) => js.patch_height(g, *v, p),
            Over::Strip(o) => {
                let geo = self.geometry(*o);
                let (s, d) = geo.nearest_s(p);
                let half = 0.5 * g.edges[*o].width_m;
                if d > half {
                    return None;
                }
                // Its own strip only: elsewhere a junction or place is
                // drawn, looked at as such.
                if js.place_runs(g, *o).iter().any(|r| s >= r.s0 && s <= r.s1) {
                    return None;
                }
                let [m0, m1] = js.mouths(g, *o);
                if s < m0 || s > geo.length() - m1 {
                    return None;
                }
                let h = geo.strip_at(half, s, p)?;
                Some(js.drawn_height(g, *o, s, p).unwrap_or(h))
            }
        }
    }

    /// The rank of what is drawn as edge `ei` at `s`.
    fn holder(&self, ei: usize, s: f64, p: [f64; 2]) -> Rank {
        let (g, js) = (&self.graph, &self.junctions);
        if let Some((i, _)) = js.place_at(g, ei, s, p) {
            return js.place_rank(g, i);
        }
        let e = &g.edges[ei];
        let [m0, m1] = js.mouths(g, ei);
        let v = if s <= m0 && m0 > 0.0 {
            e.from
        } else if m1 > 0.0 && s >= self.geometry(ei).length() - m1 {
            e.to
        } else {
            return Rank::strip(g, ei);
        };
        js.patch(g, v.0 as usize)
            .map_or_else(|| Rank::strip(g, ei), |q| Rank::patch(g, q))
    }

    fn find_over(&self, ei: usize) -> Vec<Stretch> {
        let (g, js) = (&self.graph, &self.junctions);
        let e = &g.edges[ei];
        if e.tunnel || e.points.len() < 2 || e.profile.is_empty() {
            return Vec::new();
        }
        let geo = self.geometry(ei);
        let len = geo.length();
        let n = (len / STEP_M).ceil().max(1.0) as usize;
        let half = 0.5 * e.width_m;
        let mine = Rank::strip(g, ei);
        let mut others: HashMap<usize, Option<Other>> = HashMap::new();
        let mut out: Vec<Stretch> = Vec::new();
        let mut open: Vec<Stretch> = Vec::new();
        let own_at = |s: f64, p: [f64; 2]| {
            self.own_height(ei, s, p)
                .unwrap_or_else(|| geo.strip_height(half, s, p))
        };
        for k in 0..=n {
            let s = len * k as f64 / n as f64;
            let c = geo.point_at(s);
            let (a, b) = (
                geo.point_at((s - 0.5).max(0.0)),
                geo.point_at((s + 0.5).min(len)),
            );
            let l = (b[0] - a[0]).hypot(b[2] - a[2]).max(1e-9);
            let r = [-(b[2] - a[2]) / l, (b[0] - a[0]) / l];
            let mut hits: Vec<(Rank, Over)> = Vec::new();
            // What bigger ways may draw here.
            let mut may: Vec<(Rank, Over)> = Vec::new();
            for o in js.edges_near(
                g,
                [c[0] - REACH_M, c[2] - REACH_M],
                [c[0] + REACH_M, c[2] + REACH_M],
            ) {
                let x = &g.edges[o];
                let Some(info) = others
                    .entry(o)
                    .or_insert_with(|| {
                        (o != ei
                            && !x.tunnel
                            && x.points.len() >= 2
                            && !js.side_paths().get(o).copied().unwrap_or(false))
                        .then(|| Other::new(self, o))
                    })
                    .as_ref()
                else {
                    continue;
                };
                let (so, d) = station(x, &info.cum, [c[0], c[2]]);
                if d.abs() > REACH_M {
                    continue;
                }
                for (i, s0, s1) in &info.places {
                    if so >= s0 - REACH_M && so <= s1 + REACH_M {
                        may.extend(
                            js.place_surface(g, *i)
                                .map(|sf| (js.place_rank(g, *i), Over::Place(sf, *i))),
                        );
                    }
                }
                may.extend(info.patches.iter().map(|&(r, v)| (r, Over::Patch(v))));
                if d.abs() <= 0.5 * x.width_m + half {
                    may.push((info.rank, Over::Strip(o)));
                }
            }
            may.retain(|m| m.0 < mine);
            if !may.is_empty() {
                for u in [0.0, -0.6 * half, 0.6 * half] {
                    let p = [c[0] + r[0] * u, c[2] + r[1] * u];
                    let me = self.holder(ei, s, p);
                    let own = own_at(s, p);
                    for (rank, over) in &may {
                        if *rank < me
                            && !hits.iter().any(|h| h.1.same(over))
                            && self
                                .height_over(over, p)
                                .is_some_and(|h| (h - own).abs() <= ONE_HEIGHT_M)
                        {
                            hits.push((*rank, over.clone()));
                        }
                    }
                }
            }
            // Goes on, begins or ends.
            let (go, done): (Vec<Stretch>, Vec<Stretch>) = open
                .into_iter()
                .partition(|o| hits.iter().any(|h| h.1.same(&o.over)));
            open = go;
            out.extend(done);
            for (rank, over) in hits {
                match open.iter_mut().find(|o| o.over.same(&over)) {
                    Some(o) => o.s1 = s,
                    None => open.push(Stretch {
                        s0: s,
                        s1: s,
                        rank,
                        over,
                    }),
                }
            }
        }
        out.extend(open);
        out.sort_by(|a, b| a.rank.cmp(&b.rank).then(a.s0.total_cmp(&b.s0)));
        out
    }
}

#[cfg(test)]
mod tests;
