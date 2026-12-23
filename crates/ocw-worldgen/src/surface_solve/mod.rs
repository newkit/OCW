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
//! - **Constraints** (all linear): the class grade + 1 % (30 %; paths and
//!   tracks follow their own terrain, spec 4.3 *Grade limits*: their own
//!   grade, at least 30 %, + 1 %; where the source is steeper – listed as
//!   `source_steep` – the climb is spread), the vertical
//!   curvature inside roads (on paths and tracks never less than their own
//!   profile's change), through every way split, across every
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
//! - **No humps from the rows themselves:** a surface that follows its
//!   roads is held as one only where one fits them ([`SURFACE_FIT_M`]; the
//!   junction plan makes no W2b cluster that misses, this is the guard);
//!   a last interval shorter than [`MIN_INTERVAL_M`] before a vertex is
//!   held on the line of its neighbours (a `short_end` row) instead of
//!   being skipped by the curvature rows, and the junction rows reach
//!   past it (`Model::near_idx`); a connecting road's curvature holds in
//!   full, widened only to what its ramp between the roads it joins
//!   needs ([`ramp_change`]). The stored profiles'
//!   check ([`crate::profile_check`]) counts what is left.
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

mod blocks;
pub mod ldl;
mod local;
pub mod qp;
pub mod synthetic;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use ocw_world::graph::{PROFILE_STEP_M, RoadClass, RoadGraph};

use crate::profile::{change_limit, grade_limit, junction_grade};
use crate::surface_plan::{SurfaceKind, SurfacePlan};
use blocks::{Solved, solve_blocks};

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
/// … and its grade limit (and its change of grade into a junction without
/// a surface) weighs this much of the others': it becomes a steep ramp
/// before the roads it joins leave their own profiles (listed as relaxed,
/// never a step: its curvature holds in full, widened only to what the
/// ramp needs, [`ramp_change`]; on paths and tracks, which follow their
/// terrain, the curvature gives way too).
pub const CONNECTOR_YIELD: f64 = 1e-4;
/// … except that its grade limit weighs this much: ten times its change of
/// grade into a junction, so it bends at its ends before it gets steeper
/// than its class in the middle, still far below every road it joins.
pub const CONNECTOR_GRADE_YIELD: f64 = 1e-3;
/// A side road at a junction without a surface is followed this far at
/// most onto the through road's carriageway (m; R1, W2c (1)) …
pub const MAX_ON_ROAD_M: f64 = 15.0;
/// … in steps this long (m).
pub const ON_ROAD_STEP_M: f64 = 0.25;
/// How much more change of grade than its own profile makes a path or
/// track may take at a sample (spec 4.3 *Grade limits*: they follow their
/// terrain; the class's change limit holds where the terrain is gentler).
pub const OWN_CHANGE_ALLOWANCE: f64 = 0.01;
/// Minor ways' change of grade at a junction: 8 points per 5 m (Q3 (c)).
pub const MINOR_CHANGE_PER_M: f64 = 0.08 / 5.0;
/// The change of grade per metre (at least its class's) a connecting road
/// of class `c`, `len` metres long, needs to climb `rise` metres between
/// two level ends: a ramp bending at `κ` over its whole length climbs at
/// most `κ·len²/4`, so `4·|rise|/len²` with a margin
/// ([`RAMP_CHANGE_MARGIN`]). R2's steep ramp between two roads metres
/// apart in height bends that fast and no faster: a step never. (With its
/// curvature given way altogether, a clearance or a junction's rows put a
/// step into it: a primary under a trunk bridge near Santiago del Teide
/// fell 5 m in 5 m, 99 %.)
///
/// Such a ramp is twice as steep in its middle as on average. Where that
/// is over its class's limit the road bends at its two ends instead and
/// climbs evenly between: with `room` metres between the level surfaces at
/// its ends and the grade limit `G` it climbs `G·(room − G/κ)`, so
/// `κ = G²/(G·room − rise)`, at most [`RAMP_CHANGE_FULL`].
///
/// A street of an old town leaves the level carriageway of one road and
/// meets the next one's: bending at what a ramp over its whole length
/// needs it spent that length bending, and what it had to climb came out in
/// the middle at twice the street's own grade (Calle Bélgica: 28 % on the
/// ground, 53 % solved).
pub fn ramp_change(c: RoadClass, len: f64, room: f64, rise: f64) -> f64 {
    let own = change_limit(c);
    if len <= 1e-3 {
        return own;
    }
    let whole = own.max(RAMP_CHANGE_MARGIN * 4.0 * rise.abs() / (len * len));
    let Some(g) = grade_limit(c).filter(|_| bends_at_ends(c, len, rise)) else {
        return whole;
    };
    let rise = RAMP_RISE_MARGIN * rise.abs();
    let left = g * room - rise;
    let ends = if left > 1e-6 {
        (g * g / left).min(RAMP_CHANGE_FULL)
    } else {
        RAMP_CHANGE_FULL
    };
    whole.max(ends)
}

