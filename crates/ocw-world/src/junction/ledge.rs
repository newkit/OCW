//! Roads beside each other at different heights (spec 4.8.6 *Rule: the wall
//! stands beside the lower road*): where the carriageways of two ways run
//! along each other, one 0.15 to 2.2 m above the other, and lie on each
//! other or leave less than a wall's thickness between them, the **lower**
//! way's drawn edge moves off the upper one's, so that the wall between
//! them stands beside its lane and not in it.
//!
//! - The lower way gives the room first, down to its lanes ([`keep_m`]);
//!   what is still missing the upper way gives on its own side, down to its
//!   lanes too. What both cannot give stays missing ([`Need::short_m`]):
//!   down to [`THIN_M`] the wall gets thinner; where the ways' lanes lie
//!   on each other neither gives anything – the wall would stand in the
//!   lane all the same – and the place is listed ([`Need::no_room`]).
//! - The room is what is left between them for a wall [`WALL_M`] thick, or
//!   for a kerb [`KERB_M`] wide where the step is small ([`KERB_UP_M`]).
//! - The edge moves gently ([`TAPER`]) before and after such a place, over
//!   way splits too, and is where it was at a junction surface's or a
//!   place's mouth: those are drawn whole.
//!
//! Found from the road graph alone (pure, deterministic, wasm-safe): the
//! renderer's strips, the riders' lateral limit and the vehicles' lanes all
//! read [`super::JunctionSet::edge_span`], so nobody rides or drives into
//! the wall, and worlds built before get it without a rebuild. Roads at one
//! height are [`super::beside`]'s; a way 2.2 m or more under a road is a
//! passage ([`crate::passages`]).

use std::cell::OnceCell;

use super::plan::EdgeGrid;
use super::{P2, cumulative, dot, frame_at, norm, side_pos, sub};
use crate::graph::{Edge, Oneway, RoadClass, RoadGraph};

/// Roads nearer in height than this are one surface ([`super::beside`]; m).
pub const MIN_UP_M: f64 = super::beside::DH_M;
/// From this height on the lower way is a passage under the upper (m).
pub const MAX_UP_M: f64 = crate::passages::MIN_GAP_M;
/// The room for the wall between the two edges (m).
pub const WALL_M: f64 = 0.3;
/// Where the lanes leave less room, the wall may be this thin (m).
pub const THIN_M: f64 = 0.02;
/// The room for the kerb of a small step (m) …
pub const KERB_M: f64 = 0.15;
/// … and up to which height it is one (m).
pub const KERB_UP_M: f64 = 0.5;
/// Only roads running within this angle of each other (degrees); others
/// cross.
pub const ALONG_DEG: f64 = 45.0;
/// The need is looked for every this many metres along an edge.
pub const SAMPLE_M: f64 = 1.0;
/// The drawn edge moves at most this much per metre along the road.
pub const TAPER: f64 = 0.125;
/// … and from a mouth, where the full width must be reached (per metre).
pub const MOUTH_TAPER: f64 = 0.5;
/// The width of a lane for cars that always stays (m).
pub const LANE_M: f64 = 2.75;
/// Roads this near beside each other need no room, but the upper one's verge
/// may reach the lower: their rows lie close together (m).
pub const NEAR_M: f64 = 3.0;
/// Cuts below this are none (m).
const EPS_M: f64 = 0.01;
/// How far beyond an edge's end the needs of the way going on there are
/// looked at (m): the longest taper.
pub(super) const ON_M: f64 = 24.0;

/// The width of `e` that always stays drawn and rideable (m): its lanes at
/// [`LANE_M`] (as many as the riding line counts), a track's or narrow
/// road's one lane, 1.5 m of a cycle way or path. Never more than it has.
pub fn keep_m(e: &Edge) -> f64 {
    let w = e.width_m;
    let lanes = match e.class {
        RoadClass::Cycleway | RoadClass::Path => return w.min(1.5),
        RoadClass::Track => 1.0,
        _ if e.oneway != Oneway::No => (w / crate::riding_line::LANE_WIDTH_M).floor().max(1.0),
        _ if w >= crate::riding_line::TWO_LANE_MIN_WIDTH_M => {
            2.0 * (0.5 * w / crate::riding_line::LANE_WIDTH_M)
                .floor()
                .max(1.0)
        }
        _ => 1.0,
    };
    w.min(lanes * LANE_M)
}

