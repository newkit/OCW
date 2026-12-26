//! Passages: where a road, track or path passes under another road
//! (decision 2026-12-23, spec 4.8.6 *Rule: a way under a road stays open*).
//! Pure, wasm-safe, shared by the renderer (the opening under the upper
//! road: no wall, verge or terrain in it, a deck over it, walls beside it)
//! and the world builder's check.
//!
//! [`LowerWays`] is the carriageways of the road graph's edges near a
//! place as straight pieces with their heights – every edge whose road is
//! drawn on the ground or a bridge, the open stretches of the tunnels
//! included ([`crate::tunnels::TunnelSections`]; a bored tunnel, a box and
//! a gallery have a roof of their own). A point of an upper road lies
//! **over a passage** where a lower way's clear width – its carriageway
//! and [`SIDE_M`] each side – is [`MIN_GAP_M`] or more below it
//! ([`LowerWays::under`]). Whether the two ways are tagged (`tunnel`,
//! `bridge`, `layer`) or not does not matter: the heights decide. Roads
//! lying on each other with less between them are no passage (4.8.6 Q2).
//!
//! [`passages`] finds the stretches of the lower ways under an upper road:
//! the axis there, for the walls beside the opening, the cut in the
//! terrain and the check's clear profile.

use std::collections::HashMap;

use crate::graph::{Edge, EdgesOf, RoadClass, RoadGraph};
use crate::junction::slots::EdgesAt;
use crate::package::TileKey;
use crate::tunnels::{SectionKind, TunnelSections};

/// An upper road this far or more above a lower way's surface passes over
/// it (m): a rider fits under it. Less: the roads lie on each other.
pub const MIN_GAP_M: f64 = 2.2;
/// The opening is this much wider than the lower carriageway on each side
/// (m): its walls stand there.
pub const SIDE_M: f64 = 0.5;
/// The deck over a passage is at most this thick (m) …
pub const DECK_M: f64 = 0.7;
/// … and at least this, however low the passage is (m).
pub const DECK_MIN_M: f64 = 0.25;
/// The axis of a passage is sampled this far apart at most (m).
pub const STEP_M: f64 = 0.5;
/// The opening is kept clear this far before and behind the upper road
/// (m): the cutting's slope does not reach into its mouth.
pub const APPROACH_M: f64 = 6.0;
/// Two stretches under upper roads this near are one passage (m; the two
/// carriageways of a road).
const JOIN_M: f64 = 6.0;
/// Two roads that meet at a junction this near (m along both together) and
/// overlap all the way to it are arms of one fork, not a way passing under
/// another, however far one has dropped.
const FORK_M: f64 = 120.0;
/// Two legs of one way on the open ground this near along it (m) are a
/// serpentine whose legs lie over each other at the turn, no passage (a
/// path climbing 2.2 m in one turn).
const TURN_M: f64 = 40.0;
/// Pieces of the lower ways are at most this long (m; as the profiles).
const PIECE_M: f64 = 5.0;
/// Grid cell of the index (m).
const CELL_M: f64 = 8.0;

/// The headroom a way of `class` needs (m; spec 4.8.10 Q8 (c), without the
/// `maxheight` tag).
pub fn headroom_m(class: RoadClass) -> f64 {
    match class {
        RoadClass::Track => 3.0,
        RoadClass::Cycleway | RoadClass::Path => 2.5,
        _ => 4.5,
    }
}

/// The thickness of the deck over a passage `gap` metres below the upper
/// road's surface that needs `headroom` (m).
pub fn deck_m(gap: f64, headroom: f64) -> f64 {
    (gap - headroom).clamp(DECK_MIN_M, DECK_M)
}

/// A straight piece of a lower way's carriageway.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Piece {
    edge: u32,
    a: [f64; 3],
    b: [f64; 3],
    half: f64,
    headroom: f64,
    /// Whether the way goes on beyond `a` / `b` (its clear width goes
    /// round the joint).
    on: [bool; 2],
    /// Whether it runs under a roof of its own (a bored tunnel, a box, a
    /// gallery).
    roofed: bool,
}

