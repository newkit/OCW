//! Matching road heights where roads meet (spec 4.8.10 W2c, junction
//! heights; the user's decision of 2026-12-09 after the parked cliff fix):
//! roads that join in reality are at one height where they meet, so a step
//! between two touching carriageways comes from the elevation data. The
//! road heights are fixed **before** the places, strips and meshes are
//! built: every stretch where a road's band touches another road's band
//! (centre line ± half width, [`TOUCH_M`] apart at most – the bands the
//! place grouping joins) becomes a row of the joint height solve
//! ([`crate::surface_solve`], [`Level`]) that holds the two heights equal
//! there. The solve weights each road by its class, so the minor road
//! (lower class, then the narrower one) takes the ramp over the metres its
//! smoothness spreads it, and two roads of one class split the difference;
//! the rider's path, the strips and the terrain (conformed to the roads
//! afterwards) all follow the same corrected profile, and a chain of
//! touching roads is levelled jointly.
//!
//! Not levelled (the height difference is real):
//! - a bridge, a tunnel or another OSM `layer`, except for opposing
//!   lanes sharing a tunnel deck from portal to portal ([`same_tunnel_deck`])
//! - an OSM line between the two roads where they touch: `barrier=
//!   retaining_wall | wall`, `man_made=embankment | dyke`, `natural=cliff`
//!   (the lines the cliff count measured);
//! - a step over [`MAX_STEP_M`] (left as it is: no ramp of that size is
//!   plausible within a junction; listed as too large).
//!
//! **The bound** ([`solve`]): the pairs and their steps are taken from a
//! solve without the level rows (the base: the heights a rider meets
//! without this work – the roads' own profiles are not, the solve moves
//! main roads by metres), and the solve with the rows holds the roads
//! near them to the base: the road that takes the ramp (the minor one, or
//! one of its class, or a road of no higher class joining it) within
//! [`MAX_STEP_M`], every other road within the main roads' cap
//! ([`crate::surface_solve::MAIN_CAP_M`]), and every one of them within
//! its class grade plus 1 % (or the base's grade where that is steeper
//! already) – far heavier than the rows
//! ([`crate::surface_solve::HOLD_WEIGHT`]). A ramp that would break them
//! is lengthened along the road as far as it can be, else the step is
//! left: no road is dragged by metres, made too steep, or a major road
//! pulled to a minor one.
//!
//! [`pairs`] is shared by the build (the rows) and the measurement
//! (`world-builder junction-steps`), which evaluates the same pairs on a
//! finished package.

mod carriageways;
mod reground;
pub use carriageways::SharedPortals;
pub(crate) use carriageways::alongside;

use std::collections::{BTreeMap, HashMap};

use ocw_world::graph::RoadGraph;
use ocw_world::junction::plan::{Separation, crossings};

use crate::par;
use crate::road_places::{RUN_MARGIN_M, TOUCH_M};
use crate::surface_solve::class_weight;

type P2 = [f64; 2];

/// A height difference above this (m) is a step (the place grouping's
/// [`crate::road_places::HEIGHT_M`]).
pub const STEP_M: f64 = crate::road_places::HEIGHT_M;
/// Pairs whose heights differ by at most this before the solve get no rows
/// (m): they are level already.
pub const LEVEL_MIN_M: f64 = 0.1;
/// Steps over this (m) are left as they are: too large for a ramp at a
/// junction (an unmapped wall, a road over a cutting).
pub const MAX_STEP_M: f64 = 2.0;
/// Except where the ground under both roads is level across: there the
/// step is no terrace but the two profiles' own smoothing, and it is
/// levelled up to twice [`MAX_STEP_M`] (what the bound of both roads can
/// close). The two carriageways of Punta de la Carretera (Puerto de la
/// Cruz, 2026-12-22) lay 3 m apart in their profiles on ground level
/// within 0.6 m: one half of them was levelled, the other left, and the
/// street climbed the difference at 27 %. The ground counts as level when
/// it differs by at most this much (m) between the two centre lines
/// wherever the profiles make a step.
pub const LEVEL_GROUND_M: f64 = 1.0;
/// From this step on (m), on ground level across, the roads' own heights
/// contradict each other and come from the ground near the rows
/// ([`Level::over`], [`reground`]). Under it the roads give the difference up within their caps.
pub const LOOSE_STEP_M: f64 = 1.0;
/// One row per this much of the minor road (m; half a profile step).
pub const ROW_STEP_M: f64 = 2.5;
/// The rows hold the two heights within this of each other (m).
pub const LEVEL_TOL_M: f64 = 0.02;
/// Samples along the minor road (m).
const SAMPLE_M: f64 = 1.0;
// An outer station may just miss the other lane's cross section.
// Bound the actual offset at the portal as well as that sampling gap.
const PORTAL_OFFSET_M: f64 = TOUCH_M + 0.5 * SAMPLE_M;
/// Grid cell (m).
const CELL_M: f64 = 16.0;
/// A wall between the two roads runs within this angle of the road.
const WALL_ANGLE_DEG: f64 = 35.0;
/// … and within this of the line between their centres (m).
const WALL_NEAR_M: f64 = 0.5;