/// What one road beside another needs at a place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Need {
    /// The other road.
    pub other: u32,
    /// The side of this road it lies on (0 left, 1 right).
    pub side: usize,
    /// How far this road's edge moves in (m).
    pub cut_m: f64,
    /// What both roads together give (m) …
    pub given_m: f64,
    /// … and what they cannot (m).
    pub short_m: f64,
    /// Whether it is short only because one of them is drawn whole there: at
    /// a junction surface's mouth or in a place.
    pub mouth: bool,
    /// The other road's height above this one's (m; negative: below).
    pub up_m: f64,
}

impl Need {
    /// Whether the two roads' lanes lie on each other: no wall fits
    /// between them.
    pub fn no_room(&self) -> bool {
        self.short_m > room_m(self.up_m) - THIN_M
    }
}

/// How two roads lie beside each other at a place ([`super::JunctionSet::
/// beside_at`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Beside {
    /// Metres along the lower road, and along the upper.
    pub s: [f64; 2],
    /// The upper road's height above the lower one (m).
    pub up_m: f64,
    /// The angle between them (degrees).
    pub angle_deg: f64,
    /// The gap between their mapped edges (m; negative: they overlap) and
    /// between the drawn ones.
    pub gap_m: f64,
    pub drawn_m: f64,
    /// The nearest mouth of a junction surface or a place on either (m;
    /// 0: in it).
    pub mouth_m: f64,
}

/// How `lower` and `upper` lie beside each other at `p`; `spans`: their
/// drawn edges, `heights` their heights.
pub fn beside_at(
    g: &RoadGraph,
    heights: Heights,
    spans: &dyn Fn(usize, f64) -> [f64; 2],
    mouth: &dyn Fn(usize, f64) -> f64,
    [lower, upper]: [usize; 2],
    p: P2,
) -> Option<Beside> {
    let (e, f) = (&g.edges[lower], &g.edges[upper]);
    let (cum_e, cum_f) = (cumulative(&e.points), cumulative(&f.points));
    let (c, s, d) = nearest(e, &cum_e, p)?;
    let (q, t, df) = nearest(f, &cum_f, c)?;
    let v = sub(q, c);
    let apart = norm(v);
    let k = usize::from(dot(v, side_pos(d)) > 0.0);
    let j = usize::from(dot(v, side_pos(df)) < 0.0);
    Some(Beside {
        s: [s, t],
        up_m: heights(upper, t, q) - heights(lower, s, c),
        angle_deg: dot(d, df).abs().min(1.0).acos().to_degrees(),
        gap_m: apart - 0.5 * (e.width_m + f.width_m),
        drawn_m: apart - spans(lower, s)[k] - spans(upper, t)[j],
        mouth_m: mouth(lower, s).min(mouth(upper, t)),
    })
}

/// The room between two roads `up` metres apart in height.
pub fn room_m(up: f64) -> f64 {
    if up.abs() < KERB_UP_M { KERB_M } else { WALL_M }
}

/// The point of `f`'s centre line nearest to `p` with its distance along
/// `f` and direction; `None` past its ends (the next road goes on there).
fn nearest(f: &Edge, cum: &[f64], p: P2) -> Option<(P2, f64, P2)> {
    let n = f.points.len();
    let mut best: Option<(f64, P2, f64, P2)> = None;
    for (k, w) in f.points.windows(2).enumerate() {
        let ab = sub(w[1], w[0]);
        let l2 = dot(ab, ab);
        if l2 <= 1e-12 {
            continue;
        }
        let l = l2.sqrt();
        let raw = dot(sub(p, w[0]), ab) / l2;
        if (k == 0 && raw * l < -0.05) || (k + 2 == n && (raw - 1.0) * l > 0.05) {
            continue;
        }
        let t = raw.clamp(0.0, 1.0);
        let q = [w[0][0] + ab[0] * t, w[0][1] + ab[1] * t];
        let d = norm(sub(q, p));
        if best.is_none_or(|b| d < b.0) {
            best = Some((d, q, cum[k] + t * l, [ab[0] / l, ab[1] / l]));
        }
    }
    best.map(|b| (b.1, b.2, b.3))
}

