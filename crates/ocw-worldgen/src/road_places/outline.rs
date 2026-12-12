//! The outline of a place (spec 4.8.10 W2c (2b-2)): the union of its
//! members' bands (centre line ± half width over the run, square at both
//! ends), its junction surfaces' outlines, a disc at every junction vertex
//! without a surface (a hub) and the hubs' corner fillets; closed by
//! [`CLOSE_M`] (grown and shrunk: gaps under 1 m become road), cut at every
//! arm's **mouth row** (full width, square to the road, at the run's open
//! end – so a surface's patch reaching further out, a long mouth, ends
//! there too); holes kept where the closed union leaves an enclosed gap of
//! [`HOLE_MIN_M2`] or more (the islands, the gore between carriageways),
//! enclosed gaps the closing paved that were at least that large become
//! **painted islands**. Every piece of the outline is tagged: a mouth row,
//! an edge's side (with its sidewalk and kerb), a fillet, an island, a
//! painted island – for the kerbs and sidewalks of step (3).
//!
//! Built on a grid (10 cm, coarser only for places over 150 m): the
//! union's signed distance is exact (the shapes' own distance functions),
//! the closing an exact Euclidean distance transform of the grid, the
//! outline the zero line of the field (marching squares, saddles by the
//! centre value) simplified within a third of a cell; the mouth corners
//! are put back square on the row. Pure and deterministic; nothing is
//! stored or drawn yet (2b-3 stores the place, 2b-4 draws it).

use std::collections::{HashMap, HashSet};

use ocw_world::graph::RoadGraph;
use ocw_world::junction::corner_radius;
use ocw_world::junction::plan::PlannedSurface;

use super::{P2, Place, norm, sub};
use crate::par;

/// An enclosed gap smaller than this (m²) is paved over (as W2b's union).
pub const HOLE_MIN_M2: f64 = 4.0;
/// A hub's disc reaches this much beyond its widest road (m).
const DISC_MARGIN_M: f64 = 0.05;
/// The closing radius (m): gaps narrower than twice this are road (R11).
pub const CLOSE_M: f64 = 0.5;
/// The finest grid cell (m).
const CELL_FINE_M: f64 = 0.1;
/// At most this many cells along a side of the grid (coarser cells above).
const MAX_CELLS: f64 = 1500.0;
/// Hubs' corners narrower than this (degrees) keep their gore (a split, a
/// fork): no fillet.
const FILLET_MIN_DEG: f64 = 45.0;
/// Corners wider than this (degrees) are nearly straight: no fillet.
const FILLET_MAX_DEG: f64 = 160.0;
/// A mouth row cuts the union this far beyond it along the road (m; past
/// the longest fork mouth of the surface plan) …
const CLIP_DEPTH_M: f64 = 45.0;
/// … and this far beside its road's band (m).
const CLIP_SIDE_M: f64 = 3.0;
/// An outline corner turning more than this (degrees, measured over
/// [`CORNER_SPAN_M`]) away from a mouth or a road's end is sharp (R8).
pub const SHARP_DEG: f64 = 60.0;
const CORNER_SPAN_M: f64 = 1.0;
/// A side leaving a mouth corner more than this (degrees) off its road's
/// edge is a kink (the outline must run on tangent to the strip).
pub const KINK_DEG: f64 = 10.0;
/// Two mouths closer than this along the outline (m) are one mouth row.
pub const MOUTH_JOIN_M: f64 = 1.0;
/// Before meshing, outline corners off the mouth rows turning more than
/// this are rounded (W2c (3), R8; °) …
pub const ROUND_DEG: f64 = 40.0;
/// … each arc step turning at most this (°) …
const ROUND_STEP_DEG: f64 = 15.0;
/// … with at least this radius where the pieces beside it allow (m; the
/// turn over a metre then stays under [`SHARP_DEG`]) …
const ROUND_MIN_M: f64 = 1.0;
/// … and at most this for a corner turning more than [`SPIKE_CUT_DEG`]
/// (a gore's tip: rounded, not paved over; m).
const ROUND_TIGHT_M: f64 = 1.0;
/// A point turning more than this whose triangle with its neighbours is
/// under [`SPIKE_CUT_M2`] is a spike and cut off (°, m²).
pub const SPIKE_CUT_DEG: f64 = 120.0;
const SPIKE_CUT_M2: f64 = 0.5;
/// At most this much surface is added or taken per ring by cutting spikes
/// (m²).
const SPIKE_CUT_TOTAL_M2: f64 = 2.0;
/// A hub's arms run on this far past their fillets' tangent points before
/// their mouth rows (m; 1 m in 2b-2: the outline then left the row through
/// the fillet's arc, a kink – more than [`CORNER_SPAN_M`] + the closing).
const FILLET_RUN_ON_M: f64 = 2.0;
/// An outline piece is the side of the nearest band within this (m) …
const SIDE_NEAR_M: f64 = 0.25;

/// The dress of an edge's two sides, seen along its points: sidewalk widths
/// (m; 0: none) and the kerb height (m).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SideDress {
    pub sidewalk_m: [f32; 2],
    pub kerb_m: f32,
}

/// What an outline piece is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tag {
    /// The place's mouth row number `n` ([`PlaceOutline::mouths`]).
    Mouth(u16),
    /// The side of an edge's carriageway (`left` seen along its points),
    /// with that side's sidewalk and kerb.
    Side {
        edge: u32,
        left: bool,
        sidewalk_m: f32,
        kerb_m: f32,
    },
    /// A rounded corner (a hub's fillet, a surface's corner, a closed gap).
    Fillet,
    /// The edge of a hole: a kerbed island.
    Island,
    /// The edge of a painted island (on the surface, no kerb).
    Painted,
}

/// A closed loop, counter-clockwise; `tags[k]` is the piece from `pts[k]`
/// to `pts[k + 1]` (the last one back to the first).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Ring {
    pub pts: Vec<P2>,
    pub tags: Vec<Tag>,
}

impl Ring {
    pub fn area(&self) -> f64 {
        area(&self.pts).abs()
    }
}

/// A mouth row: where the strips of `edges` hand over to the place, full
/// width and square to the road; `row` [left, right] seen out of the place.
#[derive(Debug, Clone, PartialEq)]
pub struct Mouth {
    pub edges: Vec<u32>,
    pub row: [P2; 2],
    /// Out of the place, along the road.
    pub out: P2,
}

/// The measures of one outline (all zero for a clean one).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct OutlineChecks {
    /// Outer loops beyond the first (a place should be one piece).
    pub extra_pieces: usize,
    /// Corners turning more than [`SHARP_DEG`] away from a mouth (R8).
    pub sharp: usize,
    /// Mouth corners whose side leaves more than [`KINK_DEG`] off the
    /// road's edge.
    pub kinks: usize,
    /// Arms' mouths with no row on the outline (inside another surface).
    pub lost_mouths: usize,
    /// Mouth rows joined because less than [`MOUTH_JOIN_M`] lay between
    /// them.
    pub joined_mouths: usize,
    /// Hub corners filleted.
    pub fillets: usize,
    /// Corners rounded before meshing (W2c (3), R8): turning more than
    /// [`ROUND_DEG`] off the mouth rows.
    pub rounded: usize,
    /// Spikes cut off before meshing (W2c (3), R8): thin points turning
    /// more than [`SPIKE_CUT_DEG`].
    pub spikes_cut: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlaceOutline {
    /// The outer loops (one for a connected place).
    pub outer: Vec<Ring>,
    /// Kerbed islands: holes in the surface (counter-clockwise too).
    pub holes: Vec<Ring>,
    /// Painted islands on the surface.
    pub painted: Vec<Ring>,
    pub mouths: Vec<Mouth>,
    /// Each member's run as the outline has it ([s0, s1], m along its
    /// edge): reaching past its hubs' fillets.
    pub spans: Vec<[f64; 2]>,
    /// The surface's area (m², holes taken out).
    pub area_m2: f64,
    /// The grid cell used (m).
    pub cell_m: f64,
    pub checks: OutlineChecks,
}

