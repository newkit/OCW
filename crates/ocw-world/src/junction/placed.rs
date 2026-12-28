//! The stored places drawn and ridden (spec 4.8.10 W2c (2b-4)): a package
//! with places draws each solved place as one mesh – its field with the
//! hand-over blended in ([`PlaceSurface::refined`]) – and the rider rides
//! the same triangles ([`JunctionSet::place_height`]); the strips of its
//! members end at the mouth rows ([`JunctionSet::shape_strip_pieces`]),
//! the junction surfaces it takes in are not drawn, and the ends inside a
//! place get no junction rule, conforming or side-by-side snapping of
//! their own. A place whose rings do not mesh (or that was not solved) is
//! not drawn: its roads and junction surfaces are drawn as before (the
//! fallback). Packages without places are not touched.

use std::sync::Arc;

use super::place::{HAND_OVER_M, PlaceScan, PlaceSurface, StoredPlace, hand_over_weight};
use super::{
    EndRule, JunctionSet, P2, Shaped, VertexRule, add, cumulative, dot, frame_at, len, mul,
    project, side_pos, sub, turn_shaped,
};
use crate::graph::{Edge, RoadGraph};

/// A drawn place's run on an edge (m from the edge's `from` vertex).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaceRun {
    pub place: usize,
    pub member: usize,
    pub s0: f64,
    pub s1: f64,
    /// The run's ends at `s0` / `s1` are mouth rows.
    pub open: [bool; 2],
}

/// A hand-over zone where the strip and the field differ by no more than
/// this (m) is not cut finer (W2c (2b-4)): its vertices still take the
/// blend, the triangles between stay within it.
pub const HAND_OVER_FLAT_M: f64 = 0.005;
/// The hand-over reaches this far beyond a member's half width (m).
pub const HAND_OVER_SIDE_M: f64 = 0.25;
/// A run reaching within this of an edge's end covers that end (m).
const END_M: f64 = 0.05;
/// Pieces of a strip shorter than this are not drawn (m).
const PIECE_MIN_M: f64 = 0.05;
/// A strip's points this close behind a cut end are left out (m).
const CUT_NEAR_M: f64 = 0.25;
/// Where a strip end inside a place leans (J5's turn of the cross slope),
/// its rows lie this far apart at most (m).
const LEAN_ROW_M: f64 = 0.5;

/// A run's ends are stored as `f32`: a point on a mouth row may compute a
/// station this far outside its run (m) and still belongs to it.
const RUN_EPS_M: f64 = 0.01;

/// Where `p` lies across edge `e`'s band: [`station`], or `None` where `p`
/// lies beyond an end of the centre line (by more than [`RUN_EPS_M`]) –
/// there the offset is the distance to that end, not across the band, and
/// a point in line with the edge would pass for one on its centre line
/// (tD1, Tenerife: the mouth row of a road 2 m before its way split took
/// the next edge's height at the split, a 0.33 m step in the drawn road).
fn band_station(e: &Edge, cum: &[f64], p: P2) -> Option<(f64, f64)> {
    let (s, d) = station(e, cum, p);
    let l = cum.last().copied().unwrap_or(0.0);
    for (end, sign) in [(0.0, -1.0), (l, 1.0)] {
        if (s - end).abs() > 1e-9 {
            continue;
        }
        let (c, fwd) = frame_at(&e.points, cum, end);
        if sign * dot(sub(p, c), fwd) > RUN_EPS_M {
            return None;
        }
    }
    Some((s, d))
}

/// Where `p` lies along edge `e`: the distance from its `from` vertex of
/// the nearest point of its centre line and the offset from it (m, + to
/// the right).
pub fn station(e: &Edge, cum: &[f64], p: P2) -> (f64, f64) {
    let mut best = (f64::INFINITY, 0.0, 0.0);
    for (k, w) in e.points.windows(2).enumerate() {
        let ab = sub(w[1], w[0]);
        let l2 = dot(ab, ab);
        if l2 <= 1e-18 {
            continue;
        }
        let t = (dot(sub(p, w[0]), ab) / l2).clamp(0.0, 1.0);
        let q = add(w[0], mul(ab, t));
        let d = len(p[0] - q[0], p[1] - q[1]);
        if d < best.0 - 1e-12 {
            // Signed by the side, as long as the distance (past an end: the
            // distance to that end).
            let side = dot(sub(p, q), side_pos(mul(ab, 1.0 / l2.sqrt())));
            best = (d, cum[k] + t * l2.sqrt(), if side < 0.0 { -d } else { d });
        }
    }
    (best.1, best.2)
}