/// An OSM line of a [`WallKind`] in lat/lon degrees.
pub type WallLine = (WallKind, Vec<(f64, f64)>);

/// The kinds of OSM lines that keep two roads at their heights.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WallKind {
    RetainingWall,
    Wall,
    Embankment,
    Dyke,
    Cliff,
}

impl WallKind {
    pub const ALL: [WallKind; 5] = [
        WallKind::RetainingWall,
        WallKind::Wall,
        WallKind::Embankment,
        WallKind::Dyke,
        WallKind::Cliff,
    ];

    /// The kind of a way's tags, if it is one.
    pub fn of_tags<'a>(mut tags: impl Iterator<Item = (&'a str, &'a str)>) -> Option<Self> {
        tags.find_map(|(k, v)| match (k, v) {
            ("barrier", "retaining_wall") => Some(WallKind::RetainingWall),
            ("barrier", "wall") => Some(WallKind::Wall),
            ("man_made", "embankment") => Some(WallKind::Embankment),
            ("man_made", "dyke") => Some(WallKind::Dyke),
            ("natural", "cliff") => Some(WallKind::Cliff),
            _ => None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            WallKind::RetainingWall => "barrier=retaining_wall",
            WallKind::Wall => "barrier=wall",
            WallKind::Embankment => "man_made=embankment",
            WallKind::Dyke => "man_made=dyke",
            WallKind::Cliff => "natural=cliff",
        }
    }
}

/// Why a step between two touching roads is real (not levelled).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Real {
    Bridge,
    Tunnel,
    Layer,
    Wall(WallKind),
    /// They cross without a shared node: the smaller way dips under
    /// (2026-12-21, [`crate::clearance`]); never levelled.
    Crossing,
}

impl Real {
    pub fn name(self) -> &'static str {
        match self {
            Real::Bridge => "bridge",
            Real::Tunnel => "tunnel",
            Real::Layer => "layer",
            Real::Wall(k) => k.name(),
            Real::Crossing => "crossing without a junction",
        }
    }
}

/// The OSM lines (local metres) that keep roads at their heights.
#[derive(Debug, Clone, Default)]
pub struct Walls {
    segs: Vec<(WallKind, P2, P2)>,
    grid: HashMap<(i64, i64), Vec<u32>>,
}

fn cell(v: f64) -> i64 {
    (v / CELL_M).floor() as i64
}

fn sub(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}

fn seg_dist(p: P2, a: P2, b: P2) -> (f64, f64) {
    let d = sub(b, a);
    let l2 = d[0] * d[0] + d[1] * d[1];
    let t = if l2 < 1e-12 {
        0.0
    } else {
        (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0)
    };
    let q = [a[0] + d[0] * t, a[1] + d[1] * t];
    ((p[0] - q[0]).hypot(p[1] - q[1]), t)
}

fn cross(a: P2, b: P2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

/// The distance between two segments.
fn seg_seg(a: P2, b: P2, c: P2, d: P2) -> f64 {
    let (r, s) = (sub(b, a), sub(d, c));
    let den = cross(r, s);
    if den.abs() > 1e-12 {
        let t = cross(sub(c, a), s) / den;
        let u = cross(sub(c, a), r) / den;
        if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
            return 0.0;
        }
    }
    seg_dist(a, c, d)
        .0
        .min(seg_dist(b, c, d).0)
        .min(seg_dist(c, a, b).0)
        .min(seg_dist(d, a, b).0)
}

impl Walls {
    /// The lines, each a polyline in local metres.
    pub fn new(lines: impl IntoIterator<Item = (WallKind, Vec<P2>)>) -> Self {
        let mut w = Self::default();
        for (k, pts) in lines {
            for s in pts.windows(2) {
                let id = w.segs.len() as u32;
                w.segs.push((k, s[0], s[1]));
                for x in cell(s[0][0].min(s[1][0]))..=cell(s[0][0].max(s[1][0])) {
                    for z in cell(s[0][1].min(s[1][1]))..=cell(s[0][1].max(s[1][1])) {
                        w.grid.entry((x, z)).or_default().push(id);
                    }
                }
            }
        }
        w
    }

    pub fn len(&self) -> usize {
        self.segs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.segs.is_empty()
    }