/// Whether a connecting road bends at its two ends and climbs evenly in
/// between ([`ramp_change`]): where a ramp over its whole length would be
/// steeper than its class's grade in its middle.
pub fn bends_at_ends(c: RoadClass, len: f64, rise: f64) -> bool {
    grade_limit(c).is_some_and(|g| 2.0 * RAMP_RISE_MARGIN * rise.abs() > g * len)
}

/// The margin on a connecting ramp's change of grade over its whole length
/// ([`ramp_change`]).
pub const RAMP_CHANGE_MARGIN: f64 = 1.5;
/// The margin on a connecting road's rise ([`ramp_change`]).
pub const RAMP_RISE_MARGIN: f64 = 1.25;
/// A connecting road bends no faster than this for its class's grade
/// (change of grade per metre: 15 points per 5 m, a kerb-side transition
/// of 10 m from level to the class grade; [`ramp_change`]).
pub const RAMP_CHANGE_FULL: f64 = 0.03;
/// How far from a level row over 2 m on level ground its roads' own heights
/// are loose (m along the roads) …
pub const LOOSE_M: f64 = 40.0;
/// … and what they weigh there. Two profiles over 2 m apart on level ground
/// cannot both be right; at full weight, and capped to it as a through road
/// ([`MAIN_CAP_M`]), each road returned to its own within two samples of the
/// row, at the steepest its class allows (Punta de la Carretera: 27 %
/// between two halves of a street that climbs 10 %). At a hundredth and
/// without the cap the deviation fades over some 30 m instead of 10.
pub const LOOSE_WEIGHT: f64 = 0.01;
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
/// Intervals shorter than this carry no curvature row (m); the sample
/// before such an interval (a profile's short last one before its vertex)
/// is held on the line through its neighbours instead ([`Kind::ShortEnd`]),
/// and the rows at the vertex measure grades from the next sample on.
const MIN_INTERVAL_M: f64 = 1.0;
/// The weight of a short end's row ([`MIN_INTERVAL_M`]), like the
/// junction heights' bound: above every road's own rows, so the sample
/// next to a vertex is never the lever that lifts or drops a road's end
/// (Calle Valois: 1.5 m above both its neighbours, 0.9 m from the
/// junction, so a side road's first metres could climb).
pub const SHORT_END_WEIGHT: f64 = HOLD_WEIGHT;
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
/// A surface that follows its roads (a cluster's, a long fork's: W2b) is
/// held as one surface only where one fits them
/// ([`ocw_world::junction::plan::SURFACE_FIT_M`]: the plan makes no such
/// cluster, this catches the rest); where one does not, its junctions are
/// solved as junctions without a surface.
pub const SURFACE_FIT_M: f64 = ocw_world::junction::plan::SURFACE_FIT_M;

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
        change_limit(c) * dbar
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
    /// A crossing without a junction and without tags (2026-12-21): the
    /// lower way dips under. Its row gives way before the lower way's
    /// ramps get steeper than [`DIP_GRADE`] (cycle and foot paths) and
    /// before the upper road leaves its cap ([`MAIN_CAP_M`], soft, within
    /// [`DIP_CAP_M`] of the crossing) – what is left short is listed
    /// (`crossing.short`), never faked.
    pub dip: bool,
}

/// The steepest ramp of a cycle or foot path dipping under a road (rule
/// 4 of 2026-12-21: "at most about 6 %"); where the path's own terrain
/// is steeper, its own grade and [`DIP_STEEPER`] more.
pub const DIP_GRADE: f64 = 0.06;
/// How much steeper than its own terrain a dipping path may get where the
/// terrain is steeper than [`DIP_GRADE`] already.
pub const DIP_STEEPER: f64 = 0.02;
/// The ramp grade holds this far from the crossing beyond the length a
/// dip of the row's depth takes at [`DIP_GRADE`] (m).
pub const DIP_RAMP_EXTRA_M: f64 = 40.0;
/// The upper road at a dip is capped this far either side of the
/// crossing (m), whatever its class.
pub const DIP_CAP_M: f64 = 60.0;
/// The price of a metre a dip is short (its slack's linear cost, an
/// exact penalty; a path's own profile costs 1 per m² and sample): far
/// above what lowering a way costs, below the upper road's cap (its
/// excess costs [`CAP_WEIGHT`] × 2 × the class weight per m² and sample)
/// and the ramp grade ([`DIP_RAMP_WEIGHT`]). Where the headroom cannot be
/// reached, a crossing's three rows push the upper road beyond its cap: a
/// primary by 0.13 m at this price, by 0.41 m at 5,000.
pub const DIP_COST: f64 = 1_000.0;
/// The weight of a dip row's slack (relative, as [`SOFT_WEIGHT`] times
/// it): a small square beside [`DIP_COST`], for the solver's
/// conditioning.
pub const DIP_WEIGHT: f64 = 1e-4;
/// The ramp grade rows of a dip weigh this many times their road's
/// class weight (so a ramp is not made steeper to meet the headroom).
pub const DIP_RAMP_WEIGHT: f64 = 100.0;

