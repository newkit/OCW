//! The joint height solve of the road surface model (spec 4.8.10 B3, W3).
//!
//! One convex quadratic programme per graph block decides every road
//! height at once – the profile samples, one height per vertex (so roads
//! meet a vertex at one height by construction: I5), and per junction
//! surface a plane (its slopes are unknowns too) – instead of the chain of
//! filters and repairs it replaces (ties, mouth easing, vertical curves,
//! through kinks, the reconciliation with its relimiting, the patch's
//! height points as a post-step: 4.8.10 part 2, item 3).
//!
//! - **Reference:** each road's own profile ([`crate::profile::add_profiles`]:
//!   the DEM along the road, median and Gaussian, the class grade); the
//!   unknowns are the deviations from it.
//! - **Objective:** the squared deviation weighted by class (a main road's
//!   own profile 100 times a path's: the priority of 4.8.8 Q1 as a weight,
//!   [`class_weight`]), the squared second differences of the deviation
//!   (the correction spreads smoothly), the patch's height points
//!   ([`Target`]), and the main road's deviation beyond its cap (Q2 (b):
//!   0.3 m, [`MAIN_CAP_M`]; a bound with a penalty above it, so a cap two
//!   main roads cannot both hold is listed, not infeasible).
//! - **Constraints** (all linear): the class grade + 1 % (where the source
//!   is steeper – listed as `source_steep` – the climb is spread), the vertical
//!   curvature inside roads, through every way split, across every
//!   junction for its through road and from every side road into the
//!   junction's surface – the roads' own limits on trunk to residential
//!   roads, 8 points per 5 m on minor ways (Q3 (c), [`junction_change`]);
//!   per junction surface its plane (a quadratic surface where it follows
//!   its roads, W2b): the members, the edges inside and every
//!   arm's samples up to its mouth on it, the arm's grade leaving the
//!   mouth matching the plane's slope (C1 within the Q3 limit), the plane
//!   flat across the through road (the main road is drawn flat across;
//!   Q6 (d): a side road leaves the main road's carriageway at its
//!   surface), a blended surface's cross slope at most 8 % (part 6);
//!   straight bridge decks and tunnels; snapped ends on the road they were
//!   snapped onto ([`Tie`]). The equalities always hold together; the
//!   inequalities (grade, curvature, junction change, cross slope) are
//!   elastic: a slack each, its square weighted [`SOFT_WEIGHT`] times the
//!   road's class weight, so where fixed heights leave no room a limit
//!   gives way, is listed with its place (`Stats::relaxed`) and the solve
//!   never fails as infeasible.
//! - **Blocks:** 16 × 16 km graph blocks solved in a fixed order (south to
//!   north by rows of growing z, west to east inside a row), each with the
//!   roads of a 1 km ring around it: those of blocks already solved fixed,
//!   the others free and solved again in their own block – so neighbours
//!   meet exactly.
//! - **Determinism:** the solver ([`qp`], [`ldl`]) is sequential, uses only
//!   `+ - * /` and `sqrt` and sums in a fixed order; the results are
//!   rounded to 1 mm. The same inputs give the same bits on Linux, macOS
//!   and Windows (the test `same_bits_everywhere`).
//!
//! The junction surfaces come from [`crate::surface_plan`] (W2's plan;
//! today's `JNCT` surfaces until then). Nothing writes a road height after
//! this stage (4.8.10 Q2 (b): "do the roads only once"); the world
//! builder's profile ledger checks that this stage wrote every road last.

pub mod ldl;
pub mod qp;
pub mod synthetic;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use ocw_world::graph::{PROFILE_STEP_M, RoadClass, RoadGraph};

use crate::profile::limits;
use crate::surface_plan::{SurfaceKind, SurfacePlan};

/// The ledger's name of this stage (4.8.10 B3).
pub const STAGE: &str = "surface solve (B3)";
/// The ledger's name of a `--bbox` part's heights taken from its context
/// graph's solve (a copy of B3's output, not a writer of its own).
pub const STAGE_CONTEXT: &str = "surface solve (B3, from the context)";

/// Whether `stage` is this stage (the profile ledger's check that B3 wrote
/// every road last, Q2 (b)).
pub fn is_b3(stage: &str) -> bool {
    stage == STAGE || stage == STAGE_CONTEXT
}

/// The point `d` metres along a polyline.
pub fn point_along(points: &[[f64; 2]], d: f64) -> [f64; 2] {
    let mut walked = 0.0;
    for w in points.windows(2) {
        let l = seg_len(w[0], w[1]);
        if walked + l >= d && l > 0.0 {
            let t = ((d - walked) / l).clamp(0.0, 1.0);
            return [
                w[0][0] + (w[1][0] - w[0][0]) * t,
                w[0][1] + (w[1][1] - w[0][1]) * t,
            ];
        }
        walked += l;
    }
    *points.last().expect("points")
}

/// How far a main road may move from its own profile (m; Q2 (b)).
pub const MAIN_CAP_M: f64 = 0.3;
/// Within this distance of a junction where a main-class road is a side
/// arm (a tertiary joining a primary), it is not capped there (m).
pub const SIDE_FREE_M: f64 = 60.0;
/// A through road's arms are capped this far from their junction even on
/// a minor class (m).
pub const THROUGH_CAP_M: f64 = 60.0;
/// The grade allowance over the class limit (part 5: "class grades + 1 %").
pub const GRADE_ALLOWANCE: f64 = 0.01;
/// How far inside the grade acceptance the solve keeps a road.
const GRADE_MARGIN: f64 = 0.005;
/// A blended junction surface's cross slope (part 6 (4)).
pub const CROSS_SLOPE_MAX: f64 = 0.08;
/// A connecting road (both ends at junctions) is at most this long (m;
/// R2, W2c (1)) …
pub const CONNECTOR_MAX_M: f64 = 100.0;
/// … and its grade and curvature limits (and its change of grade into a
/// junction without a surface) weigh this much of the others':
/// it becomes a steep ramp before the roads it joins leave their own
/// profiles (listed as relaxed, never a step).
pub const CONNECTOR_YIELD: f64 = 1e-4;
/// A side road at a junction without a surface is followed this far at
/// most onto the through road's carriageway (m; R1, W2c (1)) …
pub const MAX_ON_ROAD_M: f64 = 15.0;
/// … in steps this long (m).
pub const ON_ROAD_STEP_M: f64 = 0.25;
/// Minor ways' change of grade at a junction: 8 points per 5 m (Q3 (c)).
pub const MINOR_CHANGE_PER_M: f64 = 0.08 / 5.0;
/// The smoothness weight of the deviation (relative to the class weight).
pub const SMOOTH_WEIGHT: f64 = 10.0;
/// The weight of a patch height point (relative to a path's own profile).
pub const TARGET_WEIGHT: f64 = 1e4;
/// The weight of a relaxed limit (elastic rows), relative to its road's
/// class weight: 1 cm over a limit costs as much as moving the road 3 m.
pub const SOFT_WEIGHT: f64 = 1e5;
/// The penalty on a main road's deviation beyond its cap (relative to its
/// class weight).
pub const CAP_WEIGHT: f64 = 50.0;
/// Intervals shorter than this carry no curvature row (m).
const MIN_INTERVAL_M: f64 = 1.0;
/// Plane slopes are solved as `10 m × slope` (metres, like the heights).
const SLOPE_SCALE: f64 = 10.0;
/// A quadratic surface's curvatures are solved as `1000 m² × curvature`
/// (the height it adds 32 m out, in metres).
const QUAD_SCALE: f64 = 1000.0;
/// The weight of a quadratic surface's curvatures (scaled): it bends only
/// as far as its roads ask.
const QUAD_WEIGHT: f64 = 1.0;
/// Rows scaled to metres: a change of grade times this.
const CHANGE_SCALE: f64 = 5.0;
/// A constraint is reported as violated beyond this (m in the row's units).
pub const VIOLATION_M: f64 = 0.01;

/// The weight of a road's own profile by class (the main road's priority,
/// 4.8.8 Q1, as a weight: trunk / primary 100 times a path).
pub fn class_weight(c: RoadClass) -> f64 {
    match c {
        RoadClass::Trunk | RoadClass::Primary => 100.0,
        RoadClass::Secondary => 60.0,
        RoadClass::Tertiary => 30.0,
        RoadClass::Unclassified => 15.0,
        RoadClass::Residential => 10.0,
        RoadClass::Service => 4.0,
        RoadClass::Cycleway => 3.0,
        RoadClass::Track => 2.0,
        RoadClass::Path => 1.0,
    }
}

/// Trunk to residential roads (Q3 (c): their own curvature limits through
/// junctions); the others are minor ways.
pub fn is_major(c: RoadClass) -> bool {
    matches!(
        c,
        RoadClass::Trunk
            | RoadClass::Primary
            | RoadClass::Secondary
            | RoadClass::Tertiary
            | RoadClass::Unclassified
            | RoadClass::Residential
    )
}

/// The classes capped along their whole length (Q2: the main road).
fn capped_class(c: RoadClass) -> bool {
    matches!(
        c,
        RoadClass::Trunk | RoadClass::Primary | RoadClass::Secondary | RoadClass::Tertiary
    )
}

fn rank(c: RoadClass) -> u8 {
    match c {
        RoadClass::Trunk => 9,
        RoadClass::Primary => 8,
        RoadClass::Secondary => 7,
        RoadClass::Tertiary => 6,
        RoadClass::Unclassified => 5,
        RoadClass::Residential => 4,
        RoadClass::Service => 3,
        RoadClass::Cycleway => 2,
        RoadClass::Track => 1,
        RoadClass::Path => 0,
    }
}

/// The change of grade a road of class `c` may make across a junction
/// over intervals averaging `dbar` metres (Q3 (c)): its own vertical-
/// curvature limit on trunk to residential roads (1 % per metre, 0.5 % on
/// trunk / primary / secondary), 8 points per 5 m on minor ways.
pub fn junction_change(c: RoadClass, dbar: f64) -> f64 {
    if is_major(c) {
        limits(c).1 * dbar
    } else {
        MINOR_CHANGE_PER_M * dbar
    }
}

/// A snapped road end: vertex `vertex` lies on edge `onto`, `along` metres
/// from its `from` vertex, and takes its height there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tie {
    pub vertex: u32,
    pub onto: usize,
    pub along: f64,
}

/// A height the road must reach (the world patch's height points, 16C).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    pub edge: usize,
    pub arc: f64,
    pub height: f64,
}

/// A straight bridge deck inside an edge (detected spans, 4.8.6).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Deck {
    pub edge: usize,
    pub from_m: f64,
    pub to_m: f64,
}