    /// A line running along the road (direction `dir`) between the
    /// centres `pa` and `pb`.
    pub fn between(&self, pa: P2, pb: P2, dir: P2) -> Option<WallKind> {
        let gap = (pa[0] - pb[0]).hypot(pa[1] - pb[1]);
        if gap < 0.5 {
            return None;
        }
        let cos = WALL_ANGLE_DEG.to_radians().cos();
        let mut found: Option<WallKind> = None;
        for x in cell(pa[0].min(pb[0]) - WALL_NEAR_M)..=cell(pa[0].max(pb[0]) + WALL_NEAR_M) {
            for z in cell(pa[1].min(pb[1]) - WALL_NEAR_M)..=cell(pa[1].max(pb[1]) + WALL_NEAR_M) {
                for &id in self.grid.get(&(x, z)).into_iter().flatten() {
                    let (k, a, b) = self.segs[id as usize];
                    let ab = sub(b, a);
                    let l = ab[0].hypot(ab[1]);
                    if l < 1e-6 || (ab[0] * dir[0] + ab[1] * dir[1]).abs() / l < cos {
                        continue;
                    }
                    if seg_seg(pa, pb, a, b) <= WALL_NEAR_M && found.is_none_or(|f| k < f) {
                        found = Some(k);
                    }
                }
            }
        }
        found
    }
}

/// One touching sample of a pair: the minor road at `s_minor`, the major
/// one at `s_major` (m from their `from` vertices), and the minor road's
/// height above the major's there (m).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub s_minor: f64,
    pub s_major: f64,
    pub at: P2,
    pub dh: f64,
}

/// Two roads whose bands touch, the `minor` one ([`minor_of`]) sampled.
#[derive(Debug, Clone, PartialEq)]
pub struct Pair {
    pub minor: usize,
    pub major: usize,
    /// They share a junction vertex (three or more roads).
    pub shared: bool,
    /// Why their height difference is real, if it is.
    pub real: Option<Real>,
    pub samples: Vec<Sample>,
    /// The ground under the two centre lines is level across wherever they
    /// make a step ([`LEVEL_GROUND_M`]; set by [`solve`], which knows the
    /// elevation data).
    pub level_ground: bool,
}

impl Pair {
    /// The largest height difference where they touch (m).
    pub fn max_dh(&self) -> f64 {
        self.samples.iter().map(|s| s.dh.abs()).fold(0.0, f64::max)
    }

    /// The sample with the largest height difference.
    pub fn worst(&self) -> Option<&Sample> {
        self.samples
            .iter()
            .max_by(|a, b| a.dh.abs().total_cmp(&b.dh.abs()))
    }

    /// What the build does with it (by its heights in the base solve).
    pub fn verdict(&self) -> Verdict {
        let dh = self.max_dh();
        match self.real {
            Some(r) => Verdict::Real(r),
            None if dh > 2.0 * MAX_STEP_M || (dh > MAX_STEP_M && !self.level_ground) => {
                Verdict::TooLarge
            }
            None if dh > LEVEL_MIN_M => Verdict::Level,
            None => Verdict::Level0,
        }
    }
}

/// What the build does with a pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Levelled by the solve's rows.
    Level,
    /// Level already (no rows).
    Level0,
    /// Left: too large.
    TooLarge,
    /// Left: real.
    Real(Real),
}

/// Which of two edges is the minor road: the lower class weight, then the
/// narrower, then the higher index (one rule both ways).
pub fn minor_of(g: &RoadGraph, a: usize, b: usize) -> usize {
    let key = |e: usize| {
        (
            class_weight(g.edges[e].class),
            g.edges[e].width_m,
            std::cmp::Reverse(e),
        )
    };
    match key(a).partial_cmp(&key(b)) {
        Some(std::cmp::Ordering::Greater) => b,
        _ => a,
    }
}

/// A row of the height solve: the height of road `a.0` at `a.1` m equals
/// that of road `b.0` at `b.1` m (within [`LEVEL_TOL_M`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Level {
    pub a: (usize, f64),
    pub b: (usize, f64),
    /// The step here was over [`LOOSE_STEP_M`], on level ground: the roads'
    /// own heights near it count no more ([`reground`]).
    pub over: bool,
}

fn cum_of(points: &[P2]) -> Vec<f64> {
    let mut s = 0.0;
    let mut c = Vec::with_capacity(points.len());
    for (k, p) in points.iter().enumerate() {
        if k > 0 {
            s += (p[0] - points[k - 1][0]).hypot(p[1] - points[k - 1][1]);
        }
        c.push(s);
    }
    c
}

