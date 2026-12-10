//! Touching roads: connected in OSM or only touching? (spec 4.8.10 W2c, a
//! measurement for the junction-heights rule; nothing in the build uses
//! it.) Every pair of roads whose bands (centre line ± half width) come
//! within [`TOUCH_M`] of each other – the pairs the place grouping
//! ([`crate::road_places`]) and the junction heights
//! ([`crate::junction_heights::pairs`]) look at – is put in one class:
//!
//! - **(A) connected**: they share a junction vertex (three or more
//!   roads), one ends on the other (a snapped end, a tie, or a dead end
//!   inside the other's band), or both are arms of one junction surface
//!   built from shared nodes;
//! - **(B) only touching, level already**: at most [`HEIGHT_M`] apart in
//!   the heights built without the junction heights (`before`);
//! - **(C) only touching, levelled**: more than that before, at most
//!   that after the junction heights (`after`);
//! - **(D) only touching, kept apart**: a bridge, tunnel or another layer,
//!   an OSM wall between them, a step over [`MAX_STEP_M`], or still a
//!   step after the solve.
//!
//! For each pair it also records the gap between the two bands, whether
//! the widths come from OSM, and the mapped separators between the two
//! centre lines (kerbs, walls, fences, hedges, guard rails, grass and
//! `area:highway` islands, `sidewalk` tags, another `highway` value).
//! Plain way splits (a shared vertex of two roads only) are one road and no
//! pair, as in the grouping.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ocw_world::graph::RoadGraph;
use ocw_world::junction::plan::PlannedSurface;

use crate::junction_heights::{MAX_STEP_M, Walls, minor_of};
use crate::par;
use crate::road_places::{HEIGHT_M, RUN_MARGIN_M, TOUCH_M};

type P2 = [f64; 2];

/// Samples along the minor road (m).
const SAMPLE_M: f64 = 1.0;
/// Grid cell (m).
const CELL_M: f64 = 16.0;
/// A dead end this close (m) to the other centre line was snapped there
/// (a tie of the height solve).
pub const TIE_M: f64 = 0.05;
/// A separator line this close (m) to the line between the two centres
/// lies between them; a kerb node this close.
pub const SEP_NEAR_M: f64 = 0.3;
pub const KERB_NODE_M: f64 = 1.0;
/// Centres closer than this (m) have nothing between them.
const SEP_MIN_GAP_M: f64 = 0.5;

/// What an OSM way says about a road edge (by its `osm_way`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WayInfo {
    pub highway: String,
    /// A `width` tag the builder uses (a number of metres, 1 – 30).
    pub osm_width: bool,
    /// A `sidewalk*` tag other than `no` / `none` / `separate`… on a side.
    pub sidewalk: bool,
    pub layer: i8,
}

impl WayInfo {
    /// From a way's tags.
    pub fn of_tags<'a>(tags: impl Iterator<Item = (&'a str, &'a str)>) -> Self {
        let mut w = WayInfo::default();
        for (k, v) in tags {
            match k {
                "highway" => w.highway = v.to_string(),
                "width" => {
                    w.osm_width = v
                        .trim_end_matches(" m")
                        .trim()
                        .parse::<f64>()
                        .is_ok_and(|x| (1.0..=30.0).contains(&x));
                }
                "layer" => w.layer = v.trim().parse().unwrap_or(0),
                "sidewalk" | "sidewalk:both" | "sidewalk:left" | "sidewalk:right"
                    if !matches!(v, "no" | "none" | "separate" | "false") =>
                {
                    w.sidewalk = true;
                }
                _ => {}
            }
        }
        w
    }
}

/// The kinds of mapped separators between two roads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Sep {
    Kerb,
    Wall,
    Fence,
    Hedge,
    GuardRail,
    /// `landuse=grass` or an `area:highway` polygon between them.
    Island,
    /// A `sidewalk` tag on either road.
    Sidewalk,
    /// Another `highway` value (service beside primary, …).
    OtherHighway,
}