/// A lower way under a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Under {
    pub edge: u32,
    /// The lower way's surface there (m).
    pub y: f64,
    /// The point's height above it (m).
    pub gap: f64,
    /// The headroom the lower way needs (m).
    pub headroom: f64,
    /// Distance from the lower way's axis (m).
    pub lateral: f64,
    /// Whether the way has a roof of its own there.
    pub roofed: bool,
}

impl Under {
    /// The thickness of the deck over it here (m).
    pub fn deck_m(&self) -> f64 {
        deck_m(self.gap, self.headroom)
    }
}

/// Which edges reach into each tile (tunnels too) and which meet at each
/// vertex of a road graph: made once per graph.
#[derive(Debug, Clone, Default)]
pub struct PassageIndex {
    tiles: HashMap<TileKey, Vec<u32>>,
    adjacency: EdgesAt,
    size: f64,
}

/// A road's verge ends before a way this much lower or more beside it (m).
const STEP_DOWN_M: f64 = 0.15;

/// An edge reaches a tile from this far outside it (m): the ways under a
/// road at the tile's border.
const TILE_REACH_M: f64 = 40.0;

impl PassageIndex {
    pub fn new(g: &RoadGraph, size: f64) -> Self {
        let mut tiles: HashMap<TileKey, Vec<u32>> = HashMap::new();
        for (ei, e) in g.edges.iter().enumerate() {
            let mut keys = std::collections::BTreeSet::new();
            for w in e.points.windows(2) {
                let lo = [w[0][0].min(w[1][0]), w[0][1].min(w[1][1])].map(|v| v - TILE_REACH_M);
                let hi = [w[0][0].max(w[1][0]), w[0][1].max(w[1][1])].map(|v| v + TILE_REACH_M);
                let (a, b) = (TileKey::containing(lo, size), TileKey::containing(hi, size));
                for x in a.x..=b.x {
                    keys.extend((a.z..=b.z).map(|z| TileKey { x, z }));
                }
            }
            for k in keys {
                tiles.entry(k).or_default().push(ei as u32);
            }
        }
        Self {
            tiles,
            adjacency: EdgesAt::new(g, |_| true),
            size,
        }
    }

    /// The edges near tile `key`, tunnels too.
    pub fn edges(&self, key: TileKey) -> &[u32] {
        self.tiles.get(&key).map_or(&[], Vec::as_slice)
    }

    /// The ways with a point in the box `lo` – `hi`.
    pub fn ways_in(
        &self,
        g: &RoadGraph,
        tunnels: Option<&TunnelSections>,
        lo: [f64; 2],
        hi: [f64; 2],
    ) -> LowerWays {
        let (a, b) = (
            TileKey::containing(lo, self.size),
            TileKey::containing(hi, self.size),
        );
        let edges: std::collections::BTreeSet<u32> = (a.x..=b.x)
            .flat_map(|x| (a.z..=b.z).map(move |z| TileKey { x, z }))
            .flat_map(|k| self.edges(k).iter().copied())
            .collect();
        LowerWays::new(g, &self.adjacency, tunnels, Stretches::All, edges, lo, hi)
    }

    /// The ways near tile `key` and their passages there (the axis with a
    /// point in the tile or within reach of it).
    pub fn of_tile(
        &self,
        g: &RoadGraph,
        tunnels: Option<&TunnelSections>,
        which: Stretches,
        key: TileKey,
    ) -> (LowerWays, Vec<Passage>) {
        let Some(edges) = self.tiles.get(&key) else {
            return Default::default();
        };
        of_tile(
            g,
            &self.adjacency,
            tunnels,
            which,
            edges,
            reach_box(key, self.size),
        )
    }
}

/// The box (x, z) of tile `key` with [`TILE_REACH_M`] round it.
fn reach_box(key: TileKey, size: f64) -> [[f64; 2]; 2] {
    let o = key.origin(size);
    [
        o.map(|v| v - TILE_REACH_M),
        o.map(|v| v + size + TILE_REACH_M),
    ]
}