/// A grade-separated crossing (I8; [`crate::clearance`]): edge `upper`
/// passes over edge `lower` (each `(edge, arc)` at the crossing) with its
/// surface at least `min_m` above the lower road's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clearance {
    pub upper: (usize, f64),
    pub lower: (usize, f64),
    pub min_m: f64,
}

/// A clearance row asks this much more than its crossing needs (m), so
/// the solve's tolerance never leaves it short.
pub const CLEARANCE_MARGIN_M: f64 = 0.02;

/// What the solve takes besides the graph and its reference profiles.
#[derive(Debug, Clone, Copy, Default)]
pub struct Inputs<'a> {
    pub plan: Option<&'a SurfacePlan>,
    pub decks: &'a [Deck],
    pub ties: &'a [Tie],
    pub targets: &'a [Target],
    /// The clearances at grade-separated crossings (spec 4.8.10 W2b (4)).
    pub clearances: &'a [Clearance],
    /// Touching roads held at one height (W2c junction heights,
    /// [`crate::junction_heights`]).
    pub levels: &'a [crate::junction_heights::Level],
    /// The heights of a solve without [`Self::levels`] (every edge's
    /// profile, as [`RoadGraph`] holds them): with it, the rows may move
    /// the road taking a ramp no more than
    /// [`crate::junction_heights::MAX_STEP_M`] from these heights, the
    /// other roads near them no more than [`MAIN_CAP_M`], and make none
    /// steeper than its class grade + 1 % where it was not
    /// ([`HOLD_WEIGHT`]; W2c junction heights, the bound).
    pub base: Option<&'a [Vec<f64>]>,
}

/// The weight of the junction heights' bound and held grades, relative to
/// a road's class weight (W2c junction heights): far above the heaviest
/// level row (a trunk's, 100), so a level row gives way first – the step
/// is left where holding it would move a road more than 2 m or make it
/// steeper than its class allows.
pub const HOLD_WEIGHT: f64 = 1e4;

/// The solve's options.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    /// Graph block size (m; 4.7.4: 16 km).
    pub block_m: f64,
    /// Context ring around each block (m).
    pub ring_m: f64,
    /// Where the block lines lie (local x, z of one block corner): `Some`
    /// puts the blocks on fixed lines – the grid's absolute 16 km lines of
    /// a UTM frame ([`grid_anchor`], spec 4.7.3 Q7 (C)), so every build of
    /// any part of a region cuts and orders them alike; `None` counts them
    /// from the graph's own south-west corner (packages on the local rule).
    pub anchor: Option<[f64; 2]>,
    pub qp: qp::Settings,
}

/// The block anchor on the grid's absolute lines (spec 4.7.4, 4.7.3 Q7
/// (C)): UTM eastings and northings that are whole multiples of the block
/// side, in the local metres of `frame` (x = E − E0, z = −(N − N0)).
pub fn grid_anchor(frame: &ocw_world::geo::UtmFrame) -> [f64; 2] {
    [-frame.easting0, frame.northing0]
}

impl Default for Options {
    fn default() -> Self {
        Self {
            block_m: 16_000.0,
            ring_m: 1_000.0,
            anchor: None,
            qp: qp::Settings::default(),
        }
    }
}

/// One block's solve.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockStats {
    pub block: (i64, i64),
    pub own_edges: usize,
    pub context_edges: usize,
    pub unknowns: usize,
    pub rows: usize,
    pub nnz_l: usize,
    pub iterations: usize,
    pub factorisations: usize,
    pub solved: bool,
    pub prim_res: f64,
    pub seconds: f64,
}

/// An interval steeper than its class grade + 1 % in the reference (the
/// source is steeper: listed, never silently).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Steep {
    pub edge: usize,
    pub at_m: f64,
    pub grade: f64,
    pub limit: f64,
}

/// A limit the solve could not hold (an elastic row relaxed).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Relaxed {
    pub kind: &'static str,
    pub at: [f64; 2],
    pub over: f64,
}

/// A road sample the solve moved far from its own profile (the report's
/// worst cases).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moved {
    pub edge: usize,
    pub at_m: f64,
    pub moved_m: f64,
    pub capped: bool,
}

/// What the solve did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stats {
    /// The rows relaxed most (the worst 20): kind, place, by how much (in
    /// the row's units: metres, or a change of grade times 5 m).
    pub relaxed: Vec<Relaxed>,
    /// The samples moved most (more than 1 m; the worst 20 per edge, by
    /// size).
    pub worst_moves: Vec<Moved>,
    pub blocks: Vec<BlockStats>,
    pub samples: usize,
    pub junction_surfaces: usize,
    /// Rows violated beyond [`VIOLATION_M`] after the solve: kind → (count,
    /// worst).
    pub violated: BTreeMap<&'static str, (usize, f64)>,
    /// The main roads' largest deviation from their own profile (m), and
    /// the samples moved beyond the cap (+1 cm).
    pub main_moved_max_m: f64,
    pub main_over_cap: usize,
    /// The largest deviation of any road from its own profile (m).
    pub moved_max_m: f64,
    pub source_steep: Vec<Steep>,
    pub seconds: f64,
}

impl Stats {
    pub fn unknowns(&self) -> usize {
        self.blocks.iter().map(|b| b.unknowns).sum()
    }

    pub fn iterations(&self) -> usize {
        self.blocks.iter().map(|b| b.iterations).sum()
    }

    /// One line for the build log.
    pub fn summary(&self) -> String {
        let viol: Vec<String> = self
            .violated
            .iter()
            .map(|(k, (n, w))| format!("{k} {n} (worst {w:.3})"))
            .collect();
        let unsolved = self.blocks.iter().filter(|b| !b.solved).count();
        format!(
            "surface solve: {} samples, {} junction surfaces, {} blocks ({} at the iteration limit), {} unknowns, {} iterations, {:.1} s; main roads moved up to {:.3} m ({} samples beyond the {MAIN_CAP_M} m cap), any road up to {:.2} m; {} intervals steeper in the source than their class allows; rows violated by more than {VIOLATION_M} m: {}",
            self.samples,
            self.junction_surfaces,
            self.blocks.len(),
            unsolved,
            self.unknowns(),
            self.iterations(),
            self.seconds,
            self.main_moved_max_m,
            self.main_over_cap,
            self.moved_max_m,
            self.source_steep.len(),
            if viol.is_empty() {
                "none".to_string()
            } else {
                viol.join(", ")
            }
        )
    }
}

// --- geometry of the samples -------------------------------------------------

/// The samples of one edge: arc lengths and positions.
struct Samples {
    arcs: Vec<f64>,
    pos: Vec<[f64; 2]>,
    len: f64,
}

fn seg_len(a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dz) = (b[0] - a[0], b[1] - a[1]);
    (dx * dx + dz * dz).sqrt()
}

fn samples_of(points: &[[f64; 2]], n: usize) -> Samples {
    let len: f64 = points.windows(2).map(|w| seg_len(w[0], w[1])).sum();
    let arcs: Vec<f64> = (0..n)
        .map(|i| {
            if i + 1 == n && n > 1 {
                len
            } else {
                (i as f64 * PROFILE_STEP_M).min(len)
            }
        })
        .collect();
    // Positions by one walk along the polyline.
    let mut pos = Vec::with_capacity(n);
    let (mut k, mut walked) = (0usize, 0.0f64);
    for &s in &arcs {
        loop {
            if k + 1 >= points.len() {
                pos.push(*points.last().expect("points"));
                break;
            }
            let l = seg_len(points[k], points[k + 1]);
            if walked + l >= s || k + 2 >= points.len() {
                let t = if l > 1e-12 {
                    ((s - walked) / l).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let (a, b) = (points[k], points[k + 1]);
                pos.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]);
                break;
            }
            walked += l;
            k += 1;
        }
    }
    Samples { arcs, pos, len }
}

/// The distance of `p` from a polyline and the arc length of the point
/// on it nearest to `p`.
fn project_arc(points: &[[f64; 2]], p: [f64; 2]) -> (f64, f64) {
    let mut best = (f64::INFINITY, 0.0);
    let mut walked = 0.0;
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let ab = [b[0] - a[0], b[1] - a[1]];
        let l2 = ab[0] * ab[0] + ab[1] * ab[1];
        let l = l2.sqrt();
        let t = if l2 > 1e-12 {
            (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / l2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let q = [a[0] + ab[0] * t, a[1] + ab[1] * t];
        let d = seg_len(p, q);
        if d < best.0 - 1e-12 {
            best = (d, walked + t * l);
        }
        walked += l;
    }
    best
}

fn unit(v: [f64; 2]) -> [f64; 2] {
    let l = (v[0] * v[0] + v[1] * v[1]).sqrt();
    if l > 1e-12 {
        [v[0] / l, v[1] / l]
    } else {
        [1.0, 0.0]
    }
}

fn dot(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[0] + a[1] * b[1]
}

fn round_mm(h: f64) -> f64 {
    (h * 1000.0).round() / 1000.0
}

// --- nodes, expressions --------------------------------------------------------

/// A height or slope of the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Node {
    /// A vertex height.
    V(u32),
    /// An edge's interior sample (1 ..= n − 2).
    S(u32, u32),
    /// A junction surface's slope (0: x, 1: z), times [`SLOPE_SCALE`], or
    /// a quadratic surface's curvature (2: x², 3: x·z, 4: z²), times
    /// [`QUAD_SCALE`].
    P(u32, u8),
}

/// A linear expression in absolute heights (and scaled slopes).
#[derive(Debug, Clone, Default)]
struct Lin {
    terms: Vec<(Node, f64)>,
}

impl Lin {
    fn add(&mut self, n: Node, c: f64) -> &mut Self {
        self.terms.push((n, c));
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    Edge(u32),
    /// A row of an edge held by the junction heights' bound (its grade
    /// and its distance from the solve without the level rows), weighted
    /// [`HOLD_WEIGHT`].
    Held(u32),
    Vertex(u32),
    Plane(u32),
}

/// A row's kind (for the report).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Grade,
    Curvature,
    Deck,
    Junction,
    Plane,
    CrossSlope,
    Tie,
    Clearance,
    Level,
    Bound,
    ZeroLength,
    OnRoad,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Grade => "grade",
            Kind::Curvature => "curvature",
            Kind::Deck => "deck",
            Kind::Junction => "junction_change",
            Kind::Plane => "on_surface",
            Kind::CrossSlope => "cross_slope",
            Kind::Tie => "tie",
            Kind::Clearance => "clearance",
            Kind::Level => "level",
            Kind::Bound => "bound",
            Kind::ZeroLength => "zero_length",
            Kind::OnRoad => "on_road",
        }
    }
}