impl Sep {
    pub const ALL: [Sep; 8] = [
        Sep::Kerb,
        Sep::Wall,
        Sep::Fence,
        Sep::Hedge,
        Sep::GuardRail,
        Sep::Island,
        Sep::Sidewalk,
        Sep::OtherHighway,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Sep::Kerb => "barrier=kerb",
            Sep::Wall => "barrier=wall",
            Sep::Fence => "barrier=fence",
            Sep::Hedge => "barrier=hedge",
            Sep::GuardRail => "barrier=guard_rail",
            Sep::Island => "grass / area:highway island",
            Sep::Sidewalk => "sidewalk tag",
            Sep::OtherHighway => "other highway value",
        }
    }

    /// The kind of a way's tags (lines and island polygons only).
    pub fn of_tags<'a>(tags: impl Iterator<Item = (&'a str, &'a str)>) -> Option<Self> {
        let mut out = None;
        for (k, v) in tags {
            let s = match (k, v) {
                ("barrier", "kerb") => Sep::Kerb,
                ("barrier", "wall" | "retaining_wall" | "city_wall") => Sep::Wall,
                ("barrier", "fence") => Sep::Fence,
                ("barrier", "hedge") => Sep::Hedge,
                ("barrier", "guard_rail" | "jersey_barrier") => Sep::GuardRail,
                ("landuse", "grass") | ("area:highway", _) => Sep::Island,
                _ => continue,
            };
            out = Some(out.map_or(s, |o: Sep| o.min(s)));
        }
        out
    }
}

/// Mapped separator lines, islands (closed outlines) and kerb nodes in
/// local metres.
#[derive(Debug, Clone, Default)]
pub struct Separators {
    segs: Vec<(Sep, P2, P2)>,
    islands: Vec<Vec<P2>>,
    kerbs: Vec<P2>,
    grid: HashMap<(i64, i64), Vec<u32>>,
    igrid: HashMap<(i64, i64), Vec<u32>>,
    kgrid: HashMap<(i64, i64), Vec<u32>>,
}

fn cell(v: f64) -> i64 {
    (v / CELL_M).floor() as i64
}

fn sub(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}

fn cross(a: P2, b: P2) -> f64 {
    a[0] * b[1] - a[1] * b[0]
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

fn inside(poly: &[P2], p: P2) -> bool {
    let mut c = false;
    let n = poly.len();
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            c = !c;
        }
        j = i;
    }
    c
}

fn cells(a: P2, b: P2, m: f64) -> impl Iterator<Item = (i64, i64)> {
    let (x0, x1) = (cell(a[0].min(b[0]) - m), cell(a[0].max(b[0]) + m));
    let (z0, z1) = (cell(a[1].min(b[1]) - m), cell(a[1].max(b[1]) + m));
    (x0..=x1).flat_map(move |x| (z0..=z1).map(move |z| (x, z)))
}

impl Separators {
    /// Lines (an island's outline counts as one closed polygon too) and
    /// kerb nodes, in local metres.
    pub fn new(lines: impl IntoIterator<Item = (Sep, Vec<P2>)>, kerbs: Vec<P2>) -> Self {
        let mut s = Separators::default();
        for (k, pts) in lines {
            for w in pts.windows(2) {
                let id = s.segs.len() as u32;
                s.segs.push((k, w[0], w[1]));
                for c in cells(w[0], w[1], 0.0) {
                    s.grid.entry(c).or_default().push(id);
                }
            }
            if k == Sep::Island && pts.len() >= 4 {
                let id = s.islands.len() as u32;
                let mut lo = [f64::MAX; 2];
                let mut hi = [f64::MIN; 2];
                for p in &pts {
                    lo = [lo[0].min(p[0]), lo[1].min(p[1])];
                    hi = [hi[0].max(p[0]), hi[1].max(p[1])];
                }
                for c in cells(lo, hi, 0.0) {
                    s.igrid.entry(c).or_default().push(id);
                }
                s.islands.push(pts);
            }
        }
        for (i, k) in kerbs.iter().enumerate() {
            s.kgrid
                .entry((cell(k[0]), cell(k[1])))
                .or_default()
                .push(i as u32);
        }
        s.kerbs = kerbs;
        s
    }

