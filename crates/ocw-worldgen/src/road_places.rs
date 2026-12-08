//! The grouping of carriageways into places (spec 4.8.10 W2c (2b-1)): one
//! place is a connected group of road bands (centre line ± half width)
//! that come within [`TOUCH_M`] of each other and either share a vertex or
//! differ by at most [`HEIGHT_M`] in height where they touch, plus every
//! junction surface they touch. Build-only and report-only: nothing in the
//! build uses it yet (the outline, the solve and the drawing come with
//! 2b-2 … 2b-4).
//!
//! - A place is made of **runs**, not whole edges: an edge's samples that
//!   touch something, cut where two of them are more than [`RUN_GAP_M`]
//!   apart. A road that meets a junction at each end belongs to two places
//!   (one run at each end), so places never chain along the road network.
//!   A run belongs to its place over its touching samples plus
//!   [`RUN_MARGIN_M`]; one touching along its whole length is an **inner**
//!   run (no strip of its own later).
//! - Bridges, tunnels and edges of another `layer` join only at their own
//!   vertices (a shared vertex of degree 3 or more, or a surface's member).
//! - A place of more than [`MAX_ARMS`] arms or [`MAX_EXTENT_M`] across is cut
//!   at the mouth of a through road (the best-class run whose removal
//!   splits it) and flagged; one that cannot be cut is flagged oversize.
//! - Edges are sampled on a spatial grid (no pair of edges is compared that
//!   is not near each other), on all cores; places are assembled in parallel.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ocw_world::graph::RoadGraph;
use ocw_world::junction::plan::PlannedSurface;

use crate::par;

type P2 = [f64; 2];

/// Bands whose edges are at most this far apart (m) touch.
pub const TOUCH_M: f64 = 1.0;
/// Touching bands without a shared vertex join up to this height
/// difference (m).
pub const HEIGHT_M: f64 = 0.3;
/// A run belongs to a place this far beyond its touching samples (m).
pub const RUN_MARGIN_M: f64 = 2.0;
/// Touching samples further apart than this (m) are two runs.
pub const RUN_GAP_M: f64 = 2.0 * RUN_MARGIN_M;
/// A place has at most this many arms …
pub const MAX_ARMS: usize = 24;
/// … and is at most this far across (m, its box's diagonal).
pub const MAX_EXTENT_M: f64 = 250.0;
/// Step of the samples along an edge (m).
const STEP_M: f64 = 1.0;
/// Grid cell (m).
const CELL_M: f64 = 16.0;
/// How many through-road runs a cut tries.
const CUT_TRIES: usize = 40;

fn sub(a: P2, b: P2) -> P2 {
    [a[0] - b[0], a[1] - b[1]]
}

fn norm(a: P2) -> f64 {
    a[0].hypot(a[1])
}

/// Why two touching roads are kept apart (or a place was cut).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Why {
    /// They differ by more than [`HEIGHT_M`] where they touch.
    Height,
    /// Their OSM `layer` differs.
    Layer,
    /// One of them is a bridge.
    Bridge,
    /// One of them is a tunnel.
    Tunnel,
    /// A place over the limit was cut at this road's mouth.
    Limit,
}

impl Why {
    pub fn name(self) -> &'static str {
        match self {
            Why::Height => "height",
            Why::Layer => "layer",
            Why::Bridge => "bridge",
            Why::Tunnel => "tunnel",
            Why::Limit => "limit",
        }
    }
}

/// Two edges kept apart (`b` is `None` for a cut: `a` is the road cut at).
#[derive(Debug, Clone, PartialEq)]
pub struct Apart {
    pub a: u32,
    pub b: Option<u32>,
    pub why: Why,
    /// Where they touch, in the plane.
    pub at: P2,
    /// The smallest height difference where they touch (m; Height only).
    pub dh: f64,
}