fn pos_dir(points: &[P2], cum: &[f64], s: f64) -> (P2, P2) {
    let k = cum.partition_point(|&c| c <= s).clamp(1, points.len() - 1);
    let (c0, c1) = (cum[k - 1], cum[k]);
    let t = if c1 > c0 {
        ((s - c0) / (c1 - c0)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (a, b) = (points[k - 1], points[k]);
    let d = sub(b, a);
    let l = d[0].hypot(d[1]).max(1e-12);
    ([a[0] + d[0] * t, a[1] + d[1] * t], [d[0] / l, d[1] / l])
}

/// Whether a road at `p` (direction `dir`, half width `ha`) lies beside
/// another one's surface where its nearest point there, at `sb`, is the
/// other's end: its cross section reaches the band before the end. A road
/// that only goes on from that end does not touch it, however near – the
/// street before and the street after a 1.3 m edge between two junctions
/// are one street, and levelling its last 6 m with the junction's height
/// made a flat step in the climb (Punta de la Carretera, 2026-12-23).
/// `true` where the nearest point is not an end.
fn abreast_of_end(p: P2, dir: P2, ha: f64, pb: &[P2], sb: f64, cum: &[f64], hb: f64) -> bool {
    let lb = *cum.last().unwrap_or(&0.0);
    let (end, out) = if sb <= 1e-6 {
        let (q, d) = pos_dir(pb, cum, 0.0);
        (q, [-d[0], -d[1]])
    } else if sb >= lb - 1e-6 {
        pos_dir(pb, cum, lb)
    } else {
        return true;
    };
    // The cross section p + t·n, |t| <= ha, in the end's frame (along the
    // road out of its end, across it): where it is before the end and
    // within the band.
    let r = sub(p, end);
    let n = [-dir[1], dir[0]];
    let across = [-out[1], out[0]];
    let dot = |a: P2, b: P2| a[0] * b[0] + a[1] * b[1];
    let (mut lo, mut hi) = (-ha, ha);
    // c + t·k <= m
    let mut keep = |c: f64, k: f64, m: f64| {
        if k.abs() < 1e-9 {
            if c > m {
                hi = f64::NEG_INFINITY;
            }
        } else if k > 0.0 {
            hi = hi.min((m - c) / k);
        } else {
            lo = lo.max((m - c) / k);
        }
    };
    keep(dot(r, out), dot(n, out), TOUCH_M);
    keep(dot(r, across), dot(n, across), hb + TOUCH_M);
    keep(-dot(r, across), -dot(n, across), hb + TOUCH_M);
    lo <= hi
}

/// Two mapped carriageways can occupy the same tunnel. Require an
/// overlapping deck running alongside its counterpart from portal to
/// portal. Touching only at a fork or crossing is not enough.
fn same_tunnel_deck(g: &RoadGraph, cum: &[Vec<f64>], p: &Pair, walls: &Walls) -> bool {
    use ocw_world::graph::{Oneway, RoadClass};
    let (a, b) = (&g.edges[p.minor], &g.edges[p.major]);
    if !a.tunnel
        || !b.tunnel
        || p.shared
        || a.class != b.class
        || a.name != b.name
        || a.name.as_ref().is_none_or(|name| name.trim().is_empty())
        || !matches!(
            a.class,
            RoadClass::Trunk | RoadClass::Primary | RoadClass::Secondary | RoadClass::Tertiary
        )
        || a.oneway == Oneway::No
        || b.oneway == Oneway::No
        || p.max_dh() > MAX_STEP_M
    {
        return false;
    }

    let (ca, cb) = (&cum[p.minor], &cum[p.major]);
    let length = *ca.last().unwrap();
    let width = (a.width_m + b.width_m) * 0.5;
    // Cover the full length with no gaps. A sample at the very end
    // can fall just beyond the other portal's cross section.
    if length < 3.0 * width
        || p.samples
            .first()
            .is_none_or(|s| s.s_minor > PORTAL_OFFSET_M)
        || length - p.samples.last().unwrap().s_minor > PORTAL_OFFSET_M
        || p.samples
            .windows(2)
            .any(|w| w[1].s_minor - w[0].s_minor > SAMPLE_M + 1e-6)
    {
        return false;
    }

    // Opposing traffic can be drawn with either order of the OSM nodes.
    let reverse = a.oneway == b.oneway;
    let length_b = *cb.last().unwrap();
    let (from, to) = if reverse {
        (length_b, 0.0)
    } else {
        (0.0, length_b)
    };
    if !alongside(
        g,
        cum,
        [(p.minor, 0.0, length), (p.major, from, to)],
        width + TOUCH_M,
    ) {
        return false;
    }

    let mut side = 0.0;
    let mut overlap = 0;
    let mut deep = 0;
    let alignment = 15_f64.to_radians().cos();
    for s in &p.samples {
        let (_, da) = pos_dir(&a.points, ca, s.s_minor);
        let (q, db) = pos_dir(&b.points, cb, s.s_major);
        let dot = da[0] * db[0] + da[1] * db[1];
        let opposed = if reverse { -dot } else { dot };
        let offset = sub(q, s.at);
        let lateral = cross(da, offset);
        if opposed < alignment
            || lateral.abs() < TOUCH_M
            || lateral * side < 0.0
            || walls.between(s.at, q, da).is_some()
        {
            return false;
        }
        side = lateral;
        let depth = width - offset[0].hypot(offset[1]);
        overlap += usize::from(depth > 0.0);
        deep += usize::from(depth >= 2.0 * TOUCH_M);
    }
    // Require real overlap along at least half the tunnel and a full
    // road width's worth of deep contact, beyond shoulder uncertainty.
    2 * overlap >= p.samples.len() && deep as f64 * SAMPLE_M >= width
}

/// Every pair of roads of `g` whose bands touch (as the place grouping
/// samples them; plain way splits are one road), with their touching
/// samples and whether their difference is real. `layer(e)` is an edge's
/// OSM layer (0 where unknown). Near a shared junction vertex (within the
/// two half widths + [`TOUCH_M`] + [`RUN_MARGIN_M`]) the roads meet at the
/// vertex's height already: those samples are left out. Sorted by
/// (minor, major).
pub fn pairs(g: &RoadGraph, layer: impl Fn(usize) -> i8 + Sync, walls: &Walls) -> Vec<Pair> {
    let ne = g.edges.len();
    let usable: Vec<bool> = g
        .edges
        .iter()
        .map(|e| e.points.len() >= 2 && !e.profile.is_empty())
        .collect();
    let cum: Vec<Vec<f64>> = g.edges.iter().map(|e| cum_of(&e.points)).collect();
    let half = |e: usize| g.edges[e].width_m / 2.0;
    let maxhalf = (0..ne).map(half).fold(0.0, f64::max);
    let deg: Vec<usize> = g.adjacency().iter().map(Vec::len).collect();
    // Crossings do not share a deck. The planner classifies two
    // tunnels on the same layer as Tunnel, even when they cross.
    let unjoined: std::collections::HashSet<(usize, usize)> = crossings(g, &layer)
        .iter()
        .filter(|c| matches!(c.separation, Separation::Untagged | Separation::Tunnel))
        .map(|c| (c.edges[0].0, c.edges[1].0))
        .collect();
    let mut grid: HashMap<(i64, i64), Vec<(u32, u32)>> = HashMap::new();
    for e in (0..ne).filter(|&e| usable[e]) {
        let m = half(e) + maxhalf + TOUCH_M;
        for (k, w) in g.edges[e].points.windows(2).enumerate() {
            for x in cell(w[0][0].min(w[1][0]) - m)..=cell(w[0][0].max(w[1][0]) + m) {
                for z in cell(w[0][1].min(w[1][1]) - m)..=cell(w[0][1].max(w[1][1]) + m) {
                    grid.entry((x, z)).or_default().push((e as u32, k as u32));
                }
            }
        }
    }
    let edges: Vec<usize> = (0..ne).filter(|&e| usable[e]).collect();
    let found: Vec<Vec<Pair>> = par::map(&edges, par::threads(), |&a| {
        let ea = &g.edges[a];
        let la = *cum[a].last().unwrap_or(&0.0);
        let n = (la / SAMPLE_M).ceil().max(1.0) as usize;
        let mut out: BTreeMap<usize, Pair> = BTreeMap::new();
        // Usually only the minor road samples the other. Check tunnel
        // lanes in both directions so an excursion in either one counts.
        let mut skip: HashMap<usize, Option<Vec<P2>>> = HashMap::new();
        let mut near: Vec<(usize, f64, f64)> = Vec::new();
        for k in 0..=n {
            let s = (k as f64 * SAMPLE_M).min(la);
            let (p, dir) = pos_dir(&ea.points, &cum[a], s);
            near.clear();
            for &(b, sg) in grid.get(&(cell(p[0]), cell(p[1]))).into_iter().flatten() {
                let b = b as usize;
                if b == a {
                    continue;
                }
                let pts = &g.edges[b].points;
                let (d, t) = seg_dist(p, pts[sg as usize], pts[sg as usize + 1]);
                let cb = &cum[b];
                let sb = cb[sg as usize] + (cb[sg as usize + 1] - cb[sg as usize]) * t;
                match near.iter_mut().find(|x| x.0 == b) {
                    Some(x) if d < x.1 => *x = (b, d, sb),
                    Some(_) => {}
                    None => near.push((b, d, sb)),
                }
            }
            for &(b, d, sb) in &near {
                if d > half(a) + half(b) + TOUCH_M {
                    continue;
                }
                let shared = skip.entry(b).or_insert_with(|| {
                    let eb = &g.edges[b];
                    if minor_of(g, a, b) != a
                        && !(ea.tunnel && eb.tunnel && !ea.bridge && !eb.bridge)
                    {
                        return None;
                    }
                    let mut at = Vec::new();
                    let mut plain = false;
                    for va in [ea.from, ea.to] {
                        if va == eb.from || va == eb.to {
                            if deg[va.0 as usize] >= 3 {
                                at.push(g.vertices[va.0 as usize]);
                            } else {
                                plain = true;
                            }
                        }
                    }
                    // A plain way split (no junction between them): one road.
                    (!(plain && at.is_empty())).then_some(at)
                });
                let Some(shared) = shared else {
                    continue;
                };
                if !abreast_of_end(p, dir, half(a), &g.edges[b].points, sb, &cum[b], half(b)) {
                    continue;
                }
                let reach = half(a) + half(b) + TOUCH_M + RUN_MARGIN_M;
                if shared
                    .iter()
                    .any(|v| (v[0] - p[0]).hypot(v[1] - p[1]) < reach)
                {
                    continue;
                }
                let eb = &g.edges[b];
                let dh = ea.height_at(s).unwrap_or(0.0) - eb.height_at(sb).unwrap_or(0.0);
                let pair = out.entry(b).or_insert_with(|| {
                    let real = if ea.bridge || eb.bridge {
                        Some(Real::Bridge)
                    } else if ea.tunnel || eb.tunnel {
                        Some(Real::Tunnel)
                    } else if layer(a) != layer(b) {
                        Some(Real::Layer)
                    } else if unjoined.contains(&(a.min(b), a.max(b))) {
                        Some(Real::Crossing)
                    } else {
                        None
                    };
                    Pair {
                        minor: a,
                        major: b,
                        shared: !shared.is_empty(),
                        real,
                        samples: Vec::new(),
                        level_ground: false,
                    }
                });
                if pair.real.is_none() && dh.abs() > STEP_M {
                    let (pb, _) = pos_dir(&eb.points, &cum[b], sb);
                    if let Some(w) = walls.between(p, pb, dir) {
                        pair.real = Some(Real::Wall(w));
                    }
                }
                pair.samples.push(Sample {
                    s_minor: s,
                    s_major: sb,
                    at: p,
                    dh,
                });
            }
        }
        out.into_values().collect()
    });
    // Retain a single set of rows. The larger edge index breaks ties in
    // minor_of, so deciding from only that edge makes the result depend
    // on which carriageway happened to be stored first.
    let mut all: Vec<Pair> = found.into_iter().flatten().collect();
    let mut lanes = std::collections::HashSet::new();
    for p in &all {
        let (a, b) = (p.minor, p.major);
        if p.real == Some(Real::Tunnel)
            && g.edges[a].tunnel
            && g.edges[b].tunnel
            && layer(a) == layer(b)
            && !unjoined.contains(&(a.min(b), a.max(b)))
            && same_tunnel_deck(g, &cum, p, walls)
        {
            lanes.insert((a, b));
        }
    }
    all.retain_mut(|p| {
        if p.real == Some(Real::Tunnel) {
            let (a, b) = (p.minor, p.major);
            if minor_of(g, a, b) != a {
                return false;
            }
            if lanes.contains(&(a, b)) && lanes.contains(&(b, a)) {
                p.real = None;
            }
        }
        true
    });
    all.sort_by_key(|p| (p.minor, p.major));
    all
}

/// Marks the pairs whose step is over [`LOOSE_STEP_M`] on ground that is
/// level across ([`Pair::level_ground`]); how many of them over
/// [`MAX_STEP_M`] are levelled for it.
fn mark_level_ground(
    g: &RoadGraph,
    pairs: &mut [Pair],
    ground: &impl Fn(P2) -> Option<f64>,
) -> usize {
    let mut n = 0;
    for p in pairs
        .iter_mut()
        .filter(|p| p.real.is_none() && p.max_dh() > LOOSE_STEP_M)
    {
        // The DEM here is the ground above the tunnel. Never use it
        // to widen the movement bounds or reset the profiles inside.
        if g.edges[p.minor].tunnel || g.edges[p.major].tunnel {
            continue;
        }
        let major = &g.edges[p.major];
        let cum = cum_of(&major.points);
        p.level_ground = p.samples.iter().filter(|s| s.dh.abs() > STEP_M).all(|s| {
            let (pb, _) = pos_dir(&major.points, &cum, s.s_major);
            matches!((ground(s.at), ground(pb)), (Some(a), Some(b)) if (a - b).abs() <= LEVEL_GROUND_M)
        });
        n += usize::from(p.max_dh() > MAX_STEP_M && p.verdict() == Verdict::Level);
    }
    n
}

/// The solve's rows of `pairs`: every pair to level, one row per
/// [`ROW_STEP_M`] of its minor road and one at its last touching sample.
pub fn levels(pairs: &[Pair]) -> Vec<Level> {
    let mut out = Vec::new();
    for p in pairs.iter().filter(|p| p.verdict() == Verdict::Level) {
        let mut last = f64::NEG_INFINITY;
        let n = p.samples.len();
        for (k, s) in p.samples.iter().enumerate() {
            // The last touching sample too (a road's end, where nothing
            // else would hold it).
            if s.s_minor - last >= ROW_STEP_M - 1e-9 || (k + 1 == n && s.s_minor - last > 0.5) {
                out.push(Level {
                    a: (p.minor, s.s_minor),
                    b: (p.major, s.s_major),
                    over: p.level_ground && s.dh.abs() > LOOSE_STEP_M,
                });
                last = s.s_minor;
            }
        }
    }
    out
}

/// The counts of a set of pairs (by their own heights).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Counts {
    pub pairs: usize,
    /// Pairs with a step over [`STEP_M`] somewhere they touch.
    pub steps: usize,
    pub by: BTreeMap<String, usize>,
}

/// The counts of `pairs`: the steps by what the build does with them.
pub fn counts(pairs: &[Pair]) -> Counts {
    let mut c = Counts {
        pairs: pairs.len(),
        ..Default::default()
    };
    for p in pairs.iter().filter(|p| p.max_dh() > STEP_M) {
        c.steps += 1;
        let key = match p.verdict() {
            Verdict::Real(r) => format!("real: {}", r.name()),
            Verdict::TooLarge => "too large".to_string(),
            _ => "to level".to_string(),
        };
        *c.by.entry(key).or_default() += 1;
    }
    c
}

/// What [`solve`] did.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    /// The touching pairs on the base solve's heights (their verdicts).
    pub pairs: Vec<Pair>,
    /// The level rows.
    pub rows: usize,
    /// Of the levelled pairs: those over [`MAX_STEP_M`] on level ground.
    pub level_ground: usize,
    /// The solve without the rows (the base) and the one with them.
    pub base: crate::surface_solve::Stats,
    pub stats: crate::surface_solve::Stats,
    /// The bound's check on the result: roads moved more than
    /// [`MAX_STEP_M`] (+ 10 cm: the bound is elastic) from the base, the
    /// largest move (m), roads now steeper than their class grade + 1 %
    /// that were not.
    pub moved_over: usize,
    pub moved_max_m: f64,
    pub steeper: usize,
    /// Pairs to level still over [`STEP_M`] after the solve (the bound or
    /// the fixed heights left the step), and those of them over 0.5 m.
    pub left: usize,
    pub left_over_half: usize,
}