/// A member's centre line, for the hand-over.
struct MemberLine<'a> {
    edge: usize,
    e: &'a Edge,
    cum: Vec<f64>,
    s0: f64,
    s1: f64,
    open: [bool; 2],
    half: f64,
}

impl JunctionSet {
    /// How many places the package stores (section `JNCT` layout 6).
    pub fn place_count(&self) -> usize {
        self.stored.as_ref().map_or(0, |i| i.places.len())
    }

    /// Stored place `i`.
    pub fn stored_place(&self, i: usize) -> Option<&StoredPlace> {
        self.places()?.place(i)
    }

    /// Stored place `i`'s centre (package metres), without decoding it.
    pub fn place_centre(&self, i: usize) -> Option<P2> {
        self.places()?.centre(i)
    }

    /// Where stored place `i` lies, without decoding or keeping it.
    pub fn place_scan(&self, i: usize) -> Option<PlaceScan> {
        self.stored.as_ref()?.places.scan(i)
    }

    /// Every stored place (tools and tests: each is decoded and kept).
    pub fn stored_places(&self) -> Vec<&StoredPlace> {
        (0..self.place_count())
            .filter_map(|i| self.stored_place(i))
            .collect()
    }

    /// Whether the package has places: then those that mesh are drawn
    /// (spec 4.8.10 W2c (2b-4)).
    pub fn has_places(&self) -> bool {
        self.place_count() > 0
    }

    /// Place `i`'s surface as drawn and ridden: its solved field with the
    /// hand-over blended in ([`PlaceSurface::refined`]); `None` for a place
    /// that is not drawn (not solved, or its rings do not mesh – its roads
    /// and junction surfaces are drawn as before).
    pub fn place_surface(&self, g: &RoadGraph, i: usize) -> Option<Arc<PlaceSurface>> {
        let places = self.places()?;
        let place = places.place(i)?;
        places
            .drawn(i, |field| {
                let lines = member_lines(g, place);
                // Only where the hand-over moves the field (by more than
                // `HAND_OVER_FLAT_M` anywhere over its zone) is it cut
                // finer; elsewhere the field's own triangles carry it.
                let zones: Vec<[P2; 4]> = hand_over_zones(&lines)
                    .into_iter()
                    .filter(|z| {
                        (0..=4).any(|i| {
                            (0..=4).any(|j| {
                                let (u, v) = (i as f64 / 4.0, j as f64 / 4.0);
                                let a = add(z[0], mul(sub(z[1], z[0]), u));
                                let b = add(z[3], mul(sub(z[2], z[3]), u));
                                let p = add(a, mul(sub(b, a), v));
                                field.height_at(p).is_some_and(|h| {
                                    (self.hand_over_height(g, &lines, p, h) - h).abs()
                                        > HAND_OVER_FLAT_M
                                })
                            })
                        })
                    })
                    .collect();
                (!zones.is_empty())
                    .then(|| field.refined(&zones, |p, h| self.hand_over_height(g, &lines, p, h)))
            })
            .cloned()
    }