/// The height at which an edge is drawn and ridden: edge, metres from its
/// `from` end, the point there. Not the profile's where a junction blends
/// or conforms the road's end: two arms of a fork lie on one surface there.
pub type Heights<'a> = &'a dyn Fn(usize, f64, P2) -> f64;

/// The stretches along an edge that are drawn whole (a junction surface's
/// mouth, a place): [`super::JunctionSet::ledge_needs`].
pub type Whole<'a> = &'a dyn Fn(usize) -> Vec<(f64, f64)>;
/// The room the walls beside an edge ask of it ([`wants`]).
pub type Wants<'a> = &'a dyn Fn(usize) -> std::sync::Arc<Vec<[f64; 2]>>;

/// The metres from `s` to the nearest of the stretches `whole`.
pub(super) fn off(whole: &[(f64, f64)], s: f64) -> f64 {
    whole
        .iter()
        .map(|&(a, b)| (a - s).max(s - b).max(0.0))
        .fold(f64::INFINITY, f64::min)
}

/// A road beside the one looked at: its edge, the metres along its points
/// and where it is drawn whole.
struct Other {
    edge: usize,
    cum: Vec<f64>,
    /// Made at its first use: it asks for the junctions at both ends.
    whole: OnceCell<Vec<(f64, f64)>>,
}

/// How the road `other` lies beside the road at `c` running along `d`: the
/// metres along it, the side it lies on and the side this road lies on seen
/// from it, how much higher it is, and the room missing between the two
/// mapped edges for the wall (m; 0: near, but clear).
struct Lie {
    s: f64,
    side: usize,
    back: usize,
    up_m: f64,
    want_m: f64,
}

/// [`Lie`] of edge `ei` `s` metres along it; `None`: they are clear of each
/// other.
fn lie(r: &Roads, (ei, s): (usize, f64), other: &Other, c: P2, d: P2) -> Option<Lie> {
    let (g, heights, fi) = (r.g, r.heights, other.edge);
    let (e, f) = (&g.edges[ei], &g.edges[fi]);
    let (q, sf, df) = nearest(f, &other.cum, c)?;
    // (Beside a tube it is the open road's edge that gives way: the tube is
    // drawn whole.)
    if !r.under_sky(ei, s) {
        return None;
    }
    let cos = dot(d, df).abs();
    if cos < ALONG_DEG.to_radians().cos() {
        return None;
    }
    let v = sub(q, c);
    let near = (norm(v) - 0.5 * f.width_m) / cos;
    if 0.5 * e.width_m + NEAR_M - near <= EPS_M {
        return None;
    }
    // As drawn where the two may need the room; the junction surfaces of
    // roads that only pass near are not looked at (they cost far more than
    // the rest, and a rider's step waits for this).
    let up = if 0.5 * e.width_m + WALL_M > near {
        heights(fi, sf, q) - heights(ei, s, c)
    } else {
        super::height(f, sf) - super::height(e, s)
    };
    if up.abs() <= MIN_UP_M || up.abs() >= MAX_UP_M {
        return None;
    }
    Some(Lie {
        s: sf,
        side: usize::from(dot(v, side_pos(d)) > 0.0),
        back: usize::from(dot(v, side_pos(df)) < 0.0),
        up_m: up,
        want_m: (0.5 * e.width_m + room_m(up) - near).max(0.0),
    })
}

/// How much of `e`'s width beyond its lanes the wall on `side` may take `s`
/// metres along it where the roads beside it ask for `wants` ([`wants`]):
/// all of it, or its part where walls on both sides want more than there is.
fn share(e: &Edge, wants: &[[f64; 2]], s: f64, side: usize) -> f64 {
    let room = e.width_m - keep_m(e);
    let n = wants.len().saturating_sub(1);
    let i = (s / e.length_m().max(1e-9) * n as f64).round() as usize;
    let w = wants.get(i.min(n)).copied().unwrap_or_default();
    let sum = w[0] + w[1];
    if sum > room {
        room * w[side] / sum
    } else {
        room
    }
}