/// The outlines of all `places`, on all cores.
pub fn outline_all(
    g: &RoadGraph,
    surfaces: &[PlannedSurface],
    places: &[Place],
    dress: &(impl Fn(usize) -> SideDress + Sync),
) -> Vec<PlaceOutline> {
    let adj = g.adjacency();
    par::map(places, par::threads(), |p| {
        outline_with(g, &adj, surfaces, p, dress)
    })
}

/// The outline of one place.
pub fn outline(
    g: &RoadGraph,
    surfaces: &[PlannedSurface],
    place: &Place,
    dress: &impl Fn(usize) -> SideDress,
) -> PlaceOutline {
    outline_with(g, &g.adjacency(), surfaces, place, dress)
}

// --- vectors ------------------------------------------------------------------

fn add(a: P2, b: P2) -> P2 {
    [a[0] + b[0], a[1] + b[1]]
}
fn mul(a: P2, k: f64) -> P2 {
    [a[0] * k, a[1] * k]
}
fn dot(a: P2, b: P2) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}
fn cross(a: P2, b: P2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}
fn unit(a: P2) -> P2 {
    let n = norm(a);
    if n < 1e-12 {
        [1.0, 0.0]
    } else {
        mul(a, 1.0 / n)
    }
}
/// The left normal (counter-clockwise).
fn left(a: P2) -> P2 {
    [-a[1], a[0]]
}
fn area(p: &[P2]) -> f64 {
    let n = p.len();
    (0..n).map(|k| cross(p[k], p[(k + 1) % n])).sum::<f64>() / 2.0
}
fn inside(poly: &[P2], p: P2) -> bool {
    super::inside(poly, p)
}
fn seg_dist(p: P2, a: P2, b: P2) -> f64 {
    super::seg_dist(p, a, b).0
}

// --- an edge's line -----------------------------------------------------------

struct Line<'a> {
    pts: &'a [P2],
    cum: Vec<f64>,
}

impl<'a> Line<'a> {
    fn new(pts: &'a [P2]) -> Self {
        let mut cum = Vec::with_capacity(pts.len());
        let mut s = 0.0;
        for (k, p) in pts.iter().enumerate() {
            if k > 0 {
                s += norm(sub(*p, pts[k - 1]));
            }
            cum.push(s);
        }
        Line { pts, cum }
    }
    fn len(&self) -> f64 {
        *self.cum.last().unwrap_or(&0.0)
    }
    fn seg(&self, s: f64) -> usize {
        self.cum
            .partition_point(|&c| c <= s)
            .clamp(1, self.pts.len().max(2) - 1)
    }
    fn pos(&self, s: f64) -> P2 {
        let s = s.clamp(0.0, self.len());
        let k = self.seg(s);
        let (c0, c1) = (self.cum[k - 1], self.cum[k]);
        let t = if c1 > c0 { (s - c0) / (c1 - c0) } else { 0.0 };
        add(self.pts[k - 1], mul(sub(self.pts[k], self.pts[k - 1]), t))
    }
    /// The direction along the points at `s` (the segment's).
    fn dir(&self, s: f64) -> P2 {
        let k = self.seg(s.clamp(0.0, self.len()));
        unit(sub(self.pts[k], self.pts[k - 1]))
    }
    /// The centre line from `s0` to `s1`.
    fn part(&self, s0: f64, s1: f64) -> Vec<P2> {
        let mut out = vec![self.pos(s0)];
        for (k, p) in self.pts.iter().enumerate() {
            if self.cum[k] > s0 + 1e-6 && self.cum[k] < s1 - 1e-6 {
                out.push(*p);
            }
        }
        out.push(self.pos(s1));
        out
    }
}

// --- shapes -------------------------------------------------------------------

/// A piece of a band: a segment of its centre line with its half width;
/// square at the band's ends, round at its inner joints.
#[derive(Clone, Copy)]
struct Piece {
    a: P2,
    b: P2,
    half: f64,
    flat_a: bool,
    flat_b: bool,
}

impl Piece {
    fn sd(&self, p: P2) -> f64 {
        let d = sub(self.b, self.a);
        let l = norm(d);
        if l < 1e-9 {
            return norm(sub(p, self.a)) - self.half;
        }
        let t = mul(d, 1.0 / l);
        let u = dot(sub(p, self.a), t);
        let v = cross(t, sub(p, self.a)).abs();
        if (u < 0.0 && self.flat_a) || (u > l && self.flat_b) {
            let du = if u < 0.0 { -u } else { u - l };
            let dv = (v - self.half).max(0.0);
            return du.hypot(dv);
        }
        let uc = u.clamp(0.0, l);
        norm(sub(p, add(self.a, mul(t, uc)))) - self.half
    }
    fn bbox(&self, m: f64) -> ([f64; 2], [f64; 2]) {
        let r = self.half + m;
        (
            [self.a[0].min(self.b[0]) - r, self.a[1].min(self.b[1]) - r],
            [self.a[0].max(self.b[0]) + r, self.a[1].max(self.b[1]) + r],
        )
    }
}

fn poly_sd(poly: &[P2], p: P2) -> f64 {
    let n = poly.len();
    let d = (0..n)
        .map(|k| seg_dist(p, poly[k], poly[(k + 1) % n]))
        .fold(f64::INFINITY, f64::min);
    if inside(poly, p) { -d } else { d }
}

fn poly_box(poly: &[P2], m: f64) -> ([f64; 2], [f64; 2]) {
    let mut lo = [f64::MAX; 2];
    let mut hi = [f64::MIN; 2];
    for q in poly {
        lo = [lo[0].min(q[0]), lo[1].min(q[1])];
        hi = [hi[0].max(q[0]), hi[1].max(q[1])];
    }
    ([lo[0] - m, lo[1] - m], [hi[0] + m, hi[1] + m])
}

/// Who a cell's deepest shape is.
const OWN_NONE: u32 = 0;
const OWN_HUB: u32 = u32::MAX;
// Members are 1 ..= m, surfaces m + 1 ..

/// An open end of a member: a mouth row before joining.
struct End {
    member: usize,
    edge: u32,
    c: P2,
    out: P2,
    half: f64,
}

struct Grid {
    lo: P2,
    h: f64,
    nx: usize,
    nz: usize,
}

impl Grid {
    fn at(&self, i: usize, j: usize) -> P2 {
        [
            self.lo[0] + i as f64 * self.h,
            self.lo[1] + j as f64 * self.h,
        ]
    }
    fn range(&self, lo: P2, hi: P2) -> (usize, usize, usize, usize) {
        let f = |v: f64, o: f64, n: usize| {
            ((v - o) / self.h).floor().clamp(0.0, (n - 1) as f64) as usize
        };
        let c = |v: f64, o: f64, n: usize| {
            ((v - o) / self.h).ceil().clamp(0.0, (n - 1) as f64) as usize
        };
        (
            f(lo[0], self.lo[0], self.nx),
            c(hi[0], self.lo[0], self.nx),
            f(lo[1], self.lo[1], self.nz),
            c(hi[1], self.lo[1], self.nz),
        )
    }
}