fn of_tile(
    g: &RoadGraph,
    adj: &(impl EdgesOf + ?Sized),
    tunnels: Option<&TunnelSections>,
    which: Stretches,
    edges: &[u32],
    [lo, hi]: [[f64; 2]; 2],
) -> (LowerWays, Vec<Passage>) {
    let ways = LowerWays::new(g, adj, tunnels, which, edges.iter().copied(), lo, hi);
    let mut ps = passages(g, adj, tunnels, which, edges.iter().copied(), &ways);
    ps.retain(|p| {
        (which == Stretches::All || !p.fork)
            && p.axis
                .iter()
                .any(|a| (0..2).all(|k| (lo[k]..=hi[k]).contains(&a.p[k])))
    });
    (ways, ps)
}

/// [`PassageIndex::of_tile`] for one tile of a graph without its index
/// (the light's geometry): one look over the edges.
pub fn tile_passages(
    g: &RoadGraph,
    tunnels: Option<&TunnelSections>,
    which: Stretches,
    key: TileKey,
    size: f64,
) -> (LowerWays, Vec<Passage>) {
    let around = reach_box(key, size);
    let within = |e: &Edge, m: f64| {
        e.points.windows(2).any(|w| {
            (0..2).all(|k| {
                w[0][k].min(w[1][k]) <= around[1][k] + m && w[0][k].max(w[1][k]) >= around[0][k] - m
            })
        })
    };
    let mut edges = Vec::new();
    // The roads round the tile too: whether two are arms of one fork.
    let mut adj: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, e) in g.edges.iter().enumerate() {
        if !within(e, FORK_M) {
            continue;
        }
        if within(e, 0.0) {
            edges.push(i as u32);
        }
        let (a, b) = (e.from.0 as usize, e.to.0 as usize);
        adj.entry(a).or_default().push(i);
        if b != a {
            adj.entry(b).or_default().push(i);
        }
    }
    of_tile(g, &adj, tunnels, which, &edges, around)
}

/// The carriageways other roads may pass over (see the module).
#[derive(Debug, Clone, Default)]
pub struct LowerWays {
    pieces: Vec<Piece>,
    cells: HashMap<(i32, i32), Vec<u32>>,
}

fn cell(v: f64) -> i32 {
    (v / CELL_M).floor() as i32
}

/// Which stretches of the tunnels count as lower ways.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stretches {
    /// Those in the open: the upper road needs an opening of its own.
    #[default]
    Open,
    /// Those under a roof too (the check: nothing stands in a tunnel under
    /// a road either).
    All,
}

/// The stretches (from, to m) of `e` whose road is a surface in the open
/// (all of it but a tunnel's roofed sections), or all of it; with whether
/// they have a roof.
fn stretches(
    e: &Edge,
    tunnels: Option<&TunnelSections>,
    which: Stretches,
) -> Vec<(f64, f64, bool)> {
    if !e.tunnel {
        return vec![(0.0, e.length_m(), false)];
    }
    match tunnels.and_then(|t| t.edges.get(&e.id.0)) {
        Some(l) => l
            .iter()
            .map(|s| (s.from, s.to, s.kind != SectionKind::Open))
            .filter(|s| which == Stretches::All || !s.2)
            .collect(),
        None if which == Stretches::All => vec![(0.0, e.length_m(), true)],
        None => Vec::new(),
    }
}

/// The stretches a passage may run along: a tunnel's sections as one.
fn runs_along(e: &Edge, tunnels: Option<&TunnelSections>, which: Stretches) -> Vec<(f64, f64)> {
    if which == Stretches::All {
        return vec![(0.0, e.length_m())];
    }
    stretches(e, tunnels, which)
        .into_iter()
        .map(|s| (s.0, s.1))
        .collect()
}

/// The length of `d` (m). `hypot` guards against overflows no road has,
/// and in the browser it is a slow software one: with the lanes of the
/// field stands a quarter of a tile's building (2026-12-26).
fn len(d: [f64; 2]) -> f64 {
    (d[0] * d[0] + d[1] * d[1]).sqrt()
}