/// What edge `ei` needs beside `other` `s` metres along it, where its centre
/// line is at `c` running along `d`; `None`: they are clear of each other.
fn need(
    r: &Roads,
    wants: Wants,
    whole: Whole,
    (ei, s, own_whole): (usize, f64, &OnceCell<Vec<(f64, f64)>>),
    other: &Other,
    (c, d): (P2, P2),
) -> Option<Need> {
    let g = r.g;
    let l = lie(r, (ei, s), other, c, d)?;
    let (e, f) = (&g.edges[ei], &g.edges[other.edge]);
    let (up, want) = (l.up_m, l.want_m);
    // What each can give: down to its lanes, nothing at a mouth.
    let most = if want > 0.0 {
        [
            share(e, &wants(ei), s, l.side),
            share(f, &wants(other.edge), l.s, l.back),
        ]
    } else {
        [0.0; 2]
    };
    let at = |m: f64, w: &OnceCell<Vec<(f64, f64)>>, edge: usize, s: f64| {
        if m > 0.0 {
            m.min(MOUTH_TAPER * off(w.get_or_init(|| whole(edge)), s))
        } else {
            0.0
        }
    };
    let own = at(most[0], own_whole, ei, s);
    let theirs = at(most[1], &other.whole, other.edge, l.s);
    let (low, high) = if up > 0.0 {
        (own, theirs)
    } else {
        (theirs, own)
    };
    let from_low = want.min(low);
    let from_high = (want - from_low).min(high);
    // Lying on each other even so, the wall would stand in the lane all the
    // same: nothing is gained by taking the roads' width (listed instead).
    let short = want - from_low - from_high;
    let mouth = short > EPS_M && want - most[0] - most[1] <= room_m(up) - THIN_M;
    let (from_low, from_high) = if short > room_m(up) - THIN_M {
        (0.0, 0.0)
    } else {
        (from_low, from_high)
    };
    Some(Need {
        other: other.edge as u32,
        side: l.side,
        cut_m: if up > 0.0 { from_low } else { from_high },
        given_m: from_low + from_high,
        short_m: short,
        mouth,
        up_m: up,
    })
}

/// The tunnels, by edge, with their stretches that lie under the open sky
/// ([`crate::tunnels::TunnelSections::sky_spans`]).
pub type Open = std::collections::HashMap<usize, Vec<(f64, f64)>>;

/// Whether edge `e` takes part: a road with a height that is drawn as a
/// strip of its own (a tunnel on its stretches under the open sky, no path
/// drawn as a road's side band).
fn usable(r: &Roads, e: usize) -> bool {
    let (g, band) = (r.g, r.band);
    let x = &g.edges[e];
    (!x.tunnel || r.open.contains_key(&e))
        && x.from != x.to
        && x.points.len() >= 2
        && !x.profile.is_empty()
        && !band.get(e).copied().unwrap_or(false)
}

/// The roads of `g` and how they are looked at.
#[derive(Clone, Copy)]
pub struct Roads<'a> {
    pub g: &'a RoadGraph,
    pub grid: &'a EdgeGrid,
    /// The paths drawn as a road's side band.
    pub band: &'a [bool],
    /// The edges at each vertex: the edge going on at a way split is the
    /// same road.
    pub degree: &'a [usize],
    /// The tunnels with their stretches under the open sky.
    pub open: &'a Open,
    pub heights: Heights<'a>,
}

impl Roads<'_> {
    /// Whether edge `e` lies under the open sky `s` metres along it.
    fn under_sky(&self, e: usize, s: f64) -> bool {
        !self.g.edges[e].tunnel
            || (self.open.get(&e)).is_some_and(|l| l.iter().any(|x| x.0 <= s && s <= x.1))
    }
}