fn outline_with(
    g: &RoadGraph,
    adj: &[Vec<usize>],
    surfaces: &[PlannedSurface],
    place: &Place,
    dress: &impl Fn(usize) -> SideDress,
) -> PlaceOutline {
    let lines: HashMap<u32, Line> = place
        .members
        .iter()
        .map(|m| (m.edge, Line::new(&g.edges[m.edge as usize].points)))
        .collect();
    let half = |e: u32| g.edges[e as usize].width_m / 2.0;
    let nm = place.members.len();

    // The runs, reaching past their hubs' fillets (below).
    let mut spans: Vec<[f64; 2]> = place.members.iter().map(|m| [m.s0, m.s1]).collect();

    // Hubs: junction vertices of the place without a surface.
    let in_surface: HashSet<u32> = place
        .surfaces
        .iter()
        .flat_map(|&s| surfaces[s as usize].members.iter().copied())
        .collect();
    let mut hubs: HashMap<usize, Vec<HubArm>> = HashMap::new();
    for (i, m) in place.members.iter().enumerate() {
        let ed = &g.edges[m.edge as usize];
        let ln = &lines[&m.edge];
        let l = ln.len();
        if ln.pts.len() < 2 {
            continue;
        }
        for (at, v, s, d, from) in [
            (m.s0 <= 0.01, ed.from.0 as usize, 0.0, 1.0, true),
            (m.s1 >= l - 0.01, ed.to.0 as usize, l, -1.0, false),
        ] {
            if at && adj[v].len() >= 3 && !in_surface.contains(&(v as u32)) {
                // The arm's direction out of the hub, over up to 5 m.
                let reach = (m.s1 - m.s0).min(5.0);
                let p = ln.pos(s + d * reach);
                hubs.entry(v).or_default().push(HubArm {
                    member: i,
                    dir: unit(sub(p, g.vertices[v])),
                    from,
                    len: l,
                });
            }
        }
    }
    let mut discs: Vec<(P2, f64)> = Vec::new();
    let mut fillets: Vec<Vec<P2>> = Vec::new();
    let mut hub_list: Vec<usize> = hubs.keys().copied().collect();
    hub_list.sort_unstable();
    for v in hub_list {
        let arms = &hubs[&v];
        let c = g.vertices[v];
        let r = arms
            .iter()
            .map(|a| half(place.members[a.member].edge))
            .fold(0.0, f64::max);
        discs.push((c, r + DISC_MARGIN_M));
        fillets.extend(hub_fillets(g, place, c, arms, &mut spans));
    }
    let n_fillets = fillets.len();

    // Bands.
    let mut pieces: Vec<(usize, Piece)> = Vec::new();
    for (i, m) in place.members.iter().enumerate() {
        let ln = &lines[&m.edge];
        let [s0, s1] = spans[i];
        if ln.pts.len() < 2 || s1 - s0 < 1e-3 {
            continue;
        }
        let part = ln.part(s0, s1);
        let last = part.len() - 2;
        // Square at mouths and dead ends, round where the band runs on
        // into a hub, a surface or the next edge of its road.
        let ed = &g.edges[m.edge as usize];
        let flat = [
            m.open[0] || (s0 <= 0.01 && adj[ed.from.0 as usize].len() == 1),
            m.open[1] || (s1 >= ln.len() - 0.01 && adj[ed.to.0 as usize].len() == 1),
        ];
        for (k, w) in part.windows(2).enumerate() {
            // Long segments are cut so each piece's box stays small.
            let n = (norm(sub(w[1], w[0])) / 4.0).ceil().max(1.0) as usize;
            for q in 0..n {
                let a = add(w[0], mul(sub(w[1], w[0]), q as f64 / n as f64));
                let b = add(w[0], mul(sub(w[1], w[0]), (q + 1) as f64 / n as f64));
                pieces.push((
                    i,
                    Piece {
                        a,
                        b,
                        half: half(m.edge),
                        flat_a: k == 0 && q == 0 && flat[0],
                        flat_b: k == last && q == n - 1 && flat[1],
                    },
                ));
            }
        }
    }

    // Open ends: the mouth rows.
    let mut ends: Vec<End> = Vec::new();
    for (i, m) in place.members.iter().enumerate() {
        let ln = &lines[&m.edge];
        if ln.pts.len() < 2 {
            continue;
        }
        for (open, s, sign) in [
            (m.open[0], spans[i][0], -1.0),
            (m.open[1], spans[i][1], 1.0),
        ] {
            if open {
                ends.push(End {
                    member: i,
                    edge: m.edge,
                    c: ln.pos(s),
                    out: mul(ln.dir(s), sign),
                    half: half(m.edge),
                });
            }
        }
    }

    // The grid.
    let margin = CLOSE_M + 2.0;
    let mut lo = [f64::MAX; 2];
    let mut hi = [f64::MIN; 2];
    let mut grow = |b: ([f64; 2], [f64; 2])| {
        lo = [lo[0].min(b.0[0]), lo[1].min(b.0[1])];
        hi = [hi[0].max(b.1[0]), hi[1].max(b.1[1])];
    };
    for (_, p) in &pieces {
        grow(p.bbox(margin));
    }
    for &s in &place.surfaces {
        grow(poly_box(&surfaces[s as usize].outline, margin));
    }
    for &(c, r) in &discs {
        grow((
            [c[0] - r - margin, c[1] - r - margin],
            [c[0] + r + margin, c[1] + r + margin],
        ));
    }
    if lo[0] > hi[0] {
        return PlaceOutline::default();
    }
    let span = (hi[0] - lo[0]).max(hi[1] - lo[1]);
    let h = CELL_FINE_M.max(span / MAX_CELLS);
    let gr = Grid {
        lo,
        h,
        nx: ((hi[0] - lo[0]) / h).ceil() as usize + 1,
        nz: ((hi[1] - lo[1]) / h).ceil() as usize + 1,
    };
    let (nx, nz) = (gr.nx, gr.nz);
    let idx = |i: usize, j: usize| j * nx + i;
    let mut f = vec![f32::INFINITY; nx * nz];
    let mut own = vec![OWN_NONE; nx * nz];
    let reach = CLOSE_M + 2.0 * h;
    let mut stamp = |b: ([f64; 2], [f64; 2]), who: u32, sd: &dyn Fn(P2) -> f64| {
        let (i0, i1, j0, j1) = gr.range(b.0, b.1);
        for j in j0..=j1 {
            for i in i0..=i1 {
                let d = sd(gr.at(i, j)) as f32;
                let k = idx(i, j);
                if d < f[k] {
                    f[k] = d;
                    own[k] = who;
                }
            }
        }
    };
    for (i, p) in &pieces {
        stamp(p.bbox(reach), *i as u32 + 1, &|q| p.sd(q));
    }
    for (k, &s) in place.surfaces.iter().enumerate() {
        let o = &surfaces[s as usize].outline;
        if o.len() >= 3 {
            stamp(poly_box(o, reach), (nm + 1 + k) as u32, &|q| poly_sd(o, q));
        }
    }
    for &(c, r) in &discs {
        let b = (
            [c[0] - r - reach, c[1] - r - reach],
            [c[0] + r + reach, c[1] + r + reach],
        );
        stamp(b, OWN_HUB, &|q| norm(sub(q, c)) - r);
    }
    for fl in &fillets {
        stamp(poly_box(fl, reach), OWN_HUB, &|q| poly_sd(fl, q));
    }

    // The closing: cells whose disc of CLOSE_M lies within the grown union.
    let grown: Vec<bool> = f.iter().map(|&d| f64::from(d) <= CLOSE_M).collect();
    let edt = distance_transform(&grown, nx, nz);
    let mut field: Vec<f64> = (0..nx * nz)
        .map(|k| {
            let e = edt[k].sqrt() * h - h - CLOSE_M;
            let d = f64::from(f[k]);
            (-d).max(e).max(-1e3)
        })
        .collect();

    // Cut at the mouth rows.
    for end in &ends {
        let n = left(end.out);
        let corners = [
            add(end.c, mul(n, end.half + CLIP_SIDE_M)),
            add(end.c, mul(n, -(end.half + CLIP_SIDE_M))),
            add(
                add(end.c, mul(end.out, CLIP_DEPTH_M)),
                mul(n, end.half + CLIP_SIDE_M),
            ),
            add(
                add(end.c, mul(end.out, CLIP_DEPTH_M)),
                mul(n, -(end.half + CLIP_SIDE_M)),
            ),
        ];
        let (i0, i1, j0, j1) = gr.range(
            [
                corners.iter().map(|c| c[0]).fold(f64::MAX, f64::min),
                corners.iter().map(|c| c[1]).fold(f64::MAX, f64::min),
            ],
            [
                corners.iter().map(|c| c[0]).fold(f64::MIN, f64::max),
                corners.iter().map(|c| c[1]).fold(f64::MIN, f64::max),
            ],
        );
        let mine = end.member as u32 + 1;
        let arm_of: Vec<u32> = place
            .surfaces
            .iter()
            .enumerate()
            .filter(|(_, s)| {
                surfaces[**s as usize]
                    .arms
                    .iter()
                    .any(|a| a.edge == end.edge as usize)
            })
            .map(|(k, _)| (nm + 1 + k) as u32)
            .collect();
        for j in j0..=j1 {
            for i in i0..=i1 {
                let q = sub(gr.at(i, j), end.c);
                let u = dot(q, end.out);
                if u <= 0.0 || u > CLIP_DEPTH_M || dot(q, n).abs() > end.half + CLIP_SIDE_M {
                    continue;
                }
                let k = idx(i, j);
                let o = own[k];
                // Outside the bare union only what the closing paved
                // (field > 0) is cut: a cell already outside keeps its
                // exact distance – pushed down to −u it dragged the
                // marching squares' zero line of a road's edge beside
                // the box up to a cell inwards, a saw-toothed kerb
                // (Liechtenstein place 1092, W2c (7) defects).
                let outside = f[k] > 0.0 && field[k] > 0.0;
                // A hub's disc and fillets end at the row too: an arm
                // shorter than the disc (a way split where a bridge
                // begins) let the disc spill past its row onto the road
                // beyond (Liechtenstein place 3263 on bridge edge 8505).
                // The fillets' tangent points lie inside every row, so
                // only such short arms are touched.
                if o == mine || o == OWN_HUB || arm_of.contains(&o) || outside {
                    // The field becomes the distance beyond the row (negative).
                    field[k] = field[k].min(-u);
                }
            }
        }
    }

    // Holes: enclosed parts of the outside; small ones paved.
    let comp = components(&field, nx, nz, |v| v < 0.0);
    let cell_area = h * h;
    let mut sizes: HashMap<u32, usize> = HashMap::new();
    for &c in &comp {
        if c > 1 {
            *sizes.entry(c).or_default() += 1;
        }
    }
    for k in 0..nx * nz {
        let c = comp[k];
        if c > 1 && (sizes[&c] as f64) * cell_area < HOLE_MIN_M2 {
            field[k] = h * 0.5;
        }
    }
    // Painted islands: holes of the bare union that the closing paved.
    let raw = components(
        &f.iter().map(|&d| -f64::from(d)).collect::<Vec<_>>(),
        nx,
        nz,
        |v| v < 0.0,
    );
    let mut raw_cells: HashMap<u32, Vec<usize>> = HashMap::new();
    for (k, &c) in raw.iter().enumerate() {
        if c > 1 {
            raw_cells.entry(c).or_default().push(k);
        }
    }
    let mut painted: Vec<Ring> = Vec::new();
    let mut raw_ids: Vec<u32> = raw_cells.keys().copied().collect();
    raw_ids.sort_unstable();
    for c in raw_ids {
        let cells = &raw_cells[&c];
        if (cells.len() as f64) * cell_area < HOLE_MIN_M2 || cells.iter().any(|&k| field[k] < 0.0) {
            continue;
        }
        let masked: Vec<f64> = (0..nx * nz)
            .map(|k| {
                if raw[k] == c {
                    f64::from(f[k]).max(1e-6)
                } else {
                    -h
                }
            })
            .collect();
        for mut p in contour(&masked, &gr) {
            // `masked` is positive outside the island: its loop runs with
            // the island on the right; turn it counter-clockwise.
            if area(&p) < 0.0 {
                p.reverse();
            }
            let p = simplify(p, h / 3.0);
            let n = p.len();
            painted.push(Ring {
                pts: p,
                tags: vec![Tag::Painted; n],
            });
        }
    }

    // The outline.
    let loops = contour(&field, &gr);
    let mut outer = Vec::new();
    let mut holes = Vec::new();
    for p in loops {
        let a = area(&p);
        let mut p = simplify(p, h / 3.0);
        if p.len() < 3 {
            continue;
        }
        if a > 0.0 {
            outer.push(p);
        } else {
            p.reverse();
            holes.push(p);
        }
    }
    outer.sort_by(|a, b| area(b).total_cmp(&area(a)));
    let mut checks = OutlineChecks {
        extra_pieces: outer.len().saturating_sub(1),
        fillets: n_fillets,
        ..Default::default()
    };

    // Mouth rows on the outer loops: square corners, tags, joins.
    let mut mouths: Vec<Mouth> = Vec::new();
    let mut found = vec![false; ends.len()];
    let mut rings: Vec<Ring> = Vec::new();
    for p in outer {
        rings.push(tag_outer(
            p,
            &ends,
            &mut found,
            &mut mouths,
            &mut checks,
            h,
            place,
            &pieces,
            dress,
        ));
    }
    checks.lost_mouths = found.iter().filter(|&&x| !x).count();
    let mut holes: Vec<Ring> = holes
        .into_iter()
        .map(|p| {
            let n = p.len();
            Ring {
                pts: p,
                tags: vec![Tag::Island; n],
            }
        })
        .collect();
    // Clean outlines before meshing (W2c (3), R8): spikes cut, corners
    // rounded with the place's kerb radius (J5 – J9).
    let radius = place
        .members
        .iter()
        .map(|m| corner_radius(g.edges[m.edge as usize].class))
        .fold(f64::INFINITY, f64::min);
    let radius = if radius.is_finite() { radius } else { 3.0 };
    for r in rings.iter_mut().chain(holes.iter_mut()) {
        let (cut, rounded) = clean_ring(r, radius);
        checks.spikes_cut += cut;
        checks.rounded += rounded;
    }
    // Sharp corners (R8) away from mouths and roads' ends.
    let road_ends: Vec<P2> = place
        .members
        .iter()
        .flat_map(|m| {
            let ln = &lines[&m.edge];
            let l = ln.len();
            let ed = &g.edges[m.edge as usize];
            let mut v = Vec::new();
            if m.s0 <= 0.01 && adj[ed.from.0 as usize].len() == 1 {
                v.push(ln.pos(0.0));
            }
            if m.s1 >= l - 0.01 && adj[ed.to.0 as usize].len() == 1 {
                v.push(ln.pos(l));
            }
            v
        })
        .collect();
    for r in rings.iter().chain(&holes) {
        checks.sharp += sharp_corners(r, &road_ends);
    }
    let area_m2 =
        rings.iter().map(Ring::area).sum::<f64>() - holes.iter().map(Ring::area).sum::<f64>();
    PlaceOutline {
        outer: rings,
        holes,
        painted,
        mouths,
        spans,
        area_m2,
        cell_m: h,
        checks,
    }
}