/// An edge's run in a place.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub edge: u32,
    /// The run (m from the edge's `from` vertex): touching samples ± margin.
    pub s0: f64,
    pub s1: f64,
    /// Touching others along its whole length.
    pub inner: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub members: Vec<Member>,
    /// Indices into the surfaces given.
    pub surfaces: Vec<u32>,
    pub arms: usize,
    /// The box's diagonal (m).
    pub extent_m: f64,
    pub centre: P2,
    /// Made by cutting a larger place.
    pub cut: bool,
    /// Still over the limit (could not be cut).
    pub oversize: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Places {
    pub places: Vec<Place>,
    pub apart: Vec<Apart>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Partner {
    Edge(usize),
    Surf(usize),
    Hub(usize),
}

/// What sampling one edge found.
#[derive(Default)]
struct Sampled {
    /// (partner, s on this edge, s on the partner edge or 0).
    touches: Vec<(Partner, f64, f64)>,
    apart: Vec<(u32, u32, Apart)>,
}

struct Ctx<'a> {
    g: &'a RoadGraph,
    cum: Vec<Vec<f64>>,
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
    (norm(sub(p, q)), t)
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

fn cell(v: f64) -> i64 {
    (v / CELL_M).floor() as i64
}

impl Ctx<'_> {
    fn len(&self, e: usize) -> f64 {
        *self.cum[e].last().unwrap_or(&0.0)
    }

    fn pos(&self, e: usize, s: f64) -> P2 {
        let pts = &self.g.edges[e].points;
        let cum = &self.cum[e];
        let s = s.clamp(0.0, self.len(e));
        let k = cum.partition_point(|&c| c <= s).clamp(1, pts.len() - 1);
        let (c0, c1) = (cum[k - 1], cum[k]);
        let t = if c1 > c0 { (s - c0) / (c1 - c0) } else { 0.0 };
        [
            pts[k - 1][0] + (pts[k][0] - pts[k - 1][0]) * t,
            pts[k - 1][1] + (pts[k][1] - pts[k - 1][1]) * t,
        ]
    }

    fn height(&self, e: usize, s: f64) -> f64 {
        self.g.edges[e].height_at(s).unwrap_or(0.0)
    }
}

/// One edge's run: its touching samples from `smin` to `smax`.
#[derive(Debug, Clone)]
struct Run {
    edge: usize,
    smin: f64,
    smax: f64,
    inner: bool,
}

/// The adjacency of the links between nodes.
type Links = HashMap<usize, Vec<usize>>;

