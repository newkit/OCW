//! The grouping of carriageways into places (spec 4.8.10 W2c (2b-1)): one
//! place is a connected group of road bands (centre line ± half width)
//! that come within [`TOUCH_M`] of each other and either share a vertex or
//! differ by at most [`HEIGHT_M`] in height where they touch, plus every
//! junction surface they touch. Build-only: the world build stores every
//! place with its outline and its solved surface in `JNCT` (2b-3,
//! [`places_of`]); the drawing comes with 2b-4.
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
//! - A road that passes over or under another road of its own place (a ramp
//!   looping back over the tunnel it came from) leaves the place there: a
//!   place's surface has one height per point ([`LEVEL_M`]).
//! - Edges are sampled on a spatial grid (no pair of edges is compared that
//!   is not near each other), on all cores; places are assembled in parallel.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use ocw_world::graph::RoadGraph;
use ocw_world::junction::plan::PlannedSurface;

use crate::junction_heights::SharedPortals;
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
/// Two bands on each other with more than this between them (m) are two
/// levels: a place has one height per point and holds only one of them.
pub const LEVEL_M: f64 = 1.5;
/// A band that passes over or under another one of its own place leaves the
/// place this far around it (m).
const LEVEL_CLEAR_M: f64 = RUN_MARGIN_M + 1.0;
/// How often the runs are cut where levels meet (a cut may part a place in
/// two, which leaves fewer meetings, never more).
const LEVEL_ROUNDS: usize = 4;
/// Step of the samples along an edge (m).
const STEP_M: f64 = 1.0;
/// Grid cell (m).
const CELL_M: f64 = 16.0;
/// How many through-road runs a cut tries.
const CUT_TRIES: usize = 40;
/// Runs of one edge in one place that leave it and come back within this
/// (m) are one stretch (rule R-b, after the Tenerife knot 2359).
pub const STRETCH_GAP_M: f64 = 25.0;
/// A surface's mouth further out than this (m) is a long mouth: where its
/// arm runs side by side with another band it is brought back to where the
/// bands stop touching (+ [`RUN_MARGIN_M`] for the run), but not closer than
/// this (Q-c (b); a plain mouth – the corner radius past the widest road –
/// is shorter).
pub const LONG_MOUTH_M: f64 = 12.0;
/// Long side-by-side stretches are cut into pieces at most this long along
/// the roads (m; Q10 (a)), so the box's diagonal stays within
/// [`MAX_EXTENT_M`] with the roads' widths.
pub const STRETCH_CUT_M: f64 = 230.0;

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
    /// The run's ends at `s0` / `s1` are arms' mouths (the road leaves the
    /// place there): the hand-over rows of the outline (W2c (2b-2)).
    pub open: [bool; 2],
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
    /// Made by cutting a long side-by-side stretch (Q10 (a)).
    pub stretch_cut: bool,
    /// Arms whose mouth row was brought back to where their side-by-side
    /// bands stop touching (Q-c (b)).
    pub long_mouths: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Places {
    pub places: Vec<Place>,
    pub apart: Vec<Apart>,
    /// Surface mouths brought back to where their side-by-side bands stop
    /// touching (Q-c (b)).
    pub long_mouths: usize,
    /// Places made by cutting long side-by-side stretches (Q10 (a)).
    pub stretch_cuts: usize,
    /// Stretches of roads left out of a place because they pass over or
    /// under another road of it ([`LEVEL_M`]).
    pub levels: usize,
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
    /// (the other edge, s here, s there): the bands lie on each other with
    /// over [`LEVEL_M`] between them.
    levels: Vec<(usize, f64, f64)>,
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

/// How far (m from the arm's vertex) an edge's band touches other bands
/// without a gap of more than [`RUN_GAP_M`], starting at the vertex: where a
/// long mouth's side-by-side carriageways part (Q-c (b)).
fn side_by_side(touches: &[(Partner, f64, f64)], at_from: bool, l: f64) -> f64 {
    let mut d: Vec<f64> = touches
        .iter()
        .filter(|t| matches!(t.0, Partner::Edge(_)))
        .map(|t| if at_from { t.1 } else { l - t.1 })
        .collect();
    d.sort_by(f64::total_cmp);
    let mut end = 0.0;
    for x in d {
        if x - end > RUN_GAP_M {
            break;
        }
        end = x;
    }
    end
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

/// The runs of the touching samples and what links them into places.
struct Linked {
    runs: Vec<Run>,
    /// Per edge its runs, along it.
    edge_runs: Vec<Vec<usize>>,
    links: Links,
    /// The first run's node number.
    base: usize,
    /// Each node's component.
    comp_of: BTreeMap<usize, usize>,
    by_comp: BTreeMap<usize, BTreeSet<usize>>,
}

/// The run of `of` nearest to `s` and how far it is from it (m).
fn nearest_run(runs: &[Run], of: &[usize], s: f64) -> Option<(usize, f64)> {
    of.iter()
        .map(|&r| (r, (runs[r].smin - s).max(s - runs[r].smax).max(0.0)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// Whether one of the stretches lies between `from` and `to`.
fn crosses(stretches: &[(f64, f64)], from: f64, to: f64) -> bool {
    stretches.iter().any(|&(a, b)| a <= to && b >= from)
}

/// A strip between runs that would be filled in by `assemble`.
fn same_stretch(away: &[(f64, f64)], from: f64, to: f64) -> bool {
    to - from <= STRETCH_GAP_M && !crosses(away, from, to)
}

impl Linked {
    /// Components covering this point, including both the margins and a
    /// short gap between two runs of the same component. A run of another
    /// component can lie in the gap, so checking only the nearest run loses
    /// crossings. Runs on each edge are in distance order.
    fn covering(&self, e: usize, s: f64, away: &[(f64, f64)]) -> impl Iterator<Item = usize> {
        let rs = &self.edge_runs[e];
        rs.iter().enumerate().filter_map(move |(i, &r)| {
            let run = &self.runs[r];
            if s < run.smin - RUN_MARGIN_M || s > run.smax + STRETCH_GAP_M {
                return None;
            }
            let &c = self.comp_of.get(&(self.base + r))?;
            if s <= run.smax + RUN_MARGIN_M {
                return Some(c);
            }
            rs[i + 1..]
                .iter()
                .take_while(|&&next| self.runs[next].smin - run.smax <= STRETCH_GAP_M)
                .any(|&next| {
                    let start = self.runs[next].smin;
                    start >= s
                        && same_stretch(away, run.smax, start)
                        && self.comp_of.get(&(self.base + next)) == Some(&c)
                })
                .then_some(c)
        })
    }
}

/// Stretches joined where they overlap.
fn union(mut v: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (a, b) in v {
        match out.last_mut() {
            Some(l) if a <= l.1 => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// Two levels in one place: where two of its bands lie on each other with
/// over [`LEVEL_M`] between them, one of them leaves the place there (its
/// own strip draws it) – never a stretch a surface or a hub holds, else the
/// one further from its junctions. Whether any did.
fn part_levels(
    cx: &Ctx,
    l: &Linked,
    levels: &[(usize, f64, usize, f64)],
    held: &[Vec<(f64, f64)>],
    touches: &mut [Vec<(Partner, f64, f64)>],
    away: &mut [Vec<(f64, f64)>],
) -> bool {
    let free = |e: usize, s: f64| !crosses(&held[e], s - LEVEL_CLEAR_M, s + LEVEL_CLEAR_M);
    let to_end = |e: usize, s: f64| s.min(cx.len(e) - s);
    let mut leave: BTreeMap<usize, Vec<(f64, f64)>> = BTreeMap::new();
    for &(a, sa, b, sb) in levels {
        if !l
            .covering(a, sa, &away[a])
            .any(|c| l.covering(b, sb, &away[b]).any(|other| other == c))
        {
            continue;
        }
        // The same choice from both sides' samples: a tie by edge number.
        let key = |e: usize, s: f64| (free(e, s), to_end(e, s).round() as i64, e);
        let (e, s) = if key(a, sa) > key(b, sb) {
            (a, sa)
        } else {
            (b, sb)
        };
        if free(e, s) {
            leave
                .entry(e)
                .or_default()
                .push((s - LEVEL_CLEAR_M, s + LEVEL_CLEAR_M));
        }
    }
    if leave.is_empty() {
        return false;
    }
    for (e, v) in leave {
        away[e].extend(v);
        away[e] = union(std::mem::take(&mut away[e]));
    }
    // Both samples of a contact have to go. A reference left on the
    // other band would otherwise attach to a distant surviving run.
    for (e, samples) in touches.iter_mut().enumerate() {
        samples.retain(|&(partner, s, sb)| {
            !crosses(&away[e], s, s)
                && !matches!(partner, Partner::Edge(b) if crosses(&away[b], sb, sb))
        });
    }
    true
}

/// Runs and links from the touching samples; `away` are stretches that no
/// longer belong to a place, over which no two runs of a road join.
fn link_runs(
    cx: &Ctx,
    ns: usize,
    base: usize,
    touches: &[Vec<(Partner, f64, f64)>],
    away: &[Vec<(f64, f64)>],
) -> Linked {
    // Runs: the touching samples of an edge, cut at gaps.
    let mut runs: Vec<Run> = Vec::new();
    let mut edge_runs: Vec<Vec<usize>> = vec![Vec::new(); touches.len()];
    #[allow(clippy::needless_range_loop)]
    for e in 0..touches.len() {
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
    let run_of = |e: usize, s: f64| {
        let (r, _) = nearest_run(&runs, &edge_runs[e], s)?;
        // The two directions are sampled independently. Even a projection
        // just outside a cut must not link to a run across it.
        let end = s.clamp(runs[r].smin, runs[r].smax);
        (!crosses(&away[e], s.min(end), s.max(end))).then_some(base + r)
    };

    // Links.
    let mut link_set: BTreeSet<(usize, usize)> = BTreeSet::new();
    #[allow(clippy::needless_range_loop)]
    for e in 0..touches.len() {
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
    // R-b: runs of one edge that leave and come back within
    // STRETCH_GAP_M are one stretch. Inside one component `assemble` merges
    // them; across two components they join only for a pair of roads that
    // touch each other on both sides and part for a few metres between
    // (two carriageways bulging apart) – a road, or two, leaving one place
    // for another nearby (a short road between two junctions, the one-ways
    // of a split running on into a junction) stays in both.
    let comp_of = components_of(&link_set);
    let mut back: BTreeMap<(usize, usize), Vec<(usize, usize)>> = BTreeMap::new();
    for rs in &edge_runs {
        for w in rs.windows(2) {
            let (from, to) = (runs[w[0]].smax, runs[w[1]].smin);
            if !same_stretch(&away[runs[w[0]].edge], from, to) {
                continue;
            }
            let (na, nb) = (base + w[0], base + w[1]);
            let (Some(&ca), Some(&cb)) = (comp_of.get(&na), comp_of.get(&nb)) else {
                continue;
            };
            if ca != cb {
                let pair = if ca < cb { (na, nb) } else { (nb, na) };
                back.entry((ca.min(cb), ca.max(cb))).or_default().push(pair);
            }
        }
    }
    let linked_runs = |a: usize, b: usize| link_set.contains(&(a.min(b), a.max(b)));
    let mut joins: Vec<(usize, usize)> = Vec::new();
    for pairs in back.values() {
        let bulge = pairs.iter().enumerate().any(|(i, p)| {
            pairs[i + 1..]
                .iter()
                .any(|q| linked_runs(p.0, q.0) && linked_runs(p.1, q.1))
        });
        if bulge {
            joins.extend(pairs.iter().copied());
        }
    }
    link_set.extend(joins);
    let mut links: Links = HashMap::new();
    for &(a, b) in &link_set {
        links.entry(a).or_default().push(b);
        links.entry(b).or_default().push(a);
    }
    let comp_of = components_of(&link_set);
    let mut by_comp: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for (&n, &c) in &comp_of {
        by_comp.entry(c).or_default().insert(n);
    }
    Linked {
        runs,
        edge_runs,
        links,
        base,
        comp_of,
        by_comp,
    }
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
    group_with_portals(g, surfaces, layer, &SharedPortals::default())
}

fn group_with_portals(
    g: &RoadGraph,
    surfaces: &[PlannedSurface],
    layer: impl Fn(usize) -> i8 + Sync,
    portals: &SharedPortals,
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
                let eb = &g.edges[bu];
                let special = special_a || eb.bridge || eb.tunnel || layer(bu) != 0;
                // At a fork on a slope the estimated shoulders may barely
                // overlap while the centres have already parted in height.
                // Keep the normal tolerance on both sides of that contact.
                // A structure, or a crossing with no shared end, still
                // needs separation right to the outer edge.
                let shoulder = if sh.is_some() && !special {
                    TOUCH_M.min(half(a)).min(half(bu))
                } else {
                    0.0
                };
                if half(a) + half(bu) - d > shoulder
                    && (cx.height(a, s) - cx.height(bu, sb)).abs() > LEVEL_M
                {
                    out.levels.push((bu, s, sb));
                }
                if sh == Some(false) {
                    continue; // a plain way split: not a junction
                }
                let pair = (a.min(bu) as u32, a.max(bu) as u32);
                let differ =
                    layer(a) != layer(bu) || ea.bridge != eb.bridge || ea.tunnel != eb.tunnel;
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
    let mut levels: Vec<(usize, f64, usize, f64)> = Vec::new();
    for (&a, s) in edges.iter().zip(sampled) {
        for &(p, _, _) in &s.touches {
            if let Partner::Edge(b) = p {
                linked.insert((a.min(b) as u32, a.max(b) as u32));
            }
        }
        touches[a] = s.touches;
        levels.extend(s.levels.iter().map(|&(b, sa, sb)| (a, sa, b, sb)));
        for (x, y, ap) in s.apart {
            let e = apart_map.entry((x, y)).or_insert(ap.clone());
            e.dh = e.dh.min(ap.dh);
        }
    }
    // R-a: a surface's arm touches it along its whole mouth (and an inner
    // edge along its whole length), so an arm touching all along is no arm.
    // Q-c (b): a long mouth on an arm running side by side with another
    // band ends where the bands stop touching.
    // Long mouths: (edge, at its start) -> (the surface's mouth, the
    // brought-back one); applied to open ends only, in `assemble`, so the
    // grouping still links the whole mouth.
    let mut long_mouth: HashMap<(usize, bool), (f64, f64)> = HashMap::new();
    // The stretches a surface or a hub holds: they never leave their place.
    let mut held: Vec<Vec<(f64, f64)>> = vec![Vec::new(); ne];
    let dense = |from: f64, to: f64, out: &mut Vec<(Partner, f64, f64)>, i: usize| {
        let mut s = from;
        while s < to {
            out.push((Partner::Surf(i), s, 0.0));
            s += STEP_M;
        }
        out.push((Partner::Surf(i), to, 0.0));
    };
    for (i, s) in surfaces.iter().enumerate() {
        for a in &s.arms {
            if !usable[a.edge] {
                continue;
            }
            let l = cx.len(a.edge);
            let mouth = a.mouth_m.min(l);
            if mouth > LONG_MOUTH_M {
                let along = side_by_side(&touches[a.edge], a.at_from, l);
                let to = along.max(LONG_MOUTH_M - RUN_MARGIN_M);
                if to < mouth {
                    long_mouth.insert((a.edge, a.at_from), (mouth, to));
                }
            }
            let (s0, s1) = if a.at_from {
                (0.0, mouth)
            } else {
                ((l - mouth).max(0.0), l)
            };
            held[a.edge].push((s0, s1));
            dense(s0, s1, &mut touches[a.edge], i);
        }
        for &e in &s.inner {
            if usable[e] {
                held[e].push((0.0, cx.len(e)));
                dense(0.0, cx.len(e), &mut touches[e], i);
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
                held[e].push((0.0, 0.0));
                touches[e].push((Partner::Hub(v), 0.0, 0.0));
            }
            if ed.to.0 as usize == v {
                held[e].push((cx.len(e), cx.len(e)));
                touches[e].push((Partner::Hub(v), cx.len(e), 0.0));
            }
        }
    }

    let base = ns + nv;
    // Stretches (from, to) that left their place for its other level.
    let mut away: Vec<Vec<(f64, f64)>> = vec![Vec::new(); ne];
    let mut round = 0;
    let (runs, links, by_comp) = loop {
        let l = link_runs(&cx, ns, base, &touches, &away);
        round += 1;
        if round > LEVEL_ROUNDS || !part_levels(&cx, &l, &levels, &held, &mut touches, &mut away) {
            break (l.runs, l.links, l.by_comp);
        }
    };
    // A place has at least two real members (runs or surfaces).
    let comps: Vec<BTreeSet<usize>> = by_comp
        .into_values()
        .filter(|comp| comp.iter().filter(|&&n| n < ns || n >= base).count() >= 2)
        .collect();

    let env = Env {
        cx: &cx,
        surfaces,
        adj: &adj,
        deg: &deg,
        runs: &runs,
        links: &links,
        ns,
        base,
        long_mouth: &long_mouth,
        away: &away,
    };
    let done: Vec<(Vec<Place>, Vec<Apart>)> =
        par::map(&comps, par::threads(), |c| env.settle(c.clone()));
    let mut out = Places::default();
    for (places, cuts) in done {
        for p in places {
            if !portals.is_empty()
                && let Some(pair) = portal::separate(&cx, &adj, &p, portals, &touches)
                && apart_map.get(&pair).is_some_and(|a| a.why == Why::Height)
            {
                // Both roads touch only here. Keep the existing sample
                // explaining their height separation in the report.
                linked.remove(&pair);
            } else {
                out.places.push(p);
            }
        }
        out.apart.extend(cuts);
    }
    let mut apart_list: Vec<Apart> = apart_map
        .into_iter()
        .filter(|(k, _)| !linked.contains(k))
        .map(|(_, v)| v)
        .collect();
    apart_list.append(&mut out.apart);
    out.apart = apart_list;
    out.long_mouths = out.places.iter().map(|p| p.long_mouths).sum();
    out.levels = away.iter().map(Vec::len).sum();
    out.stretch_cuts = out.places.iter().filter(|p| p.stretch_cut).count();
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
    long_mouth: &'a HashMap<(usize, bool), (f64, f64)>,
    away: &'a [Vec<(f64, f64)>],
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
                    // Q10 (a): a long side-by-side stretch has no through
                    // road to cut at: cut it every STRETCH_CUT_M at most.
                    if place.extent_m > MAX_EXTENT_M
                        && let Some((mut parts, cuts)) = self.cut_stretch(&place)
                    {
                        if let Some(first) = parts.first_mut() {
                            first.long_mouths = place.long_mouths;
                        }
                        places.extend(parts);
                        apart.extend(cuts);
                        continue;
                    }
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

    /// The place of a set of nodes: the runs of each edge merged where they
    /// come back within [`STRETCH_GAP_M`] (R-b: one stretch, the strip
    /// between them in the place), arms only at the stretches' open ends.
    fn assemble(&self, set: &BTreeSet<usize>, cut: bool) -> Place {
        let cx = self.cx;
        let mut surf = Vec::new();
        let mut by_edge: BTreeMap<usize, Vec<(f64, f64, bool)>> = BTreeMap::new();
        for &n in set {
            if n < self.ns {
                surf.push(n as u32);
            } else if n >= self.base {
                let r = &self.runs[n - self.base];
                by_edge
                    .entry(r.edge)
                    .or_default()
                    .push((r.smin, r.smax, r.inner));
            }
        }
        let edges_in: HashSet<usize> = by_edge.keys().copied().collect();
        let mut members = Vec::new();
        let mut long_mouths = 0;
        for (e, mut rs) in by_edge {
            rs.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut merged: Vec<(f64, f64, bool)> = Vec::new();
            for (a, b, inner) in rs {
                match merged.last_mut() {
                    Some(m) if same_stretch(&self.away[e], m.1, a) => {
                        m.1 = m.1.max(b);
                        m.2 = true; // the strip between is in the place
                    }
                    _ => merged.push((a, b, inner)),
                }
            }
            let l = cx.len(e);
            let ed = &cx.g.edges[e];
            for (mut smin, mut smax, whole) in merged {
                let covered = [smin <= STEP_M / 2.0, smax >= l - STEP_M / 2.0];
                let open = [ed.from.0 as usize, ed.to.0 as usize]
                    .iter()
                    .zip(covered)
                    .map(|(&v, c)| {
                        !c || (self.deg[v] == 2
                            && self.adj[v]
                                .iter()
                                .any(|&o| o != e && !edges_in.contains(&o)))
                    })
                    .collect::<Vec<_>>();
                // Q-c (b): an arm leaving the place through a long mouth
                // where its carriageways run side by side hands over where
                // the bands stop touching (+ the run's margin), not at the
                // surface's mouth.
                let at_mouth = |end: f64, mouth: f64| (end - mouth).abs() <= STEP_M + 0.01;
                if open[1]
                    && covered[0]
                    && let Some(&(full, short)) = self.long_mouth.get(&(e, true))
                    && at_mouth(smax, full)
                {
                    smax = short;
                    long_mouths += 1;
                }
                if open[0]
                    && covered[1]
                    && let Some(&(full, short)) = self.long_mouth.get(&(e, false))
                    && at_mouth(smin, l - full)
                {
                    smin = l - short;
                    long_mouths += 1;
                }
                members.push(Member {
                    edge: e as u32,
                    s0: (smin - RUN_MARGIN_M).max(0.0),
                    s1: (smax + RUN_MARGIN_M).min(l),
                    inner: whole && smin <= 1.0 && smax >= l - 1.0,
                    open: [open[0], open[1]],
                });
            }
        }
        let mut p = self.place_of(members, surf, cut);
        p.long_mouths = long_mouths;
        p
    }

    /// A place of `members` and `surfaces`: its arms (the open ends), box
    /// and centre.
    pub(crate) fn place_of(
        &self,
        mut members: Vec<Member>,
        surfaces: Vec<u32>,
        cut: bool,
    ) -> Place {
        let cx = self.cx;
        let mut lo = [f64::MAX; 2];
        let mut hi = [f64::MIN; 2];
        let mut grow = |p: P2| {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        };
        for &s in &surfaces {
            for p in &self.surfaces[s as usize].outline {
                grow(*p);
            }
        }
        let mut arms = 0;
        for m in &members {
            let e = m.edge as usize;
            arms += m.open.iter().filter(|&&o| o).count();
            grow(cx.pos(e, m.s0));
            grow(cx.pos(e, m.s1));
            for (k, p) in cx.g.edges[e].points.iter().enumerate() {
                if cx.cum[e][k] > m.s0 && cx.cum[e][k] < m.s1 {
                    grow(*p);
                }
            }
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
            surfaces,
            arms,
            extent_m: extent,
            centre,
            cut,
            oversize: false,
            stretch_cut: false,
            long_mouths: 0,
        }
    }
}

/// The connected components of the links: node -> component number (the
/// smallest node of the component).
fn components_of(link_set: &BTreeSet<(usize, usize)>) -> BTreeMap<usize, usize> {
    let mut parent: BTreeMap<usize, usize> = BTreeMap::new();
    fn root(p: &mut BTreeMap<usize, usize>, x: usize) -> usize {
        let mut r = x;
        while let Some(&q) = p.get(&r) {
            if q == r {
                break;
            }
            r = q;
        }
        let mut y = x;
        while y != r {
            let q = p[&y];
            p.insert(y, r);
            y = q;
        }
        r
    }
    for &(a, b) in link_set {
        parent.entry(a).or_insert(a);
        parent.entry(b).or_insert(b);
        let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
        if ra != rb {
            parent.insert(ra.max(rb), ra.min(rb));
        }
    }
    let nodes: Vec<usize> = parent.keys().copied().collect();
    nodes
        .into_iter()
        .map(|n| (n, root(&mut parent, n)))
        .collect()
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

mod outline;
mod portal;
mod solve;
mod stretch;

pub use outline::{Mouth, OutlineChecks, PlaceOutline, Ring, SideDress, Tag, outline, outline_all};
pub use solve::{SolveStats, solve, solve_all, solve_all_by_blocks, solve_summary};

/// Every edge's dress from the package's strips (the first strip of each
/// edge; the class default where it has none).
pub fn edge_dress(pkg: &ocw_world::WorldPackage, g: &RoadGraph) -> Vec<SideDress> {
    let mut d: Vec<Option<SideDress>> = vec![None; g.edges.len()];
    for (key, strips) in crate::package::road_strips(g, f64::from(pkg.tile_size_m)) {
        let Some(tile) = pkg.tiles.get(&key) else {
            continue;
        };
        for (road, (ei, _)) in tile.roads.iter().zip(strips) {
            if d[ei].is_none() {
                d[ei] = Some(SideDress {
                    sidewalk_m: road.dress.sidewalk_m,
                    kerb_m: road.dress.kerb_m,
                });
            }
        }
    }
    d.into_iter()
        .enumerate()
        .map(|(e, x)| {
            x.unwrap_or_else(|| {
                let r = ocw_world::RoadDress::of_class(g.edges[e].class, g.edges[e].width_m as f32);
                SideDress {
                    sidewalk_m: r.sidewalk_m,
                    kerb_m: r.kerb_m,
                }
            })
        })
        .collect()
}

/// Every edge's dress as [`edge_dress`] reads it from the strips, made
/// from the OSM dress of each edge (`dress::edge_dresses`, what
/// `dress::apply_road_dress` gives its strips) without any tile: the
/// roads pass of a region (spec 4.7.3 Q7 (C)) solves the places before a
/// piece has tiles. Tunnels have no strips: the class default.
pub fn side_dress(g: &RoadGraph, edges: &[Option<ocw_world::RoadDress>]) -> Vec<SideDress> {
    g.edges
        .iter()
        .enumerate()
        .map(|(e, edge)| {
            let r = edges
                .get(e)
                .and_then(Option::as_ref)
                .filter(|_| !edge.tunnel)
                .cloned()
                .unwrap_or_else(|| ocw_world::RoadDress::of_class(edge.class, edge.width_m as f32));
            SideDress {
                sidewalk_m: r.sidewalk_m,
                kerb_m: r.kerb_m,
            }
        })
        .collect()
}

/// The places of a package (spec 4.8.10 W2c (2b-3)) for its junction
/// rules `index` (section `JNCT`, made for its graph): the plan's
/// surfaces, the grouping, the outlines and the solved surfaces – the
/// records to store in `index.places` – with the report's lines.
pub fn places_of(
    pkg: &ocw_world::WorldPackage,
    index: std::sync::Arc<ocw_world::junction::section::JunctionIndex>,
) -> (Vec<ocw_world::junction::place::StoredPlace>, Vec<String>) {
    let Some(g) = pkg.graph.as_ref() else {
        return (Vec::new(), Vec::new());
    };
    places_of_graph(g, index, &edge_dress(pkg, g))
}

/// [`places_of`] on a graph with every edge's dress given ([`side_dress`]):
/// no tiles needed (the roads pass, spec 4.7.3 Q7 (C)).
pub fn places_of_graph(
    g: &RoadGraph,
    index: std::sync::Arc<ocw_world::junction::section::JunctionIndex>,
    dress: &[SideDress],
) -> (Vec<ocw_world::junction::place::StoredPlace>, Vec<String>) {
    places_of_graph_in_blocks(g, index, dress, Some(ocw_world::junction::PASS_BLOCK_M))
}

/// [`places_of_graph`] block by block (`block_m` metres a side): the
/// junction set forgets its patches after each block (spec 4.7 *The roads
/// pass keeps no junction meshes*); `None` keeps every patch (the way
/// before; the same places).
pub fn places_of_graph_in_blocks(
    g: &RoadGraph,
    index: std::sync::Arc<ocw_world::junction::section::JunctionIndex>,
    dress: &[SideDress],
    block_m: Option<f64>,
) -> (Vec<ocw_world::junction::place::StoredPlace>, Vec<String>) {
    places_with_portals(g, index, dress, block_m, &SharedPortals::default())
}

/// As [`places_of_graph_in_blocks`], with the common tunnel portals
/// identified by the height plan of this graph.
pub fn places_with_portals(
    g: &RoadGraph,
    index: std::sync::Arc<ocw_world::junction::section::JunctionIndex>,
    dress: &[SideDress],
    block_m: Option<f64>,
    portals: &SharedPortals,
) -> (Vec<ocw_world::junction::place::StoredPlace>, Vec<String>) {
    let t = std::time::Instant::now();
    let mut js = ocw_world::junction::JunctionSet::with_index(g, Some(index));
    let plan = match block_m {
        Some(b) => ocw_world::junction::plan::SurfacePlan::of_by_blocks(g, &mut js, b),
        None => ocw_world::junction::plan::SurfacePlan::of(g, &js),
    };
    let t_plan = t.elapsed().as_secs_f64();
    let t = std::time::Instant::now();
    let p = group_with_portals(g, &plan.surfaces, |_| 0, portals);
    let t_group = t.elapsed().as_secs_f64();
    let t = std::time::Instant::now();
    let outlines = outline_all(g, &plan.surfaces, &p.places, &|e| dress[e]);
    let t_outline = t.elapsed().as_secs_f64();
    let t = std::time::Instant::now();
    let solved = match block_m {
        Some(b) => solve_all_by_blocks(g, &mut js, &plan.surfaces, &p.places, &outlines, b),
        None => solve_all(g, &js, &plan.surfaces, &p.places, &outlines),
    };
    let t_solve = t.elapsed().as_secs_f64();
    let mut lines = vec![format!(
        "places (4.8.10 W2c (2b-3)): {} places; plan {t_plan:.1} s, grouping {t_group:.1} s, outlines {t_outline:.1} s",
        p.places.len()
    )];
    lines.extend(solve_summary(&solved, t_solve));
    (solved.into_iter().map(|x| x.0).collect(), lines)
}

#[cfg(test)]
mod tests;