/// An arm of a hub: its member, its direction out of the hub, whether the
/// edge starts there, its edge's length.
struct HubArm {
    member: usize,
    dir: P2,
    from: bool,
    len: f64,
}

/// The fillets of a hub's corners: between each two neighbouring arms (by
/// angle), the corner between their carriageways' edges rounded with the
/// corner radius of the smaller road (J5 – J9's table), as a polygon (the
/// corner, the tangent points and the arc between them). Narrow corners
/// (a split's gore) and nearly straight ones get none. The arms' runs
/// (`spans`) reach [`FILLET_RUN_ON_M`] past the tangent points, so their mouth rows lie
/// beyond the fillet; the radius shrinks only where an edge is too short.
fn hub_fillets(
    g: &RoadGraph,
    place: &Place,
    c: P2,
    arms: &[HubArm],
    spans: &mut [[f64; 2]],
) -> Vec<Vec<P2>> {
    let mut a: Vec<(f64, &HubArm)> = arms.iter().map(|x| (x.dir[1].atan2(x.dir[0]), x)).collect();
    a.sort_by(|x, y| x.0.total_cmp(&y.0));
    let n = a.len();
    let mut out = Vec::new();
    if n < 2 {
        return out;
    }
    for k in 0..n {
        let (ai, x) = a[k];
        let (aj, y) = a[(k + 1) % n];
        let (di, dj) = (x.dir, y.dir);
        let mut phi = aj - ai;
        if phi <= 0.0 {
            phi += std::f64::consts::TAU;
        }
        let deg = phi.to_degrees();
        if !(FILLET_MIN_DEG..=FILLET_MAX_DEG).contains(&deg) {
            continue;
        }
        let (ei, ej) = (
            &g.edges[place.members[x.member].edge as usize],
            &g.edges[place.members[y.member].edge as usize],
        );
        let (hi, hj) = (ei.width_m / 2.0, ej.width_m / 2.0);
        // Arm i's left edge, arm j's right edge.
        let pi = add(c, mul(left(di), hi));
        let pj = add(c, mul(left(dj), -hj));
        let den = cross(di, dj);
        if den.abs() < 1e-9 {
            continue;
        }
        let t = cross(sub(pj, pi), dj) / den;
        let corner = add(pi, mul(di, t));
        let half_phi = phi / 2.0;
        let mut r = corner_radius(ei.class.max(ej.class));
        // The tangent points' distance from the vertex along each arm.
        let along = |d: P2, r: f64| dot(sub(add(corner, mul(d, r / half_phi.tan())), c), d);
        let fits = |r: f64| along(di, r) <= x.len - 1.0 && along(dj, r) <= y.len - 1.0;
        for _ in 0..20 {
            if fits(r) {
                break;
            }
            r *= 0.8;
        }
        if r < 0.5 || !fits(r) {
            continue;
        }
        let tl = r / half_phi.tan();
        let ti = add(corner, mul(di, tl));
        let tj = add(corner, mul(dj, tl));
        let o = add(corner, mul(unit(add(di, dj)), r / half_phi.sin()));
        let (a0, a1) = (sub(ti, o), sub(tj, o));
        let sweep = cross(a0, a1).atan2(dot(a0, a1));
        if sweep.abs() < 1e-9 {
            continue;
        }
        let steps = ((sweep.abs() * r) / 0.25).ceil().max(2.0) as usize;
        let start = a0[1].atan2(a0[0]);
        let mut poly = vec![corner];
        for s in 0..=steps {
            let ang = start + sweep * s as f64 / steps as f64;
            poly.push(add(o, [r * ang.cos(), r * ang.sin()]));
        }
        if area(&poly) < 0.0 {
            poly.reverse();
        }
        out.push(poly);
        // The runs reach past the tangent points.
        for (arm, d) in [(x, di), (y, dj)] {
            let reach = (along(d, r) + FILLET_RUN_ON_M).min(arm.len);
            let sp = &mut spans[arm.member];
            if arm.from {
                sp[1] = sp[1].max(reach);
            } else {
                sp[0] = sp[0].min(arm.len - reach);
            }
        }
    }
    out
}