/// The places of `g` with the junction `surfaces` (as the plan has them);
/// `layer(e)` is an edge's OSM layer (0 where unknown).
pub fn group(
    g: &RoadGraph,
    surfaces: &[PlannedSurface],
    layer: impl Fn(usize) -> i8 + Sync,
) -> Places {
    let ne = g.edges.len();
    let ns = surfaces.len();
    let nv = g.vertices.len();
    let usable: Vec<bool> = g.edges.iter().map(|e| e.points.len() >= 2).collect();
    let cum: Vec<Vec<f64>> = g
        .edges
        .iter()
        .map(|e| {
            let mut s = 0.0;
            let mut c = Vec::with_capacity(e.points.len());
            for (k, p) in e.points.iter().enumerate() {
                if k > 0 {
                    s += norm(sub(*p, e.points[k - 1]));
                }
                c.push(s);
            }
            c
        })
        .collect();
    let cx = Ctx { g, cum };
    let half = |e: usize| g.edges[e].width_m / 2.0;
    let maxhalf = (0..ne).map(half).fold(0.0, f64::max);
    let adj = g.adjacency();
    let deg: Vec<usize> = adj.iter().map(Vec::len).collect();

    let mut covered: BTreeSet<u32> = BTreeSet::new();
    for s in surfaces {
        covered.extend(s.members.iter().copied());
        covered.insert(s.vertex);
    }

    // Grids: edge segments and surface outlines.
    let mut egrid: HashMap<(i64, i64), Vec<(u32, u32)>> = HashMap::new();
    for e in (0..ne).filter(|&e| usable[e]) {
        let m = half(e) + maxhalf + TOUCH_M;
        for (k, w) in g.edges[e].points.windows(2).enumerate() {
            for x in cell(w[0][0].min(w[1][0]) - m)..=cell(w[0][0].max(w[1][0]) + m) {
                for z in cell(w[0][1].min(w[1][1]) - m)..=cell(w[0][1].max(w[1][1]) + m) {
                    egrid.entry((x, z)).or_default().push((e as u32, k as u32));
                }
            }
        }
    }
    let mut sgrid: HashMap<(i64, i64), Vec<u32>> = HashMap::new();
    let mut srange: Vec<(f64, f64)> = Vec::with_capacity(ns);
    for (i, s) in surfaces.iter().enumerate() {
        let mut lo = [f64::MAX; 2];
        let mut hi = [f64::MIN; 2];
        for p in &s.outline {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        if s.outline.is_empty() {
            srange.push((0.0, 0.0));
            continue;
        }
        let m = maxhalf + TOUCH_M;
        for x in cell(lo[0] - m)..=cell(hi[0] + m) {
            for z in cell(lo[1] - m)..=cell(hi[1] + m) {
                sgrid.entry((x, z)).or_default().push(i as u32);
            }
        }
        let hs: Vec<f64> = s
            .arms
            .iter()
            .filter_map(|a| g.edges[a.edge].height_at(a.s_edge()))
            .collect();
        srange.push((
            hs.iter().copied().fold(f64::MAX, f64::min),
            hs.iter().copied().fold(f64::MIN, f64::max),
        ));
    }

    // Some(true): a shared vertex of degree 3 or more (joined there);
    // Some(false): only plain way splits; None: no shared vertex.
    let shares = |a: usize, b: usize| -> Option<bool> {
        let (ea, eb) = (&g.edges[a], &g.edges[b]);
        let mut any = None;
        for va in [ea.from, ea.to] {
            if va == eb.from || va == eb.to {
                if deg[va.0 as usize] >= 3 {
                    return Some(true);
                }
                any = Some(false);
            }
        }
        any
    };

    // Samples against neighbours, on all cores.
    let edges: Vec<usize> = (0..ne).filter(|&e| usable[e]).collect();
    let sampled: Vec<Sampled> = par::map(&edges, par::threads(), |&a| {
        let mut out = Sampled::default();
        let la = cx.len(a);
        let n = la.ceil().max(1.0) as usize;
        let ea = &g.edges[a];
        let special_a = ea.bridge || ea.tunnel || layer(a) != 0;
        let mut near: Vec<(u32, f64, f64)> = Vec::new();
        for k in 0..=n {
            let s = (k as f64 * STEP_M).min(la);
            let p = cx.pos(a, s);
            let key = (cell(p[0]), cell(p[1]));
            near.clear();
            if let Some(segs) = egrid.get(&key) {
                for &(b, sg) in segs {
                    if b as usize == a {
                        continue;
                    }
                    let pts = &g.edges[b as usize].points;
                    let (d, t) = seg_dist(p, pts[sg as usize], pts[sg as usize + 1]);
                    let cb = &cx.cum[b as usize];
                    let sb = cb[sg as usize] + (cb[sg as usize + 1] - cb[sg as usize]) * t;
                    match near.iter_mut().find(|x| x.0 == b) {
                        Some(x) => {
                            if d < x.1 {
                                x.1 = d;
                                x.2 = sb;
                            }
                        }
                        None => near.push((b, d, sb)),
                    }
                }
            }
            for &(b, d, sb) in &near {
                let bu = b as usize;
                if d > half(a) + half(bu) + TOUCH_M {
                    continue;
                }
                let sh = shares(a, bu);
                if sh == Some(false) {
                    continue; // a plain way split: not a junction
                }
                let eb = &g.edges[bu];
                let pair = (a.min(bu) as u32, a.max(bu) as u32);
                let differ =
                    layer(a) != layer(bu) || ea.bridge != eb.bridge || ea.tunnel != eb.tunnel;
                let special = special_a || eb.bridge || eb.tunnel || layer(bu) != 0;
                if sh.is_some() {
                    // A shared vertex joins them; the bands' touching
                    // counts only if they are of one kind.
                    if special && differ {
                        continue;
                    }
                } else {
                    let reason = if ea.bridge || eb.bridge {
                        Some(Why::Bridge)
                    } else if ea.tunnel || eb.tunnel {
                        Some(Why::Tunnel)
                    } else if layer(a) != layer(bu) {
                        Some(Why::Layer)
                    } else {
                        None
                    };
                    let dh = (cx.height(a, s) - cx.height(bu, sb)).abs();
                    let why = reason.or((dh > HEIGHT_M).then_some(Why::Height));
                    if let Some(why) = why {
                        out.apart.push((
                            pair.0,
                            pair.1,
                            Apart {
                                a: pair.0,
                                b: Some(pair.1),
                                why,
                                at: p,
                                dh,
                            },
                        ));
                        continue;
                    }
                }
                out.touches.push((Partner::Edge(bu), s, sb));
            }
            // Surfaces the edge passes through or runs along.
            if !special_a && let Some(ss) = sgrid.get(&key) {
                for &si in ss {
                    let sf = &surfaces[si as usize];
                    if sf.arms.iter().any(|x| x.edge == a) || sf.inner.contains(&a) {
                        continue;
                    }
                    let h = cx.height(a, s);
                    let (lo, hi) = srange[si as usize];
                    if h < lo - HEIGHT_M || h > hi + HEIGHT_M {
                        continue;
                    }
                    let touching = inside(&sf.outline, p) || {
                        let m = sf.outline.len();
                        (0..m).any(|j| {
                            seg_dist(p, sf.outline[j], sf.outline[(j + 1) % m]).0
                                <= half(a) + TOUCH_M
                        })
                    };
                    if touching {
                        out.touches.push((Partner::Surf(si as usize), s, 0.0));
                    }
                }
            }
        }
        out
    });

    // Per edge: its touches (with the surfaces' arms and the hubs added).
    let mut touches: Vec<Vec<(Partner, f64, f64)>> = vec![Vec::new(); ne];
    let mut apart_map: BTreeMap<(u32, u32), Apart> = BTreeMap::new();
    let mut linked: BTreeSet<(u32, u32)> = BTreeSet::new();
    for (&a, s) in edges.iter().zip(sampled) {
        for &(p, _, _) in &s.touches {
            if let Partner::Edge(b) = p {
                linked.insert((a.min(b) as u32, a.max(b) as u32));
            }
        }
        touches[a] = s.touches;
        for (x, y, ap) in s.apart {
            let e = apart_map.entry((x, y)).or_insert(ap.clone());
            e.dh = e.dh.min(ap.dh);
        }
    }
    for (i, s) in surfaces.iter().enumerate() {
        for a in &s.arms {
            if !usable[a.edge] {
                continue;
            }
            let l = cx.len(a.edge);
            let (s0, s1) = if a.at_from {
                (0.0, a.mouth_m.min(l))
            } else {
                ((l - a.mouth_m).max(0.0), l)
            };
            touches[a.edge].extend([(Partner::Surf(i), s0, 0.0), (Partner::Surf(i), s1, 0.0)]);
        }
        for &e in &s.inner {
            if usable[e] {
                touches[e].extend([
                    (Partner::Surf(i), 0.0, 0.0),
                    (Partner::Surf(i), cx.len(e), 0.0),
                ]);
            }
        }
    }
    for (v, a) in adj.iter().enumerate() {
        if a.len() < 3 || covered.contains(&(v as u32)) {
            continue;
        }
        for &e in a.iter().filter(|&&e| usable[e]) {
            let ed = &g.edges[e];
            if ed.from.0 as usize == v {
                touches[e].push((Partner::Hub(v), 0.0, 0.0));
            }
            if ed.to.0 as usize == v {
                touches[e].push((Partner::Hub(v), cx.len(e), 0.0));
            }
        }
    }
    let mut apart_list: Vec<Apart> = apart_map
        .into_iter()
        .filter(|(k, _)| !linked.contains(k))
        .map(|(_, v)| v)
        .collect();

    // Runs: the touching samples of an edge, cut at gaps.
    let base = ns + nv;
    let mut runs: Vec<Run> = Vec::new();
    let mut edge_runs: Vec<Vec<usize>> = vec![Vec::new(); ne];
    #[allow(clippy::needless_range_loop)]
    for e in 0..ne {
        if touches[e].is_empty() {
            continue;
        }
        let mut ss: Vec<f64> = touches[e].iter().map(|t| t.1).collect();
        ss.sort_by(f64::total_cmp);
        ss.dedup();
        let l = cx.len(e);
        let mut start = 0;
        for k in 1..=ss.len() {
            if k == ss.len() || ss[k] - ss[k - 1] > RUN_GAP_M {
                let part = &ss[start..k];
                let (smin, smax) = (part[0], part[part.len() - 1]);
                let inner = smin <= 1.0
                    && smax >= l - 1.0
                    && part.windows(2).all(|w| w[1] - w[0] <= 1.5 + 1e-9);
                edge_runs[e].push(runs.len());
                runs.push(Run {
                    edge: e,
                    smin,
                    smax,
                    inner,
                });
                start = k;
            }
        }
    }
    let run_of = |e: usize, s: f64| -> Option<usize> {
        edge_runs[e]
            .iter()
            .copied()
            .min_by(|&x, &y| {
                let d = |r: &Run| (r.smin - s).max(s - r.smax).max(0.0);
                d(&runs[x]).total_cmp(&d(&runs[y]))
            })
            .map(|r| base + r)
    };

    // Links.
    let mut link_set: BTreeSet<(usize, usize)> = BTreeSet::new();
    #[allow(clippy::needless_range_loop)]
    for e in 0..ne {
        for &(p, s, sb) in &touches[e] {
            let Some(na) = run_of(e, s) else { continue };
            let nb = match p {
                Partner::Surf(i) => Some(i),
                Partner::Hub(v) => Some(ns + v),
                Partner::Edge(b) => run_of(b, sb),
            };
            if let Some(nb) = nb
                && nb != na
            {
                link_set.insert((na.min(nb), na.max(nb)));
            }
        }
    }
    let mut links: Links = HashMap::new();
    for &(a, b) in &link_set {
        links.entry(a).or_default().push(b);
        links.entry(b).or_default().push(a);
    }
    let mut seen: HashSet<usize> = HashSet::new();
    let mut comps: Vec<BTreeSet<usize>> = Vec::new();
    let mut starts: Vec<usize> = links.keys().copied().collect();
    starts.sort_unstable();
    for start in starts {
        if seen.contains(&start) {
            continue;
        }
        let mut comp = BTreeSet::new();
        let mut stack = vec![start];
        while let Some(n) = stack.pop() {
            if !comp.insert(n) {
                continue;
            }
            seen.insert(n);
            stack.extend(links[&n].iter().copied().filter(|m| !comp.contains(m)));
        }
        // A place has at least two real members (runs or surfaces).
        if comp.iter().filter(|&&n| n < ns || n >= base).count() >= 2 {
            comps.push(comp);
        }
    }

    let env = Env {
        cx: &cx,
        surfaces,
        adj: &adj,
        deg: &deg,
        runs: &runs,
        links: &links,
        ns,
        base,
    };
    let done: Vec<(Vec<Place>, Vec<Apart>)> =
        par::map(&comps, par::threads(), |c| env.settle(c.clone()));
    let mut out = Places::default();
    for (p, a) in done {
        out.places.extend(p);
        apart_list.extend(a);
    }
    out.apart = apart_list;
    out.places.sort_by(|a, b| {
        (a.members.first().map(|m| m.edge), a.surfaces.first())
            .cmp(&(b.members.first().map(|m| m.edge), b.surfaces.first()))
    });
    out
}

struct Env<'a> {
    cx: &'a Ctx<'a>,
    surfaces: &'a [PlannedSurface],
    adj: &'a [Vec<usize>],
    deg: &'a [usize],
    runs: &'a [Run],
    links: &'a Links,
    ns: usize,
    base: usize,
}