struct RowDef {
    lin: Lin,
    lo: f64,
    hi: f64,
    kind: Kind,
    owner: Owner,
}

struct SquareDef {
    lin: Lin,
    /// The expression's value the square is measured from.
    target: f64,
    weight: f64,
}

// --- the model -------------------------------------------------------------------

/// Everything the blocks share.
struct Model<'a> {
    g: &'a RoadGraph,
    refs: Vec<Vec<f64>>,
    samples: Vec<Samples>,
    ref_v: Vec<f64>,
    weight_v: Vec<f64>,
    adj: Vec<Vec<usize>>,
    plan: &'a SurfacePlan,
    plan_of: Vec<Option<u32>>,
    /// Unplanned vertices with three or more roads: their through pair.
    through: Vec<Option<[usize; 2]>>,
    /// Per edge and end: main (through) at that end, side arm at that end.
    main_at: Vec<[bool; 2]>,
    side_at: Vec<[bool; 2]>,
    /// Connecting roads (R2): both ends at a junction of three or more
    /// roads, at most [`CONNECTOR_MAX_M`] long.
    connector: Vec<bool>,
    decks_of: BTreeMap<usize, Vec<(f64, f64)>>,
    ties: &'a [Tie],
    targets: &'a [Target],
    clearances: &'a [Clearance],
    levels: &'a [crate::junction_heights::Level],
    base: Option<&'a [Vec<f64>]>,
}