impl LowerWays {
    /// The ways of `edges` of `g` with a point in the box `lo` – `hi`.
    /// `adj`: the edges at each vertex ([`RoadGraph::adjacency`]).
    pub fn new(
        g: &RoadGraph,
        adj: &(impl EdgesOf + ?Sized),
        tunnels: Option<&TunnelSections>,
        which: Stretches,
        edges: impl IntoIterator<Item = u32>,
        lo: [f64; 2],
        hi: [f64; 2],
    ) -> Self {
        let mut out = Self::default();
        for ei in edges {
            let Some(e) = g.edges.get(ei as usize) else {
                continue;
            };
            if e.points.len() < 2 || e.profile.is_empty() {
                continue;
            }
            let whole = e.length_m();
            let goes_on =
                [e.from, e.to].map(|v| adj.at(v.0 as usize).iter().any(|&o| o != ei as usize));
            for (from, to, roofed) in stretches(e, tunnels, which) {
                let mut s0 = 0.0;
                for w in e.points.windows(2) {
                    let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
                    let l = len(d);
                    let (t0, t1) = ((from - s0).max(0.0), (to - s0).min(l));
                    let near = (0..2)
                        .all(|k| w[0][k].min(w[1][k]) <= hi[k] && w[0][k].max(w[1][k]) >= lo[k]);
                    if near && l > 1e-6 && t1 - t0 > 1e-6 {
                        let at = |t: f64| {
                            [
                                w[0][0] + d[0] * t / l,
                                e.height_at(s0 + t).unwrap_or(0.0),
                                w[0][1] + d[1] * t / l,
                            ]
                        };
                        let n = ((t1 - t0) / PIECE_M).ceil().max(1.0) as usize;
                        for k in 0..n {
                            let q0 = t0 + (t1 - t0) * k as f64 / n as f64;
                            let q1 = t0 + (t1 - t0) * (k + 1) as f64 / n as f64;
                            out.push(Piece {
                                edge: ei,
                                a: at(q0),
                                b: at(q1),
                                half: e.width_m / 2.0,
                                headroom: headroom_m(e.class),
                                on: [
                                    s0 + q0 > 1e-3 || goes_on[0],
                                    s0 + q1 < whole - 1e-3 || goes_on[1],
                                ],
                                roofed,
                            });
                        }
                    }
                    s0 += l;
                }
            }
        }
        out
    }

    fn push(&mut self, p: Piece) {
        let r = p.half + SIDE_M;
        let id = self.pieces.len() as u32;
        for x in cell(p.a[0].min(p.b[0]) - r)..=cell(p.a[0].max(p.b[0]) + r) {
            for z in cell(p.a[2].min(p.b[2]) - r)..=cell(p.a[2].max(p.b[2]) + r) {
                self.cells.entry((x, z)).or_default().push(id);
            }
        }
        self.pieces.push(p);
    }

    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// Whether any piece in the cells `e` runs through lies high enough
    /// above it to pass over (a quick no for most edges).
    fn may_cover(&self, e: &Edge) -> bool {
        let r = e.width_m / 2.0;
        let mut s = 0.0;
        e.points.windows(2).any(|w| {
            let l = len([w[1][0] - w[0][0], w[1][1] - w[0][1]]);
            let from = s;
            s += l;
            // The highest piece in the cells the segment runs through: none
            // for most segments, whose heights nobody needs then.
            let mut top = f64::NEG_INFINITY;
            for x in cell(w[0][0].min(w[1][0]) - r)..=cell(w[0][0].max(w[1][0]) + r) {
                for z in cell(w[0][1].min(w[1][1]) - r)..=cell(w[0][1].max(w[1][1]) + r) {
                    for &i in self.cells.get(&(x, z)).into_iter().flatten() {
                        let p = &self.pieces[i as usize];
                        top = top.max(p.a[1]).max(p.b[1]);
                    }
                }
            }
            if top == f64::NEG_INFINITY {
                return false;
            }
            // The lowest road height along the segment.
            let n = (l / crate::graph::PROFILE_STEP_M).ceil() as usize + 1;
            let low = (0..=n)
                .filter_map(|k| e.height_at(from + l * k as f64 / n as f64))
                .fold(f64::INFINITY, f64::min);
            top >= low + MIN_GAP_M
        })
    }