/// Tags an outer loop: mouth rows (square corners put back on the row),
/// sides, fillets; joins mouths closer than [`MOUTH_JOIN_M`]; counts kinks.
#[allow(clippy::too_many_arguments)]
fn tag_outer(
    mut p: Vec<P2>,
    ends: &[End],
    found: &mut [bool],
    mouths: &mut Vec<Mouth>,
    checks: &mut OutlineChecks,
    h: f64,
    place: &Place,
    pieces: &[(usize, Piece)],
    dress: &impl Fn(usize) -> SideDress,
) -> Ring {
    let tol = 1.6 * h;
    // Rows' corners lying on a piece become points of the loop: the
    // simplified line may run straight across two rows side by side and
    // the gap between them (one piece from the first row's outer corner to
    // the second's).
    for e in ends {
        for sgn in [-1.0, 1.0] {
            let c = add(e.c, mul(left(e.out), e.half * sgn));
            let n = p.len();
            if n < 2 || p.iter().any(|&q| norm(sub(q, c)) <= tol) {
                continue;
            }
            if let Some(k) = (0..n).find(|&k| seg_dist(c, p[k], p[(k + 1) % n]) <= tol / 4.0) {
                p.insert(k + 1, c);
            }
        }
    }
    // Which end's row a point lies on.
    let on_row = |q: P2| -> Option<usize> {
        ends.iter().position(|e| {
            let d = sub(q, e.c);
            dot(d, e.out).abs() <= tol && dot(d, left(e.out)).abs() <= e.half + tol
        })
    };
    // Put each row's corners back: snap the row's points onto the row and
    // its two end points onto the corners.
    let n = p.len();
    let mut row: Vec<Option<usize>> = p.iter().map(|&q| on_row(q)).collect();
    for k in 0..n {
        if let Some(e) = row[k] {
            let end = &ends[e];
            let d = sub(p[k], end.c);
            let v = dot(d, left(end.out)).clamp(-end.half, end.half);
            p[k] = add(end.c, mul(left(end.out), v));
        }
    }
    // A row's first and last points become its exact corners.
    for k in 0..n {
        let Some(e) = row[k] else { continue };
        let prev = row[(k + n - 1) % n];
        let next = row[(k + 1) % n];
        let end = &ends[e];
        if prev != Some(e) || next != Some(e) {
            let d = sub(p[k], end.c);
            let v = dot(d, left(end.out));
            // Only a corner of the row (not a point where a closed gap
            // meets it).
            if v.abs() >= end.half - 2.0 * tol {
                p[k] = add(end.c, mul(left(end.out), end.half * v.signum()));
            }
        }
    }
    // Drop points that collapsed onto the same place.
    let mut q: Vec<(P2, Option<usize>)> = Vec::with_capacity(n);
    for k in 0..n {
        if q.last()
            .is_some_and(|l: &(P2, Option<usize>)| norm(sub(l.0, p[k])) < 1e-6)
        {
            continue;
        }
        q.push((p[k], row[k]));
    }
    while q.len() > 1 && norm(sub(q[0].0, q[q.len() - 1].0)) < 1e-6 {
        q.pop();
    }
    let n = q.len();
    p = q.iter().map(|x| x.0).collect();
    row = q.iter().map(|x| x.1).collect();
    // Pieces on a row: both ends on the same row.
    let mut piece_row: Vec<Option<usize>> = (0..n)
        .map(|k| match (row[k], row[(k + 1) % n]) {
            (Some(a), Some(b)) if a == b => Some(a),
            _ => None,
        })
        .collect();
    for x in piece_row.iter().flatten() {
        found[*x] = true;
    }
    // Rows less than MOUTH_JOIN_M apart along the loop become one.
    let mut group: Vec<usize> = (0..ends.len()).collect();
    fn root(g: &mut [usize], x: usize) -> usize {
        let mut r = x;
        while g[r] != r {
            r = g[r];
        }
        g[x] = r;
        r
    }
    if piece_row.iter().any(Option::is_some) {
        let start = (0..n).find(|&k| piece_row[k].is_some()).unwrap_or(0);
        let mut last: Option<usize> = None;
        let mut last_pt = p[start];
        let mut gap_pieces: Vec<usize> = Vec::new();
        for s in 0..=n {
            let k = (start + s) % n;
            match piece_row[k] {
                Some(r) => {
                    // The gap measured straight across (the closing may
                    // have notched it a little).
                    let gap = norm(sub(p[k], last_pt));
                    if let Some(l) = last
                        && l != r
                        && gap < MOUTH_JOIN_M
                    {
                        let (a, b) = (root(&mut group, l), root(&mut group, r));
                        if a != b {
                            group[b] = a;
                            checks.joined_mouths += 1;
                        }
                        // Rows in one line: the gap's points go onto it,
                        // so the joined row is straight and full width.
                        let (el, er) = (&ends[l], &ends[r]);
                        let in_line = dot(el.out, er.out) > 0.999
                            && dot(sub(er.c, el.c), el.out).abs() <= tol;
                        for (i, &gp) in gap_pieces.iter().enumerate() {
                            piece_row[gp] = Some(r);
                            if in_line && i + 1 < gap_pieces.len() {
                                let j = (gp + 1) % n;
                                let d = dot(sub(p[j], er.c), er.out);
                                p[j] = sub(p[j], mul(er.out, d));
                            }
                        }
                    }
                    last = Some(r);
                    last_pt = p[(k + 1) % n];
                    gap_pieces.clear();
                }
                None => {
                    gap_pieces.push(k);
                }
            }
        }
    }
    // One mouth per group of found rows.
    let mut mouth_of: HashMap<usize, u16> = HashMap::new();
    for e in 0..ends.len() {
        if !found[e] {
            continue;
        }
        let r = root(&mut group, e);
        let id = *mouth_of.entry(r).or_insert_with(|| {
            mouths.push(Mouth {
                edges: Vec::new(),
                row: [[0.0; 2]; 2],
                out: ends[r].out,
            });
            (mouths.len() - 1) as u16
        });
        let m = &mut mouths[id as usize];
        if !m.edges.contains(&ends[e].edge) {
            m.edges.push(ends[e].edge);
        }
    }
    // The rows' ends: the extreme points of the group's pieces across.
    for (&r, &id) in &mouth_of {
        let out = ends[r].out;
        let mut lo = (f64::MAX, [0.0; 2]);
        let mut hi = (f64::MIN, [0.0; 2]);
        for k in 0..n {
            if let Some(x) = piece_row[k]
                && root(&mut group, x) == r
            {
                for q in [p[k], p[(k + 1) % n]] {
                    let v = dot(sub(q, ends[r].c), left(out));
                    if v < lo.0 {
                        lo = (v, q);
                    }
                    if v > hi.0 {
                        hi = (v, q);
                    }
                }
            }
        }
        mouths[id as usize].row = [hi.1, lo.1];
    }
    // Tags.
    let tags: Vec<Tag> = (0..n)
        .map(|k| {
            if let Some(r) = piece_row[k] {
                return Tag::Mouth(mouth_of[&root(&mut group, r)]);
            }
            let mid = mul(add(p[k], p[(k + 1) % n]), 0.5);
            side_tag(mid, place, pieces, dress).unwrap_or(Tag::Fillet)
        })
        .collect();
    // Kinks: the side leaving a mouth corner along the road's edge.
    for k in 0..n {
        let prev = (k + n - 1) % n;
        let entering = matches!(tags[prev], Tag::Mouth(_)) && !matches!(tags[k], Tag::Mouth(_));
        let leaving = !matches!(tags[prev], Tag::Mouth(_)) && matches!(tags[k], Tag::Mouth(_));
        if !entering && !leaving {
            continue;
        }
        let m = match (tags[prev], tags[k]) {
            (Tag::Mouth(m), _) | (_, Tag::Mouth(m)) => m as usize,
            _ => continue,
        };
        let out = mouths[m].out;
        // The side's direction over up to CORNER_SPAN_M from the corner.
        let side = if entering {
            walk(&p, k, 1, CORNER_SPAN_M)
        } else {
            walk(&p, k, -1, CORNER_SPAN_M)
        };
        let d = unit(sub(side, p[k]));
        // It runs back into the place, against `out`.
        let ang = dot(d, mul(out, -1.0)).clamp(-1.0, 1.0).acos().to_degrees();
        if ang > KINK_DEG {
            checks.kinks += 1;
        }
    }
    Ring { pts: p, tags }
}