    /// Place `i`'s surface as drawn on screen: [`Self::place_surface`]
    /// without the triangles a deeper place holds where the runs of two
    /// places overlap on a road between them ([`Places::place_on`]: the
    /// rider rides that place there, and it is drawn there).
    pub fn place_shown(&self, g: &RoadGraph, i: usize) -> Option<Arc<PlaceSurface>> {
        let surface = self.place_surface(g, i)?;
        let places = self.places()?;
        let shared: Vec<(usize, &Edge, Vec<f64>, f64, f64)> = places
            .place(i)?
            .members
            .iter()
            .filter(|mb| {
                (mb.edge as usize) < g.edges.len() && places.on_edge(mb.edge as usize).len() > 1
            })
            .map(|mb| {
                let e = &g.edges[mb.edge as usize];
                (
                    mb.edge as usize,
                    e,
                    cumulative(&e.points),
                    f64::from(mb.s0),
                    f64::from(mb.s1),
                )
            })
            .collect();
        if shared.is_empty() {
            return Some(surface);
        }
        let held = |q: [P2; 3]| {
            let c = [
                (q[0][0] + q[1][0] + q[2][0]) / 3.0,
                (q[0][1] + q[1][1] + q[2][1]) / 3.0,
            ];
            for (ei, e, cum, s0, s1) in &shared {
                let Some((s, d)) = band_station(e, cum, c) else {
                    continue;
                };
                if s < s0 - RUN_EPS_M
                    || s > s1 + RUN_EPS_M
                    || d.abs() > 0.5 * e.width_m + HAND_OVER_SIDE_M
                {
                    continue;
                }
                if places.place_on(g, *ei, s, c).is_some_and(|(j, _)| j != i) {
                    return false;
                }
            }
            true
        };
        Some(Arc::new(surface.keeping(held)))
    }

    /// The place (and its member) whose surface holds `p` at `s` on edge
    /// `ei` ([`Places::place_on`]).
    pub fn place_at(&self, g: &RoadGraph, ei: usize, s: f64, p: P2) -> Option<(usize, usize)> {
        self.places()?.place_on(g, ei, s, p)
    }

    /// Whether place `i` is drawn (solved and meshed).
    pub fn place_drawn(&self, i: usize) -> bool {
        self.places().is_some_and(|p| p.surface(i).is_some())
    }

    /// The height at `p` of a point `h` of a place's field: within
    /// [`HAND_OVER_M`] inside an open end of the member whose band holds
    /// it (the nearest centre line), the strip blended into the field
    /// ([`hand_over_weight`], as [`PlaceSurface::height_on`]); else `h`.
    fn hand_over_height(&self, g: &RoadGraph, lines: &[MemberLine<'_>], p: P2, h: f64) -> f64 {
        let mut best: Option<(f64, f64, usize, f64)> = None;
        for l in lines {
            let Some((s, d)) = band_station(l.e, &l.cum, p) else {
                continue;
            };
            if s < l.s0 - RUN_EPS_M || s > l.s1 + RUN_EPS_M || d.abs() > l.half + HAND_OVER_SIDE_M {
                continue;
            }
            if best.is_some_and(|b| d.abs() >= b.0) {
                continue;
            }
            let blend = HAND_OVER_M.min((l.s1 - l.s0) / 2.0);
            let mut w: f64 = 1.0;
            if blend > 1e-6 {
                if l.open[0] {
                    w = w.min(hand_over_weight((s - l.s0) / blend));
                }
                if l.open[1] {
                    w = w.min(hand_over_weight((l.s1 - s) / blend));
                }
            }
            best = Some((d.abs(), w, l.edge, s));
        }
        match best {
            Some((_, w, e, s)) if w < 1.0 => self.strip_height(g, e, s, p) * (1.0 - w) + h * w,
            _ => h,
        }
    }

    /// The runs of the drawn places on edge `ei`.
    pub fn place_runs(&self, ei: usize) -> Vec<PlaceRun> {
        self.drawn_runs(ei, |_| true).collect()
    }

    /// Check the station before asking for a surface. A preview can visit
    /// the same edge many times and the first surface lookup meshes it.
    pub(super) fn drawn_runs(
        &self,
        ei: usize,
        accept: impl Fn(&PlaceRun) -> bool + Copy,
    ) -> impl Iterator<Item = PlaceRun> {
        self.places().into_iter().flat_map(move |places| {
            places.on_edge(ei).iter().filter_map(move |&(i, m)| {
                let mb = places.place(i as usize)?.members.get(m as usize)?;
                let run = PlaceRun {
                    place: i as usize,
                    member: m as usize,
                    s0: f64::from(mb.s0),
                    s1: f64::from(mb.s1),
                    open: mb.open,
                };
                (accept(&run) && places.surface(run.place).is_some()).then_some(run)
            })
        })
    }

    /// First drawn run containing the requested station (in edge order).
    pub(crate) fn place_run_at(&self, ei: usize, s: f64) -> Option<PlaceRun> {
        self.drawn_runs(ei, |r| s >= r.s0 - 1e-6 && s <= r.s1 + 1e-6)
            .next()
    }

    /// The stored places on edge `ei` with their runs (from, to: m), drawn
    /// or not (no surface is made for it: [`Self::place_runs`] does).
    pub fn places_along(&self, ei: usize) -> impl Iterator<Item = (usize, f64, f64)> + '_ {
        self.places().into_iter().flat_map(move |places| {
            places.on_edge(ei).iter().filter_map(move |&(i, m)| {
                let mb = places.place(i as usize)?.members.get(m as usize)?;
                Some((i as usize, f64::from(mb.s0), f64::from(mb.s1)))
            })
        })
    }