    /// Every way whose carriageway, widened by `side`, covers `p`: (its
    /// piece, its height there, the distance from its axis).
    fn at(&self, p: [f64; 2], side: f64) -> impl Iterator<Item = (&Piece, f64, f64)> + '_ {
        self.cells
            .get(&(cell(p[0]), cell(p[1])))
            .into_iter()
            .flatten()
            .filter_map(move |&i| {
                let w = &self.pieces[i as usize];
                let d = [w.b[0] - w.a[0], w.b[2] - w.a[2]];
                let l = len(d);
                let q = [p[0] - w.a[0], p[1] - w.a[2]];
                let s = (q[0] * d[0] + q[1] * d[1]) / l;
                if (s < 0.0 && !w.on[0]) || (s > l && !w.on[1]) {
                    return None;
                }
                let t = (s / l).clamp(0.0, 1.0);
                let lat = len([q[0] - d[0] * t, q[1] - d[1] * t]);
                (lat <= w.half + side).then(|| (w, w.a[1] + (w.b[1] - w.a[1]) * t, lat))
            })
    }

    /// The lowest other road whose carriageway, widened by `side`, lies over
    /// `p`, [`MIN_GAP_M`] or more above `y`.
    pub fn over(&self, p: [f64; 2], y: f64, side: f64) -> Option<f64> {
        self.at(p, side)
            .map(|(_, h, _)| h)
            .filter(|h| h - y >= MIN_GAP_M)
            .min_by(f64::total_cmp)
    }

    /// Whether another road's carriageway, widened by `side`, lies over `p`
    /// between `low` and [`MIN_GAP_M`] above `y`: the two roads lie on each
    /// other there, nothing can pass between them (4.8.6 Q2).
    pub fn on_it(&self, p: [f64; 2], y: f64, low: f64, side: f64) -> bool {
        self.at(p, side)
            .any(|(_, h, _)| (low..MIN_GAP_M).contains(&(h - y)))
    }

    /// The way passing under a point at `p`, `y` m high: the highest whose
    /// clear width covers it [`MIN_GAP_M`] or more below.
    pub fn under(&self, p: [f64; 2], y: f64) -> Option<Under> {
        self.under_within(p, y, SIDE_M)
    }

    /// [`Self::under`] with `side` metres beside the carriageway.
    pub fn under_within(&self, p: [f64; 2], y: f64, side: f64) -> Option<Under> {
        self.under_where(p, y, side, &|_| true)
    }

    /// [`Self::under_within`] among the edges `of`.
    pub fn under_where(
        &self,
        p: [f64; 2],
        y: f64,
        side: f64,
        of: &dyn Fn(u32) -> bool,
    ) -> Option<Under> {
        self.at(p, side)
            .filter(|(w, h, _)| y - h >= MIN_GAP_M && of(w.edge))
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.2.total_cmp(&a.2)))
            .map(|(w, h, lateral)| Under {
                edge: w.edge,
                y: h,
                gap: y - h,
                headroom: w.headroom,
                lateral,
                roofed: w.roofed,
            })
    }

    /// Whether a way of `of` runs at `p`, its carriageway widened by `side`,
    /// with its clear profile – from its surface to its headroom – between
    /// the heights `lo` and `hi`: a block standing there from `lo` to `hi`
    /// stands in it, also with its foot on the ground above the way.
    pub fn stands_in(
        &self,
        p: [f64; 2],
        (lo, hi): (f64, f64),
        side: f64,
        of: &dyn Fn(u32) -> bool,
    ) -> bool {
        self.at(p, side)
            .any(|(w, h, _)| h < hi && h + w.headroom > lo && of(w.edge))
    }

    /// Whether the carriageway of a way of `of` lies at `p`, [`STEP_DOWN_M`]
    /// to [`MIN_GAP_M`] under the height `y`: a verge from there has no
    /// business over it.
    pub fn just_under(&self, p: [f64; 2], y: f64, of: &dyn Fn(u32) -> bool) -> bool {
        self.at(p, 0.05)
            .any(|(w, h, _)| (STEP_DOWN_M..MIN_GAP_M).contains(&(y - h)) && of(w.edge))
    }

    /// Whether another way than `edge` runs at `p` within 1 m of the
    /// height `y`, its carriageway there (a sidewalk or a second road in
    /// the same opening): no wall stands there.
    pub fn beside(&self, p: [f64; 2], y: f64, edge: u32) -> bool {
        self.at(p, 0.1)
            .any(|(w, h, _)| w.edge != edge && (h - y).abs() < 1.0)
    }
}