impl Model<'_> {
    fn n(&self, e: usize) -> usize {
        self.refs[e].len()
    }

    /// The node of edge `e`'s profile sample `i`.
    fn node(&self, e: usize, i: usize) -> Node {
        let edge = &self.g.edges[e];
        let n = self.n(e);
        if i == 0 {
            Node::V(edge.from.0)
        } else if i + 1 == n {
            Node::V(edge.to.0)
        } else {
            Node::S(e as u32, i as u32)
        }
    }

    fn reference(&self, n: Node) -> f64 {
        match n {
            Node::V(v) => self.ref_v[v as usize],
            Node::S(e, i) => self.refs[e as usize][i as usize],
            Node::P(..) => 0.0,
        }
    }

    /// Profile index `k` steps from the end of `e` at its `from` end
    /// (`at_from`) or `to` end.
    fn idx(&self, e: usize, at_from: bool, k: usize) -> usize {
        if at_from { k } else { self.n(e) - 1 - k }
    }

    /// Distance of sample `i` from the edge's end (`at_from`).
    fn dist(&self, e: usize, at_from: bool, i: usize) -> f64 {
        let s = &self.samples[e];
        if at_from {
            s.arcs[i]
        } else {
            s.len - s.arcs[i]
        }
    }

    fn interval(&self, e: usize, i: usize) -> f64 {
        let a = &self.samples[e].arcs;
        a[i + 1] - a[i]
    }

    /// The outward direction of `e` at its end (the first 8 m).
    fn dir(&self, e: usize, at_from: bool) -> [f64; 2] {
        let pts = &self.g.edges[e].points;
        let ordered: Vec<[f64; 2]> = if at_from {
            pts.clone()
        } else {
            pts.iter().rev().copied().collect()
        };
        let o = ordered[0];
        let mut walked = 0.0;
        let mut q = *ordered.last().expect("points");
        for w in ordered.windows(2) {
            walked += seg_len(w[0], w[1]);
            if walked >= 8.0 {
                q = w[1];
                break;
            }
        }
        unit([q[0] - o[0], q[1] - o[1]])
    }

    /// Height expression of the plane `j` at `p`: h(v0) + S·(p − p0) / 10
    /// (a quadratic surface: + (qxx·dx² + qxz·dx·dz + qzz·dz²) / 1000).
    fn plane_at(&self, j: usize, p: [f64; 2], lin: &mut Lin, sign: f64) {
        let jp = &self.plan.junctions[j];
        let p0 = self.g.vertices[jp.vertex as usize];
        lin.add(Node::V(jp.vertex), sign);
        let (dx, dz) = (p[0] - p0[0], p[1] - p0[1]);
        if dx != 0.0 {
            lin.add(Node::P(j as u32, 0), sign * dx / SLOPE_SCALE);
        }
        if dz != 0.0 {
            lin.add(Node::P(j as u32, 1), sign * dz / SLOPE_SCALE);
        }
        if jp.kind == SurfaceKind::Quadratic {
            for (k, c) in [(2u8, dx * dx), (3, dx * dz), (4, dz * dz)] {
                if c != 0.0 {
                    lin.add(Node::P(j as u32, k), sign * c / QUAD_SCALE);
                }
            }
        }
    }

    /// The surface `j`'s slope along the unit direction `t` at `p`, times
    /// `scale` (a plane's is the same everywhere).
    fn slope_at(&self, j: usize, p: [f64; 2], t: [f64; 2], scale: f64, lin: &mut Lin) {
        let jp = &self.plan.junctions[j];
        lin.add(Node::P(j as u32, 0), scale * t[0] / SLOPE_SCALE);
        lin.add(Node::P(j as u32, 1), scale * t[1] / SLOPE_SCALE);
        if jp.kind == SurfaceKind::Quadratic {
            let p0 = self.g.vertices[jp.vertex as usize];
            let (dx, dz) = (p[0] - p0[0], p[1] - p0[1]);
            // ∂h/∂x = (2·qxx·dx + qxz·dz) / Q, ∂h/∂z = (qxz·dx + 2·qzz·dz) / Q.
            for (k, c) in [
                (2u8, 2.0 * dx * t[0]),
                (3, dz * t[0] + dx * t[1]),
                (4, 2.0 * dz * t[1]),
            ] {
                if c != 0.0 {
                    lin.add(Node::P(j as u32, k), scale * c / QUAD_SCALE);
                }
            }
        }
    }

    /// Linear interpolation of edge `e`'s height at `arc` (as
    /// `Edge::height_at` reads it).
    fn height_lin(&self, e: usize, arc: f64, lin: &mut Lin, sign: f64) {
        let s = &self.samples[e];
        let n = self.n(e);
        if n == 1 {
            lin.add(self.node(e, 0), sign);
            return;
        }
        let d = arc.clamp(0.0, s.len);
        let mut i = ((d / PROFILE_STEP_M).floor() as usize).min(n - 2);
        while i > 0 && s.arcs[i] > d {
            i -= 1;
        }
        let seg = (s.arcs[i + 1] - s.arcs[i]).max(1e-9);
        let t = ((d - s.arcs[i]) / seg).clamp(0.0, 1.0);
        lin.add(self.node(e, i), sign * (1.0 - t));
        lin.add(self.node(e, i + 1), sign * t);
    }

    /// The junction heights' bound on edge `e` (its rows from `first` on,
    /// as [`Self::edge_rows`] made them): its grades held within the class
    /// grade + 1 % or the base solve's grade where that was steeper, and
    /// every interior sample within `width` of the base solve (the
    /// vertices are bounded once by the caller).
    fn hold_edge(
        &self,
        e: usize,
        first: usize,
        base_v: &[Option<f64>],
        width: f64,
        rows: &mut Vec<RowDef>,
    ) {
        let Some(base) = self.base else {
            return;
        };
        let b = &base[e];
        let value = |node: Node| -> Option<f64> {
            match node {
                Node::V(v) => base_v[v as usize],
                Node::S(f, i) if f as usize == e => b.get(i as usize).copied(),
                _ => None,
            }
        };
        for r in &mut rows[first..] {
            if r.kind != Kind::Grade || r.owner != Owner::Edge(e as u32) {
                continue;
            }
            let Some(v) = r
                .lin
                .terms
                .iter()
                .map(|&(n, c)| value(n).map(|h| c * h))
                .sum::<Option<f64>>()
            else {
                continue;
            };
            r.lo = r.lo.min(v);
            r.hi = r.hi.max(v);
            r.owner = Owner::Held(e as u32);
        }
        let n = self.n(e);
        for (i, &h) in b.iter().enumerate().take(n.saturating_sub(1)).skip(1) {
            let mut lin = Lin::default();
            lin.add(Node::S(e as u32, i as u32), 1.0);
            rows.push(RowDef {
                lin,
                lo: h - width,
                hi: h + width,
                kind: Kind::Bound,
                owner: Owner::Held(e as u32),
            });
        }
    }

    fn usable(&self, e: usize) -> bool {
        let edge = &self.g.edges[e];
        edge.from != edge.to && self.n(e) >= 2
    }

    // --- the rows ----------------------------------------------------------

    /// Rows and squares of one edge's own samples.
    fn edge_rows(&self, e: usize, rows: &mut Vec<RowDef>, sq: &mut Vec<SquareDef>) {
        let edge = &self.g.edges[e];
        let n = self.n(e);
        let r = &self.refs[e];
        let owner = Owner::Edge(e as u32);
        if n == 1 {
            if edge.from != edge.to {
                let mut lin = Lin::default();
                lin.add(Node::V(edge.from.0), 1.0)
                    .add(Node::V(edge.to.0), -1.0);
                rows.push(RowDef {
                    lin,
                    lo: 0.0,
                    hi: 0.0,
                    kind: Kind::ZeroLength,
                    owner,
                });
            }
            return;
        }
        let (max_grade, max_change) = limits(edge.class);
        let structure = edge.bridge || edge.tunnel;
        let w = class_weight(edge.class);
        let decks = self.decks_of.get(&e);
        let in_deck =
            |s: f64| decks.is_some_and(|d| d.iter().any(|&(a, b)| s > a + 1e-6 && s < b - 1e-6));
        // Grades.
        for i in 0..n - 1 {
            let d = self.interval(e, i);
            if d < 1e-3 {
                continue;
            }
            // Inside the acceptance (class + 1 %, part 5) by a margin. Where
            // the source is steeper (listed) the solve spreads the climb
            // over the neighbouring samples, as `relimit_grades` did; where
            // fixed heights leave no room the elastic row gives way and is
            // listed.
            let g = max_grade + GRADE_ALLOWANCE - GRADE_MARGIN;
            let mut lin = Lin::default();
            lin.add(self.node(e, i + 1), 1.0).add(self.node(e, i), -1.0);
            rows.push(RowDef {
                lin,
                lo: -g * d,
                hi: g * d,
                kind: Kind::Grade,
                owner,
            });
        }
        // Curvature, decks, smoothness, data.
        for i in 1..n - 1 {
            let (d0, d1) = (self.interval(e, i - 1), self.interval(e, i));
            let node = self.node(e, i);
            // Data: the deviation from the own profile (none on decks and
            // in tunnels: the DEM is the valley or the mountain there).
            let deck = structure || in_deck(self.samples[e].arcs[i]);
            if !deck {
                let mut lin = Lin::default();
                lin.add(node, 1.0);
                sq.push(SquareDef {
                    lin,
                    target: r[i],
                    weight: w,
                });
            }
            if d0 < MIN_INTERVAL_M || d1 < MIN_INTERVAL_M {
                continue;
            }
            let mut lin = Lin::default();
            lin.add(self.node(e, i + 1), CHANGE_SCALE / d1)
                .add(node, -CHANGE_SCALE / d1 - CHANGE_SCALE / d0)
                .add(self.node(e, i - 1), CHANGE_SCALE / d0);
            let change_ref = (r[i + 1] - r[i]) / d1 - (r[i] - r[i - 1]) / d0;
            sq.push(SquareDef {
                lin: lin.clone(),
                target: CHANGE_SCALE * change_ref,
                weight: SMOOTH_WEIGHT * w,
            });
            if deck {
                rows.push(RowDef {
                    lin,
                    lo: 0.0,
                    hi: 0.0,
                    kind: Kind::Deck,
                    owner,
                });
            } else {
                let b = CHANGE_SCALE * max_change * 0.5 * (d0 + d1);
                rows.push(RowDef {
                    lin,
                    lo: -b,
                    hi: b,
                    kind: Kind::Curvature,
                    owner,
                });
            }
        }
    }

    /// The change-of-grade row through vertex `v` from edge `a` into edge
    /// `b` (the samples next to `v` on each): (expression, the reference's
    /// value, mean interval).
    fn through_lin(&self, v: usize, a: usize, b: usize) -> Option<(Lin, f64, f64)> {
        let end = |e: usize| self.g.edges[e].from.0 as usize == v;
        let (fa, fb) = (end(a), end(b));
        let (ia, ib) = (self.idx(a, fa, 1), self.idx(b, fb, 1));
        let (da, db) = (self.dist(a, fa, ia), self.dist(b, fb, ib));
        if da < MIN_INTERVAL_M || db < MIN_INTERVAL_M {
            return None;
        }
        let (na, nb) = (self.node(a, ia), self.node(b, ib));
        // Along a → v → b: grade in (h_v − h_a) / da, grade out (h_b − h_v) / db.
        let mut lin = Lin::default();
        lin.add(nb, CHANGE_SCALE / db)
            .add(Node::V(v as u32), -CHANGE_SCALE / db - CHANGE_SCALE / da)
            .add(na, CHANGE_SCALE / da);
        let rv = self.ref_v[v];
        let change_ref = (self.reference(nb) - rv) / db - (rv - self.reference(na)) / da;
        Some((lin, change_ref, 0.5 * (da + db)))
    }

    /// Rows at an unplanned vertex: through every way split (the road's
    /// own limit, or the reference's change where that is larger), and at
    /// a junction without a surface the through road's limit across it and
    /// each side road's C1 into the through road's slope (Q3 (c)).
    fn vertex_rows(&self, v: usize, rows: &mut Vec<RowDef>) {
        if self.plan_of[v].is_some()
            || self
                .g
                .boundary_vertices
                .contains(&ocw_world::graph::VertexId(v as u32))
        {
            return;
        }
        let owner = Owner::Vertex(v as u32);
        let edges = &self.adj[v];
        if edges.len() == 2 {
            let (a, b) = (edges[0], edges[1]);
            if a == b || !self.usable(a) || !self.usable(b) {
                return;
            }
            if let Some((lin, _, dbar)) = self.through_lin(v, a, b) {
                let ca = self.g.edges[a].class;
                let cb = self.g.edges[b].class;
                let k = limits(ca).1.max(limits(cb).1);
                let bnd = CHANGE_SCALE * k * dbar;
                rows.push(RowDef {
                    lin,
                    lo: -bnd,
                    hi: bnd,
                    kind: Kind::Curvature,
                    owner,
                });
            }
            return;
        }
        let Some([a, b]) = self.through[v] else {
            return;
        };
        if let Some((lin, _, dbar)) = self.through_lin(v, a, b) {
            let ca = self.g.edges[a].class;
            let cb = self.g.edges[b].class;
            let bnd = CHANGE_SCALE * junction_change(ca, dbar).max(junction_change(cb, dbar));
            rows.push(RowDef {
                lin,
                lo: -bnd,
                hi: bnd,
                kind: Kind::Junction,
                owner,
            });
        }
        // Side roads: their first grade against the through road's slope
        // along their direction.
        let end = |e: usize| self.g.edges[e].from.0 as usize == v;
        let (fa, fb) = (end(a), end(b));
        let (ia, ib) = (self.idx(a, fa, 1), self.idx(b, fb, 1));
        let (da, db) = (self.dist(a, fa, ia), self.dist(b, fb, ib));
        if da + db < MIN_INTERVAL_M {
            return;
        }
        let pa = self.samples[a].pos[ia];
        let pb = self.samples[b].pos[ib];
        let t_main = unit([pb[0] - pa[0], pb[1] - pa[1]]);
        for &s in edges {
            if s == a || s == b || !self.usable(s) {
                continue;
            }
            let fs = end(s);
            let is = self.idx(s, fs, 1);
            let ds = self.dist(s, fs, is);
            if ds < MIN_INTERVAL_M {
                continue;
            }
            let c = dot(t_main, self.dir(s, fs));
            let mut lin = Lin::default();
            lin.add(self.node(s, is), CHANGE_SCALE / ds)
                .add(Node::V(v as u32), -CHANGE_SCALE / ds);
            let k = CHANGE_SCALE * c / (da + db);
            if k != 0.0 {
                lin.add(self.node(b, ib), -k).add(self.node(a, ia), k);
            }
            let bnd = CHANGE_SCALE * junction_change(self.g.edges[s].class, ds);
            rows.push(RowDef {
                lin,
                lo: -bnd,
                hi: bnd,
                kind: Kind::Junction,
                // A connecting road's own (R2: it yields).
                owner: if self.connector[s] {
                    Owner::Edge(s as u32)
                } else {
                    owner
                },
            });
            self.on_road_rows(v, [a, b], s, rows);
        }
    }

    /// R1 (spec 4.8.10 part 6, I19, W2c (1)) at a junction without a
    /// surface: side road `s` lies on the through road's surface (drawn
    /// flat across) up to where its centre line leaves the through road's
    /// carriageway – its samples there and its height at that point (as
    /// the edge interpolates it) equal the through road's – a hard row, so
    /// the side road meets it level however steep that makes its first
    /// metres (R2: its grade limit gives way, listed).
    fn on_road_rows(&self, v: usize, main: [usize; 2], s: usize, rows: &mut Vec<RowDef>) {
        let es = &self.g.edges[s];
        if es.bridge || es.tunnel {
            return;
        }
        let half = main
            .iter()
            .map(|&e| 0.5 * self.g.edges[e].width_m)
            .fold(0.0, f64::max);
        if half < 0.5 {
            return;
        }
        let from = es.from.0 as usize == v;
        let len = self.samples[s].len;
        let pts: Vec<[f64; 2]> = if from {
            es.points.clone()
        } else {
            es.points.iter().rev().copied().collect()
        };
        // The through road's surface at `p`: its nearer edge's height at
        // the point square to `p` (on the carriageway, within `half`).
        let on_main = |p: [f64; 2]| -> Option<(usize, f64)> {
            let mut best: Option<(f64, usize, f64)> = None;
            for &e in &main {
                let (d, arc) = project_arc(&self.g.edges[e].points, p);
                if best.is_none_or(|b| d < b.0) {
                    best = Some((d, e, arc));
                }
            }
            let (d, e, arc) = best?;
            (d <= half).then_some((e, arc))
        };
        let reach = (0.45 * len).min(MAX_ON_ROAD_M);
        let mut cross: Option<f64> = None;
        let mut d = ON_ROAD_STEP_M;
        while d <= reach {
            if on_main(point_along(&pts, d)).is_none() {
                cross = Some(d);
                break;
            }
            d += ON_ROAD_STEP_M;
        }
        let Some(cross) = cross else {
            return;
        };
        let owner = Owner::Vertex(v as u32);
        let arc_of = |d: f64| if from { d } else { len - d };
        // The samples on the carriageway, then the point where it leaves.
        let mut at: Vec<f64> = (1..self.n(s).saturating_sub(1))
            .map(|i| self.dist(s, from, i))
            .filter(|&x| x < cross - 1e-6)
            .collect();
        at.push((cross - ON_ROAD_STEP_M).max(ON_ROAD_STEP_M));
        at.sort_by(f64::total_cmp);
        at.dedup_by(|x, y| (*x - *y).abs() < 1e-6);
        for x in at {
            let p = point_along(&pts, x);
            let Some((e, arc)) = on_main(p) else {
                continue;
            };
            let mut lin = Lin::default();
            self.height_lin(s, arc_of(x), &mut lin, 1.0);
            self.height_lin(e, arc, &mut lin, -1.0);
            rows.push(RowDef {
                lin,
                lo: 0.0,
                hi: 0.0,
                kind: Kind::OnRoad,
                owner,
            });
        }
    }

    /// The rows of junction surface `j`: members, inner edges and every
    /// arm's samples up to its mouth on the plane; each arm's grade leaving
    /// the mouth against the plane's slope (C1 within Q3's limit); the
    /// plane flat across a through road, else its cross slope within 8 %
    /// and its slope along each arm within that arm's grade.
    fn plane_rows(&self, j: usize, rows: &mut Vec<RowDef>) {
        let jp = &self.plan.junctions[j];
        let owner = Owner::Plane(j as u32);
        // A quadratic surface's mouths: its cross slope holds there too.
        let mut mouths: Vec<[f64; 2]> = Vec::new();
        let on_plane = |node: Node, p: [f64; 2], rows: &mut Vec<RowDef>| {
            let mut lin = Lin::default();
            lin.add(node, 1.0);
            self.plane_at(j, p, &mut lin, -1.0);
            rows.push(RowDef {
                lin,
                lo: 0.0,
                hi: 0.0,
                kind: Kind::Plane,
                owner,
            });
        };
        for &m in jp.members.iter().skip(1) {
            if m != jp.vertex {
                on_plane(Node::V(m), self.g.vertices[m as usize], rows);
            }
        }
        for &e in &jp.inner {
            for i in 1..self.n(e).saturating_sub(1) {
                on_plane(self.node(e, i), self.samples[e].pos[i], rows);
            }
        }
        for arm in &jp.arms {
            let e = arm.edge;
            if !self.usable(e) || jp.inner.contains(&e) {
                continue;
            }
            let n = self.n(e);
            let mut last = 0;
            for k in 1..n - 1 {
                let i = self.idx(e, arm.at_from, k);
                if self.dist(e, arm.at_from, i) > arm.mouth_m + 1e-6 {
                    break;
                }
                on_plane(self.node(e, i), self.samples[e].pos[i], rows);
                last = k;
            }
            // C1 leaving the surface.
            let (i0, i1) = (
                self.idx(e, arm.at_from, last),
                self.idx(e, arm.at_from, last + 1),
            );
            let d = (self.dist(e, arm.at_from, i1) - self.dist(e, arm.at_from, i0)).abs();
            if d < MIN_INTERVAL_M {
                continue;
            }
            let (p0, p1) = (self.samples[e].pos[i0], self.samples[e].pos[i1]);
            let t = unit([p1[0] - p0[0], p1[1] - p0[1]]);
            let mut lin = Lin::default();
            lin.add(self.node(e, i1), CHANGE_SCALE / d)
                .add(self.node(e, i0), -CHANGE_SCALE / d);
            self.slope_at(j, p0, t, -CHANGE_SCALE, &mut lin);
            if jp.kind == SurfaceKind::Quadratic {
                mouths.push(p0);
            }
            let bnd = CHANGE_SCALE * junction_change(self.g.edges[e].class, d);
            rows.push(RowDef {
                lin,
                lo: -bnd,
                hi: bnd,
                kind: Kind::Junction,
                owner,
            });
        }
        let slope = |dir: [f64; 2]| {
            let mut lin = Lin::default();
            lin.add(Node::P(j as u32, 0), dir[0])
                .add(Node::P(j as u32, 1), dir[1]);
            lin
        };
        if let Some([a, b]) = jp.through {
            let (da, db) = (jp.arms[a].dir, jp.arms[b].dir);
            let t = unit([db[0] - da[0], db[1] - da[1]]);
            rows.push(RowDef {
                lin: slope([-t[1], t[0]]),
                lo: 0.0,
                hi: 0.0,
                kind: Kind::CrossSlope,
                owner,
            });
            self.mouth_cross_rows(j, &mouths, [-t[1], t[0]], rows);
        } else if !jp.arms.is_empty() {
            let wide = (0..jp.arms.len())
                .max_by(|&x, &y| {
                    let (ex, ey) = (
                        &self.g.edges[jp.arms[x].edge],
                        &self.g.edges[jp.arms[y].edge],
                    );
                    ex.width_m
                        .total_cmp(&ey.width_m)
                        .then(rank(ex.class).cmp(&rank(ey.class)))
                        .then(y.cmp(&x))
                })
                .unwrap_or(0);
            let t = jp.arms[wide].dir;
            let c = SLOPE_SCALE * CROSS_SLOPE_MAX;
            rows.push(RowDef {
                lin: slope([-t[1], t[0]]),
                lo: -c,
                hi: c,
                kind: Kind::CrossSlope,
                owner,
            });
            self.mouth_cross_rows(j, &mouths, [-t[1], t[0]], rows);
            for arm in &jp.arms {
                let e = arm.edge;
                let r = &self.refs[e];
                let mut g = limits(self.g.edges[e].class).0 + GRADE_ALLOWANCE;
                for k in 0..2.min(self.n(e).saturating_sub(1)) {
                    let (i0, i1) = (self.idx(e, arm.at_from, k), self.idx(e, arm.at_from, k + 1));
                    let d = (self.samples[e].arcs[i1] - self.samples[e].arcs[i0]).abs();
                    if d > 1e-3 {
                        g = g.max(((r[i1] - r[i0]) / d).abs());
                    }
                }
                let c = SLOPE_SCALE * g;
                rows.push(RowDef {
                    lin: slope(arm.dir),
                    lo: -c,
                    hi: c,
                    kind: Kind::CrossSlope,
                    owner,
                });
            }
        }
    }

    /// A quadratic surface's cross slope (across `n`) at its mouths within
    /// [`CROSS_SLOPE_MAX`] (at its vertex the plane's rows hold it).
    fn mouth_cross_rows(&self, j: usize, mouths: &[[f64; 2]], n: [f64; 2], rows: &mut Vec<RowDef>) {
        let c = SLOPE_SCALE * CROSS_SLOPE_MAX;
        for &p in mouths {
            let mut lin = Lin::default();
            self.slope_at(j, p, n, SLOPE_SCALE, &mut lin);
            rows.push(RowDef {
                lin,
                lo: -c,
                hi: c,
                kind: Kind::CrossSlope,
                owner: Owner::Plane(j as u32),
            });
        }
    }

    /// Whether sample `i` of edge `e` is held within the main road's cap.
    fn capped(&self, e: usize, i: usize) -> bool {
        let edge = &self.g.edges[e];
        let s = &self.samples[e];
        let (near_from, near_to) = (s.arcs[i] <= SIDE_FREE_M, s.len - s.arcs[i] <= SIDE_FREE_M);
        let main = (near_from && self.main_at[e][0] && s.arcs[i] <= THROUGH_CAP_M)
            || (near_to && self.main_at[e][1] && s.len - s.arcs[i] <= THROUGH_CAP_M);
        main || (capped_class(edge.class)
            && !(near_from && self.side_at[e][0])
            && !(near_to && self.side_at[e][1]))
    }

    fn vertex_capped(&self, v: usize) -> bool {
        self.adj[v].iter().any(|&e| {
            let i = if self.g.edges[e].from.0 as usize == v {
                0
            } else {
                self.n(e) - 1
            };
            self.capped(e, i)
        })
    }
}