    /// The drawn place that takes in the junction surface (JNCT patch) of
    /// vertex `v`.
    pub fn patch_place(&self, v: u32) -> Option<usize> {
        let places = self.places()?;
        places
            .of_surface(v)
            .filter(|&i| places.surface(i).is_some())
    }

    /// Whether end `k` (0 `from`, 1 `to`) of edge `ei` lies in a drawn
    /// place: a run reaches it, or its vertex's junction surface is taken
    /// in by one. Such an end has no junction rule of its own for the
    /// drawing ([`Self::shape_ends`]): the place draws it.
    pub fn end_in_place(&self, g: &RoadGraph, ei: usize, k: usize) -> bool {
        if !self.has_places() || ei >= g.edges.len() {
            return false;
        }
        let station = if k == 0 { 0.0 } else { g.edges[ei].length_m() };
        self.end_in_place_at(g, ei, k, station)
    }

    /// The caller already has the end's station along this edge.
    pub(super) fn end_in_place_at(&self, g: &RoadGraph, ei: usize, k: usize, station: f64) -> bool {
        let e = &g.edges[ei];
        let reaches = |r: &PlaceRun| {
            if k == 0 {
                r.s0 <= END_M
            } else {
                r.s1 >= station - END_M
            }
        };
        if self.drawn_runs(ei, reaches).next().is_some() {
            return true;
        }
        let v = if k == 0 { e.from } else { e.to };
        match self.rule(g, v.0 as usize) {
            Some(VertexRule::Patch(p)) => self.patch_place(p.vertex).is_some(),
            _ => false,
        }
    }

    /// The rules of edge `ei`'s ends as the strip is shaped: an end inside
    /// a drawn place has none (W2c (2b-4)).
    pub fn shape_ends(&self, g: &RoadGraph, ei: usize) -> [Option<EndRule<'_>>; 2] {
        let mut ends = self.ends(g, ei);
        if self.has_places() {
            for (k, end) in ends.iter_mut().enumerate() {
                if end.is_some() && self.end_in_place(g, ei, k) {
                    *end = None;
                }
            }
        }
        ends
    }

    /// How far from end `k` of edge `ei` its strip leans (J5's turn of the
    /// cross slope past a junction surface's mouth; m from the vertex, 0:
    /// not at all).
    fn lean_reach(&self, g: &RoadGraph, ei: usize, k: usize) -> f64 {
        match self.ends(g, ei)[k] {
            Some(EndRule::Patch(p, ai)) => p.arms[ai].mouth_m + self.warp_len(g, p, ai),
            _ => 0.0,
        }
    }

    /// The ridden height at `p` on edge `ei` (`s` from its `from` vertex)
    /// a distance `m` from end `k` inside a drawn place, outside its runs:
    /// the strip as drawn – its profile, leaning where J5 turns its cross
    /// slope (`None`: the profile).
    pub(super) fn placed_end_height(
        &self,
        g: &RoadGraph,
        ei: usize,
        k: usize,
        s: f64,
        p: P2,
        m: f64,
    ) -> Option<f64> {
        (m <= self.lean_reach(g, ei, k)).then(|| self.strip_height(g, ei, s, p))
    }