/// A point of a passage's axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisPoint {
    /// Distance along the edge (m).
    pub s: f64,
    pub p: [f64; 2],
    /// The lower way's surface (m).
    pub y: f64,
    /// Unit direction (x, z); right = (−z, x).
    pub dir: [f64; 2],
    /// Whether an upper road lies over the way here (else its approach).
    pub covered: bool,
    /// Whether the way has a roof of its own here ([`Stretches::All`]).
    pub roofed: bool,
}

impl AxisPoint {
    /// The point `l` metres right of the axis.
    pub fn at(&self, l: f64) -> [f64; 2] {
        [self.p[0] - self.dir[1] * l, self.p[1] + self.dir[0] * l]
    }
}

impl Passage {
    /// Whether `p` lies beside its axis, in its clear width.
    pub fn covers(&self, p: [f64; 2]) -> bool {
        let r = self.half + SIDE_M + STEP_M;
        self.axis
            .iter()
            .any(|a| (a.p[0] - p[0]).hypot(a.p[1] - p[1]) <= r)
    }
}

/// A stretch of a lower way under an upper road, with its approaches.
#[derive(Debug, Clone, PartialEq)]
pub struct Passage {
    /// The lower way's edge.
    pub edge: u32,
    /// Half its carriageway (m).
    pub half: f64,
    /// The headroom it needs (m).
    pub headroom: f64,
    /// The edges passing over it.
    pub over: Vec<u32>,
    /// The lowest surface of theirs over it (m).
    pub over_y: f64,
    /// The two are arms of one fork ([`FORK_M`]) that lie over each other:
    /// a fault of their heights, no passage – no opening is drawn.
    pub fork: bool,
    /// Its axis every [`STEP_M`] or less, the approaches included.
    pub axis: Vec<AxisPoint>,
}

/// The passages of the lower ways `edges` of `g` (each once): every
/// stretch of their open road (`which`) over which a
/// carriageway of `upper` lies [`MIN_GAP_M`] or more higher, with
/// [`APPROACH_M`] before and behind it – carried on over the edge's end
/// into the edges that continue it.
pub fn passages(
    g: &RoadGraph,
    adj: &(impl EdgesOf + ?Sized),
    tunnels: Option<&TunnelSections>,
    which: Stretches,
    edges: impl IntoIterator<Item = u32>,
    upper: &LowerWays,
) -> Vec<Passage> {
    let mut out: Vec<Passage> = Vec::new();
    // Approaches carried on past an edge's end: (edge, from its start?,
    // metres, the roads over).
    let mut on: Vec<(u32, bool, f64, Over)> = Vec::new();
    for ei in edges {
        let Some(e) = g.edges.get(ei as usize) else {
            continue;
        };
        if e.points.len() < 2 || e.profile.is_empty() {
            continue;
        }
        let len = e.length_m();
        for (from, to) in runs_along(e, tunnels, which) {
            for (a, b, mut over) in covered_runs(e, from, to, upper) {
                over.2 = over.0.iter().all(|&u| forks(g, adj, ei, (a + b) / 2.0, u));
                let (a0, b0) = ((a - APPROACH_M).max(from), (b + APPROACH_M).min(to));
                for (short, v, end) in [
                    (APPROACH_M - (a - a0), e.from, a0 <= 1e-3),
                    (APPROACH_M - (b0 - b), e.to, b0 >= len - 1e-3),
                ] {
                    if end && short > 0.1 && !over.2 {
                        for &o in adj.at(v.0 as usize).iter().filter(|&&o| o != ei as usize) {
                            let at_from = g.edges[o].from == v;
                            on.push((o as u32, at_from, short, over.clone()));
                        }
                    }
                }
                out.push(passage(e, ei, tunnels, (a0, b0), (a, b), over));
            }
        }
    }
    for (ei, at_from, short, over) in on {
        let e = &g.edges[ei as usize];
        if e.points.len() < 2 || e.profile.is_empty() {
            continue;
        }
        let len = e.length_m();
        let (a, b) = if at_from {
            (0.0, short.min(len))
        } else {
            ((len - short).max(0.0), len)
        };
        for (from, to) in runs_along(e, tunnels, which) {
            let (a, b) = (a.max(from), b.min(to));
            if b - a > 0.1 {
                let none = (f64::MAX, f64::MIN);
                out.push(passage(e, ei, tunnels, (a, b), none, over.clone()));
            }
        }
    }
    out
}