/// The through pair of an unplanned vertex with three or more roads: the
/// two highest-ranked roads that continue each other (more than 120°
/// apart), the straightest pair among equals.
fn unplanned_through(m: &Model<'_>, v: usize) -> Option<[usize; 2]> {
    let edges = &m.adj[v];
    if edges.len() < 3 {
        return None;
    }
    let mut best: Option<((u8, u8, i64), [usize; 2])> = None;
    for (x, &a) in edges.iter().enumerate() {
        for &b in &edges[x + 1..] {
            if a == b || !m.usable(a) || !m.usable(b) {
                continue;
            }
            let ea = &m.g.edges[a];
            let eb = &m.g.edges[b];
            if ea.bridge || ea.tunnel || eb.bridge || eb.tunnel {
                continue;
            }
            let da = m.dir(a, ea.from.0 as usize == v);
            let db = m.dir(b, eb.from.0 as usize == v);
            let c = dot(da, db);
            if c > -0.5 {
                continue;
            }
            let (ra, rb) = (rank(ea.class), rank(eb.class));
            let key = (ra.min(rb), ra.max(rb), (-c * 1e6) as i64);
            if best.is_none_or(|(k, _)| key > k) {
                best = Some((key, [a, b]));
            }
        }
    }
    let [a, b] = best?.1;
    // A clear through road only: no other road outranks it.
    let lo = rank(m.g.edges[a].class).min(rank(m.g.edges[b].class));
    let outranked = edges
        .iter()
        .any(|&s| s != a && s != b && rank(m.g.edges[s].class) > lo);
    (!outranked).then_some([a, b])
}

// --- the solve --------------------------------------------------------------------

/// One height per vertex after a part's profiles were copied from its
/// context's solve (`--bbox` builds, `transfer_profiles`): a road the copy
/// did not reach (`kept[e]` false: its way not in the context or off it
/// by more than the tolerance) still has the part's own solve, so where it
/// meets a copied road the two ends differ. Each vertex takes the height
/// of its first copied road (else its first road), and every other road
/// ending there is moved to it by a linear ramp over its length (its far
/// end unchanged). Returns the number of road ends moved. Part of the
/// context copy (`STAGE_CONTEXT`), not a writer of its own.
pub fn join_vertices(g: &mut RoadGraph, kept: &[bool]) -> usize {
    let nv = g.vertices.len();
    let mut ends: Vec<Vec<(usize, bool)>> = vec![Vec::new(); nv];
    for (e, edge) in g.edges.iter().enumerate() {
        if edge.profile.len() < 2 || edge.from == edge.to {
            continue;
        }
        ends[edge.from.0 as usize].push((e, true));
        ends[edge.to.0 as usize].push((e, false));
    }
    let end_h = |g: &RoadGraph, (e, at_from): (usize, bool)| {
        let p = &g.edges[e].profile;
        if at_from { p[0] } else { p[p.len() - 1] }
    };
    let mut moved = 0;
    for list in &ends {
        let Some(&first) = list
            .iter()
            .find(|&&(e, _)| kept.get(e).copied().unwrap_or(false))
            .or_else(|| list.first())
        else {
            continue;
        };
        let h = end_h(g, first);
        for &(e, at_from) in list {
            let delta = h - end_h(g, (e, at_from));
            if delta.abs() <= 0.0005 {
                continue;
            }
            let edge = &mut g.edges[e];
            let len = edge.length_m().max(1e-9);
            let n = edge.profile.len();
            for (k, z) in edge.profile.iter_mut().enumerate() {
                let d = if k == n - 1 {
                    len
                } else {
                    (k as f64 * PROFILE_STEP_M).min(len)
                };
                let w = if at_from { 1.0 - d / len } else { d / len };
                *z = round_mm(*z + delta * w);
            }
            if at_from {
                edge.profile[0] = h;
            } else {
                edge.profile[n - 1] = h;
            }
            moved += 1;
        }
    }
    moved
}