/// A way that OSM tags as rising or falling (`incline=up|down|±N%`) along
/// edge `edge` ([`crate::inclines`]): every sample no lower (`rising`) or
/// no higher than the one before it, from the edge's `from` vertex to its
/// `to` vertex – elastic like a grade, so a ramp mapped as descending from
/// a bridge deck to the dyke is never drawn climbing to it (the deck held
/// under the ramps' feet: Haag – Bendern, 2026-12-21).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Incline {
    pub edge: usize,
    pub rising: bool,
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
    /// The ways tagged as rising or falling ([`Incline`]).
    pub inclines: &'a [Incline],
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
    /// The block-local solve (spec 4.7.5 E1): the graph (uncut) solved
    /// whole on a first build, else block by block on the 8 km blocks with
    /// a margin of their neighbours' roads, a rebuild's clean blocks held
    /// at their stored heights ([`crate::road_blocks`]; the cut comes after
    /// the solve); `None`: the blocks with their context rings (the whole
    /// region at once).
    pub local: Option<&'a crate::road_blocks::LocalInput>,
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
    /// Threads for the blocks (1, the default: one block after the other in
    /// the fixed order; 0: all cores). The result is the same bits for every
    /// count; at most [`Options::mem_budget`] of blocks run at once.
    pub threads: usize,
    /// The blocks' fixed order (spec 4.7 *Checkerboard height solve*):
    /// it defines the result, the threads only run it faster.
    pub order: SolveOrder,
    /// The memory the blocks running at once may take together (bytes;
    /// each block estimated at [`BLOCK_BYTES_PER_UNKNOWN`] per unknown); 0:
    /// half of the memory available when the solve starts. A block larger
    /// than the budget runs alone.
    pub mem_budget: u64,
    /// Each block's solve a stage of the build profile (time and peak
    /// memory; one thread only): the block-by-block modes (4.7.5 E1).
    pub stage_blocks: bool,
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
            threads: 1,
            order: SolveOrder::Checkerboard,
            mem_budget: 0,
            stage_blocks: false,
        }
    }
}

/// The fixed order of the height solve's blocks (spec 4.7 *Checkerboard
/// height solve*).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SolveOrder {
    /// By rows of growing z, west to east inside a row (before v10.91):
    /// each block sees its southern and western neighbours solved, so the
    /// blocks form a chain and hardly run together.
    Sequential,
    /// Four colours by the parity of the block's row and column – (even,
    /// even), (even, odd), (odd, even), (odd, odd) – each colour's blocks
    /// in the row order: blocks of one colour are two blocks apart and
    /// never read or write each other's roads, so a colour runs at once
    /// and a region is four rounds long.
    #[default]
    Checkerboard,
}

/// A block's estimated memory per free height (bytes; its heights,
/// profile samples and surface unknowns with nothing committed, before
/// the slacks and caps of its problem): the biggest block of the quarter
/// of Black Forest north (about 0.7 million free heights, 2.5 million
/// unknowns with the slacks) took about 1.9 GB above the stage's floor;
/// 3 KB gives it 2.1 GB.
pub const BLOCK_BYTES_PER_UNKNOWN: u64 = 3_000;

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
    /// Of `seconds`: building the block's rows, then the QP solve.
    pub prepare_s: f64,
    pub qp_s: f64,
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