impl Env<'_> {
    /// The places of one component, cut while they are over the limits.
    fn settle(&self, comp: BTreeSet<usize>) -> (Vec<Place>, Vec<Apart>) {
        let mut places = Vec::new();
        let mut apart = Vec::new();
        let mut work = vec![(comp, false)];
        while let Some((set, cut)) = work.pop() {
            let place = self.assemble(&set, cut);
            if place.arms <= MAX_ARMS && place.extent_m <= MAX_EXTENT_M {
                places.push(place);
                continue;
            }
            match self.split(&set) {
                Some((run, parts)) => {
                    let r = &self.runs[run - self.base];
                    apart.push(Apart {
                        a: r.edge as u32,
                        b: None,
                        why: Why::Limit,
                        at: self.cx.pos(r.edge, (r.smin + r.smax) / 2.0),
                        dh: 0.0,
                    });
                    for p in parts {
                        work.push((p, true));
                    }
                }
                None => {
                    let mut p = place;
                    p.oversize = true;
                    places.push(p);
                }
            }
        }
        (places, apart)
    }

    fn run_mid(&self, n: usize) -> P2 {
        let r = &self.runs[n - self.base];
        self.cx.pos(r.edge, (r.smin + r.smax) / 2.0)
    }

    /// Cuts `set` at the mouth of a through road: the best-class (then
    /// most central) run whose removal splits it; the run goes to the part
    /// it has most links to.
    fn split(&self, set: &BTreeSet<usize>) -> Option<(usize, Vec<BTreeSet<usize>>)> {
        let mut cands: Vec<usize> = set.iter().copied().filter(|&n| n >= self.base).collect();
        let c = centroid(&cands.iter().map(|&n| self.run_mid(n)).collect::<Vec<_>>());
        cands.sort_by(|&a, &b| {
            let ca = self.cx.g.edges[self.runs[a - self.base].edge].class;
            let cb = self.cx.g.edges[self.runs[b - self.base].edge].class;
            ca.cmp(&cb)
                .then(norm(sub(self.run_mid(a), c)).total_cmp(&norm(sub(self.run_mid(b), c))))
        });
        for &e in cands.iter().take(CUT_TRIES) {
            let mut parts: Vec<BTreeSet<usize>> = Vec::new();
            let mut seen: HashSet<usize> = HashSet::new();
            for &start in set.iter().filter(|&&n| n != e) {
                if seen.contains(&start) {
                    continue;
                }
                let mut comp = BTreeSet::new();
                let mut stack = vec![start];
                while let Some(n) = stack.pop() {
                    if n == e || !comp.insert(n) {
                        continue;
                    }
                    seen.insert(n);
                    stack.extend(self.links[&n].iter().copied().filter(|m| set.contains(m)));
                }
                parts.push(comp);
            }
            // Parts that hold no real member (a lone hub) are not places.
            parts.retain(|p| p.iter().any(|&n| n < self.ns || n >= self.base));
            if parts.len() < 2 {
                continue;
            }
            let best = (0..parts.len())
                .max_by_key(|&i| {
                    (
                        self.links[&e]
                            .iter()
                            .filter(|m| parts[i].contains(m))
                            .count(),
                        std::cmp::Reverse(i),
                    )
                })
                .unwrap_or(0);
            parts[best].insert(e);
            return Some((e, parts));
        }
        None
    }

    fn assemble(&self, set: &BTreeSet<usize>, cut: bool) -> Place {
        let cx = self.cx;
        let mut members = Vec::new();
        let mut surf = Vec::new();
        let mut lo = [f64::MAX; 2];
        let mut hi = [f64::MIN; 2];
        let mut grow = |p: P2| {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        };
        let edges_in: HashSet<usize> = set
            .iter()
            .filter(|&&n| n >= self.base)
            .map(|&n| self.runs[n - self.base].edge)
            .collect();
        let mut arms = 0;
        for &n in set {
            if n < self.ns {
                surf.push(n as u32);
                for p in &self.surfaces[n].outline {
                    grow(*p);
                }
                continue;
            }
            if n < self.base {
                continue;
            }
            let r = &self.runs[n - self.base];
            let e = r.edge;
            let l = cx.len(e);
            let (s0, s1) = (
                (r.smin - RUN_MARGIN_M).max(0.0),
                (r.smax + RUN_MARGIN_M).min(l),
            );
            let ed = &cx.g.edges[e];
            if !r.inner {
                for (covered, v) in [
                    (r.smin <= 0.01, ed.from.0 as usize),
                    (r.smax >= l - 0.01, ed.to.0 as usize),
                ] {
                    let exits = if !covered {
                        true
                    } else if self.deg[v] == 2 {
                        self.adj[v]
                            .iter()
                            .any(|&o| o != e && !edges_in.contains(&o))
                    } else {
                        false
                    };
                    if exits {
                        arms += 1;
                    }
                }
            }
            grow(cx.pos(e, s0));
            grow(cx.pos(e, s1));
            for (k, p) in ed.points.iter().enumerate() {
                if cx.cum[e][k] > s0 && cx.cum[e][k] < s1 {
                    grow(*p);
                }
            }
            members.push(Member {
                edge: e as u32,
                s0,
                s1,
                inner: r.inner,
            });
        }
        let extent = if lo[0] > hi[0] {
            0.0
        } else {
            norm([hi[0] - lo[0], hi[1] - lo[1]])
        };
        let centre = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
        members.sort_by(|a, b| a.edge.cmp(&b.edge).then(a.s0.total_cmp(&b.s0)));
        Place {
            members,
            surfaces: surf,
            arms,
            extent_m: extent,
            centre,
            cut,
            oversize: false,
        }
    }
}

fn centroid(p: &[P2]) -> P2 {
    if p.is_empty() {
        return [0.0; 2];
    }
    let n = p.len() as f64;
    [
        p.iter().map(|q| q[0]).sum::<f64>() / n,
        p.iter().map(|q| q[1]).sum::<f64>() / n,
    ]
}

#[cfg(test)]
mod tests;