/// The edges over a passage, the lowest of their surfaces there (m) and
/// whether they are arms of one fork with it.
type Over = (Vec<u32>, f64, bool);

/// The stretches of `e` between `from` and `to` with an upper road over
/// any part of its carriageway, and the edges over them.
fn covered_runs(e: &Edge, from: f64, to: f64, upper: &LowerWays) -> Vec<(f64, f64, Over)> {
    if !upper.may_cover(e) {
        return Vec::new();
    }
    let n = ((to - from) / STEP_M).ceil().max(1.0) as usize;
    let mut runs: Vec<(f64, f64, Over)> = Vec::new();
    let half = e.width_m / 2.0;
    for k in 0..=n {
        let s = from + (to - from) * k as f64 / n as f64;
        let (p, dir) = crate::tunnels::point_dir(&e.points, s);
        let Some(y) = e.height_at(s) else { continue };
        for f in [-1.0, -0.5, 0.0, 0.5, 1.0] {
            let l = half * f;
            let q = [p[0] - dir[1] * l, p[1] + dir[0] * l];
            for (w, h, _) in upper.at(q, 0.0) {
                if h - y < MIN_GAP_M {
                    continue;
                }
                match runs.last_mut() {
                    Some(r) if s - r.1 <= JOIN_M => {
                        r.1 = s;
                        if !r.2.0.contains(&w.edge) {
                            r.2.0.push(w.edge);
                        }
                        r.2.1 = r.2.1.min(h);
                    }
                    _ => runs.push((s, s, (vec![w.edge], h, false))),
                }
            }
        }
    }
    runs
}

/// The distance from `p` to the polyline `line` (m).
fn off_line(p: [f64; 2], line: &[[f64; 2]]) -> f64 {
    line.windows(2)
        .map(|w| {
            let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
            let l2 = (d[0] * d[0] + d[1] * d[1]).max(1e-12);
            let q = [p[0] - w[0][0], p[1] - w[0][1]];
            let t = ((q[0] * d[0] + q[1] * d[1]) / l2).clamp(0.0, 1.0);
            (q[0] - d[0] * t).hypot(q[1] - d[1] * t)
        })
        .fold(f64::INFINITY, f64::min)
}