/// The largest grade of a profile (|rise| / run over intervals of 1 m or
/// more, as the measurement reads it).
fn max_grade(e: &ocw_world::graph::Edge, profile: &[f64]) -> f64 {
    let len = e.length_m();
    let arc = |i: usize| (i as f64 * ocw_world::graph::PROFILE_STEP_M).min(len);
    let mut g = 0.0f64;
    for i in 0..profile.len().saturating_sub(1) {
        let ds = arc(i + 1) - arc(i);
        if ds >= 1.0 {
            g = g.max(((profile[i + 1] - profile[i]) / ds).abs());
        }
    }
    g
}

/// The height solve with junction heights (W2c), bounded: first the solve
/// without level rows (the base: the heights a rider would meet without
/// this work), then the touching pairs on those heights ([`pairs`]: a step
/// over [`MAX_STEP_M`] is too large there), then the solve again from the
/// roads' own profiles with their rows – each road near them held within
/// [`MAX_STEP_M`] of the base and its grades within its class grade + 1 %
/// (or the base's grade where that was steeper already), both far above
/// the level rows' weight: where a ramp would break either, the ramp is
/// lengthened as far as the road allows and else the step is left
/// (counted in [`Outcome::left`]). Writes the result into `graph`.
pub fn solve(
    graph: &mut RoadGraph,
    inputs: &crate::surface_solve::Inputs<'_>,
    opt: &crate::surface_solve::Options,
    layer: impl Fn(usize) -> i8 + Sync,
    walls: &Walls,
    ground: &impl Fn(P2) -> Option<f64>,
) -> Outcome {
    use crate::surface_solve::{Inputs, surface_solve};
    let mut base_g = graph.clone();
    let base = surface_solve(
        &mut base_g,
        &Inputs {
            levels: &[],
            base: None,
            ..*inputs
        },
        opt,
    );
    let mut ps = pairs(&base_g, &layer, walls);
    let level_ground = mark_level_ground(&base_g, &mut ps, ground);
    let mut rows = levels(&ps);
    if rows.is_empty() {
        *graph = base_g;
        return Outcome {
            pairs: ps,
            stats: base.clone(),
            base,
            ..Default::default()
        };
    }
    let mut base_profiles: Vec<Vec<f64>> = base_g.edges.iter().map(|e| e.profile.clone()).collect();
    // Where two roads' own heights contradict each other, the ground's: for
    // the solve and for its bound, and the steps left between them.
    let loose = reground::stretches(graph, &rows, ground);
    if !loose.is_empty() {
        let mut own: Vec<Vec<f64>> = graph.edges.iter().map(|e| e.profile.clone()).collect();
        reground::reground(graph, &mut own, &loose, &rows, ground);
        reground::reground(graph, &mut base_profiles, &loose, &rows, ground);
        for (e, (p, b)) in own.into_iter().zip(&base_profiles).enumerate() {
            graph.edges[e].profile = p;
            base_g.edges[e].profile.clone_from(b);
        }
        let mut again = pairs(&base_g, &layer, walls);
        mark_level_ground(&base_g, &mut again, ground);
        rows = levels(&again);
    }
    let stats = surface_solve(
        graph,
        &Inputs {
            levels: &rows,
            base: Some(&base_profiles),
            ..*inputs
        },
        opt,
    );
    let mut out = Outcome {
        rows: rows.len(),
        level_ground,
        base,
        stats,
        ..Default::default()
    };
    for (e, (a, b)) in graph.edges.iter().zip(&base_profiles).enumerate() {
        if a.profile.len() != b.len() || b.len() < 2 {
            continue;
        }
        let moved = a
            .profile
            .iter()
            .zip(b)
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f64::max);
        out.moved_max_m = out.moved_max_m.max(moved);
        if moved > MAX_STEP_M + 0.1 {
            out.moved_over += 1;
        }
        if a.bridge || a.tunnel {
            continue;
        }
        // Paths and tracks have no grade limit: never steeper than it.
        let Some(grade) = crate::profile::grade_limit(a.class) else {
            continue;
        };
        let lim = grade + crate::surface_solve::GRADE_ALLOWANCE + 1e-3;
        if max_grade(a, &a.profile) > lim && max_grade(&graph.edges[e], b) <= lim {
            out.steeper += 1;
        }
    }
    let after: BTreeMap<(usize, usize), f64> = pairs(graph, &layer, walls)
        .iter()
        .map(|p| ((p.minor, p.major), p.max_dh()))
        .collect();
    for p in ps.iter().filter(|p| p.verdict() == Verdict::Level) {
        let dh = after.get(&(p.minor, p.major)).copied().unwrap_or(0.0);
        if dh > STEP_M {
            out.left += 1;
            if dh > 0.5 {
                out.left_over_half += 1;
            }
        }
    }
    out.pairs = ps;
    out
}