/// Cleans a ring before meshing (W2c (3), R8): (1) spikes cut – a point
/// off the mouth rows turning more than [`SPIKE_CUT_DEG`] whose triangle
/// with its neighbours is under [`SPIKE_CUT_M2`] (a needle of the traced
/// grid) is dropped, again until none is left; (2) every other corner off
/// the mouth rows turning more than [`ROUND_DEG`] becomes an arc of
/// `radius` (the J5 – J9 kerb radius; [`ROUND_TIGHT_M`] for one turning
/// more than [`SPIKE_CUT_DEG`]), each step turning at most
/// [`ROUND_STEP_DEG`], its tangent points at most 45 % along the pieces
/// beside it (the radius shrinks to fit), the incoming piece's tag on its
/// first half and the outgoing one's on its second; an arc that would come
/// within 5 cm of another piece of the ring is left out. The mouth rows'
/// corners stay. Returns (spikes cut, corners rounded).
pub(crate) fn clean_ring(r: &mut Ring, radius: f64) -> (usize, usize) {
    let fixed = |tags: &[Tag], k: usize| {
        let n = tags.len();
        matches!(tags[k], Tag::Mouth(_)) || matches!(tags[(k + n - 1) % n], Tag::Mouth(_))
    };
    let turn_at = |p: &[P2], k: usize| -> f64 {
        let n = p.len();
        let (a, b, c) = (p[(k + n - 1) % n], p[k], p[(k + 1) % n]);
        let (u, v) = (sub(b, a), sub(c, b));
        cross(u, v).atan2(dot(u, v)).to_degrees()
    };
    // (1) Spikes, and points on top of each other (at most 2 m² of
    // surface changed per ring: a narrow gore stays a gore).
    let mut changed = 0.0;
    let mut cut = cut_spikes(r, &mut changed);
    // (2) Rounded corners.
    let n = r.pts.len();
    if n < 3 {
        return (cut, 0);
    }
    let p = r.pts.clone();
    let seg = |k: usize| norm(sub(p[(k + 1) % n], p[k]));
    let mut pts: Vec<P2> = Vec::with_capacity(n);
    let mut tags: Vec<Tag> = Vec::with_capacity(n);
    let mut rounded = 0;
    // Whether the arc's points keep clear of the ring's other pieces.
    let clear = |arc: &[P2], k: usize| {
        let kp = (k + n - 1) % n;
        arc.iter().all(|&q| {
            (0..n)
                .filter(|&j| j != kp && j != k)
                .all(|j| seg_dist(q, p[j], p[(j + 1) % n]) > 0.05)
        })
    };
    for k in 0..n {
        let prev_tag = r.tags[(k + n - 1) % n];
        let turn = turn_at(&p, k);
        let th = turn.abs().to_radians();
        let arc: Option<Vec<P2>> = (!fixed(&r.tags, k) && turn.abs() > ROUND_DEG)
            .then(|| {
                let (a, b) = (p[(k + n - 1) % n], p[k]);
                let want = if turn.abs() > SPIKE_CUT_DEG {
                    ROUND_TIGHT_M
                } else {
                    radius.max(ROUND_MIN_M)
                };
                let half = th / 2.0;
                let room = 0.45 * seg((k + n - 1) % n).min(seg(k));
                let t = (want * half.tan()).min(room);
                let rad = t / half.tan();
                if rad < 0.05 {
                    return None;
                }
                let u = unit(sub(b, a));
                let t1 = sub(b, mul(u, t));
                // The centre: from t1 square to u, towards the turn.
                let nrm = if turn > 0.0 {
                    left(u)
                } else {
                    mul(left(u), -1.0)
                };
                let o = add(t1, mul(nrm, rad));
                let a0 = sub(t1, o);
                // The radius turns with the tangent: by the corner's own
                // turn (atan2 of the two radii picks the wrong way round
                // near 180° and drew a needle).
                let sweep = turn.to_radians();
                let steps = (sweep.abs().to_degrees() / ROUND_STEP_DEG).ceil().max(1.0) as usize;
                let start = a0[1].atan2(a0[0]);
                Some(
                    (0..=steps)
                        .map(|s| {
                            let ang = start + sweep * s as f64 / steps as f64;
                            add(o, [rad * ang.cos(), rad * ang.sin()])
                        })
                        .collect(),
                )
            })
            .flatten()
            .filter(|arc: &Vec<P2>| clear(arc, k));
        match arc {
            Some(arc) => {
                rounded += 1;
                let m = arc.len();
                for (i, q) in arc.into_iter().enumerate() {
                    pts.push(q);
                    // The piece from this point on.
                    tags.push(if 2 * (i + 1) > m { r.tags[k] } else { prev_tag });
                }
            }
            None => {
                pts.push(p[k]);
                tags.push(r.tags[k]);
            }
        }
    }
    r.pts = pts;
    r.tags = tags;
    // (3) What the arcs left too close together or doubled back.
    cut += cut_spikes(r, &mut changed);
    (cut, rounded)
}

