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
//! jumps. Nor where the two part in height on the same ground: from
//! [`ONE_HEIGHT_M`] apart on the smaller way is drawn at its own height, a
//! step of that much in the picture; the ride leads over it ([`lead`]).
//!
//! A tunnel's open and gallery stretches are roads like any other (they
//! are drawn as such); inside its tube nothing else has the ground.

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

/// Where the bigger way lies this far over or under the smaller one's
/// height on its ground (m), the ride has left it.
const PARTED_M: f64 = 0.45;

/// How much the bigger way's height holds on its ground, `dy` (m) over or
/// under the smaller one's: all of it where only it is drawn.
fn lead(dy: f64) -> f64 {
    ((PARTED_M - dy.abs()) / (PARTED_M - ONE_HEIGHT_M)).clamp(0.0, 1.0)
}

/// A junction surface reaches at most this far from its vertex (m).
const PATCH_REACH_M: f64 = 60.0;

/// A road near the one looked at: what of it is bigger.
struct Other {
    edge: usize,
    /// Its box.
    lo: [f64; 2],
    hi: [f64; 2],
    /// Its strip's rank, if that is bigger.
    strip: Option<Rank>,
    cum: Vec<f64>,
    /// The bigger places on it with its run in each.
    places: Vec<(Rank, usize, f64, f64)>,
    /// The junction surfaces at its ends, looked up when first near.
    patches: [Option<Option<(Rank, usize)>>; 2],
}

impl Other {
    fn new(net: &RoadNetwork, o: usize, mine: Rank) -> Self {
        let (g, js) = (&net.graph, &net.junctions);
        let x = &g.edges[o];
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for p in &x.points {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        Self {
            edge: o,
            lo,
            hi,
            strip: Some(Rank::strip(g, o)).filter(|r| *r < mine),
            cum: cumulative_lengths(&x.points),
            places: js
                .places_along(g, o)
                .map(|(i, s0, s1)| (js.place_rank(g, i), i, s0, s1))
                .filter(|p| p.0 < mine)
                .collect(),
            patches: [None; 2],
        }
    }
}

impl RoadNetwork {
    /// The stretches of edge `ei` on a bigger way's ground.
    pub fn over_stretches(&self, ei: usize) -> &[Stretch] {
        self.over[ei].get_or_init(|| Arc::new(self.find_over(ei)))
    }

    /// Gives `n`, this network grown ([`RoadNetwork::regrown_on`]), the
    /// stretches found here of every road round which no road came or went.
    pub(super) fn keep_over(&self, n: &Self) {
        let live = |g: &crate::graph::RoadGraph, e: usize| {
            g.edges.get(e).is_some_and(|x| !x.is_tombstone())
        };
        for (e, found) in self.over.iter().enumerate() {
            let Some(found) = found.get().filter(|_| live(&n.graph, e)) else {
                continue;
            };
            let was = self.edges_along(e, REACH_M + PATCH_REACH_M);
            let is = n.edges_along(e, REACH_M + PATCH_REACH_M);
            if was.iter().all(|&o| live(&n.graph, o)) && is.iter().all(|&o| live(&self.graph, o)) {
                let _ = n.over[e].set(found.clone());
            }
        }
    }