/// Whether the lower edge `low` at `s` and the edge `up` over it are arms
/// of one fork: the way between them along the roads is short
/// ([`FORK_M`]), and its one half runs beside the other half all along,
/// their carriageways touching.
fn forks(g: &RoadGraph, adj: &(impl EdgesOf + ?Sized), low: u32, s: f64, up: u32) -> bool {
    let (l, u) = (&g.edges[low as usize], &g.edges[up as usize]);
    let (at, _) = crate::tunnels::point_dir(&l.points, s);
    if low == up {
        // Where the way itself lies over the place.
        let y = l.height_at(s).unwrap_or(0.0) + MIN_GAP_M;
        let near = l.width_m + 1.0;
        let n = l.length_m().ceil() as usize;
        return !l.bridge
            && !l.tunnel
            && (0..=n)
                .map(|k| l.length_m() * k as f64 / n as f64)
                .filter(|&t| {
                    let q = crate::tunnels::point_dir(&l.points, t).0;
                    (q[0] - at[0]).hypot(q[1] - at[1]) <= near
                        && l.height_at(t).is_some_and(|h| h >= y - 0.3)
                })
                .all(|t| (t - s).abs() <= TURN_M);
    }
    // The upper road's station there.
    let (mut to, mut best, mut walked) = (0.0, f64::INFINITY, 0.0);
    for w in u.points.windows(2) {
        let d = [w[1][0] - w[0][0], w[1][1] - w[0][1]];
        let len = d[0].hypot(d[1]).max(1e-9);
        let q = [at[0] - w[0][0], at[1] - w[0][1]];
        let t = ((q[0] * d[0] + q[1] * d[1]) / len).clamp(0.0, len);
        let off = (q[0] - d[0] * t / len).hypot(q[1] - d[1] * t / len);
        if off < best {
            (best, to) = (off, walked + t);
        }
        walked += len;
    }
    // The shortest way from the one to the other: vertices by distance, each
    // with the vertex and edge it was reached by.
    type By = Option<(u32, usize)>;
    let mut dist: HashMap<u32, (f64, By)> = HashMap::new();
    let mut open: Vec<(f64, u32, By)> = vec![(s, l.from.0, None), (l.length_m() - s, l.to.0, None)];
    while let Some(i) = (0..open.len()).min_by(|&a, &b| open[a].0.total_cmp(&open[b].0)) {
        let (d, v, by) = open.swap_remove(i);
        if d > FORK_M || dist.contains_key(&v) {
            continue;
        }
        dist.insert(v, (d, by));
        for &e in adj.at(v as usize) {
            let o = &g.edges[e];
            let next = if o.from.0 == v { o.to.0 } else { o.from.0 };
            open.push((d + o.length_m(), next, Some((v, e))));
        }
    }
    let ends = [(u.from.0, to), (u.to.0, u.length_m() - to)];
    let Some((v, rest, total)) = ends
        .into_iter()
        .filter_map(|(v, r)| dist.get(&v).map(|d| (v, r, d.0 + r)))
        .min_by(|a, b| a.2.total_cmp(&b.2))
    else {
        return false;
    };
    if total > FORK_M {
        return false;
    }
    // Its points from the upper road back to the lower one.
    let step = 1.0;
    let mut way: Vec<[f64; 2]> = Vec::new();
    let mut walk = |e: &Edge, from: f64, to: f64| {
        let n = ((to - from).abs() / step).ceil().max(1.0) as usize;
        for k in 0..=n {
            let s = from + (to - from) * k as f64 / n as f64;
            way.push(crate::tunnels::point_dir(&e.points, s).0);
        }
    };
    if v == u.from.0 && (rest - to).abs() < 1e-9 {
        walk(u, to, 0.0);
    } else {
        walk(u, to, u.length_m());
    }
    let mut at = v;
    while let Some((from, e)) = dist[&at].1 {
        let o = &g.edges[e];
        if o.to.0 == at {
            walk(o, o.length_m(), 0.0);
        } else {
            walk(o, 0.0, o.length_m());
        }
        at = from;
    }
    if at == l.from.0 && (dist[&at].0 - s).abs() < 1e-9 {
        walk(l, 0.0, s);
    } else {
        walk(l, l.length_m(), s);
    }
    let half = way.len() / 2;
    if half < 1 || way.len() - half < 2 {
        return true;
    }
    let near = (l.width_m + u.width_m) / 2.0 + 1.0;
    way[..half]
        .iter()
        .all(|&p| off_line(p, &way[half - 1..]) <= near)
}

fn passage(
    e: &Edge,
    ei: u32,
    tunnels: Option<&TunnelSections>,
    (a, b): (f64, f64),
    cover: (f64, f64),
    over: Over,
) -> Passage {
    let roofs = if e.tunnel {
        stretches(e, tunnels, Stretches::All)
    } else {
        Vec::new()
    };
    let n = ((b - a) / STEP_M).ceil().max(1.0) as usize;
    let axis = (0..=n)
        .map(|k| {
            let s = a + (b - a) * k as f64 / n as f64;
            let (p, dir) = crate::tunnels::point_dir(&e.points, s);
            AxisPoint {
                s,
                p,
                y: e.height_at(s).unwrap_or(0.0),
                dir,
                covered: s >= cover.0 - 1e-6 && s <= cover.1 + 1e-6,
                roofed: roofs.iter().any(|r| r.2 && s > r.0 && s < r.1),
            }
        })
        .collect();
    Passage {
        edge: ei,
        half: e.width_m / 2.0,
        headroom: headroom_m(e.class),
        over: over.0,
        over_y: over.1,
        fork: over.2,
        axis,
    }
}

#[doc(hidden)]
pub mod fixture;

#[cfg(test)]
mod tests;