/// Removes spikes (turns over [`SPIKE_CUT_DEG`] enclosing less than
/// [`SPIKE_CUT_M2`], at most [`SPIKE_CUT_TOTAL_M2`] in all with `changed`)
/// and points within 2 cm of the one before; mouth corners stay. Returns
/// the spikes cut.
fn cut_spikes(r: &mut Ring, changed: &mut f64) -> usize {
    let fixed = |tags: &[Tag], k: usize| {
        let n = tags.len();
        matches!(tags[k], Tag::Mouth(_)) || matches!(tags[(k + n - 1) % n], Tag::Mouth(_))
    };
    let mut cut = 0;
    loop {
        let n = r.pts.len();
        if n <= 4 {
            break;
        }
        let drop = (0..n).find(|&k| {
            if fixed(&r.tags, k) {
                return false;
            }
            let (a, b, c) = (r.pts[(k + n - 1) % n], r.pts[k], r.pts[(k + 1) % n]);
            if norm(sub(b, a)) < 0.02 {
                return true;
            }
            let (u, v) = (sub(b, a), sub(c, b));
            let turn = cross(u, v).atan2(dot(u, v)).to_degrees();
            let tri = (cross(sub(b, a), sub(c, a)) / 2.0).abs();
            turn.abs() > SPIKE_CUT_DEG && tri < SPIKE_CUT_M2 && *changed + tri <= SPIKE_CUT_TOTAL_M2
        });
        let Some(k) = drop else { break };
        let (a, b, c) = (r.pts[(k + n - 1) % n], r.pts[k], r.pts[(k + 1) % n]);
        let near = norm(sub(b, a)) < 0.02;
        if !near {
            *changed += (cross(sub(b, a), sub(c, a)) / 2.0).abs();
            cut += 1;
        }
        r.pts.remove(k);
        // The piece before it now reaches the next point.
        r.tags.remove(k);
    }
    cut
}

/// The point `span` metres along the loop from `p[k]` (forwards for
/// `dir` 1, backwards for -1).
fn walk(p: &[P2], k: usize, dir: i64, span: f64) -> P2 {
    let n = p.len() as i64;
    let mut at = k as i64;
    let mut left_m = span;
    loop {
        let next = (at + dir).rem_euclid(n);
        let d = norm(sub(p[next as usize], p[at as usize]));
        if d >= left_m || next == k as i64 {
            let t = if d > 0.0 { (left_m / d).min(1.0) } else { 0.0 };
            return add(
                p[at as usize],
                mul(sub(p[next as usize], p[at as usize]), t),
            );
        }
        left_m -= d;
        at = next;
    }
}

/// The side of the nearest band at `q` (within [`SIDE_NEAR_M`] of its
/// edge), with the edge's dress on that side.
fn side_tag(
    q: P2,
    place: &Place,
    pieces: &[(usize, Piece)],
    dress: &impl Fn(usize) -> SideDress,
) -> Option<Tag> {
    let mut best: Option<(f64, usize, &Piece)> = None;
    for (i, pc) in pieces {
        let d = pc.sd(q).abs();
        if d <= SIDE_NEAR_M && best.is_none_or(|b| d < b.0) {
            best = Some((d, *i, pc));
        }
    }
    let (_, i, pc) = best?;
    let edge = place.members[i].edge;
    // Left seen along the edge's points, x east and z south (the
    // renderer's and OSM's left; W2c (3): this was the right side before,
    // so a one-sided sidewalk was drawn on the place's other side).
    let left_side = cross(sub(pc.b, pc.a), sub(q, pc.a)) < 0.0;
    let d = dress(edge as usize);
    Some(Tag::Side {
        edge,
        left: left_side,
        sidewalk_m: d.sidewalk_m[usize::from(!left_side)],
        kerb_m: d.kerb_m,
    })
}

/// Corners turning more than [`SHARP_DEG`] over [`CORNER_SPAN_M`], away
/// from the mouth rows and dead ends; one per corner (neighbouring points
/// of one corner count once).
fn sharp_corners(r: &Ring, road_ends: &[P2]) -> usize {
    let n = r.pts.len();
    if n < 3 {
        return 0;
    }
    let near_mouth = |k: usize| {
        (0..n).any(|j| {
            matches!(r.tags[j], Tag::Mouth(_))
                && (norm(sub(r.pts[j], r.pts[k])) < 1.5
                    || norm(sub(r.pts[(j + 1) % n], r.pts[k])) < 1.5)
        })
    };
    let mut count = 0;
    let mut in_corner = false;
    for k in 0..n {
        let a = walk(&r.pts, k, -1, CORNER_SPAN_M / 2.0);
        let b = walk(&r.pts, k, 1, CORNER_SPAN_M / 2.0);
        let (u, v) = (sub(r.pts[k], a), sub(b, r.pts[k]));
        let turn = cross(u, v).atan2(dot(u, v)).abs().to_degrees();
        let sharp = turn > SHARP_DEG
            && !near_mouth(k)
            && !road_ends.iter().any(|e| norm(sub(*e, r.pts[k])) < 6.0);
        if sharp && !in_corner {
            count += 1;
        }
        in_corner = sharp;
    }
    count
}

// --- grid tools -----------------------------------------------------------------

/// Squared distance (in cells) from every cell to the nearest cell that is
/// not `inside` (Felzenszwalb – Huttenlocher, exact).
fn distance_transform(inside: &[bool], nx: usize, nz: usize) -> Vec<f64> {
    let big = 1e20;
    let mut d: Vec<f64> = inside.iter().map(|&x| if x { big } else { 0.0 }).collect();
    let n = nx.max(nz);
    let mut fbuf = vec![0.0; n];
    let mut out = vec![0.0; n];
    let mut v = vec![0usize; n];
    let mut z = vec![0.0; n + 1];
    for j in 0..nz {
        for i in 0..nx {
            fbuf[i] = d[j * nx + i];
        }
        dt1(&fbuf[..nx], &mut out[..nx], &mut v, &mut z);
        for i in 0..nx {
            d[j * nx + i] = out[i];
        }
    }
    for i in 0..nx {
        for j in 0..nz {
            fbuf[j] = d[j * nx + i];
        }
        dt1(&fbuf[..nz], &mut out[..nz], &mut v, &mut z);
        for j in 0..nz {
            d[j * nx + i] = out[j];
        }
    }
    d
}