/// Solves every road height of `graph` together (its profiles are the
/// reference and are replaced, rounded to 1 mm).
pub fn surface_solve(graph: &mut RoadGraph, inputs: &Inputs<'_>, opt: &Options) -> Stats {
    let t0 = std::time::Instant::now();
    let empty = SurfacePlan::default();
    let plan = inputs.plan.unwrap_or(&empty);
    let g: &RoadGraph = graph;
    let nv = g.vertices.len();
    let refs: Vec<Vec<f64>> = g.edges.iter().map(|e| e.profile.clone()).collect();
    if refs.iter().any(Vec::is_empty) {
        // A graph without profiles: nothing to solve.
        return Stats::default();
    }
    let samples: Vec<Samples> = g
        .edges
        .iter()
        .zip(&refs)
        .map(|(e, r)| samples_of(&e.points, r.len()))
        .collect();
    let adj = g.adjacency();
    // The vertex references: the mean of the roads' ends (they agree after
    // `add_profiles`), the weight the highest of its roads'.
    let mut ref_v = vec![0.0; nv];
    let mut weight_v = vec![0.0; nv];
    for (v, edges) in adj.iter().enumerate() {
        let (mut s, mut k) = (0.0, 0.0);
        for &e in edges {
            let edge = &g.edges[e];
            let h = if edge.from.0 as usize == v {
                refs[e][0]
            } else {
                *refs[e].last().expect("profile")
            };
            s += h;
            k += 1.0;
            if !edge.tunnel {
                weight_v[v] = f64::max(weight_v[v], class_weight(edge.class));
            }
        }
        if k > 0.0 {
            ref_v[v] = s / k;
        }
    }
    let plan_of = plan.by_vertex(nv);
    let mut decks_of: BTreeMap<usize, Vec<(f64, f64)>> = BTreeMap::new();
    for d in inputs.decks {
        decks_of.entry(d.edge).or_default().push((d.from_m, d.to_m));
    }
    let mut model = Model {
        g,
        refs,
        samples,
        ref_v,
        weight_v,
        adj,
        plan,
        plan_of,
        through: vec![None; nv],
        main_at: vec![[false; 2]; g.edges.len()],
        side_at: vec![[false; 2]; g.edges.len()],
        connector: vec![false; g.edges.len()],
        decks_of,
        ties: inputs.ties,
        targets: inputs.targets,
        clearances: inputs.clearances,
        levels: inputs.levels,
        base: inputs
            .base
            .filter(|b| !inputs.levels.is_empty() && b.len() == g.edges.len()),
    };
    let through: Vec<Option<[usize; 2]>> = (0..nv)
        .map(|v| {
            if model.plan_of[v].is_some() {
                None
            } else {
                unplanned_through(&model, v)
            }
        })
        .collect();
    model.through = through;
    // Main and side roles at each end.
    let mut main_at = vec![[false; 2]; g.edges.len()];
    let mut side_at = vec![[false; 2]; g.edges.len()];
    let end_of = |e: usize, v: usize| usize::from(g.edges[e].from.0 as usize != v);
    for jp in &plan.junctions {
        let Some([a, b]) = jp.through else {
            continue;
        };
        for (k, arm) in jp.arms.iter().enumerate() {
            let end = usize::from(!arm.at_from);
            if k == a || k == b {
                main_at[arm.edge][end] = true;
            } else {
                side_at[arm.edge][end] = true;
            }
        }
    }
    for v in 0..nv {
        if let Some([a, b]) = model.through[v] {
            for &e in &model.adj[v] {
                if model.g.edges[e].from == model.g.edges[e].to {
                    continue;
                }
                if e == a || e == b {
                    main_at[e][end_of(e, v)] = true;
                } else {
                    side_at[e][end_of(e, v)] = true;
                }
            }
        }
    }
    model.main_at = main_at;
    model.side_at = side_at;
    model.connector = g
        .edges
        .iter()
        .map(|e| {
            e.from != e.to
                && !e.bridge
                && !e.tunnel
                && e.length_m() <= CONNECTOR_MAX_M
                && model.adj[e.from.0 as usize].len() >= 3
                && model.adj[e.to.0 as usize].len() >= 3
        })
        .collect();
    let mut stats = Stats {
        samples: model.refs.iter().map(Vec::len).sum(),
        junction_surfaces: plan.junctions.len(),
        ..Default::default()
    };
    // Source steeper than the class allows.
    for (e, edge) in g.edges.iter().enumerate() {
        if edge.bridge || edge.tunnel {
            continue;
        }
        let lim = limits(edge.class).0 + GRADE_ALLOWANCE;
        for i in 0..model.n(e).saturating_sub(1) {
            let d = model.interval(e, i);
            if d < 1.0 {
                continue;
            }
            let gr = (model.refs[e][i + 1] - model.refs[e][i]) / d;
            if gr.abs() > lim + 1e-9 {
                stats.source_steep.push(Steep {
                    edge: e,
                    at_m: model.samples[e].arcs[i],
                    grade: gr,
                    limit: lim,
                });
            }
        }
    }
    let solved = solve_blocks(&model, opt, &mut stats);
    drop(model);
    // Write the profiles.
    let Solved { vertex, interior } = solved;
    for (e, edge) in graph.edges.iter_mut().enumerate() {
        let n = edge.profile.len();
        let mut p = interior[e].clone();
        if p.len() != n {
            p = edge.profile.clone();
        }
        p[0] = vertex[edge.from.0 as usize].unwrap_or(p[0]);
        if n > 1 {
            p[n - 1] = vertex[edge.to.0 as usize].unwrap_or(p[n - 1]);
        }
        edge.profile = p;
    }
    // The worst moves: one per edge, the 20 largest.
    stats.worst_moves.sort_by(|a, b| {
        b.moved_m
            .abs()
            .total_cmp(&a.moved_m.abs())
            .then(a.edge.cmp(&b.edge))
    });
    let mut seen = std::collections::BTreeSet::new();
    stats.worst_moves.retain(|w| seen.insert(w.edge));
    stats.worst_moves.truncate(20);
    stats
        .relaxed
        .sort_by(|a, b| b.over.total_cmp(&a.over).then(a.kind.cmp(b.kind)));
    stats.relaxed.truncate(20);
    stats.seconds = t0.elapsed().as_secs_f64();
    stats
}

/// The committed heights.
struct Solved {
    vertex: Vec<Option<f64>>,
    interior: Vec<Vec<f64>>,
}

/// Where a node's value comes from in a block.
#[derive(Clone, Copy)]
enum Var {
    Free(u32),
    Fixed(f64),
    Absent,
}