/// The roads that may lie beside edge `ei`, with the box round each it is
/// looked for in.
fn others(r: &Roads, ei: usize) -> Vec<(Other, P2, P2)> {
    let g = r.g;
    if !usable(r, ei) {
        return Vec::new();
    }
    let e = &g.edges[ei];
    let boxed = |pts: &[P2], m: f64| {
        let (mut lo, mut hi) = (pts[0], pts[0]);
        for q in pts {
            lo = [lo[0].min(q[0]), lo[1].min(q[1])];
            hi = [hi[0].max(q[0]), hi[1].max(q[1])];
        }
        ([lo[0] - m, lo[1] - m], [hi[0] + m, hi[1] + m])
    };
    // The widest road reaches 15 m from its centre line.
    let (lo, hi) = boxed(&e.points, 0.5 * e.width_m + 15.0);
    r.grid
        .near(lo, hi)
        .into_iter()
        .filter(|&f| f != ei && usable(r, f))
        .filter(|&f| {
            let x = &g.edges[f];
            ![e.from, e.to].into_iter().any(|v| {
                (v == x.from || v == x.to) && r.degree.get(v.0 as usize).copied().unwrap_or(0) <= 2
            })
        })
        .map(|f| {
            let x = &g.edges[f];
            let (a, b) = boxed(&x.points, 1.5 * (0.5 * (x.width_m + e.width_m) + WALL_M));
            let other = Other {
                edge: f,
                cum: cumulative(&x.points),
                whole: OnceCell::new(),
            };
            (other, a, b)
        })
        .collect()
}

/// `look` at every road beside edge `ei`, by sample along it ([`SAMPLE_M`]:
/// the metres, the point and the direction there); empty where none is.
fn along<T>(
    e: &Edge,
    cands: &[(Other, P2, P2)],
    look: impl Fn(&Other, f64, P2, P2) -> Option<T>,
) -> Vec<Vec<T>> {
    if cands.is_empty() {
        return Vec::new();
    }
    let cum = cumulative(&e.points);
    let len = cum.last().copied().unwrap_or(0.0);
    let n = samples(len);
    let out: Vec<Vec<T>> = (0..=n)
        .map(|i| {
            let s = len * i as f64 / n as f64;
            let (c, d) = frame_at(&e.points, &cum, s);
            cands
                .iter()
                .filter(|(_, a, b)| (0..2).all(|k| c[k] >= a[k] && c[k] <= b[k]))
                .filter_map(|(f, _, _)| look(f, s, c, d))
                .collect()
        })
        .collect();
    if out.iter().all(Vec::is_empty) {
        Vec::new()
    } else {
        out
    }
}

/// How much room the walls [left, right] of edge `ei` ask of it, by sample
/// along it, eased along the road as its edges are ([`TAPER`]): all that is
/// missing beside a higher road, what a lower one cannot give itself.
pub fn wants(r: &Roads, ei: usize) -> Vec<[f64; 2]> {
    let e = &r.g.edges[ei];
    let cands = others(r, ei);
    let asked = along(e, &cands, |f, s, c, d| {
        let l = lie(r, (ei, s), f, c, d)?;
        let x = &r.g.edges[f.edge];
        let spare = x.width_m - keep_m(x);
        if l.want_m - spare - (e.width_m - keep_m(e)) > room_m(l.up_m) - THIN_M {
            // No room between those two whatever they give: nothing is asked.
            return None;
        }
        let by = if l.up_m > 0.0 {
            l.want_m
        } else {
            l.want_m - spare
        };
        (by > 0.0).then_some((l.side, by))
    });
    if asked.is_empty() {
        return Vec::new();
    }
    let n = asked.len() - 1;
    let mut at = vec![[0.0f64; 2]; n + 1];
    for (i, l) in asked.iter().enumerate() {
        for &(side, by) in l {
            // Held to the next samples, as in [`cuts`].
            for c in &mut at[i.saturating_sub(1)..=(i + 1).min(n)] {
                c[side] = c[side].max(by);
            }
        }
    }
    ease(&mut at, TAPER * e.length_m() / n.max(1) as f64);
    at
}

/// Lets the edges' cuts `at` go down by at most `step` from one sample to
/// the next.
fn ease(at: &mut [[f64; 2]], step: f64) {
    let eased = |c: [f64; 2], next: [f64; 2]| std::array::from_fn(|k| c[k].max(next[k] - step));
    for i in 1..at.len() {
        at[i] = eased(at[i], at[i - 1]);
    }
    for i in (1..at.len()).rev() {
        at[i - 1] = eased(at[i - 1], at[i]);
    }
}