    pub fn len(&self) -> usize {
        self.segs.len() + self.kerbs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The separators on the line between the two centres `pa` and `pb`.
    pub fn between(&self, pa: P2, pb: P2, out: &mut BTreeSet<Sep>) {
        if (pa[0] - pb[0]).hypot(pa[1] - pb[1]) < SEP_MIN_GAP_M {
            return;
        }
        for c in cells(pa, pb, SEP_NEAR_M) {
            for &id in self.grid.get(&c).into_iter().flatten() {
                let (k, a, b) = self.segs[id as usize];
                if !out.contains(&k) && seg_seg(pa, pb, a, b) <= SEP_NEAR_M {
                    out.insert(k);
                }
            }
        }
        let mid = [(pa[0] + pb[0]) / 2.0, (pa[1] + pb[1]) / 2.0];
        if !out.contains(&Sep::Island) {
            for &id in self
                .igrid
                .get(&(cell(mid[0]), cell(mid[1])))
                .into_iter()
                .flatten()
            {
                if inside(&self.islands[id as usize], mid) {
                    out.insert(Sep::Island);
                    break;
                }
            }
        }
        if !out.contains(&Sep::Kerb) {
            for c in cells(pa, pb, KERB_NODE_M) {
                for &id in self.kgrid.get(&c).into_iter().flatten() {
                    if seg_dist(self.kerbs[id as usize], pa, pb).0 <= KERB_NODE_M {
                        out.insert(Sep::Kerb);
                    }
                }
            }
        }
    }

    /// The lines near a point (for the sketches).
    pub fn near(&self, at: P2, r: f64) -> Vec<(Sep, P2, P2)> {
        let mut ids: BTreeSet<u32> = BTreeSet::new();
        for c in cells(at, at, r) {
            ids.extend(self.grid.get(&c).into_iter().flatten().copied());
        }
        ids.into_iter()
            .map(|i| self.segs[i as usize])
            .filter(|&(_, a, b)| seg_dist(at, a, b).0 <= r)
            .collect()
    }

    /// The kerb nodes near a point.
    pub fn kerbs_near(&self, at: P2, r: f64) -> Vec<P2> {
        self.kerbs
            .iter()
            .copied()
            .filter(|k| (k[0] - at[0]).hypot(k[1] - at[1]) <= r)
            .collect()
    }
}

/// Why a pair counts as connected (A).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Link {
    /// A shared vertex of three or more roads.
    Vertex,
    /// One road's dead end lies on the other's centre line (snapped there:
    /// a tie of the height solve).
    Tie,
    /// One road's dead end lies inside the other's band (not snapped).
    EndInBand,
    /// Both are arms (or inner edges) of one junction surface.
    Surface,
}

impl Link {
    pub fn name(self) -> &'static str {
        match self {
            Link::Vertex => "shared vertex",
            Link::Tie => "snapped end (tie)",
            Link::EndInBand => "dead end in the other's band",
            Link::Surface => "one junction surface",
        }
    }
}

/// Why an only-touching pair is kept apart (D).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Apart {
    Bridge,
    Tunnel,
    Layer,
    /// An OSM wall, embankment, dyke or cliff between them (as the junction
    /// heights exclude it).
    Wall,
    /// A step over [`MAX_STEP_M`] before.
    TooLarge,
    /// Levelled, but still a step over [`HEIGHT_M`] after.
    Left,
}

impl Apart {
    pub fn name(self) -> &'static str {
        match self {
            Apart::Bridge => "bridge",
            Apart::Tunnel => "tunnel",
            Apart::Layer => "layer",
            Apart::Wall => "OSM wall / embankment / cliff",
            Apart::TooLarge => "step over 2 m",
            Apart::Left => "still a step after levelling",
        }
    }
}

/// The class of a pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    /// (A) connected in OSM.
    Connected(Link),
    /// (B) only touching, level already before the junction heights.
    Level,
    /// (C) only touching, levelled only by the junction heights.
    Levelled,
    /// (D) only touching, kept apart.
    Apart(Apart),
}

impl Class {
    /// The letter of the class.
    pub fn letter(self) -> char {
        match self {
            Class::Connected(_) => 'A',
            Class::Level => 'B',
            Class::Levelled => 'C',
            Class::Apart(_) => 'D',
        }
    }
}

/// One touching sample: the minor road at `s_minor`, the major at
/// `s_major`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TSample {
    pub s_minor: f64,
    pub s_major: f64,
    pub at: P2,
    pub at_major: P2,
    /// Centre distance minus the two half widths (m; negative: the bands
    /// overlap).
    pub gap: f64,
    /// Minor minus major height, before and after the junction heights.
    pub dh_before: f64,
    pub dh_after: f64,
    /// Within reach of a shared junction vertex (where the junction
    /// heights leave the pair alone).
    pub near_vertex: bool,
}