    /// A strip of edge `ei` shaped for its junctions and places: as
    /// [`Self::shape_strip`] (`None`: unchanged), and where drawn places
    /// lie on the edge, cut into the pieces outside their runs – each
    /// ending at a mouth row on the place's row (its corners on the row's
    /// line, its heights the strip's, as the place's hard row has them),
    /// leaning where J5 turns the cross slope of an end inside a place.
    /// An empty list: the strip lies inside places.
    pub fn shape_strip_pieces(
        &self,
        g: &RoadGraph,
        ei: usize,
        pts: &[[f32; 3]],
        half: f32,
    ) -> Option<Vec<Shaped>> {
        if pts.len() < 2 {
            return None;
        }
        let runs = self.place_runs(ei);
        let leans = [0, 1].map(|k| {
            if self.end_in_place(g, ei, k) {
                self.lean_reach(g, ei, k)
            } else {
                0.0
            }
        });
        let shaped = self.shape_strip(g, ei, pts, half);
        if runs.is_empty() && leans == [0.0, 0.0] {
            return shaped.map(|s| vec![s]);
        }
        let base = match shaped {
            Some(sh) if sh.points.len() < 2 => return Some(Vec::new()),
            Some(sh) => sh,
            None => Shaped {
                points: pts.to_vec(),
                rows: (0..pts.len())
                    .map(|i| super::plain_row(pts, i, half))
                    .collect(),
                cut_m: [0.0; 2],
                junction_end: [false; 2],
            },
        };
        Some(self.cut_for_places(g, ei, base, &runs, leans))
    }