fn dt1(f: &[f64], d: &mut [f64], v: &mut [usize], z: &mut [f64]) {
    let n = f.len();
    if n == 0 {
        return;
    }
    let mut k = 0;
    v[0] = 0;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;
    for q in 1..n {
        loop {
            let p = v[k];
            let s =
                ((f[q] + (q * q) as f64) - (f[p] + (p * p) as f64)) / (2.0 * (q as f64 - p as f64));
            if s <= z[k] && k > 0 {
                k -= 1;
                continue;
            }
            if s <= z[k] {
                // k == 0: replace.
                v[0] = q;
                z[0] = f64::NEG_INFINITY;
                z[1] = f64::INFINITY;
                break;
            }
            k += 1;
            v[k] = q;
            z[k] = s;
            z[k + 1] = f64::INFINITY;
            break;
        }
    }
    k = 0;
    for (q, dq) in d.iter_mut().enumerate() {
        while z[k + 1] < q as f64 {
            k += 1;
        }
        let p = v[k];
        let dx = q as f64 - p as f64;
        *dq = dx * dx + f[p];
    }
}

/// Labels the 4-connected components of the cells where `sel(field)`:
/// 0 for the others, 1 for the component touching the grid's border, 2 …
/// for the enclosed ones.
fn components(field: &[f64], nx: usize, nz: usize, sel: impl Fn(f64) -> bool) -> Vec<u32> {
    let mut lab = vec![0u32; nx * nz];
    let mut next = 2u32;
    let mut stack = Vec::new();
    // The border's component first.
    let mut seeds: Vec<usize> = Vec::new();
    for i in 0..nx {
        seeds.push(i);
        seeds.push((nz - 1) * nx + i);
    }
    for j in 0..nz {
        seeds.push(j * nx);
        seeds.push(j * nx + nx - 1);
    }
    let fill = |start: usize, id: u32, lab: &mut Vec<u32>, stack: &mut Vec<usize>| {
        stack.push(start);
        lab[start] = id;
        while let Some(k) = stack.pop() {
            let (i, j) = (k % nx, k / nx);
            let mut nb = [usize::MAX; 4];
            if i > 0 {
                nb[0] = k - 1;
            }
            if i + 1 < nx {
                nb[1] = k + 1;
            }
            if j > 0 {
                nb[2] = k - nx;
            }
            if j + 1 < nz {
                nb[3] = k + nx;
            }
            for m in nb {
                if m != usize::MAX && lab[m] == 0 && sel(field[m]) {
                    lab[m] = id;
                    stack.push(m);
                }
            }
        }
    };
    for s in seeds {
        if lab[s] == 0 && sel(field[s]) {
            fill(s, 1, &mut lab, &mut stack);
        }
    }
    for k in 0..nx * nz {
        if lab[k] == 0 && sel(field[k]) {
            fill(k, next, &mut lab, &mut stack);
            next += 1;
        }
    }
    lab
}

/// The zero lines of `field` on the grid (marching squares, inside where
/// `field >= 0`), as closed loops with the inside on the left (outer loops
/// counter-clockwise, holes clockwise). Saddles follow the centre value.
fn contour(field: &[f64], gr: &Grid) -> Vec<Vec<P2>> {
    let (nx, nz) = (gr.nx, gr.nz);
    let val = |i: usize, j: usize| field[j * nx + i];
    // Edge ids: horizontal (i, j)-(i+1, j) = 2 (j nx + i); vertical
    // (i, j)-(i, j+1) = 2 (j nx + i) + 1.
    let point = |id: usize| -> P2 {
        let base = id / 2;
        let (i, j) = (base % nx, base / nx);
        let (a, b, i2, j2) = if id.is_multiple_of(2) {
            (val(i, j), val(i + 1, j), i + 1, j)
        } else {
            (val(i, j), val(i, j + 1), i, j + 1)
        };
        let t = (a / (a - b)).clamp(0.0, 1.0);
        let p0 = gr.at(i, j);
        let p1 = gr.at(i2, j2);
        add(p0, mul(sub(p1, p0), t))
    };
    let mut next: HashMap<usize, usize> = HashMap::new();
    for j in 0..nz - 1 {
        for i in 0..nx - 1 {
            // Corners counter-clockwise and the edges between them.
            let c = [val(i, j), val(i + 1, j), val(i + 1, j + 1), val(i, j + 1)];
            let ins = c.map(|v| v >= 0.0);
            if ins.iter().all(|&x| x) || ins.iter().all(|&x| !x) {
                continue;
            }
            let e = [
                2 * (j * nx + i),
                2 * (j * nx + i + 1) + 1,
                2 * ((j + 1) * nx + i),
                2 * (j * nx + i) + 1,
            ];
            // Exits (inside → outside, walking counter-clockwise) and
            // entries.
            let mut exits = Vec::new();
            let mut entries = Vec::new();
            for k in 0..4 {
                let (a, b) = (ins[k], ins[(k + 1) % 4]);
                if a && !b {
                    exits.push(k);
                }
                if !a && b {
                    entries.push(k);
                }
            }
            let centre_in = c.iter().sum::<f64>() >= 0.0;
            for &x in &exits {
                // The next entry counter-clockwise (centre inside) or
                // clockwise (outside).
                let en = (1..4)
                    .map(|d| {
                        if centre_in {
                            (x + d) % 4
                        } else {
                            (x + 4 - d) % 4
                        }
                    })
                    .find(|k| entries.contains(k));
                if let Some(en) = en {
                    next.insert(e[x], e[en]);
                }
            }
        }
    }
    let mut loops = Vec::new();
    let mut keys: Vec<usize> = next.keys().copied().collect();
    keys.sort_unstable();
    let mut used: HashSet<usize> = HashSet::new();
    for k in keys {
        if used.contains(&k) {
            continue;
        }
        let mut lp = Vec::new();
        let mut at = k;
        loop {
            if !used.insert(at) {
                break;
            }
            lp.push(point(at));
            match next.get(&at) {
                Some(&n) => at = n,
                None => break,
            }
        }
        if lp.len() >= 3 {
            loops.push(lp);
        }
    }
    loops
}

/// Douglas – Peucker on a closed loop.
fn simplify(p: Vec<P2>, tol: f64) -> Vec<P2> {
    let n = p.len();
    if n < 4 {
        return p;
    }
    // Split at the point furthest from the first.
    let far = (1..n)
        .max_by(|&a, &b| norm(sub(p[a], p[0])).total_cmp(&norm(sub(p[b], p[0]))))
        .unwrap_or(n / 2);
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[far] = true;
    let mut stack = vec![(0, far), (far, n)];
    while let Some((a, b)) = stack.pop() {
        if b - a < 2 {
            continue;
        }
        let pb = p[b % n];
        let (mut dmax, mut at) = (0.0, a);
        for k in a + 1..b {
            let d = seg_dist(p[k], p[a], pb);
            if d > dmax {
                dmax = d;
                at = k;
            }
        }
        if dmax > tol {
            keep[at] = true;
            stack.push((a, at));
            stack.push((at, b));
        }
    }
    p.into_iter()
        .zip(keep)
        .filter(|x| x.1)
        .map(|x| x.0)
        .collect()
}