    /// The roads that may pass within `reach` of edge `ei` (sorted, without
    /// it; from the 100 m cells).
    fn edges_along(&self, ei: usize, reach: f64) -> Vec<usize> {
        let grid = self
            .edge_grid
            .get_or_init(|| super::EdgeGrid::of(&self.graph));
        let cell = |v: f64| (v / super::EDGE_CELL_M).floor() as i32;
        let mut cells: Vec<(i32, i32)> = Vec::new();
        for w in self.graph.edges[ei].points.windows(2) {
            let lo = [0, 1].map(|k| cell(w[0][k].min(w[1][k]) - reach));
            let hi = [0, 1].map(|k| cell(w[0][k].max(w[1][k]) + reach));
            for x in lo[0]..=hi[0] {
                cells.extend((lo[1]..=hi[1]).map(|z| (x, z)));
            }
        }
        cells.sort_unstable();
        cells.dedup();
        let mut out: Vec<usize> = cells
            .iter()
            .filter_map(|c| grid.cells.get(c))
            .flatten()
            .map(|&o| o as usize)
            .filter(|&o| o != ei)
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The height at `p` beside `s` metres along edge `ei` where a bigger
    /// way holds the ground there or leads to it (`own`: the edge's own
    /// height at `p`); `None`: the edge's own.
    pub(crate) fn over_height(&self, ei: usize, s: f64, p: [f64; 2], own: f64) -> Option<f64> {
        // How far `s` lies outside a stretch as it was looked for.
        let past = |o: &Stretch| (o.s0 - s).max(s - o.s1) - STEP_M;
        let near: Vec<&Stretch> = self
            .over_stretches(ei)
            .iter()
            .filter(|o| past(o) < TURN_M)
            .collect();
        if near.is_empty() {
            return None;
        }
        let me = self.holder(ei, s, p);
        let mut dir = None;
        // The biggest way first; what it does not hold is the next one's.
        let (mut h, mut left) = (own, 1.0);
        for o in near.iter().filter(|o| o.rank < me) {
            let holds = 1.0 - past(o).max(0.0) / TURN_M;
            let (w, dy) = match self.height_over(&o.over, p) {
                Some(y) => (lead(y - own).min(holds), y - own),
                None => {
                    let dir = *dir.get_or_insert_with(|| {
                        let geo = self.geometry(ei);
                        let (a, b) = (geo.point_at((s - 0.5).max(0.0)), geo.point_at(s + 0.5));
                        super::unit([b[0] - a[0], b[2] - a[2]])
                    });
                    self.beside(ei, &o.over, p, dir, holds)
                        .unwrap_or((0.0, 0.0))
                }
            };
            h += left * w * dy;
            left *= 1.0 - w;
            if left < 1e-9 {
                break;
            }
        }
        (left < 1.0).then_some(h)
    }

    /// Beside `over`'s ground: how much its height leads there (at most
    /// `holds` on it), and how far it lies over edge `ei`'s own at the
    /// nearest point of its ground.
    fn beside(
        &self,
        ei: usize,
        over: &Over,
        p: [f64; 2],
        dir: [f64; 2],
        holds: f64,
    ) -> Option<(f64, f64)> {
        let q = self.edge_of(over, p, dir)?;
        let v = [q[0] - p[0], q[1] - p[1]];
        let (along, aside) = (v[0] * dir[0] + v[1] * dir[1], v[1] * dir[0] - v[0] * dir[1]);
        let t = 1.0 - (along / TURN_M).hypot(aside / SIDE_M);
        if t <= 0.0 {
            return None;
        }
        let h = self.height_over(over, q)?;
        let (sq, _) = self.geometry(ei).nearest_s(q);
        let own = self
            .own_height(ei, sq, q)
            .unwrap_or_else(|| self.strip_height(ei, sq, q));
        let dy = h - own;
        Some((t * t * (3.0 - 2.0 * t) * lead(dy).min(holds), dy))
    }

    /// The nearest point of `over`'s ground to `p` beside it (within
    /// [`TURN_M`] along `dir`, [`SIDE_M`] across it).
    fn edge_of(&self, over: &Over, p: [f64; 2], dir: [f64; 2]) -> Option<[f64; 2]> {
        if let Over::Strip(o) = over {
            return self.strip_edge_of(*o, p, dir);
        }
        // The nearest point of its triangles, near as [`Self::beside`]
        // counts it: it moves on evenly with `p` whatever the outline does
        // (looked for along four lines only, it came and went beside a
        // place's corner, 28 cm up and down within a metre).
        let near = |v: &[[f64; 3]], t: [u32; 3], best: &mut Option<([f64; 2], f64)>| {
            // In the way's own frame, a metre along and across as wide as
            // the lead reaches.
            let q = t.map(|i| {
                let v = v[i as usize];
                let d = [v[0] - p[0], v[2] - p[1]];
                [
                    (d[0] * dir[0] + d[1] * dir[1]) / TURN_M,
                    (d[1] * dir[0] - d[0] * dir[1]) / SIDE_M,
                ]
            });
            for k in 0..3 {
                let (a, b) = (q[k], q[(k + 1) % 3]);
                let ab = [b[0] - a[0], b[1] - a[1]];
                let l2 = ab[0] * ab[0] + ab[1] * ab[1];
                let f = if l2 > 0.0 {
                    (-(a[0] * ab[0] + a[1] * ab[1]) / l2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let c = [a[0] + ab[0] * f, a[1] + ab[1] * f];
                let far = c[0].hypot(c[1]);
                if far < best.map_or(1.0, |b| b.1) {
                    let (x, z) = (c[0] * TURN_M, c[1] * SIDE_M);
                    *best = Some((
                        [
                            p[0] + x * dir[0] - z * dir[1],
                            p[1] + x * dir[1] + z * dir[0],
                        ],
                        far,
                    ));
                }
            }
        };
        let mut best = None;
        let mut on_place = |sf: &PlaceSurface| {
            for t in sf.triangles_near(p, TURN_M) {
                near(&sf.vertices, sf.triangles[t as usize], &mut best);
            }
        };
        match over {
            Over::Place(sf, _) => on_place(sf),
            Over::Patch(v) => {
                let (g, js) = (&self.graph, &self.junctions);
                let patch = js.patch(g, *v)?;
                match js.patch_place(g, patch.vertex) {
                    Some(i) => on_place(js.place_surface(g, i)?.as_ref()),
                    None => {
                        for &t in &patch.triangles {
                            near(&patch.vertices, t, &mut best);
                        }
                    }
                }
            }
            Over::Strip(_) => {}
        }
        let (q, _) = best?;
        // A hair inside: its height is asked for there.
        let v = [q[0] - p[0], q[1] - p[1]];
        let l = v[0].hypot(v[1]).max(1e-9);
        Some([q[0] + v[0] / l * 1e-6, q[1] + v[1] / l * 1e-6])
    }

    /// [`Self::edge_of`] for edge `o`'s strip: the row of its drawn part
    /// nearest to `p`, and on it the point nearest to it – past the strip's
    /// end too, where the next piece of the same road begins or a tunnel's
    /// roof does.
    fn strip_edge_of(&self, o: usize, p: [f64; 2], dir: [f64; 2]) -> Option<[f64; 2]> {
        let geo = self.geometry(o);
        let (s, d) = geo.nearest_s(p);
        let half = 0.5 * self.graph.edges[o].width_m;
        if d - half > TURN_M {
            return None;
        }
        let near = |[a, b]: [f64; 2]| {
            // A hair inside: its height is asked for there.
            let at = s.clamp(a + 1e-3, b - 1e-3);
            let c = geo.point_at(at);
            let (u, w) = (geo.point_at(at - 0.05), geo.point_at(at + 0.05));
            let t = super::unit([w[0] - u[0], w[2] - u[2]]);
            let off = (p[0] - c[0]) * -t[1] + (p[1] - c[2]) * t[0];
            let off = off.clamp(1e-6 - half, half - 1e-6);
            let q = [c[0] - t[1] * off, c[2] + t[0] * off];
            let v = [q[0] - p[0], q[1] - p[1]];
            let (along, aside) = (v[0] * dir[0] + v[1] * dir[1], v[1] * dir[0] - v[0] * dir[1]);
            (q, (along / TURN_M).hypot(aside / SIDE_M))
        };
        self.strip_spans(o)
            .into_iter()
            .filter(|[a, b]| b - a > 0.01 && s > a - 2.0 * TURN_M && s < b + 2.0 * TURN_M)
            .map(near)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|q| q.1 < 1.0)
            .map(|q| q.0)
    }

    /// The parts of edge `o` drawn as its own strip (m along it): between
    /// its mouths, without the places on it; a tunnel's in the open.
    fn strip_spans(&self, o: usize) -> Vec<[f64; 2]> {
        let (g, js) = (&self.graph, &self.junctions);
        if g.edges[o].tunnel {
            let open = self.tunnels.as_ref();
            return open.map_or(Vec::new(), |t| {
                let spans = t.drawn_spans(g.edges[o].id.0);
                spans.into_iter().map(|(a, b)| [a, b]).collect()
            });
        }
        let [m0, m1] = js.mouths(g, o);
        let (mut from, end) = (m0, self.geometry(o).length() - m1);
        let mut runs: Vec<[f64; 2]> = js.place_runs(g, o).iter().map(|r| [r.s0, r.s1]).collect();
        runs.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let mut out = Vec::new();
        for [a, b] in runs {
            out.push([from, a.min(end)]);
            from = from.max(b);
        }
        out.push([from, end]);
        out.retain(|[a, b]| b > a);
        out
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
                if g.edges[*o].tunnel {
                    // Drawn plain, where it lies in the open.
                    return self.open_at(*o, s).then(|| geo.strip_at(half, s, p))?;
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

    /// Whether tunnel edge `ei` is drawn as a road at `s`: in the open or
    /// in a gallery.
    fn open_at(&self, ei: usize, s: f64) -> bool {
        self.tunnels.as_ref().is_some_and(|t| {
            t.drawn_spans(self.graph.edges[ei].id.0)
                .iter()
                .any(|(a, b)| s >= *a && s <= *b)
        })
    }

    fn find_over(&self, ei: usize) -> Vec<Stretch> {
        let (g, js) = (&self.graph, &self.junctions);
        let e = &g.edges[ei];
        if e.points.len() < 2 || e.profile.is_empty() || (e.tunnel && self.tunnels.is_none()) {
            return Vec::new();
        }
        let geo = self.geometry(ei);
        let len = geo.length();
        let n = (len / STEP_M).ceil().max(1.0) as usize;
        let half = 0.5 * e.width_m;
        let mine = Rank::strip(g, ei);
        let side = js.side_paths();
        let mut others: Vec<Other> = self
            .edges_along(ei, REACH_M)
            .into_iter()
            .filter(|&o| {
                let x = &g.edges[o];
                x.points.len() >= 2
                    && !side.get(o).copied().unwrap_or(false)
                    && (!x.tunnel || self.tunnels.is_some())
            })
            .map(|o| Other::new(self, o, mine))
            .collect();
        let mut out: Vec<Stretch> = Vec::new();
        let mut open: Vec<Stretch> = Vec::new();
        let own_at = |s: f64, p: [f64; 2]| {
            self.own_height(ei, s, p)
                .unwrap_or_else(|| geo.strip_height(half, s, p))
        };
        // What bigger ways may draw at a point.
        let mut may: Vec<(Rank, Over)> = Vec::new();
        for k in 0..=n {
            let s = len * k as f64 / n as f64;
            let c = geo.point_at(s);
            may.clear();
            let shown = !e.tunnel || self.open_at(ei, s);
            for o in others.iter_mut().filter(|_| shown) {
                if c[0] < o.lo[0] - REACH_M
                    || c[2] < o.lo[1] - REACH_M
                    || c[0] > o.hi[0] + REACH_M
                    || c[2] > o.hi[1] + REACH_M
                {
                    continue;
                }
                let x = &g.edges[o.edge];
                let (so, d) = station(x, &o.cum, [c[0], c[2]]);
                if d.abs() > REACH_M {
                    continue;
                }
                let mut add = |rank: Rank, over: Over| {
                    if rank < mine && !may.iter().any(|m| m.1.same(&over)) {
                        may.push((rank, over));
                    }
                };
                for &(rank, i, s0, s1) in &o.places {
                    if so >= s0 - REACH_M
                        && so <= s1 + REACH_M
                        && let Some(sf) = js.place_surface(g, i)
                    {
                        add(rank, Over::Place(sf, i));
                    }
                }
                let all = o.cum.last().copied().unwrap_or(0.0);
                for (k, (v, far)) in [(x.from, so), (x.to, all - so)].into_iter().enumerate() {
                    if far > PATCH_REACH_M {
                        continue;
                    }
                    let p = *o.patches[k].get_or_insert_with(|| {
                        js.patch(g, v.0 as usize)
                            .map(|p| (Rank::patch(g, p), p.vertex as usize))
                    });
                    if let Some((rank, v)) = p {
                        add(rank, Over::Patch(v));
                    }
                }
                if let Some(rank) = o.strip
                    && d.abs() <= 0.5 * x.width_m + half
                {
                    add(rank, Over::Strip(o.edge));
                }
            }
            let mut hits: Vec<(Rank, Over)> = Vec::new();
            if !may.is_empty() {
                let (a, b) = (
                    geo.point_at((s - 0.5).max(0.0)),
                    geo.point_at((s + 0.5).min(len)),
                );
                let l = (b[0] - a[0]).hypot(b[2] - a[2]).max(1e-9);
                let r = [-(b[2] - a[2]) / l, (b[0] - a[0]) / l];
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