    fn cut_for_places(
        &self,
        g: &RoadGraph,
        ei: usize,
        base: Shaped,
        runs: &[PlaceRun],
        leans: [f64; 2],
    ) -> Vec<Shaped> {
        let e = &g.edges[ei];
        let el = e.length_m();
        let cum = cumulative(&e.points);
        let n = base.points.len();
        let mut s: Vec<f64> = base.points.iter().map(|q| project(e, &cum, *q)).collect();
        let forward = s[n - 1] >= s[0];
        let (cut0, end0) = (base.cut_m, base.junction_end);
        let mut sh = base;
        if !forward {
            turn_shaped(&mut sh);
            s.reverse();
        }
        let (first, last) = (s[0], s[n - 1]);
        // The covered stretches, merged.
        let mut cov: Vec<(f64, f64)> = runs.iter().map(|r| (r.s0, r.s1)).collect();
        cov.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut merged: Vec<(f64, f64)> = Vec::new();
        for c in cov {
            match merged.last_mut() {
                Some(m) if c.0 <= m.1 + 0.01 => m.1 = m.1.max(c.1),
                _ => merged.push(c),
            }
        }
        let mut keep: Vec<(f64, f64)> = Vec::new();
        let mut a = first;
        for (c0, c1) in merged {
            if c1 <= a {
                continue;
            }
            if c0 >= last {
                break;
            }
            if c0 > a + PIECE_MIN_M {
                keep.push((a, c0));
            }
            a = a.max(c1);
        }
        if a < last - PIECE_MIN_M {
            keep.push((a, last));
        }
        // 3D arc length along the strip (forward order).
        let mut arc = vec![0.0f64; n];
        for i in 1..n {
            let (p, q) = (sh.points[i - 1], sh.points[i]);
            arc[i] = arc[i - 1]
                + f64::from(
                    ((q[0] - p[0]).powi(2) + (q[1] - p[1]).powi(2) + (q[2] - p[2]).powi(2)).sqrt(),
                );
        }
        let arc_at = |x: f64| -> f64 {
            let k = s.partition_point(|&v| v <= x).clamp(1, n - 1);
            let t = ((x - s[k - 1]) / (s[k] - s[k - 1]).max(1e-9)).clamp(0.0, 1.0);
            arc[k - 1] + (arc[k] - arc[k - 1]) * t
        };
        let total = arc[n - 1];
        let lerp3 = |p: [f32; 3], q: [f32; 3], t: f32| -> [f32; 3] {
            std::array::from_fn(|k| p[k] + (q[k] - p[k]) * t)
        };
        let at = |x: f64| -> ([f32; 3], [[f32; 3]; 2]) {
            let k = s.partition_point(|&v| v <= x).clamp(1, n - 1);
            let t = ((x - s[k - 1]) / (s[k] - s[k - 1]).max(1e-9)).clamp(0.0, 1.0) as f32;
            (
                lerp3(sh.points[k - 1], sh.points[k], t),
                [
                    lerp3(sh.rows[k - 1][0], sh.rows[k][0], t),
                    lerp3(sh.rows[k - 1][1], sh.rows[k][1], t),
                ],
            )
        };
        let mut out = Vec::new();
        for (a, b) in keep {
            let cut_a = a > first + 1e-6;
            let cut_b = b < last - 1e-6;
            let near = CUT_NEAR_M.min(0.4 * (b - a));
            let mut pts: Vec<[f32; 3]> = Vec::new();
            let mut rows: Vec<[[f32; 3]; 2]> = Vec::new();
            let mut ss: Vec<f64> = Vec::new();
            if cut_a {
                let (p, r) = at(a);
                pts.push(p);
                rows.push(r);
                ss.push(a);
            }
            for (i, &si) in s.iter().enumerate().take(n) {
                // A point just behind a cut end would turn the road back on
                // itself there (the end moves onto its mouth row): a round
                // end drawn into the place.
                let inside = if cut_a { si > a + near } else { si >= a - 1e-9 };
                let before = if cut_b { si < b - near } else { si <= b + 1e-9 };
                if inside && before {
                    pts.push(sh.points[i]);
                    rows.push(sh.rows[i]);
                    ss.push(si);
                }
            }
            if cut_b {
                let (p, r) = at(b);
                pts.push(p);
                rows.push(r);
                ss.push(b);
            }
            if pts.len() < 2 {
                continue;
            }
            // The cut ends on their mouth rows.
            for (cut, x, j, out_dir) in
                [(cut_a, a, 0usize, -1.0f64), (cut_b, b, pts.len() - 1, 1.0)]
            {
                if !cut {
                    continue;
                }
                let row = self.mouth_row_at(g, ei, runs, x, out_dir);
                let r = &mut rows[j];
                for c in r.iter_mut() {
                    let mut q = [f64::from(c[0]), f64::from(c[2])];
                    if let Some((m0, m1)) = row {
                        q = onto_line(q, m0, m1);
                    }
                    let h = self.strip_height(g, ei, x, q);
                    *c = [q[0] as f32, h as f32, q[1] as f32];
                }
                pts[j] = std::array::from_fn(|k| 0.5 * (r[0][k] + r[1][k]));
            }
            // Ends inside a place: the strip leans as the place's hard row
            // has it (J5's turn), rows every LEAN_ROW_M there.
            if leans != [0.0, 0.0] {
                lean_rows(self, g, ei, el, leans, &mut pts, &mut rows, &mut ss);
            }
            let start = if forward {
                arc_at(ss[0])
            } else {
                total - arc_at(ss[ss.len() - 1])
            };
            let end = if forward {
                total - arc_at(ss[ss.len() - 1])
            } else {
                arc_at(ss[0])
            };
            let mut piece = Shaped {
                points: pts,
                rows,
                cut_m: [start as f32, end as f32],
                junction_end: [
                    if cut_a {
                        true
                    } else {
                        end0[usize::from(!forward)]
                    },
                    if cut_b {
                        true
                    } else {
                        end0[usize::from(forward)]
                    },
                ],
            };
            if !forward {
                turn_shaped(&mut piece);
            }
            piece.cut_m[0] += cut0[0];
            piece.cut_m[1] += cut0[1];
            out.push(piece);
        }
        out
    }