/// Every need of edge `ei`, by sample along it ([`SAMPLE_M`]); empty where
/// it has none.
pub fn needs(r: &Roads, wants: Wants, whole: Whole, ei: usize) -> Vec<Vec<Need>> {
    let own_whole = OnceCell::new();
    along(&r.g.edges[ei], &others(r, ei), |f, s, c, d| {
        let own = (ei, s, &own_whole);
        need(r, wants, whole, own, f, (c, d))
    })
}

/// A stretch of a lower road beside one higher road.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stretch {
    pub lower: u32,
    pub upper: u32,
    /// Its metres along the lower road, and where the least room is (x, z).
    pub from_m: f64,
    pub to_m: f64,
    pub at: P2,
    /// The most the upper road lies higher, both roads give, and is
    /// missing there (m).
    pub up_m: f64,
    pub given_m: f64,
    pub short_m: f64,
    /// Whether the lanes lie on each other ([`Need::no_room`]), and whether
    /// only at a mouth ([`Need::mouth`]).
    pub no_room: bool,
    pub mouth: bool,
}

/// The stretches of edge `ei` beside higher roads, from its `needs`; those
/// with and without enough room on their own.
pub fn stretches(e: &Edge, ei: usize, needs: &[Vec<Need>]) -> Vec<Stretch> {
    let len = e.length_m();
    let n = samples(len);
    let cum = cumulative(&e.points);
    let step = len / n as f64;
    let mut out: Vec<Stretch> = Vec::new();
    for (i, l) in needs.iter().enumerate() {
        let s = step * i as f64;
        let needy = |x: &&Need| x.up_m > 0.0 && x.given_m + x.short_m > EPS_M;
        for x in l.iter().filter(needy) {
            let kind = (x.no_room(), x.mouth);
            let open = out.iter_mut().rev().find(|o| {
                o.upper == x.other && (o.no_room, o.mouth) == kind && s - o.to_m <= 1.5 * step
            });
            match open {
                Some(o) => {
                    o.to_m = s;
                    o.up_m = o.up_m.max(x.up_m);
                    o.given_m = o.given_m.max(x.given_m);
                    if x.short_m > o.short_m {
                        o.short_m = x.short_m;
                        o.at = frame_at(&e.points, &cum, s).0;
                    }
                }
                None => out.push(Stretch {
                    lower: ei as u32,
                    upper: x.other,
                    from_m: s,
                    to_m: s,
                    at: frame_at(&e.points, &cum, s).0,
                    up_m: x.up_m,
                    given_m: x.given_m,
                    short_m: x.short_m,
                    no_room: kind.0,
                    mouth: kind.1,
                }),
            }
        }
    }
    out
}

/// The number of steps between the samples of an edge `len` metres long.
fn samples(len: f64) -> usize {
    (len / SAMPLE_M).ceil().max(1.0) as usize
}

/// How far a road's drawn edges move in, sampled along the edge.
#[derive(Debug, Clone, PartialEq)]
pub struct Cuts {
    len: f64,
    /// [left, right] seen from the edge's `from` end (m), per sample.
    at: Vec<[f64; 2]>,
    /// Per sample: whether room for a wall is made beside the road there, by
    /// this road or the other – its rows lie close together, as the other
    /// road's.
    dense: Vec<bool>,
}

impl Cuts {
    /// The cuts [left, right] at `s` metres from the `from` end.
    pub fn at(&self, s: f64) -> [f64; 2] {
        let n = self.at.len() - 1;
        let x = (s / self.len.max(1e-9)).clamp(0.0, 1.0) * n as f64;
        let i = (x as usize).min(n - 1);
        let t = x - i as f64;
        std::array::from_fn(|k| self.at[i][k] + (self.at[i + 1][k] - self.at[i][k]) * t)
    }

    /// Whether a road at another height runs beside it, or its edges move,
    /// anywhere within `a` – `b`.
    pub fn any_within(&self, a: f64, b: f64) -> bool {
        let n = self.at.len() - 1;
        let i = |s: f64| (s / self.len.max(1e-9)).clamp(0.0, 1.0) * n as f64;
        let (a, b) = (i(a.min(b)).floor() as usize, i(a.max(b)).ceil() as usize);
        self.dense[a..=b.min(n)].iter().any(|&c| c)
    }
}