/// A touching pair with its class.
#[derive(Debug, Clone, PartialEq)]
pub struct TouchPair {
    pub minor: usize,
    pub major: usize,
    pub class: Class,
    pub samples: Vec<TSample>,
    /// The mapped separators between them (at any sample).
    pub seps: BTreeSet<Sep>,
    /// Shared junction vertices.
    pub shared: Vec<u32>,
}

impl TouchPair {
    /// Metres of touching run (of the minor road).
    pub fn metres(&self) -> f64 {
        self.samples.len() as f64 * SAMPLE_M
    }

    pub fn max_before(&self) -> f64 {
        self.samples
            .iter()
            .map(|s| s.dh_before.abs())
            .fold(0.0, f64::max)
    }

    pub fn max_after(&self) -> f64 {
        self.samples
            .iter()
            .map(|s| s.dh_after.abs())
            .fold(0.0, f64::max)
    }

    /// The median gap between the bands (m).
    pub fn gap(&self) -> f64 {
        let mut g: Vec<f64> = self.samples.iter().map(|s| s.gap).collect();
        g.sort_by(f64::total_cmp);
        g.get(g.len() / 2).copied().unwrap_or(0.0)
    }

    /// The sample in the middle of the run.
    pub fn mid(&self) -> &TSample {
        &self.samples[self.samples.len() / 2]
    }
}

/// The inputs of [`classify`]: one road graph with the heights built
/// without (`before`) and with (`after`) the junction heights – the same
/// edges and points.
pub struct Input<'a> {
    pub before: &'a RoadGraph,
    pub after: &'a RoadGraph,
    pub surfaces: &'a [PlannedSurface],
    /// Per edge (index); missing: unknown way.
    pub ways: &'a [WayInfo],
    pub walls: &'a Walls,
    pub seps: &'a Separators,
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

/// The distance from `p` to an edge's centre line.
fn dist_to(points: &[P2], p: P2) -> f64 {
    points
        .windows(2)
        .map(|w| seg_dist(p, w[0], w[1]).0)
        .fold(f64::INFINITY, f64::min)
}