    /// The mouth row where a run of a drawn place on edge `ei` ends at `x`
    /// (`out`: +1 the place lies beyond `x` along the edge, −1 before it):
    /// its corners (package metres), if the place stores one for the edge.
    fn mouth_row_at(
        &self,
        g: &RoadGraph,
        ei: usize,
        runs: &[PlaceRun],
        x: f64,
        out: f64,
    ) -> Option<(P2, P2)> {
        let e = &g.edges[ei];
        let cum = cumulative(&e.points);
        let c = frame_at(&e.points, &cum, x).0;
        let mut best: Option<(f64, P2, P2)> = None;
        for r in runs {
            let at_end = if out > 0.0 {
                (r.s0 - x).abs() < 0.02 && r.open[0]
            } else {
                (r.s1 - x).abs() < 0.02 && r.open[1]
            };
            if !at_end {
                continue;
            }
            let Some(pl) = self.stored_place(r.place) else {
                continue;
            };
            for m in pl.mouths.iter().filter(|m| m.edges.contains(&(ei as u32))) {
                let (a, b) = (pl.at(m.row[0]), pl.at(m.row[1]));
                let d = super::seg_dist(c, a, b);
                if best.is_none_or(|bb| d < bb.0) {
                    best = Some((d, a, b));
                }
            }
        }
        best.filter(|b| b.0 < 2.0).map(|b| (b.1, b.2))
    }
}

/// `q` moved onto the line through `a` and `b`.
fn onto_line(q: P2, a: P2, b: P2) -> P2 {
    let ab = sub(b, a);
    let l2 = dot(ab, ab);
    if l2 <= 1e-12 {
        return q;
    }
    add(a, mul(ab, dot(sub(q, a), ab) / l2))
}

/// The rows of a piece within the lean of an end inside a place: at the
/// strip's height (profile and lean), more rows where they lie far apart.
#[allow(clippy::too_many_arguments)]
fn lean_rows(
    js: &JunctionSet,
    g: &RoadGraph,
    ei: usize,
    el: f64,
    leans: [f64; 2],
    pts: &mut Vec<[f32; 3]>,
    rows: &mut Vec<[[f32; 3]; 2]>,
    ss: &mut Vec<f64>,
) {
    let in_lean =
        |x: f64| (leans[0] > 0.0 && x <= leans[0]) || (leans[1] > 0.0 && el - x <= leans[1]);
    if !ss.iter().any(|&x| in_lean(x)) {
        return;
    }
    let mut np = Vec::with_capacity(pts.len());
    let mut nr = Vec::with_capacity(rows.len());
    let mut ns = Vec::with_capacity(ss.len());
    for i in 0..pts.len() {
        if i > 0 && (in_lean(ss[i - 1]) || in_lean(ss[i])) {
            let gap = ss[i] - ss[i - 1];
            let k = (gap.abs() / LEAN_ROW_M).ceil() as usize;
            for j in 1..k {
                let t = j as f32 / k as f32;
                let l = |p: [f32; 3], q: [f32; 3]| -> [f32; 3] {
                    std::array::from_fn(|c| p[c] + (q[c] - p[c]) * t)
                };
                np.push(l(pts[i - 1], pts[i]));
                nr.push([l(rows[i - 1][0], rows[i][0]), l(rows[i - 1][1], rows[i][1])]);
                ns.push(ss[i - 1] + gap * f64::from(t));
            }
        }
        np.push(pts[i]);
        nr.push(rows[i]);
        ns.push(ss[i]);
    }
    for i in 0..np.len() {
        if !in_lean(ns[i]) {
            continue;
        }
        for c in nr[i].iter_mut() {
            let q = [f64::from(c[0]), f64::from(c[2])];
            c[1] = js.strip_height(g, ei, ns[i], q) as f32;
        }
        np[i][1] = 0.5 * (nr[i][0][1] + nr[i][1][1]);
    }
    *pts = np;
    *rows = nr;
    *ss = ns;
}

/// The members' centre lines (those with an open end) of a place.
fn member_lines<'a>(g: &'a RoadGraph, place: &StoredPlace) -> Vec<MemberLine<'a>> {
    place
        .members
        .iter()
        .filter(|m| (m.open[0] || m.open[1]) && (m.edge as usize) < g.edges.len())
        .filter_map(|m| {
            let e = &g.edges[m.edge as usize];
            (e.points.len() >= 2).then(|| MemberLine {
                edge: m.edge as usize,
                e,
                cum: cumulative(&e.points),
                s0: f64::from(m.s0),
                s1: f64::from(m.s1),
                open: m.open,
                half: 0.5 * e.width_m,
            })
        })
        .collect()
}