/// A need of the way going on beyond an end of an edge: the metres beyond
/// that end, the side in the edge's own direction, the cut (m).
pub type Beyond = (f64, usize, f64);

/// The cuts of `e` from its own `needs`, those `beyond` its [`from`, `to`]
/// ends and the stretches `whole` along it that are drawn at their full
/// width (junction surfaces and places); `None`: no road at another height
/// runs beside it.
pub fn cuts(
    e: &Edge,
    needs: &[Vec<Need>],
    beyond: &[Vec<Beyond>; 2],
    whole: &[(f64, f64)],
) -> Option<Cuts> {
    let len = e.length_m();
    let n = samples(len);
    let s = |i: usize| len * i as f64 / n as f64;
    let mut at = vec![[0.0f64; 2]; n + 1];
    for (i, l) in needs.iter().enumerate().take(n + 1) {
        for x in l {
            // Held to the next samples: the road between them too.
            for c in &mut at[i.saturating_sub(1)..=(i + 1).min(n)] {
                c[x.side] = c[x.side].max(x.cut_m);
            }
        }
    }
    for (k, l) in beyond.iter().enumerate() {
        let i = if k == 0 { 0 } else { n };
        for &(d, side, cut) in l {
            at[i][side] = at[i][side].max(cut - TAPER * d);
        }
    }
    ease(&mut at, TAPER * len / n as f64);
    let room = e.width_m - keep_m(e);
    let reach = (ON_M / (len / n as f64)).ceil() as usize;
    let mut dense = vec![false; n + 1];
    // (Not where nothing is gained: those roads stay as they are.)
    let given = |l: &[Need]| l.iter().any(|x| !x.no_room());
    for (i, _) in needs.iter().enumerate().filter(|(_, l)| given(l)) {
        dense[i.saturating_sub(reach)..=(i + reach).min(n)].fill(true);
    }
    for (k, l) in beyond.iter().enumerate() {
        if !l.is_empty() {
            let r = reach.min(n);
            dense[if k == 0 { 0..=r } else { n - r..=n }].fill(true);
        }
    }
    for (i, c) in at.iter_mut().enumerate() {
        // Full width at the mouths.
        let off = off(whole, s(i));
        for x in c.iter_mut() {
            *x = x.min(MOUTH_TAPER * off);
            if *x < EPS_M {
                *x = 0.0;
            }
        }
        // Both sides together leave it its lanes.
        let sum = c[0] + c[1];
        if sum > room {
            *c = c.map(|x| x * room / sum);
        }
    }
    dense.contains(&true).then_some(Cuts { len, at, dense })
}

/// An edge of a tile with roads at another height beside it.
#[derive(Debug, Clone)]
pub struct TileLedge {
    pub edge: usize,
    pub cuts: Cuts,
    pub needs: Vec<Vec<Need>>,
}

/// The cuts of the edges in and round tile `key` from the road graph alone:
/// for the light's geometry (cells of 1 m), which has no junctions at hand.
/// The heights are the roads' own, and no mouth is held whole: at a junction
/// this differs from [`super::JunctionSet::ledge`] by some metres of taper.
/// Tunnels under the open sky are no roads here either.
pub fn tile_ledges(g: &RoadGraph, key: crate::package::TileKey, size: f64) -> Vec<TileLedge> {
    let lo = key.origin(size);
    let within = |e: &Edge, m: f64| {
        e.points.windows(2).any(|w| {
            (0..2).all(|k| {
                w[0][k].min(w[1][k]) <= lo[k] + size + m && w[0][k].max(w[1][k]) >= lo[k] - m
            })
        })
    };
    let mut degree = vec![0usize; g.vertices.len()];
    let mut near = vec![false; g.edges.len()];
    for (e, near) in g.edges.iter().zip(&mut near) {
        degree[e.from.0 as usize] += 1;
        degree[e.to.0 as usize] += 1;
        *near = within(e, ON_M);
    }
    let grid = EdgeGrid::of(g, |i| near[i]);
    let open = Open::default();
    let roads = Roads {
        g,
        grid: &grid,
        band: &[],
        degree: &degree,
        open: &open,
        heights: &|e, s, _| super::height(&g.edges[e], s),
    };
    let asked = std::cell::RefCell::new(std::collections::HashMap::new());
    let wants = |e: usize| -> std::sync::Arc<Vec<[f64; 2]>> {
        let made = asked.borrow().get(&e).cloned();
        made.unwrap_or_else(|| {
            let w = std::sync::Arc::new(wants(&roads, e));
            asked.borrow_mut().insert(e, w.clone());
            w
        })
    };
    (0..g.edges.len())
        .filter(|&i| near[i] && within(&g.edges[i], 0.0))
        .filter_map(|edge| {
            let needs = needs(&roads, &wants, &|_| Vec::new(), edge);
            if needs.is_empty() {
                return None;
            }
            let cuts = cuts(&g.edges[edge], &needs, &[Vec::new(), Vec::new()], &[])?;
            Some(TileLedge { edge, cuts, needs })
        })
        .collect()
}