/// Whether the build levels touching roads (`OCW_JUNCTION_HEIGHTS=off`
/// builds as before, for the before / after comparison).
pub fn enabled() -> bool {
    std::env::var("OCW_JUNCTION_HEIGHTS").map_or(true, |v| v != "off" && v != "0")
}

/// The OSM lines of [`WallKind`] in an extract, as (kind, lat/lon points),
/// those with a point inside `bounds` (south, west, north, east).
pub fn read_walls(
    path: &std::path::Path,
    bounds: (f64, f64, f64, f64),
) -> Result<Vec<WallLine>, crate::osm::OsmError> {
    use crate::osm::par_elements;
    let lines = par_elements(path, |el, out| {
        if let osmpbf::Element::Way(w) = el
            && let Some(k) = WallKind::of_tags(w.tags())
        {
            out.push((k, w.refs().collect::<Vec<i64>>()));
        }
    })?;
    let needed: std::collections::HashSet<i64> =
        lines.iter().flat_map(|l| l.1.iter().copied()).collect();
    let nodes: HashMap<i64, (f64, f64)> = par_elements(path, |el, out| match el {
        osmpbf::Element::Node(n) if needed.contains(&n.id()) => {
            out.push((n.id(), (n.lat(), n.lon())))
        }
        osmpbf::Element::DenseNode(n) if needed.contains(&n.id()) => {
            out.push((n.id(), (n.lat(), n.lon())));
        }
        _ => {}
    })?
    .into_iter()
    .collect();
    let (s, w, n, e) = bounds;
    Ok(lines
        .into_iter()
        .filter_map(|(k, refs)| {
            let pts: Vec<(f64, f64)> = refs.iter().filter_map(|r| nodes.get(r).copied()).collect();
            pts.iter()
                .any(|&(la, lo)| la >= s && la <= n && lo >= w && lo <= e)
                .then_some((k, pts))
        })
        .collect())
}

static WALLS: std::sync::RwLock<Vec<WallLine>> = std::sync::RwLock::new(Vec::new());

/// The lines the build's levelling uses from now on (read with the OSM).
pub fn keep_walls(lines: Vec<WallLine>) {
    if let Ok(mut w) = WALLS.write() {
        *w = lines;
    }
}

/// The kept lines in local metres.
pub fn kept_walls(project: impl Fn(f64, f64) -> P2) -> Walls {
    let lines = WALLS.read().map(|w| w.clone()).unwrap_or_default();
    Walls::new(
        lines
            .into_iter()
            .map(|(k, pts)| (k, pts.into_iter().map(|(la, lo)| project(la, lo)).collect())),
    )
}

#[cfg(test)]
mod tests;