/// The hand-over zones of a place: per open member end, the quad over the
/// band (± [`HAND_OVER_SIDE_M`]) from the mouth row to the row
/// [`HAND_OVER_M`] inside it (at most half the run).
fn hand_over_zones(lines: &[MemberLine<'_>]) -> Vec<[P2; 4]> {
    let mut out = Vec::new();
    for l in lines {
        let blend = HAND_OVER_M.min((l.s1 - l.s0) / 2.0);
        if blend <= 1e-6 {
            continue;
        }
        let w = l.half + HAND_OVER_SIDE_M;
        for (k, (a, b)) in [(l.s0, l.s0 + blend), (l.s1, l.s1 - blend)]
            .into_iter()
            .enumerate()
        {
            if !l.open[k] {
                continue;
            }
            let (ca, fa) = frame_at(&l.e.points, &l.cum, a);
            let (cb, fb) = frame_at(&l.e.points, &l.cum, b);
            let (ra, rb) = (side_pos(fa), side_pos(fb));
            out.push([
                add(ca, mul(ra, -w)),
                add(ca, mul(ra, w)),
                add(cb, mul(rb, w)),
                add(cb, mul(rb, -w)),
            ]);
        }
    }
    out
}

#[cfg(test)]
mod diag {
    use super::*;

    /// Diagnostic (ignored): the hand-over of one place of a package
    /// (`OCW_PLACE_PKG`, `OCW_PLACE_I`, `OCW_PLACE_AT=x,z`).
    #[test]
    #[ignore]
    fn hand_over_of_a_place() {
        let Ok(path) = std::env::var("OCW_PLACE_PKG") else {
            return;
        };
        let i: usize = std::env::var("OCW_PLACE_I").unwrap().parse().unwrap();
        let at: Vec<f64> = std::env::var("OCW_PLACE_AT")
            .unwrap()
            .split(',')
            .map(|x| x.parse().unwrap())
            .collect();
        let q = [at[0], at[1]];
        let pkg = crate::WorldPackage::from_bytes(&std::fs::read(path).unwrap()).unwrap();
        let g = pkg.graph.clone().unwrap();
        let index = pkg
            .junctions
            .as_ref()
            .and_then(|j| j.index_for(&g))
            .unwrap();
        let js = JunctionSet::with_index(&g, Some(index.clone()));
        let rec = js.stored_place(i).unwrap();
        let field = PlaceSurface::of(rec).unwrap();
        let lines = member_lines(&g, rec);
        let zones = hand_over_zones(&lines);
        for z in &zones {
            let c = [(z[0][0] + z[2][0]) / 2.0, (z[0][1] + z[2][1]) / 2.0];
            if len(c[0] - q[0], c[1] - q[1]) < 5.0 {
                eprintln!("zone near: {z:?}");
            }
        }
        eprintln!(
            "target at q {}",
            js.hand_over_height(&g, &lines, q, field.height_at(q).unwrap())
        );
        let pts = rec.points();
        let tags: Vec<_> = rec.outer.iter().flat_map(|r| r.tags.clone()).collect();
        for (j, p) in pts.iter().enumerate() {
            if len(p[0] - q[0], p[1] - q[1]) < 3.0 {
                eprintln!("point {j} {p:?} tag {:?}", tags.get(j));
            }
        }
        let d = js.place_surface(&g, i).unwrap();
        for v in &d.vertices {
            if len(v[0] - q[0], v[2] - q[1]) < 1.0 {
                let p = [v[0], v[2]];
                eprintln!(
                    "v {v:?} field {:?} target {}",
                    field.height_at(p),
                    js.hand_over_height(&g, &lines, p, field.height_at(p).unwrap_or(f64::NAN))
                );
            }
        }
        for m in &rec.mouths {
            eprintln!("mouth {:?} row {:?} out {:?}", m.edges, m.row, m.out);
        }
    }
}