fn solve_blocks(m: &Model<'_>, opt: &Options, stats: &mut Stats) -> Solved {
    let g = m.g;
    let ne = g.edges.len();
    let nv = g.vertices.len();
    let np = m.plan.junctions.len();
    // Blocks by the edges' middles.
    let (mut minx, mut minz) = (f64::INFINITY, f64::INFINITY);
    for p in &g.vertices {
        minx = minx.min(p[0]);
        minz = minz.min(p[1]);
    }
    if !minx.is_finite() {
        minx = 0.0;
        minz = 0.0;
    }
    if let Some([ax, az]) = opt.anchor {
        (minx, minz) = (ax, az);
    }
    let bm = opt.block_m.max(1.0);
    let mut bbox = Vec::with_capacity(ne);
    let mut blocks: BTreeMap<(i64, i64), Vec<usize>> = BTreeMap::new();
    for (e, edge) in g.edges.iter().enumerate() {
        let (mut lo, mut hi) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for p in &edge.points {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        bbox.push((lo, hi));
        let (a, b) = (
            g.vertices[edge.from.0 as usize],
            g.vertices[edge.to.0 as usize],
        );
        let mid = [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])];
        let key = (
            ((mid[1] - minz) / bm).floor() as i64,
            ((mid[0] - minx) / bm).floor() as i64,
        );
        blocks.entry(key).or_default().push(e);
    }
    let mut edge_done = vec![false; ne];
    let mut vertex = vec![None; nv];
    let mut plane: Vec<Option<[f64; 5]>> = vec![None; np];
    let mut interior: Vec<Vec<f64>> = vec![Vec::new(); ne];
    // Ties and targets by edge, ties by vertex.
    let mut ties_of: Vec<Vec<usize>> = vec![Vec::new(); ne];
    let mut ties_at: Vec<Vec<usize>> = vec![Vec::new(); nv];
    for (k, t) in m.ties.iter().enumerate() {
        if t.onto < ne && (t.vertex as usize) < nv {
            ties_of[t.onto].push(k);
            ties_at[t.vertex as usize].push(k);
        }
    }
    let mut targets_of: Vec<Vec<usize>> = vec![Vec::new(); ne];
    for (k, t) in m.targets.iter().enumerate() {
        if t.edge < ne {
            targets_of[t.edge].push(k);
        }
    }
    let mut clearances_of: Vec<Vec<usize>> = vec![Vec::new(); ne];
    for (k, c) in m.clearances.iter().enumerate() {
        if c.upper.0 < ne && c.lower.0 < ne {
            clearances_of[c.upper.0].push(k);
            clearances_of[c.lower.0].push(k);
        }
    }
    let mut levels_of: Vec<Vec<usize>> = vec![Vec::new(); ne];
    for (k, l) in m.levels.iter().enumerate() {
        if l.a.0 < ne && l.b.0 < ne {
            levels_of[l.a.0].push(k);
            levels_of[l.b.0].push(k);
        }
    }
    // The edges the bound holds: those with level rows and their
    // neighbours (a road dragged at its end drags the next one), and the
    // base heights of their vertices. A held edge may move up to 2 m if it
    // is no heavier than a minor road of the rows on it or beside it (it
    // takes the ramp), else as little as a main road's cap.
    let mut held = vec![false; ne];
    let mut width = vec![MAIN_CAP_M; ne];
    let mut base_v: Vec<Option<f64>> = vec![None; nv];
    if let Some(base) = m.base {
        let mut taker = vec![0.0f64; ne];
        for l in m.levels.iter().filter(|l| l.a.0 < ne && l.b.0 < ne) {
            let w = class_weight(g.edges[l.a.0].class);
            for e in [l.a.0, l.b.0] {
                held[e] = true;
                taker[e] = taker[e].max(w);
            }
            let edge = &g.edges[l.a.0];
            for v in [edge.from.0 as usize, edge.to.0 as usize] {
                for &f in &m.adj[v] {
                    taker[f] = taker[f].max(w);
                }
            }
        }
        for e in (0..ne).filter(|&e| !levels_of[e].is_empty()) {
            let edge = &g.edges[e];
            for v in [edge.from.0 as usize, edge.to.0 as usize] {
                for &f in &m.adj[v] {
                    held[f] = true;
                }
            }
        }
        for e in 0..ne {
            if class_weight(g.edges[e].class) <= taker[e] {
                width[e] = crate::junction_heights::MAX_STEP_M;
            }
        }
        for (e, edge) in g.edges.iter().enumerate() {
            let (b, n) = (&base[e], m.n(e));
            if held[e] && b.len() == n && n > 0 {
                base_v[edge.from.0 as usize].get_or_insert(b[0]);
                base_v[edge.to.0 as usize].get_or_insert(b[n - 1]);
            } else {
                held[e] = false;
            }
        }
    }
    // Planes touching each edge.
    let mut planes_of: Vec<Vec<u32>> = vec![Vec::new(); ne];
    for (j, jp) in m.plan.junctions.iter().enumerate() {
        for e in jp
            .arms
            .iter()
            .map(|a| a.edge)
            .chain(jp.inner.iter().copied())
        {
            if e < ne && !planes_of[e].contains(&(j as u32)) {
                planes_of[e].push(j as u32);
            }
        }
    }
    // Scratch, reset per block.
    let mut vvar = vec![u32::MAX; nv];
    let mut pvar = vec![u32::MAX; np];
    let mut ebase = vec![u32::MAX; ne];
    let mut in_block = vec![false; ne];
    let keys: Vec<(i64, i64)> = blocks.keys().copied().collect();
    for key in keys {
        let tb = std::time::Instant::now();
        let own = &blocks[&key];
        let (z0, x0) = (minz + key.0 as f64 * bm, minx + key.1 as f64 * bm);
        let (lo, hi) = (
            [x0 - opt.ring_m, z0 - opt.ring_m],
            [x0 + bm + opt.ring_m, z0 + bm + opt.ring_m],
        );
        // The free edges: own, and the context not solved yet.
        let mut free: Vec<usize> = own.clone();
        let mut context = 0;
        for dz in -1..=1 {
            for dx in -1..=1 {
                if dz == 0 && dx == 0 {
                    continue;
                }
                let Some(list) = blocks.get(&(key.0 + dz, key.1 + dx)) else {
                    continue;
                };
                for &e in list {
                    let (a, b) = bbox[e];
                    if edge_done[e] || b[0] < lo[0] || b[1] < lo[1] || a[0] > hi[0] || a[1] > hi[1]
                    {
                        continue;
                    }
                    free.push(e);
                    context += 1;
                }
            }
        }
        free.sort_unstable();
        for &e in &free {
            in_block[e] = true;
        }
        // Variables: vertices, samples, planes.
        let mut n = 0u32;
        let mut vlist: Vec<usize> = Vec::new();
        let mut plist: Vec<usize> = Vec::new();
        let touch_v = |v: usize, vvar: &mut Vec<u32>, n: &mut u32, vlist: &mut Vec<usize>| {
            if vertex[v].is_none() && vvar[v] == u32::MAX {
                vvar[v] = *n;
                *n += 1;
                vlist.push(v);
            }
        };
        for &e in &free {
            let edge = &g.edges[e];
            touch_v(edge.from.0 as usize, &mut vvar, &mut n, &mut vlist);
            touch_v(edge.to.0 as usize, &mut vvar, &mut n, &mut vlist);
            let k = m.n(e).saturating_sub(2);
            if k > 0 {
                ebase[e] = n;
                n += k as u32;
            }
            for &j in &planes_of[e] {
                let j = j as usize;
                if plane[j].is_none() && pvar[j] == u32::MAX {
                    pvar[j] = n;
                    n += m.plan.junctions[j].kind.unknowns() as u32;
                    plist.push(j);
                }
            }
        }
        for &v in &vlist {
            if let Some(j) = m.plan_of[v] {
                let j = j as usize;
                if plane[j].is_none() && pvar[j] == u32::MAX {
                    pvar[j] = n;
                    n += m.plan.junctions[j].kind.unknowns() as u32;
                    plist.push(j);
                }
            }
        }
        plist.sort_unstable();
        for &j in &plist.clone() {
            for &mv in &m.plan.junctions[j].members {
                touch_v(mv as usize, &mut vvar, &mut n, &mut vlist);
            }
        }
        let var = |node: Node| -> Var {
            match node {
                Node::V(v) => {
                    let v = v as usize;
                    if let Some(h) = vertex[v] {
                        Var::Fixed(h)
                    } else if vvar[v] != u32::MAX {
                        Var::Free(vvar[v])
                    } else {
                        Var::Absent
                    }
                }
                Node::S(e, i) => {
                    let e = e as usize;
                    if edge_done[e] {
                        Var::Fixed(interior[e][i as usize])
                    } else if in_block[e] {
                        Var::Free(ebase[e] + i - 1)
                    } else {
                        Var::Absent
                    }
                }
                Node::P(j, k) => {
                    let j = j as usize;
                    if let Some(s) = plane[j] {
                        Var::Fixed(s[k as usize])
                    } else if pvar[j] != u32::MAX {
                        Var::Free(pvar[j] + u32::from(k))
                    } else {
                        Var::Absent
                    }
                }
            }
        };
        // Rows and squares.
        let mut rows: Vec<RowDef> = Vec::new();
        let mut squares: Vec<SquareDef> = Vec::new();
        for &e in &free {
            let first = rows.len();
            m.edge_rows(e, &mut rows, &mut squares);
            if held[e] {
                m.hold_edge(e, first, &base_v, width[e], &mut rows);
            }
        }
        // The bound's vertices (once each).
        let mut hv: Vec<usize> = Vec::new();
        for &e in free.iter().filter(|&&e| held[e]) {
            hv.push(g.edges[e].from.0 as usize);
            hv.push(g.edges[e].to.0 as usize);
        }
        hv.sort_unstable();
        hv.dedup();
        for v in hv {
            if let Some(b) = base_v[v] {
                let mut lin = Lin::default();
                lin.add(Node::V(v as u32), 1.0);
                let owner = m.adj[v].iter().copied().find(|&e| held[e]).unwrap_or(0);
                // The narrowest of its held roads' bounds.
                let wv = m.adj[v]
                    .iter()
                    .filter(|&&e| held[e])
                    .map(|&e| width[e])
                    .fold(crate::junction_heights::MAX_STEP_M, f64::min);
                rows.push(RowDef {
                    lin,
                    lo: b - wv,
                    hi: b + wv,
                    kind: Kind::Bound,
                    owner: Owner::Held(owner as u32),
                });
            }
        }
        let mut vseen: Vec<usize> = Vec::new();
        for &e in &free {
            let edge = &g.edges[e];
            vseen.push(edge.from.0 as usize);
            vseen.push(edge.to.0 as usize);
        }
        vseen.sort_unstable();
        vseen.dedup();
        for &v in &vseen {
            m.vertex_rows(v, &mut rows);
        }
        // Every surface the block touches, solved already or not: a fixed
        // plane still holds the free samples of its arms.
        let mut relevant: Vec<usize> = plist.clone();
        for &e in &free {
            relevant.extend(planes_of[e].iter().map(|&j| j as usize));
        }
        for &v in &vseen {
            relevant.extend(m.plan_of[v].map(|j| j as usize));
        }
        relevant.sort_unstable();
        relevant.dedup();
        for &j in &relevant {
            m.plane_rows(j, &mut rows);
        }
        // A quadratic surface bends only as far as its roads ask.
        for &j in &plist {
            if m.plan.junctions[j].kind == SurfaceKind::Quadratic {
                for k in 2..5u8 {
                    let mut lin = Lin::default();
                    lin.add(Node::P(j as u32, k), 1.0);
                    squares.push(SquareDef {
                        lin,
                        target: 0.0,
                        weight: QUAD_WEIGHT,
                    });
                }
            }
        }
        // Vertex data.
        for &v in &vlist {
            let mut lin = Lin::default();
            lin.add(Node::V(v as u32), 1.0);
            squares.push(SquareDef {
                lin,
                target: m.ref_v[v],
                weight: m.weight_v[v].max(1.0),
            });
        }
        // Ties (once each).
        let mut tie_list: Vec<usize> = Vec::new();
        for &e in &free {
            tie_list.extend_from_slice(&ties_of[e]);
        }
        for &v in &vlist {
            tie_list.extend_from_slice(&ties_at[v]);
        }
        tie_list.sort_unstable();
        tie_list.dedup();
        for k in tie_list {
            let t = m.ties[k];
            let mut lin = Lin::default();
            lin.add(Node::V(t.vertex), 1.0);
            m.height_lin(t.onto, t.along, &mut lin, -1.0);
            rows.push(RowDef {
                lin,
                lo: 0.0,
                hi: 0.0,
                kind: Kind::Tie,
                owner: Owner::Vertex(t.vertex),
            });
        }
        for &e in &free {
            for &k in &targets_of[e] {
                let t = m.targets[k];
                let mut lin = Lin::default();
                m.height_lin(e, t.arc, &mut lin, 1.0);
                squares.push(SquareDef {
                    lin,
                    target: t.height,
                    weight: TARGET_WEIGHT,
                });
            }
        }
        // Clearances at grade-separated crossings (once each; elastic, by
        // the heavier road's weight: where fixed heights leave no room the
        // shortfall is listed, never infeasible).
        let mut clear_list: Vec<usize> = Vec::new();
        for &e in &free {
            clear_list.extend_from_slice(&clearances_of[e]);
        }
        clear_list.sort_unstable();
        clear_list.dedup();
        for k in clear_list {
            let c = m.clearances[k];
            let mut lin = Lin::default();
            m.height_lin(c.upper.0, c.upper.1, &mut lin, 1.0);
            m.height_lin(c.lower.0, c.lower.1, &mut lin, -1.0);
            let heavier = if class_weight(g.edges[c.upper.0].class)
                >= class_weight(g.edges[c.lower.0].class)
            {
                c.upper.0
            } else {
                c.lower.0
            };
            // 2 cm over what it needs: the ADMM ends within about 1 cm of
            // a row's bound (Liechtenstein: one crossing 1.1 cm short).
            rows.push(RowDef {
                lin,
                lo: c.min_m + CLEARANCE_MARGIN_M,
                hi: f64::INFINITY,
                kind: Kind::Clearance,
                owner: Owner::Edge(heavier as u32),
            });
        }
        // Touching roads at one height (W2c junction heights; once each;
        // elastic, by the heavier road's weight: the minor road's own
        // grade gives way first – it takes the ramp – and where fixed
        // heights leave no room the step is listed, never infeasible).
        let mut level_list: Vec<usize> = Vec::new();
        for &e in &free {
            level_list.extend_from_slice(&levels_of[e]);
        }
        level_list.sort_unstable();
        level_list.dedup();
        for k in level_list {
            let l = m.levels[k];
            let mut lin = Lin::default();
            m.height_lin(l.a.0, l.a.1, &mut lin, 1.0);
            m.height_lin(l.b.0, l.b.1, &mut lin, -1.0);
            let heavier =
                if class_weight(g.edges[l.a.0].class) >= class_weight(g.edges[l.b.0].class) {
                    l.a.0
                } else {
                    l.b.0
                };
            let tol = crate::junction_heights::LEVEL_TOL_M;
            rows.push(RowDef {
                lin,
                lo: -tol,
                hi: tol,
                kind: Kind::Level,
                owner: Owner::Edge(heavier as u32),
            });
        }
        // The caps (an extra unknown per capped free height).
        let mut caps: Vec<(u32, f64)> = Vec::new();
        for &v in &vlist {
            if m.vertex_capped(v) {
                caps.push((vvar[v], m.weight_v[v].max(1.0)));
            }
        }
        for &e in &free {
            if ebase[e] == u32::MAX {
                continue;
            }
            let w = class_weight(g.edges[e].class);
            for i in 1..m.n(e) - 1 {
                if m.capped(e, i) {
                    caps.push((ebase[e] + i as u32 - 1, w));
                }
            }
        }
        let n_main = n as usize;
        // Elastic inequality rows (grades, curvature, junction changes,
        // cross slopes): a slack each, its square weighted far above the
        // roads' own profiles – the limits hold wherever they can, and
        // where they cannot all hold (fixed heights too far apart) the
        // stretch is relaxed and listed, never infeasible. The equalities
        // (surfaces, decks, ties) always hold together (all flat does).
        let mut slack_of: Vec<u32> = Vec::new();
        let mut n_slack = 0u32;
        let mut row_info: Vec<(f64, [f64; 2])> = Vec::with_capacity(rows.len());
        for r in &rows {
            let soft = matches!(
                r.kind,
                Kind::Grade
                    | Kind::Curvature
                    | Kind::Junction
                    | Kind::CrossSlope
                    | Kind::Clearance
                    | Kind::Level
                    | Kind::Bound
            );
            let w = match r.owner {
                // R2 (W2c (1)): a connecting road's grade and curvature are
                // goals that give way – it takes the whole height between
                // the roads it joins (a steep ramp) before they move.
                Owner::Edge(e)
                    if m.connector[e as usize]
                        && matches!(r.kind, Kind::Grade | Kind::Curvature | Kind::Junction) =>
                {
                    class_weight(g.edges[e as usize].class) * CONNECTOR_YIELD
                }
                Owner::Edge(e) => class_weight(g.edges[e as usize].class),
                Owner::Held(_) => HOLD_WEIGHT,
                Owner::Vertex(v) => m.weight_v[v as usize].max(1.0),
                Owner::Plane(j) => {
                    m.weight_v[m.plan.junctions[j as usize].vertex as usize].max(1.0)
                }
            };
            let at = r
                .lin
                .terms
                .first()
                .map_or([0.0, 0.0], |&(node, _)| match node {
                    Node::S(e, i) => m.samples[e as usize].pos[i as usize],
                    Node::V(v) => g.vertices[v as usize],
                    Node::P(j, _) => g.vertices[m.plan.junctions[j as usize].vertex as usize],
                });
            row_info.push((if soft { w } else { 0.0 }, at));
        }
        let soft_count = row_info.iter().filter(|r| r.0 > 0.0).count();
        let nu = n_main + caps.len() + soft_count;
        // Assemble the problem in deviations x = h − reference.
        let mut prob = qp::Problem {
            n: nu,
            q: vec![0.0; nu],
            a: qp::Rows::new(),
            ..Default::default()
        };
        let mut kinds: Vec<(Kind, Owner)> = Vec::new();
        let resolve = |lin: &Lin, terms: &mut Vec<(u32, f64)>| -> Option<f64> {
            terms.clear();
            let mut c = 0.0;
            for &(node, coef) in &lin.terms {
                match var(node) {
                    Var::Free(k) => {
                        terms.push((k, coef));
                        c += coef * m.reference(node);
                    }
                    Var::Fixed(h) => c += coef * h,
                    Var::Absent => return None,
                }
            }
            Some(c)
        };
        let mut terms = Vec::new();
        let mut placed: Vec<[f64; 2]> = Vec::new();
        let slack_base = (n_main + caps.len()) as u32;
        for (r, &(w, at)) in rows.iter().zip(&row_info) {
            let Some(c) = resolve(&r.lin, &mut terms) else {
                continue;
            };
            if terms.is_empty() {
                continue;
            }
            if w > 0.0 {
                let sv = slack_base + n_slack;
                n_slack += 1;
                terms.push((sv, -1.0));
                prob.p.push((sv, sv, 2.0 * SOFT_WEIGHT * w));
                slack_of.push(sv);
            } else {
                slack_of.push(u32::MAX);
            }
            prob.a.push(terms.iter().copied());
            prob.l.push(r.lo - c);
            prob.u.push(r.hi - c);
            kinds.push((r.kind, r.owner));
            placed.push(at);
        }
        prob.n = (slack_base + n_slack) as usize;
        prob.q.truncate(prob.n);
        for s in &squares {
            let Some(c) = resolve(&s.lin, &mut terms) else {
                continue;
            };
            if terms.is_empty() {
                continue;
            }
            // w (aᵀx + b)²: P += 2w a aᵀ, q += 2w b a.
            let b = c - s.target;
            for (x, &(k1, c1)) in terms.iter().enumerate() {
                prob.q[k1 as usize] += 2.0 * s.weight * b * c1;
                for (y, &(k2, c2)) in terms.iter().enumerate().skip(x) {
                    let mut v = 2.0 * s.weight * c1 * c2;
                    if y != x && k1 == k2 {
                        v += v;
                    }
                    prob.p.push((k1, k2, v));
                }
            }
        }
        for (k, &(xv, w)) in caps.iter().enumerate() {
            let a = (n_main + k) as u32;
            let wc = 2.0 * CAP_WEIGHT * w;
            prob.p.push((xv, xv, wc));
            prob.p.push((a, a, wc));
            prob.p.push((xv, a, -wc));
            prob.a.push([(a, 1.0)]);
            prob.l.push(-MAIN_CAP_M);
            prob.u.push(MAIN_CAP_M);
            kinds.push((Kind::Grade, Owner::Vertex(u32::MAX)));
            slack_of.push(u32::MAX);
            placed.push([0.0, 0.0]);
        }
        let n_rows = prob.m();
        let sol = qp::solve(&prob, &opt.qp);
        // Values of the free heights.
        let value = |node: Node| -> f64 {
            match var(node) {
                Var::Free(k) => match node {
                    Node::P(..) => sol.x[k as usize],
                    _ => m.reference(node) + sol.x[k as usize],
                },
                Var::Fixed(h) => h,
                Var::Absent => m.reference(node),
            }
        };
        // Commit: own edges' samples, their vertices, the planes of those.
        let mut newly_v: Vec<usize> = Vec::new();
        let mut v_values: Vec<(usize, f64)> = Vec::new();
        let mut s_values: Vec<(usize, Vec<f64>)> = Vec::new();
        for &e in own {
            let nn = m.n(e);
            let mut p = Vec::with_capacity(nn);
            for i in 0..nn {
                p.push(round_mm(value(m.node(e, i))));
            }
            s_values.push((e, p));
            let edge = &g.edges[e];
            for v in [edge.from.0 as usize, edge.to.0 as usize] {
                if vertex[v].is_none() && !newly_v.contains(&v) {
                    newly_v.push(v);
                    v_values.push((v, round_mm(value(Node::V(v as u32)))));
                }
            }
        }
        let mut p_values: Vec<(usize, [f64; 5])> = Vec::new();
        for &j in &plist {
            let v0 = m.plan.junctions[j].vertex as usize;
            if newly_v.contains(&v0) {
                let mut s = [0.0; 5];
                for (k, x) in s
                    .iter_mut()
                    .enumerate()
                    .take(m.plan.junctions[j].kind.unknowns())
                {
                    *x = (value(Node::P(j as u32, k as u8)) * 1e6).round() / 1e6;
                }
                p_values.push((j, s));
            }
        }
        // Report: rows violated, owned by what this block commits.
        for (r, &(kind, owner)) in kinds.iter().enumerate() {
            if owner == Owner::Vertex(u32::MAX) {
                continue;
            }
            let mine = match owner {
                Owner::Edge(e) | Owner::Held(e) => own.binary_search(&(e as usize)).is_ok(),
                Owner::Vertex(v) => newly_v.contains(&(v as usize)),
                Owner::Plane(j) => p_values.iter().any(|p| p.0 == j as usize),
            };
            if !mine {
                continue;
            }
            // The row without its slack.
            let ax = sol.ax[r]
                + if slack_of[r] != u32::MAX {
                    sol.x[slack_of[r] as usize]
                } else {
                    0.0
                };
            let over = (prob.l[r] - ax).max(ax - prob.u[r]);
            if over > VIOLATION_M {
                let s = stats.violated.entry(kind.name()).or_insert((0, 0.0));
                s.0 += 1;
                s.1 = f64::max(s.1, over);
                stats.relaxed.push(Relaxed {
                    kind: kind.name(),
                    at: placed[r],
                    over,
                });
            }
        }
        for &e in own {
            for i in 1..m.n(e).saturating_sub(1) {
                let node = m.node(e, i);
                if let Var::Free(k) = var(node) {
                    let x = sol.x[k as usize].abs();
                    stats.moved_max_m = stats.moved_max_m.max(x);
                    if x > 1.0 {
                        stats.worst_moves.push(Moved {
                            edge: e,
                            at_m: m.samples[e].arcs[i],
                            moved_m: sol.x[k as usize],
                            capped: m.capped(e, i),
                        });
                    }
                    if m.capped(e, i) {
                        stats.main_moved_max_m = stats.main_moved_max_m.max(x);
                        if x > MAIN_CAP_M + 0.01 {
                            stats.main_over_cap += 1;
                        }
                    }
                }
            }
        }
        for &(v, _) in &v_values {
            if let Var::Free(k) = var(Node::V(v as u32)) {
                let x = sol.x[k as usize].abs();
                stats.moved_max_m = stats.moved_max_m.max(x);
                if m.vertex_capped(v) {
                    stats.main_moved_max_m = stats.main_moved_max_m.max(x);
                    if x > MAIN_CAP_M + 0.01 {
                        stats.main_over_cap += 1;
                    }
                }
            }
        }
        stats.blocks.push(BlockStats {
            block: key,
            own_edges: own.len(),
            context_edges: context,
            unknowns: nu,
            rows: n_rows,
            nnz_l: sol.nnz_l,
            iterations: sol.iterations,
            factorisations: sol.factorisations,
            solved: sol.status == qp::Status::Solved,
            prim_res: sol.prim_res,
            seconds: tb.elapsed().as_secs_f64(),
        });
        // Reset the scratch, then commit.
        for &v in &vlist {
            vvar[v] = u32::MAX;
        }
        for &j in &plist {
            pvar[j] = u32::MAX;
        }
        for &e in &free {
            ebase[e] = u32::MAX;
            in_block[e] = false;
        }
        for (v, h) in v_values {
            vertex[v] = Some(h);
        }
        for (j, s) in p_values {
            plane[j] = Some(s);
        }
        for (e, p) in s_values {
            interior[e] = p;
            edge_done[e] = true;
        }
    }
    Solved { vertex, interior }
}