/// A surface one surface of its kind could not fit (not held as one).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Uneven {
    /// Its vertex (the first member).
    pub vertex: u32,
    pub members: usize,
    /// The largest miss of the best fit (m).
    pub off_m: f64,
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
    /// The surfaces that follow their roads (W2b clusters and long forks)
    /// and how many of them one surface could not fit
    /// ([`SURFACE_FIT_M`]): solved as junctions without a surface.
    pub following_surfaces: usize,
    pub uneven_surfaces: Vec<Uneven>,
    pub seconds: f64,
    /// The block-local solve's report (spec 4.7.5 E1).
    pub local: Option<crate::road_blocks::LocalReport>,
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
            "surface solve: {} samples, {} junction surfaces ({} following their roads, {} of them too uneven for one surface: off by more than {SURFACE_FIT_M} m, up to {:.2} m), {} blocks ({} at the iteration limit), {} unknowns, {} iterations, {:.1} s; main roads moved up to {:.3} m ({} samples beyond the {MAIN_CAP_M} m cap), any road up to {:.2} m; {} intervals steeper in the source than their class allows; rows violated by more than {VIOLATION_M} m: {}",
            self.samples,
            self.junction_surfaces,
            self.following_surfaces,
            self.uneven_surfaces.len(),
            self.uneven_surfaces
                .iter()
                .map(|u| u.off_m)
                .fold(0.0, f64::max),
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
    /// A dip's ramp grade on edge `e` ([`DIP_RAMP_WEIGHT`]).
    Ramp(u32),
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
    Incline,
    ShortEnd,
    Dip,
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
            Kind::Incline => "incline",
            Kind::ShortEnd => "short_end",
            Kind::Dip => "dip",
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
    /// The change of grade per metre each road may make: its class's,
    /// on a connecting road whose ends lie further apart in height than a
    /// ramp of that can climb what its ramp needs ([`ramp_change`]).
    max_change: Vec<f64>,
    decks_of: BTreeMap<usize, Vec<(f64, f64)>>,
    /// Per edge tagged with an incline: whether it rises from `from`.
    inclines_of: BTreeMap<usize, bool>,
    /// Per cycle or foot path near a dip: the samples (first, last) whose
    /// intervals keep the dip's ramp grade ([`DIP_GRADE`]).
    ramps_of: BTreeMap<usize, Vec<(usize, usize)>>,
    /// The stretches of an edge (m along it) whose own profile's height is
    /// contradicted by a level row ([`loose_stretches`]).
    loose_of: BTreeMap<usize, Vec<(f64, f64)>>,
    /// Per upper road of a dip: the samples (first, last) capped.
    dip_caps_of: BTreeMap<usize, Vec<(usize, usize)>>,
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

    /// The sample the rows at a vertex measure grades from: the one next
    /// to the vertex at the `at_from` end of `e`, or the one after it where
    /// that lies within [`MIN_INTERVAL_M`] of the vertex (a short last
    /// interval: its sample is held on the line, [`Kind::ShortEnd`]). Only
    /// on roads with a grade limit: a path's or track's short last interval
    /// keeps leaving it out of the vertex rows (a tunnel's straight line
    /// through a junction row tilted the footpaths around its portal by up
    /// to 83 m: Teno, 2026-12-22).
    fn near_idx(&self, e: usize, at_from: bool) -> usize {
        let i = self.idx(e, at_from, 1);
        if self.n(e) > 2
            && grade_limit(self.g.edges[e].class).is_some()
            && self.dist(e, at_from, i) < MIN_INTERVAL_M
        {
            self.idx(e, at_from, 2)
        } else {
            i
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
        let (max_grade, max_change) = (grade_limit(edge.class), self.max_change[e]);
        let structure = edge.bridge || edge.tunnel;
        let w = class_weight(edge.class);
        let decks = self.decks_of.get(&e);
        let in_deck =
            |s: f64| decks.is_some_and(|d| d.iter().any(|&(a, b)| s > a + 1e-6 && s < b - 1e-6));
        // Grades (on paths and tracks their own: they follow their terrain).
        for i in 0..n - 1 {
            let d = self.interval(e, i);
            if d < 1e-3 {
                continue;
            }
            // Inside the acceptance (class + 1 %, part 5) by a margin. Where
            // the source is steeper (listed) the solve spreads the climb
            // over the neighbouring samples, as `relimit_grades` did; where
            // fixed heights leave no room the elastic row gives way and is
            // listed. Paths and tracks have no limit: their row allows
            // their own grade (at least the junction grade), so it never
            // pulls them off their terrain or drags a road they meet, but
            // still ties every sample to the next – also across the short
            // last interval before a vertex, which carries no curvature row
            // (without it a tunnel's straight line ran on from its portal
            // and ended 117 m above its own end: Teno, 2026-12-20).
            // A dip's ramp (2026-12-21; only cycle and foot paths have
            // them): at most 6 %, or a little steeper than the path's own
            // terrain where that is steeper already.
            let ramp = self.on_ramp(e, i);
            let g = match max_grade {
                _ if ramp => {
                    let own = ((r[i + 1] - r[i]) / d).abs();
                    if own > DIP_GRADE - GRADE_MARGIN {
                        own + DIP_STEEPER
                    } else {
                        DIP_GRADE - GRADE_MARGIN
                    }
                }
                Some(g) => g + GRADE_ALLOWANCE - GRADE_MARGIN,
                None => {
                    let own = ((r[i + 1] - r[i]) / d).abs();
                    own.max(junction_grade(edge.class)) + GRADE_ALLOWANCE
                }
            };
            let mut lin = Lin::default();
            lin.add(self.node(e, i + 1), 1.0).add(self.node(e, i), -1.0);
            rows.push(RowDef {
                lin,
                lo: -g * d,
                hi: g * d,
                kind: Kind::Grade,
                owner: if ramp { Owner::Ramp(e as u32) } else { owner },
            });
        }
        // OSM's incline: no sample above (falling) or below (rising) the
        // one before it.
        if let Some(&rising) = self.inclines_of.get(&e) {
            for i in 0..n - 1 {
                let mut lin = Lin::default();
                lin.add(self.node(e, i + 1), 1.0).add(self.node(e, i), -1.0);
                let (lo, hi) = if rising {
                    (0.0, f64::INFINITY)
                } else {
                    (f64::NEG_INFINITY, 0.0)
                };
                rows.push(RowDef {
                    lin,
                    lo,
                    hi,
                    kind: Kind::Incline,
                    owner,
                });
            }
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
                let loose = self.loose_of.get(&e).is_some_and(|v| {
                    v.iter()
                        .any(|&(a, b)| (a..=b).contains(&self.samples[e].arcs[i]))
                });
                sq.push(SquareDef {
                    lin,
                    target: r[i],
                    weight: if loose { LOOSE_WEIGHT * w } else { w },
                });
            }
            if d0 < MIN_INTERVAL_M || d1 < MIN_INTERVAL_M {
                // A short interval: the sample on the line through its
                // neighbours, within the class's change of grade (the
                // height a parabola of that curvature leaves there). Roads
                // with a grade limit only, like [`Model::near_idx`].
                if d0 + d1 > 1e-3 && max_grade.is_some() {
                    let (a, b) = (d1 / (d0 + d1), d0 / (d0 + d1));
                    let mut lin = Lin::default();
                    lin.add(node, 1.0)
                        .add(self.node(e, i - 1), -a)
                        .add(self.node(e, i + 1), -b);
                    let bnd = 0.5 * max_change * d0 * d1;
                    rows.push(RowDef {
                        lin,
                        lo: -bnd,
                        hi: bnd,
                        kind: Kind::ShortEnd,
                        owner,
                    });
                }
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
                // Paths and tracks (no grade limit) follow their terrain:
                // their own profile's change of grade is always allowed,
                // the class limit only where the terrain is gentler.
                let mut b = max_change * 0.5 * (d0 + d1);
                if max_grade.is_none() {
                    b = b.max(change_ref.abs() + OWN_CHANGE_ALLOWANCE);
                }
                let b = CHANGE_SCALE * b;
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
        let (ia, ib) = (self.near_idx(a, fa), self.near_idx(b, fb));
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
            if let Some((lin, change_ref, dbar)) = self.through_lin(v, a, b) {
                let ca = self.g.edges[a].class;
                let cb = self.g.edges[b].class;
                let k = change_limit(ca).max(change_limit(cb));
                // A split between two paths or tracks: their own change of
                // grade is allowed (they follow their terrain).
                let mut bnd = k * dbar;
                if grade_limit(ca).is_none() && grade_limit(cb).is_none() {
                    bnd = bnd.max(change_ref.abs() + OWN_CHANGE_ALLOWANCE);
                }
                let bnd = CHANGE_SCALE * bnd;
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
        let (ia, ib) = (self.near_idx(a, fa), self.near_idx(b, fb));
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
            let is = self.near_idx(s, fs);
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
            // C1 leaving the surface (from the next sample on where the
            // one after the mouth is within a metre: a short last interval).
            let i0 = self.idx(e, arm.at_from, last);
            let mut i1 = self.idx(e, arm.at_from, last + 1);
            if last + 2 < n
                && (self.dist(e, arm.at_from, i1) - self.dist(e, arm.at_from, i0)).abs()
                    < MIN_INTERVAL_M
            {
                i1 = self.idx(e, arm.at_from, last + 2);
            }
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
            let mut bnd = junction_change(self.g.edges[e].class, d);
            let r = &self.refs[e];
            if self.connector[e]
                && bends_at_ends(
                    self.g.edges[e].class,
                    self.samples[e].len,
                    r[r.len() - 1] - r[0],
                )
            {
                // It leaves the surface as fast as it bends on.
                bnd = bnd.max(self.max_change[e] * d);
            }
            rows.push(RowDef {
                lin,
                lo: -CHANGE_SCALE * bnd,
                hi: CHANGE_SCALE * bnd,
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
                let mut g = junction_grade(self.g.edges[e].class) + GRADE_ALLOWANCE;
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
    /// Never on a bridge or in a tunnel: their own profile is no data (the
    /// line between the structure's ends, at a vertex touched only by
    /// structures the inverse-length mean of its anchored ends – the feet
    /// of two 12 m ramps held the Haag – Bendern deck 3 m under the dyke
    /// its ramps fall to, 2026-12-21), so a deck follows its approaches,
    /// its clearances and the ramps' inclines, as its missing data term
    /// says.
    /// Whether interval `i` of edge `e` (samples `i`, `i + 1`) is on a
    /// dip's ramp.
    fn on_ramp(&self, e: usize, i: usize) -> bool {
        self.ramps_of
            .get(&e)
            .is_some_and(|v| v.iter().any(|&(a, b)| i + 1 >= a && i < b.max(a + 1)))
    }

    /// Whether sample `i` of edge `e` lies on a stretch whose own height is
    /// loose ([`loose_stretches`]).
    fn loose(&self, e: usize, i: usize) -> bool {
        self.loose_of.get(&e).is_some_and(|v| {
            v.iter()
                .any(|&(a, b)| (a..=b).contains(&self.samples[e].arcs[i]))
        })
    }

    /// The weight of vertex `v`'s own height: loose where every road there
    /// is.
    fn data_v(&self, v: usize) -> f64 {
        let w = self.weight_v[v].max(1.0);
        let loose = !self.loose_of.is_empty()
            && !self.adj[v].is_empty()
            && self.adj[v].iter().all(|&e| {
                self.g.edges[e].from.0 as usize == v && self.loose(e, 0)
                    || self.g.edges[e].to.0 as usize == v && self.loose(e, self.n(e) - 1)
            });
        if loose { LOOSE_WEIGHT * w } else { w }
    }

    fn capped(&self, e: usize, i: usize) -> bool {
        let edge = &self.g.edges[e];
        if edge.bridge || edge.tunnel {
            return false;
        }
        if self
            .dip_caps_of
            .get(&e)
            .is_some_and(|v| v.iter().any(|&(a, b)| i >= a && i <= b))
        {
            return true;
        }
        // Its own height is no more the measure there.
        if self.loose(e, i) && !capped_class(edge.class) {
            return false;
        }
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

// --- surfaces that fit their roads ------------------------------------------------

/// Whether surface `jp` follows its roads (W2b: a cluster, or a fork whose
/// mouths lie far out – a quadratic surface).
fn follows_roads(jp: &crate::surface_plan::JunctionPlan) -> bool {
    jp.members.len() > 1 || jp.kind == SurfaceKind::Quadratic
}

/// The nodes surface `jp` holds (members, the samples of the edges inside
/// and of every arm up to its mouth, as [`Model::plane_rows`] puts them
/// on it), as positions and the roads' own heights there.
fn surface_nodes(
    g: &RoadGraph,
    adj: &[Vec<usize>],
    jp: &crate::surface_plan::JunctionPlan,
) -> Vec<([f64; 2], f64)> {
    let arms: Vec<(usize, bool, f64)> = jp
        .arms
        .iter()
        .map(|a| (a.edge, a.at_from, a.mouth_m))
        .collect();
    ocw_world::junction::plan::surface_nodes(g, adj, &jp.members, &jp.inner, &arms)
}

/// The largest miss (m) of the best surface of `kind` through `nodes`
/// around `p0` ([`ocw_world::junction::plan::surface_fit_m`]).
pub fn surface_fit_m(kind: SurfaceKind, p0: [f64; 2], nodes: &[([f64; 2], f64)]) -> f64 {
    ocw_world::junction::plan::surface_fit_m(kind == SurfaceKind::Quadratic, p0, nodes)
}

/// The plan without the surfaces that follow their roads but that one
/// surface of their kind cannot fit ([`SURFACE_FIT_M`]; `None`: all fit),
/// the number of surfaces that follow their roads, and those left out.
fn fitting_plan(g: &RoadGraph, plan: &SurfacePlan) -> (Option<SurfacePlan>, usize, Vec<Uneven>) {
    let mut following = 0;
    let mut uneven = Vec::new();
    if g.edges.iter().any(|e| e.profile.is_empty()) {
        return (None, 0, uneven);
    }
    let adj = g.adjacency();
    let keep: Vec<bool> = plan
        .junctions
        .iter()
        .map(|jp| {
            if !follows_roads(jp) {
                return true;
            }
            following += 1;
            let p0 = g.vertices[jp.vertex as usize];
            let off = surface_fit_m(jp.kind, p0, &surface_nodes(g, &adj, jp));
            if off > SURFACE_FIT_M {
                uneven.push(Uneven {
                    vertex: jp.vertex,
                    members: jp.members.len(),
                    off_m: off,
                });
                false
            } else {
                true
            }
        })
        .collect();
    if uneven.is_empty() {
        return (None, following, uneven);
    }
    let junctions = plan
        .junctions
        .iter()
        .zip(&keep)
        .filter(|(_, k)| **k)
        .map(|(j, _)| j.clone())
        .collect();
    (Some(SurfacePlan { junctions }), following, uneven)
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

/// The samples near the dips of `clearances` (2026-12-21): on every
/// cycle and foot path within reach of a dip whose lower way is one – the
/// length its depth takes at [`DIP_GRADE`] and [`DIP_RAMP_EXTRA_M`] – the
/// ramp grade; on each dip's upper road within [`DIP_CAP_M`] of the
/// crossing, the cap. Each as runs (first, last sample) per edge, in a
/// fixed order.
type Runs = BTreeMap<usize, Vec<(usize, usize)>>;

fn dip_zones(g: &RoadGraph, samples: &[Samples], clearances: &[Clearance]) -> (Runs, Runs) {
    let mut ramps: Runs = BTreeMap::new();
    let mut caps: Runs = BTreeMap::new();
    let dips: Vec<&Clearance> = clearances.iter().filter(|c| c.dip).collect();
    if dips.is_empty() {
        return (ramps, caps);
    }
    let is_path = |c: RoadClass| matches!(c, RoadClass::Path | RoadClass::Cycleway);
    // Every path's box, to find the ones near a dip.
    let boxes: Vec<Option<[f64; 4]>> = g
        .edges
        .iter()
        .zip(samples)
        .map(|(e, s)| {
            (is_path(e.class) && !e.bridge && !e.tunnel && !s.pos.is_empty()).then(|| {
                s.pos.iter().fold(
                    [
                        f64::INFINITY,
                        f64::INFINITY,
                        f64::NEG_INFINITY,
                        f64::NEG_INFINITY,
                    ],
                    |b, p| {
                        [
                            b[0].min(p[0]),
                            b[1].min(p[1]),
                            b[2].max(p[0]),
                            b[3].max(p[1]),
                        ]
                    },
                )
            })
        })
        .collect();
    let add = |runs: &mut Runs, e: usize, idx: &[usize]| {
        // Consecutive indices as runs.
        let mut k = 0;
        while k < idx.len() {
            let mut j = k;
            while j + 1 < idx.len() && idx[j + 1] == idx[j] + 1 {
                j += 1;
            }
            runs.entry(e).or_default().push((idx[k], idx[j]));
            k = j + 1;
        }
    };
    for c in dips {
        let up = c.upper.0;
        let su = c.upper.1;
        let idx: Vec<usize> = (0..samples[up].arcs.len())
            .filter(|&i| (samples[up].arcs[i] - su).abs() <= DIP_CAP_M)
            .collect();
        add(&mut caps, up, &idx);
        if !is_path(g.edges[c.lower.0].class) {
            continue;
        }
        let at = point_along(&g.edges[c.lower.0].points, c.lower.1);
        let reach = c.min_m / DIP_GRADE + DIP_RAMP_EXTRA_M;
        for (e, b) in boxes.iter().enumerate() {
            let Some(b) = b else {
                continue;
            };
            if at[0] < b[0] - reach
                || at[0] > b[2] + reach
                || at[1] < b[1] - reach
                || at[1] > b[3] + reach
            {
                continue;
            }
            let idx: Vec<usize> = samples[e]
                .pos
                .iter()
                .enumerate()
                .filter(|(_, p)| seg_len(**p, at) <= reach)
                .map(|(i, _)| i)
                .collect();
            add(&mut ramps, e, &idx);
        }
    }
    for runs in [&mut ramps, &mut caps] {
        for v in runs.values_mut() {
            v.sort_unstable();
            v.dedup();
        }
    }
    (ramps, caps)
}

/// The stretches whose own profile's height is contradicted by a level row
/// over [`crate::junction_heights::MAX_STEP_M`] on level ground
/// ([`crate::junction_heights::Level::over`]): within [`LOOSE_M`] of such a
/// row along roads no heavier than its own two, structures aside. There the
/// height weighs [`LOOSE_WEIGHT`], the shape (the change of grade) as ever.
fn loose_stretches(
    g: &RoadGraph,
    samples: &[Samples],
    adj: &[Vec<usize>],
    levels: &[crate::junction_heights::Level],
) -> BTreeMap<usize, Vec<(f64, f64)>> {
    let mut out: BTreeMap<usize, Vec<(f64, f64)>> = BTreeMap::new();
    let ne = g.edges.len();
    for l in levels.iter().filter(|l| l.over && l.a.0 < ne && l.b.0 < ne) {
        for (e, s) in [l.a, l.b] {
            let most = class_weight(g.edges[e].class);
            out.entry(e).or_default().push((s - LOOSE_M, s + LOOSE_M));
            let ends = |e: usize| (g.edges[e].from.0 as usize, g.edges[e].to.0 as usize);
            let mut left: BTreeMap<usize, f64> = BTreeMap::new();
            let mut open = vec![
                (ends(e).0, LOOSE_M - s),
                (ends(e).1, LOOSE_M - (samples[e].len - s)),
            ];
            while let Some((v, m)) = open.pop() {
                if m <= 0.0 || left.get(&v).is_some_and(|&x| x >= m) {
                    continue;
                }
                left.insert(v, m);
                for &f in &adj[v] {
                    let edge = &g.edges[f];
                    if f == e || edge.bridge || edge.tunnel || class_weight(edge.class) > most {
                        continue;
                    }
                    let len = samples[f].len;
                    let (from, to) = ends(f);
                    if from == v {
                        out.entry(f).or_default().push((0.0, m));
                        open.push((to, m - len));
                    }
                    if to == v {
                        out.entry(f).or_default().push((len - m, len));
                        open.push((from, m - len));
                    }
                }
            }
        }
    }
    // One stretch each where they overlap.
    for v in out.values_mut() {
        v.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut one: Vec<(f64, f64)> = Vec::new();
        for &(a, b) in v.iter() {
            match one.last_mut() {
                Some(x) if a <= x.1 => x.1 = x.1.max(b),
                _ => one.push((a, b)),
            }
        }
        *v = one;
    }
    out
}

/// No junction surfaces.
static NO_PLAN: SurfacePlan = SurfacePlan {
    junctions: Vec::new(),
};

/// The model of `g`'s solve: its references, samples and the roles of its
/// roads (`None`: a graph without profiles).
fn model<'a>(g: &'a RoadGraph, inputs: &Inputs<'a>) -> Option<Model<'a>> {
    let plan = inputs.plan.unwrap_or(&NO_PLAN);
    let nv = g.vertices.len();
    let refs: Vec<Vec<f64>> = g.edges.iter().map(|e| e.profile.clone()).collect();
    if refs.iter().any(Vec::is_empty) {
        return None;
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
            // A bridge's or tunnel's end height is no data (the deck's
            // line, or the inverse-length mean along the structure): a
            // vertex touched only by structures keeps the least weight.
            if !edge.tunnel && !edge.bridge {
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
    let inclines_of: BTreeMap<usize, bool> =
        inputs.inclines.iter().map(|i| (i.edge, i.rising)).collect();
    let (ramps_of, dip_caps_of) = dip_zones(g, &samples, inputs.clearances);
    let loose_of = loose_stretches(g, &samples, &adj, inputs.levels);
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
        max_change: Vec::new(),
        decks_of,
        inclines_of,
        ramps_of,
        loose_of,
        dip_caps_of,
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
    // The level metres at a connecting road's two ends: up to the mouths of
    // the surfaces it leaves.
    let mut mouth_of: BTreeMap<usize, [f64; 2]> = BTreeMap::new();
    for arm in model.plan.junctions.iter().flat_map(|j| &j.arms) {
        mouth_of.entry(arm.edge).or_default()[usize::from(!arm.at_from)] = arm.mouth_m;
    }
    model.max_change = g
        .edges
        .iter()
        .enumerate()
        .map(|(e, edge)| {
            let r = &model.refs[e];
            if model.connector[e] && !r.is_empty() && grade_limit(edge.class).is_some() {
                let len = model.samples[e].len;
                let level: f64 = mouth_of.get(&e).map_or(0.0, |m| m[0] + m[1]);
                ramp_change(edge.class, len, len - level, r[r.len() - 1] - r[0])
            } else {
                change_limit(edge.class)
            }
        })
        .collect();
    Some(model)
}

/// Solves every road height of `graph` together (its profiles are the
/// reference and are replaced, rounded to 1 mm).
pub fn surface_solve(graph: &mut RoadGraph, inputs: &Inputs<'_>, opt: &Options) -> Stats {
    let t0 = std::time::Instant::now();
    let g: &RoadGraph = graph;
    // The surfaces that follow their roads, held only where one fits.
    let (kept_plan, following, uneven) = match inputs.plan {
        Some(p) => fitting_plan(g, p),
        None => (None, 0, Vec::new()),
    };
    let inputs = &Inputs {
        plan: kept_plan.as_ref().or(inputs.plan),
        ..*inputs
    };
    let Some(model) = crate::stages::time("solve: model and rows", || model(g, inputs)) else {
        // A graph without profiles: nothing to solve.
        return Stats::default();
    };
    let plan = model.plan;
    let mut stats = Stats {
        samples: model.refs.iter().map(Vec::len).sum(),
        junction_surfaces: plan.junctions.len() + uneven.len(),
        following_surfaces: following,
        uneven_surfaces: uneven,
        ..Default::default()
    };
    // Source steeper than the class allows (paths and tracks have no limit).
    for (e, edge) in g.edges.iter().enumerate() {
        let Some(grade) = grade_limit(edge.class) else {
            continue;
        };
        if edge.bridge || edge.tunnel {
            continue;
        }
        let lim = grade + GRADE_ALLOWANCE;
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
    let solved = crate::stages::time("solve: blocks", || {
        let solved = match inputs.local {
            Some(li) => local::solve_local(&model, opt, li, &mut stats),
            None => solve_blocks(&model, opt, &mut stats),
        };
        crate::stages::note("blocks", stats.blocks.len());
        crate::stages::note("own edges", stats.blocks.iter().map(|b| b.own_edges).sum());
        crate::stages::note("unknowns", stats.unknowns());
        crate::stages::note("rows", stats.blocks.iter().map(|b| b.rows).sum());
        crate::stages::note("L nonzeros", stats.blocks.iter().map(|b| b.nnz_l).sum());
        crate::stages::note("iterations", stats.iterations());
        crate::stages::note(
            "factorisations",
            stats.blocks.iter().map(|b| b.factorisations).sum(),
        );
        solved
    });
    drop(model);
    // Write the profiles.
    crate::stages::start("solve: write profiles");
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
    crate::stages::end();
    stats.seconds = t0.elapsed().as_secs_f64();
    stats
}