/// Every touching pair of `inp`, classified; sorted by (minor, major).
pub fn classify(inp: &Input) -> Vec<TouchPair> {
    let g = inp.after;
    let gb = inp.before;
    let ne = g.edges.len();
    let usable: Vec<bool> = g
        .edges
        .iter()
        .map(|e| e.points.len() >= 2 && !e.profile.is_empty())
        .collect();
    let cum: Vec<Vec<f64>> = g.edges.iter().map(|e| cum_of(&e.points)).collect();
    let half = |e: usize| g.edges[e].width_m / 2.0;
    let maxhalf = (0..ne).map(half).fold(0.0, f64::max);
    let adj = g.adjacency();
    let deg: Vec<usize> = adj.iter().map(Vec::len).collect();
    let way = |e: usize| inp.ways.get(e).cloned().unwrap_or_default();
    let mut surf_of: HashMap<usize, Vec<u32>> = HashMap::new();
    for (i, s) in inp.surfaces.iter().enumerate() {
        for e in s.arms.iter().map(|a| a.edge).chain(s.inner.iter().copied()) {
            surf_of.entry(e).or_default().push(i as u32);
        }
    }
    let mut grid: HashMap<(i64, i64), Vec<(u32, u32)>> = HashMap::new();
    for e in (0..ne).filter(|&e| usable[e]) {
        let m = half(e) + maxhalf + TOUCH_M;
        for (k, w) in g.edges[e].points.windows(2).enumerate() {
            for c in cells(w[0], w[1], m) {
                grid.entry(c).or_default().push((e as u32, k as u32));
            }
        }
    }
    let edges: Vec<usize> = (0..ne).filter(|&e| usable[e]).collect();
    let found: Vec<Vec<TouchPair>> = par::map(&edges, par::threads(), |&a| {
        let ea = &g.edges[a];
        let la = *cum[a].last().unwrap_or(&0.0);
        let n = (la / SAMPLE_M).ceil().max(1.0) as usize;
        let mut out: BTreeMap<usize, TouchPair> = BTreeMap::new();
        // Partners: None = no pair (a plain way split, or `a` is not the
        // minor road); Some(shared junction vertices).
        let mut seen: HashMap<usize, Option<Vec<u32>>> = HashMap::new();
        let mut near: Vec<(usize, f64, f64)> = Vec::new();
        for k in 0..=n {
            let s = (k as f64 * SAMPLE_M).min(la);
            let (p, _) = pos_dir(&ea.points, &cum[a], s);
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
                let shared = seen.entry(b).or_insert_with(|| {
                    if minor_of(g, a, b) != a {
                        return None;
                    }
                    let eb = &g.edges[b];
                    let mut at = Vec::new();
                    let mut plain = false;
                    for va in [ea.from, ea.to] {
                        if va == eb.from || va == eb.to {
                            if deg[va.0 as usize] >= 3 {
                                at.push(va.0);
                            } else {
                                plain = true;
                            }
                        }
                    }
                    (!(plain && at.is_empty())).then_some(at)
                });
                let Some(shared) = shared else {
                    continue;
                };
                let reach = half(a) + half(b) + TOUCH_M + RUN_MARGIN_M;
                let near_vertex = shared.iter().any(|&v| {
                    let q = g.vertices[v as usize];
                    (q[0] - p[0]).hypot(q[1] - p[1]) < reach
                });
                let eb = &g.edges[b];
                let (pb, _) = pos_dir(&eb.points, &cum[b], sb);
                let dh = |gr: &RoadGraph| {
                    gr.edges[a].height_at(s).unwrap_or(0.0)
                        - gr.edges[b].height_at(sb).unwrap_or(0.0)
                };
                let pair = out.entry(b).or_insert_with(|| TouchPair {
                    minor: a,
                    major: b,
                    class: Class::Level,
                    samples: Vec::new(),
                    seps: BTreeSet::new(),
                    shared: shared.clone(),
                });
                inp.seps.between(p, pb, &mut pair.seps);
                pair.samples.push(TSample {
                    s_minor: s,
                    s_major: sb,
                    at: p,
                    at_major: pb,
                    gap: d - half(a) - half(b),
                    dh_before: dh(gb),
                    dh_after: dh(g),
                    near_vertex,
                });
            }
        }
        out.into_values().collect()
    });
    let mut all: Vec<TouchPair> = found.into_iter().flatten().collect();
    for p in &mut all {
        let (wa, wb) = (way(p.minor), way(p.major));
        if wa.sidewalk || wb.sidewalk {
            p.seps.insert(Sep::Sidewalk);
        }
        if !wa.highway.is_empty() && !wb.highway.is_empty() && wa.highway != wb.highway {
            p.seps.insert(Sep::OtherHighway);
        }
        p.class = class_of(g, p, &surf_of, &deg, inp.walls, &wa, &wb);
    }
    all.sort_by_key(|p| (p.minor, p.major));
    all
}

/// The class of a pair (its samples and shared vertices filled in).
fn class_of(
    g: &RoadGraph,
    p: &TouchPair,
    surf_of: &HashMap<usize, Vec<u32>>,
    deg: &[usize],
    walls: &Walls,
    wa: &WayInfo,
    wb: &WayInfo,
) -> Class {
    let (a, b) = (p.minor, p.major);
    let (ea, eb) = (&g.edges[a], &g.edges[b]);
    if !p.shared.is_empty() {
        return Class::Connected(Link::Vertex);
    }
    // A dead end of one on the other: snapped (a tie) or inside its band.
    let mut end = None;
    for (x, y) in [(a, b), (b, a)] {
        let ex = &g.edges[x];
        for v in [ex.from, ex.to] {
            if deg[v.0 as usize] != 1 {
                continue;
            }
            let d = dist_to(&g.edges[y].points, g.vertices[v.0 as usize]);
            if d <= TIE_M {
                end = Some(Link::Tie);
            } else if d <= g.edges[y].width_m / 2.0 + TOUCH_M && end.is_none() {
                end = Some(Link::EndInBand);
            }
        }
    }
    if let Some(l) = end {
        return Class::Connected(l);
    }
    if let (Some(sa), Some(sb)) = (surf_of.get(&a), surf_of.get(&b))
        && sa.iter().any(|s| sb.contains(s))
    {
        return Class::Connected(Link::Surface);
    }
    if ea.bridge || eb.bridge {
        return Class::Apart(Apart::Bridge);
    }
    if ea.tunnel || eb.tunnel {
        return Class::Apart(Apart::Tunnel);
    }
    if wa.layer != wb.layer {
        return Class::Apart(Apart::Layer);
    }
    let before = p.max_before();
    if before <= HEIGHT_M {
        return Class::Level;
    }
    let cum = cum_of(&ea.points);
    let wall = p.samples.iter().any(|s| {
        if s.dh_before.abs() <= HEIGHT_M {
            return false;
        }
        let (_, dir) = pos_dir(&ea.points, &cum, s.s_minor);
        walls.between(s.at, s.at_major, dir).is_some()
    });
    if wall {
        return Class::Apart(Apart::Wall);
    }
    if before > MAX_STEP_M {
        return Class::Apart(Apart::TooLarge);
    }
    if p.max_after() <= HEIGHT_M {
        Class::Levelled
    } else {
        Class::Apart(Apart::Left)
    }
}