/// What an edge's needs mean to the way that goes on from its end `v` into
/// the edge before it: the metres from that end and the sides turned into
/// the direction of the edge asking (`same`: both run the same way).
pub fn beyond(e: &Edge, needs: &[Vec<Need>], from_start: bool, same: bool) -> Vec<Beyond> {
    let len = e.length_m();
    let n = samples(len);
    let mut out = Vec::new();
    for (i, l) in needs.iter().enumerate() {
        let s = len * i as f64 / n as f64;
        let d = if from_start { s } else { len - s };
        if d <= ON_M {
            out.extend(
                l.iter()
                    .filter(|x| x.given_m > EPS_M)
                    .map(|x| (d, if same { x.side } else { 1 - x.side }, x.cut_m)),
            );
        }
    }
    out
}

/// Moves the rows of a strip in by `cuts` (`pts` its centre points, `rows`
/// their edges [left, right] along the edge, `s` their metres along it),
/// densified where an edge moves. The centre points stay: they are the
/// road's axis. `held`: the first and the last row stay as they are (they
/// are a junction surface's mouth rows).
#[allow(clippy::type_complexity)]
pub fn apply(
    cuts: &Cuts,
    half: f64,
    pts: &[[f32; 3]],
    rows: &[[[f32; 3]; 2]],
    s: &[f64],
    held: [bool; 2],
) -> (Vec<[f32; 3]>, Vec<[[f32; 3]; 2]>) {
    let lerp = |x: [f32; 3], y: [f32; 3], t: f32| -> [f32; 3] {
        std::array::from_fn(|q| x[q] + (y[q] - x[q]) * t)
    };
    let moved = |c: [f32; 3], r: [[f32; 3]; 2], at: f64| -> [[f32; 3]; 2] {
        let cut = cuts.at(at);
        std::array::from_fn(|k| {
            // From the centre: an edge moved in before ([`super::beside`])
            // is not moved twice.
            let v = [f64::from(r[k][0] - c[0]), f64::from(r[k][2] - c[2])];
            let w = norm(v);
            let most = w.max(half) * (1.0 - cut[k] / half.max(1e-6));
            if cut[k] <= 0.0 || w <= most {
                r[k]
            } else {
                lerp(c, r[k], (most / w).max(0.0) as f32)
            }
        })
    };
    let (mut np, mut nr) = (Vec::new(), Vec::new());
    for i in 0..pts.len() {
        if i > 0 && cuts.any_within(s[i - 1], s[i]) {
            let k = ((s[i] - s[i - 1]).abs() / SAMPLE_M).ceil() as usize;
            for j in 1..k {
                let t = j as f32 / k as f32;
                let c = lerp(pts[i - 1], pts[i], t);
                let r = std::array::from_fn(|q| lerp(rows[i - 1][q], rows[i][q], t));
                np.push(c);
                nr.push(moved(c, r, s[i - 1] + (s[i] - s[i - 1]) * f64::from(t)));
            }
        }
        np.push(pts[i]);
        let keep = (i == 0 && held[0]) || (i + 1 == pts.len() && held[1]);
        nr.push(if keep {
            rows[i]
        } else {
            moved(pts[i], rows[i], s[i])
        });
    }
    (np, nr)
}

#[doc(hidden)]
pub mod fixture;

#[cfg(test)]
mod tests;