/// What [`read_osm`] reads from an extract.
#[derive(Debug, Clone, Default)]
pub struct OsmSide {
    /// The way info of the wanted road ways, by OSM way id.
    pub ways: HashMap<i64, WayInfo>,
    /// Separator lines and islands (lat/lon) with a point in the bounds.
    pub lines: Vec<(Sep, Vec<(f64, f64)>)>,
    /// `barrier=kerb` nodes (lat/lon) in the bounds.
    pub kerbs: Vec<(f64, f64)>,
}

/// The road ways `wanted` and the separators of an extract inside
/// `bounds` (south, west, north, east).
pub fn read_osm(
    path: &std::path::Path,
    wanted: &std::collections::HashSet<i64>,
    bounds: (f64, f64, f64, f64),
) -> Result<OsmSide, crate::osm::OsmError> {
    use crate::osm::par_elements;
    enum W {
        Road(i64, WayInfo),
        Sep(Sep, Vec<i64>),
    }
    let ws = par_elements(path, |el, out| {
        if let osmpbf::Element::Way(w) = el {
            if wanted.contains(&w.id()) {
                out.push(W::Road(w.id(), WayInfo::of_tags(w.tags())));
            } else if let Some(k) = Sep::of_tags(w.tags()) {
                out.push(W::Sep(k, w.refs().collect()));
            }
        }
    })?;
    let mut side = OsmSide::default();
    let mut seps = Vec::new();
    for w in ws {
        match w {
            W::Road(id, info) => {
                side.ways.insert(id, info);
            }
            W::Sep(k, refs) => seps.push((k, refs)),
        }
    }
    let needed: std::collections::HashSet<i64> =
        seps.iter().flat_map(|l| l.1.iter().copied()).collect();
    let (s, w, n, e) = bounds;
    let inb = |la: f64, lo: f64| la >= s && la <= n && lo >= w && lo <= e;
    fn kerb<'a>(mut tags: impl Iterator<Item = (&'a str, &'a str)>) -> bool {
        tags.any(|(k, v)| k == "barrier" && v == "kerb")
    }
    enum N {
        Pos(i64, (f64, f64)),
        Kerb((f64, f64)),
    }
    let ns = par_elements(path, |el, out| {
        let (id, la, lo, k) = match el {
            osmpbf::Element::Node(nd) => (nd.id(), nd.lat(), nd.lon(), kerb(nd.tags())),
            osmpbf::Element::DenseNode(nd) => (nd.id(), nd.lat(), nd.lon(), kerb(nd.tags())),
            _ => return,
        };
        if k && inb(la, lo) {
            out.push(N::Kerb((la, lo)));
        }
        if needed.contains(&id) {
            out.push(N::Pos(id, (la, lo)));
        }
    })?;
    let mut nodes: HashMap<i64, (f64, f64)> = HashMap::new();
    for x in ns {
        match x {
            N::Pos(id, p) => {
                nodes.insert(id, p);
            }
            N::Kerb(p) => side.kerbs.push(p),
        }
    }
    for (k, refs) in seps {
        let pts: Vec<(f64, f64)> = refs.iter().filter_map(|r| nodes.get(r).copied()).collect();
        if pts.len() >= 2 && pts.iter().any(|&(la, lo)| inb(la, lo)) {
            side.lines.push((k, pts));
        }
    }
    Ok(side)
}

#[cfg(test)]
mod tests;
